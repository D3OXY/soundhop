import AppKit
import ServiceManagement

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
  private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
  private let menu = NSMenu()
  private let status = NSMenuItem(title: "Starting…", action: nil, keyEquivalent: "")
  private let login = NSMenuItem(
    title: "Launch at Login", action: #selector(toggleLogin), keyEquivalent: "")
  private let enable = NSMenuItem(
    title: "Stream to Windows", action: #selector(toggleEnabled), keyEquivalent: "")
  private let mute = NSMenuItem(
    title: "Mute Mac While Streaming", action: #selector(toggleMute), keyEquivalent: "")
  private let defaults = UserDefaults.standard
  private var capture: Capture?
  private var retry = Date.distantPast
  private var lastBlock = Date.distantPast
  private var lastCheck = Date.distantPast
  private var blocks: UInt32 = 0
  private var sleeping = false

  func applicationDidFinishLaunching(_ notification: Notification) {
    defaults.register(defaults: ["mute": true, "enabled": true])
    menu.delegate = self
    for entry in [
      status, .separator(), enable, mute, .separator(), login,
      NSMenuItem(title: "Quit Soundhop", action: #selector(quit), keyEquivalent: "q"),
    ] {
      entry.target = self
      menu.addItem(entry)
    }
    item.menu = menu
    show("Waiting for Windows")
    let resources = Bundle.main.resourceURL!
    let ip =
      (try? String(contentsOf: resources.appendingPathComponent("destination"), encoding: .utf8))
      ?? ""
    var addr = in_addr()
    _ = inet_pton(AF_INET, ip.trimmingCharacters(in: .whitespacesAndNewlines), &addr)
    guard let key = try? Data(contentsOf: resources.appendingPathComponent("soundhop.key")),
      key.count == 32,
      key.withUnsafeBytes({
        sh_start($0.bindMemory(to: UInt8.self).baseAddress, UInt32(bigEndian: addr.s_addr))
      })
    else {
      show("Startup failed · Check pairing key and network")
      enable.action = nil
      mute.action = nil
      return
    }
    let center = NSWorkspace.shared.notificationCenter
    center.addObserver(
      self, selector: #selector(sleep), name: NSWorkspace.willSleepNotification, object: nil)
    center.addObserver(
      self, selector: #selector(wake), name: NSWorkspace.didWakeNotification, object: nil)
    let timer = Timer(
      timeInterval: 0.2, target: self, selector: #selector(tick), userInfo: nil, repeats: true)
    RunLoop.main.add(timer, forMode: .common)
    tick()
  }

  private func show(_ text: String, streaming: Bool = false) {
    if status.title == text { return }
    status.title = text
    item.button?.toolTip = "Soundhop · \(text)"
    item.button?.image = NSImage(
      systemSymbolName: streaming ? "waveform.circle.fill" : "waveform.circle",
      accessibilityDescription: "Soundhop")
  }

  @objc private func tick() {
    let flags = sh_status()
    let enabled = defaults.bool(forKey: "enabled")
    guard enabled, !sleeping, flags & 1 != 0 else {
      capture = nil
      show(enabled ? "Waiting for Windows" : "Streaming paused")
      return
    }
    let now = Date()
    guard now >= retry else { return }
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
        try newCapture.start()
        capture = newCapture
        lastBlock = Date()
        show("Connecting to Windows…")
        return
      }
      let playing = flags & 2 != 0
      try capture?.setMuted(playing && defaults.bool(forKey: "mute"))
      let path = flags & 4 != 0 ? "Tailscale" : "LAN"
      let local = capture?.muted == true ? "Mac muted" : "Mac playing"
      show(
        playing ? "Windows via \(path) · \(local)" : "Waiting for playback · \(path)",
        streaming: playing)
    } catch {
      capture = nil
      show("\(error) · Retrying")
      retry = Date().addingTimeInterval(5)
    }
  }

  func menuNeedsUpdate(_ menu: NSMenu) {
    enable.state = defaults.bool(forKey: "enabled") ? .on : .off
    mute.state = defaults.bool(forKey: "mute") ? .on : .off
    login.state = SMAppService.mainApp.status == .enabled ? .on : .off
  }

  @objc private func toggleMute() {
    defaults.set(!defaults.bool(forKey: "mute"), forKey: "mute")
    tick()
  }

  @objc private func toggleEnabled() {
    defaults.set(!defaults.bool(forKey: "enabled"), forKey: "enabled")
    retry = .distantPast
    tick()
  }

  @objc private func toggleLogin() {
    do {
      let app = SMAppService.mainApp
      if app.status == .enabled {
        try app.unregister()
      } else if app.status == .requiresApproval {
        SMAppService.openSystemSettingsLoginItems()
      } else {
        try app.register()
      }
    } catch {
      NSAlert(error: error).runModal()
    }
  }

  @objc private func sleep() {
    sleeping = true
    capture = nil
  }
  @objc private func wake() {
    sleeping = false
    retry = Date().addingTimeInterval(1.5)
  }
  @objc private func quit() { NSApp.terminate(nil) }
  func applicationWillTerminate(_ notification: Notification) { capture = nil }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.run()
