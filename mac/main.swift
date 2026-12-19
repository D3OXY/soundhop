import AppKit
import ServiceManagement
import SwiftUI

final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate, ObservableObject {
  @Published private(set) var status = "Waiting for Windows"
  @Published private(set) var detail = "Looking for your PC on LAN and Tailscale."
  @Published private(set) var login = false
  @Published private(set) var enabled = true
  @Published private(set) var mute = true
  @Published private(set) var useMic = false
  @Published private(set) var micDetail = "Use your PC’s input in Mac apps."
  @Published private(set) var available = false

  @Published private(set) var settingsVisible = false
  @Published var showingPairing = false
  @Published private(set) var pairing = false
  @Published private(set) var pairingError: String?
  @Published private(set) var address = ""

  private var window: NSWindow?
  private var timer: Timer?
  private var capture: Capture?
  private var microphone: Microphone?
  private var retry = Date.distantPast
  private var lastBlock = Date.distantPast
  private var lastCheck = Date.distantPast
  private var quietUntil = Date.distantPast
  private var blocks: UInt32 = 0
  private var sleeping = false

  func applicationDidFinishLaunching(_ notification: Notification) {
    let event = NSAppleEventManager.shared().currentAppleEvent
    let loginLaunch =
      event?.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue
      == OSType(keyAELaunchedAsLogInItem)
      || event?.paramDescriptor(forKeyword: AEKeyword(keyAELaunchedAsLogInItem)) != nil
    let defaults = UserDefaults.standard
    defaults.register(defaults: ["mute": true, "enabled": true])
    useMic = defaults.bool(forKey: "useMic")
    mute = defaults.bool(forKey: "mute")
    enabled = defaults.bool(forKey: "enabled")
    let center = NSWorkspace.shared.notificationCenter
    center.addObserver(
      self, selector: #selector(sleep), name: NSWorkspace.willSleepNotification, object: nil)
    center.addObserver(
      self, selector: #selector(wake), name: NSWorkspace.didWakeNotification, object: nil)
    address = defaults.string(forKey: "receiverAddress") ?? ""
    do {
      if let key = try Pairing.load() {
        start(key: key, ip: Pairing.address(address) ?? 0)
      } else {
        showingPairing = true
      }
    } catch {
      show("Pairing unavailable", String(describing: error))
    }
    if !loginLaunch { showSettings() }
  }

  @discardableResult
  private func start(key: Data, ip: UInt32) -> Bool {
    timer?.invalidate()
    microphone = nil
    capture = nil
    guard
      key.withUnsafeBytes({
        sh_start($0.bindMemory(to: UInt8.self).baseAddress, ip, enabled && !sleeping)
      })
    else {
      sh_enable(false)
      available = false
      show("Couldn’t start Soundhop", "Check your network and reopen Soundhop.")
      return false
    }
    available = true
    retry = .distantPast
    tick()
    return true
  }

  func editPairing() {
    pairingError = nil
    showingPairing = true
  }

  @MainActor
  func connect(code: String, destination: String, selected: Pairing.PC?) async {
    guard !pairing, let ip = Pairing.address(destination) else { return }
    pairing = true
    pairingError = nil
    defer { pairing = false }
    do {
      let key: Data
      if code.isEmpty {
        guard let stored = try Pairing.load() else { throw Pairing.Failure.invalid }
        key = stored
      } else {
        key = try await Task.detached(priority: .userInitiated) {
          try Pairing.pair(code: code, ip: ip, selected: selected)
        }.value
      }
      address = destination
      UserDefaults.standard.set(destination, forKey: "receiverAddress")
      if start(key: key, ip: ip) {
        showingPairing = false
      } else {
        pairingError = detail
      }
    } catch {
      pairingError = String(describing: error)
    }
  }

  func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool
  {
    showSettings()
    return false
  }

  func applicationDidBecomeActive(_ notification: Notification) {
    login = SMAppService.mainApp.status == .enabled
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

  private func showSettings() {
    login = SMAppService.mainApp.status == .enabled
    if window == nil {
      let host = NSHostingController(rootView: SettingsView(app: self))
      host.safeAreaRegions = []
      let panel = NSWindow(contentViewController: host)
      panel.delegate = self
      panel.title = "Soundhop"
      panel.styleMask = [.titled, .closable, .fullSizeContentView]
      panel.titlebarAppearsTransparent = true
      panel.titleVisibility = .hidden
      panel.isReleasedWhenClosed = false
      panel.setContentSize(host.view.fittingSize)
      panel.appearance = NSAppearance(named: .darkAqua)
      panel.isMovableByWindowBackground = true
      panel.backgroundColor = NSColor(srgbRed: 0.062, green: 0.071, blue: 0.084, alpha: 1)
      window = panel
    }
    let screen =
      NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) } ?? NSScreen.main
    if let panel = window, let frame = screen?.visibleFrame {
      panel.contentView?.layoutSubtreeIfNeeded()
      panel.setFrameOrigin(
        NSPoint(
          x: (frame.midX - panel.frame.width / 2).rounded(),
          y: (frame.midY - panel.frame.height / 2).rounded()))
    }
    NSApp.activate(ignoringOtherApps: true)
    window?.makeKeyAndOrderFront(nil)
    settingsVisible = true
  }

  func windowWillClose(_ notification: Notification) {
    settingsVisible = false
  }

  private func show(_ text: String, _ subtitle: String) {
    if status != text { status = text }
    if detail != subtitle { detail = subtitle }
  }

  private func schedule(_ delay: TimeInterval) {
    let interval = useMic ? min(delay, 0.35) : delay
    let next = Timer(
      timeInterval: interval, target: self, selector: #selector(tick), userInfo: nil, repeats: false)
    next.tolerance = interval * 0.1
    timer = next
    RunLoop.main.add(next, forMode: .common)
  }

  @objc private func tick() {
    timer?.invalidate()
    if available && useMic && !sleeping {
      let message = updateMic()
      if micDetail != message { micDetail = message }
    } else {
      microphone = nil
    }
    guard available, enabled, !sleeping else {
      capture = nil
      if available {
        show("Mac audio paused", "System audio stays on this Mac.")
        if useMic && !sleeping { schedule(0.35) }
      }
      return
    }
    let flags = sh_status()
    guard flags & 1 != 0 else {
      capture = nil
      show(
        "Waiting for Windows",
        address.isEmpty
          ? "Looking for your PC on the local network."
          : "Checking the local network and your saved address.")
      schedule(0.8)
      return
    }
    let now = Date()
    guard now >= retry else {
      schedule(retry.timeIntervalSince(now))
      return
    }
    if blocks != sh_blocks() {
      blocks = sh_blocks()
      lastBlock = now
    }
    if now.timeIntervalSince(lastCheck) > 1 {
      if capture?.needsRestart == true || now.timeIntervalSince(lastBlock) > 3 { capture = nil }
      lastCheck = now
    }
    do {
      if capture == nil {
        let newCapture = Capture()
        try newCapture.start(excludingSelf: microphone != nil)
        capture = newCapture
        lastBlock = Date()
        quietUntil = .distantPast
        show("Connecting to Windows", "Starting system audio capture…")
        schedule(0.2)
        return
      }
      let quiet = sh_quiet()
      let playing = flags & 2 != 0
      // The receiver stops reporting playback when silence is suppressed.
      // Preserve an existing mute briefly while fresh audio reaches Windows.
      if quiet { quietUntil = now.addingTimeInterval(1.0) }
      let holdingMute = capture?.muted == true && now < quietUntil
      try capture?.setMuted(mute && (playing || holdingMute))
      capture?.setActive(!quiet)
      let path: String
      if flags & 4 == 0 {
        path = "LAN"
      } else if let ip = Pairing.address(address), (0x6440_0000...0x647F_FFFF).contains(ip) {
        // Tailscale addresses use the shared 100.64.0.0/10 range.
        path = "Tailscale"
      } else {
        path = "direct IP"
      }
      if quiet {
        show("Ready to stream", "Connected via \(path) · No audio playing")
      } else if playing {
        let local = capture?.muted == true ? "Mac muted" : "Mac playing"
        show("Streaming to Windows", "Connected via \(path) · \(local)")
      } else {
        show("Waiting for playback", "Connected to Windows via \(path)")
      }
      schedule(quiet ? 0.5 : 0.2)
    } catch {
      capture = nil
      show("Retrying capture", "\(error)")
      retry = Date().addingTimeInterval(5)
      schedule(5)
    }
  }

  private func updateMic() -> String {
    let input = Microphone.input
    let feed = Microphone.feed
    guard input != 0, feed != 0 else {
      microphone = nil
      return "Install SoundhopMicrophone.pkg and restart."
    }
    guard Microphone.inUse(input) else {
      microphone = nil
      return "Select Soundhop Microphone in your app."
    }
    if microphone != nil && !Microphone.inUse(feed) { microphone = nil }
    if microphone == nil {
      // Rebuild the system tap with the feed process excluded before sending audio.
      capture = nil
      do {
        let mic = Microphone()
        try mic.start(feed)
        microphone = mic
      } catch {
        return "Couldn’t open the microphone feed."
      }
    }
    if sh_mic_receiving() { return "Receiving audio from Windows." }
    return sh_status() & 1 == 0 ? "Waiting for Windows." : "Allow microphone sharing in the PC tray."
  }

  func setUseMic(_ value: Bool) {
    useMic = value
    UserDefaults.standard.set(value, forKey: "useMic")
    if !value { micDetail = "Use your PC’s input in Mac apps." }
    tick()
  }

  func setMute(_ value: Bool) {
    mute = value
    UserDefaults.standard.set(value, forKey: "mute")
    tick()
  }

  func setEnabled(_ value: Bool) {
    enabled = value
    UserDefaults.standard.set(value, forKey: "enabled")
    if !value { capture = nil }
    sh_enable(value)
    retry = .distantPast
    tick()
  }

  func setLogin(_ value: Bool) {
    do {
      let app = SMAppService.mainApp
      if !value {
        try app.unregister()
      } else if app.status == .requiresApproval {
        SMAppService.openSystemSettingsLoginItems()
      } else {
        try app.register()
      }
    } catch {
      NSAlert(error: error).runModal()
    }
    login = SMAppService.mainApp.status == .enabled
  }

  @objc private func sleep() {
    sleeping = true
    microphone = nil
    capture = nil
    timer?.invalidate()
    sh_enable(false)
  }

  @objc private func wake() {
    sleeping = false
    if enabled { sh_enable(true) }
    tick()
  }

  func applicationWillTerminate(_ notification: Notification) {
    microphone = nil
    capture = nil
  }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.run()
