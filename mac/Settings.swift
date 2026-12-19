import SwiftUI

private let jade = Color(red: 0.28, green: 0.92, blue: 0.73)

struct SettingsView: View {
  @ObservedObject var app: AppDelegate

  var body: some View {
    VStack(spacing: 0) {
      HStack(spacing: 6) {
        Image(systemName: "waveform").foregroundStyle(jade)
        Text("Soundhop").font(.system(size: 14, weight: .semibold, design: .rounded))
      }
      .frame(height: 42)
      if app.showingPairing {
        PairingView(app: app, address: app.address)
      } else {
        WaveArtwork()
          .frame(height: 104)
          .opacity(app.enabled ? 1 : 0.22)
          .accessibilityHidden(true)
        VStack(spacing: 5) {
          Text(app.status).font(.system(size: 22, weight: .semibold)).tracking(-0.55)
          Text(app.detail).font(.system(size: 12.5)).foregroundStyle(.white.opacity(0.64))
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .frame(height: 62)

        VStack(spacing: 0) {
          setting(
            "hifispeaker.2", "Stream to Windows", "Send system audio to your paired PC.",
            Binding(get: { app.enabled }, set: app.setEnabled)
          )
          .disabled(!app.available)
          separator
          setting(
            "speaker.slash", "Mute Mac", "Silence local speakers while streaming.",
            Binding(get: { app.mute }, set: app.setMute)
          )
          .disabled(!app.available || !app.enabled)
          .opacity(app.enabled ? 1 : 0.45)
          separator
          setting(
            "mic", "Use Windows microphone", app.micDetail,
            Binding(get: { app.useMic }, set: app.setUseMic)
          )
          .disabled(!app.available)
          separator
          setting(
            "power", "Launch at login", "Start quietly in the background.",
            Binding(get: { app.login }, set: app.setLogin))
        }
        .padding(.horizontal, 16)
        .background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 18))
        .overlay(RoundedRectangle(cornerRadius: 18).stroke(.white.opacity(0.08), lineWidth: 1))
        .padding(.horizontal, 20)
        .padding(.top, 17)

      }
      HStack(spacing: 6) {
        if !app.showingPairing {
          Button(action: app.editPairing) {
            Label("Pair with Windows", systemImage: "link")
          }.buttonStyle(.plain).foregroundStyle(jade)
        } else {
          Label("Encrypted pairing", systemImage: "lock.fill").font(.system(size: 12))
        }
        Spacer()
        Button("Quit Soundhop") { NSApp.terminate(nil) }
          .buttonStyle(.plain).keyboardShortcut("q").disabled(app.pairing)
          .foregroundStyle(.white.opacity(0.8)).font(.system(size: 12, weight: .medium))
          .padding(.horizontal, 10).padding(.vertical, 5)
          .background(.white.opacity(0.065), in: Capsule())
      }
      .foregroundStyle(.white.opacity(0.55))
      .padding(.horizontal, 28)
      .frame(height: 60)
      .background(
        Button("Close") { NSApp.keyWindow?.performClose(nil) }.keyboardShortcut("w").hidden())
    }
    .frame(width: 440)
    .background {
      ZStack {
        Color(red: 0.062, green: 0.071, blue: 0.084)
        RadialGradient(
          colors: [jade.opacity(0.14), .clear], center: UnitPoint(x: 0.45, y: 0.16),
          startRadius: 0, endRadius: 210)
      }.ignoresSafeArea()
    }
    .environment(\.colorScheme, .dark)
    .ignoresSafeArea()
  }

  private var separator: some View {
    Rectangle().fill(.white.opacity(0.075)).frame(height: 1).padding(.leading, 46)
  }

  private func setting(
    _ symbol: String, _ title: String, _ subtitle: String, _ value: Binding<Bool>
  ) -> some View {
    HStack(spacing: 12) {
      Image(systemName: symbol)
        .font(.system(size: 15, weight: .medium))
        .foregroundStyle(value.wrappedValue ? jade : Color.secondary)
        .frame(width: 34, height: 34)
        .background(
          (value.wrappedValue ? jade : Color.white).opacity(0.09),
          in: RoundedRectangle(cornerRadius: 10)
        )
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 3) {
        Text(title).font(.system(size: 13.5, weight: .medium))
        Text(subtitle).font(.system(size: 11.5)).foregroundStyle(.white.opacity(0.6))
      }
      Spacer(minLength: 6)
      Toggle(title, isOn: value).toggleStyle(.switch).labelsHidden().tint(jade)
    }
    .frame(height: 63)
    .contentShape(Rectangle())
  }
}

private struct PairingView: View {
  @ObservedObject var app: AppDelegate
  @State var address: String
  @State private var code = ""
  @State private var nearby: [Pairing.PC] = []
  @State private var selected: Pairing.PC?
  @FocusState private var focused: Bool

  private var destination: String { address.trimmingCharacters(in: .whitespacesAndNewlines) }
  private var invalidIP: Bool { Pairing.address(destination) == nil }
  private var editingAddress: Bool { app.available && code.isEmpty && destination != app.address }

  private var scanning: Bool { app.settingsVisible && !app.pairing }
  private var needsSelection: Bool {
    nearby.count > 1 && selected == nil && destination.isEmpty && !editingAddress
  }
  private var canSubmit: Bool {
    !invalidIP && !needsSelection && (editingAddress || code.count == 8)
  }

  private var deviceLabel: String {
    if let selected { return selected.name + " · " + selected.address }
    if nearby.count == 1 { return "Automatic · " + nearby[0].name }
    if nearby.isEmpty { return "Automatic · Searching LAN…" }
    return (needsSelection ? "Choose a PC" : "Automatic") + " · " + String(nearby.count) + " nearby"
  }

  var body: some View {
    VStack(spacing: 12) {
      VStack(spacing: 6) {
        Text("Pair with Windows").font(.system(size: 22, weight: .semibold)).tracking(-0.5)
        Text("Choose **Pair with Mac** in the Windows tray, then enter the eight-digit code.")
          .font(.system(size: 13)).foregroundStyle(.white.opacity(0.72))
          .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
      }
      Menu {
        Button("Automatic") { selected = nil }
        if !nearby.isEmpty {
          Divider()
          ForEach(nearby, id: \.self) { pc in
            Button(pc.name + "  ·  " + pc.address) { selected = pc }
          }
        }
      } label: {
        Label(deviceLabel, systemImage: "display")
      }
      .menuStyle(.borderlessButton).menuIndicator(.visible)
      .padding(.horizontal, 14).frame(maxWidth: .infinity).frame(height: 42)
      .background(jade.opacity(0.08), in: RoundedRectangle(cornerRadius: 12))
      .overlay(RoundedRectangle(cornerRadius: 12).stroke(jade.opacity(0.18)))
      .accessibilityLabel("Windows PC").accessibilityValue(deviceLabel)
      TextField("00000000", text: $code)
        .textFieldStyle(.plain).font(.system(size: 28, weight: .medium, design: .monospaced))
        .tracking(6).multilineTextAlignment(.center)
        .frame(height: 56).background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 14))
        .overlay(
          RoundedRectangle(cornerRadius: 14).stroke(
            focused ? jade.opacity(0.72) : .white.opacity(0.12))
        )
        .focused($focused).accessibilityLabel("Eight-digit pairing code")
        .onChange(of: code) { _, value in
          code = String(value.filter { $0.isASCII && $0.isNumber }.prefix(8))
        }
      HStack(spacing: 10) {
        Image(systemName: "network").foregroundStyle(jade)
        TextField("Optional IPv4 or Tailscale address", text: $address)
          .textFieldStyle(.plain).accessibilityLabel("Optional Windows IPv4 address")
        if !address.isEmpty {
          Button {
            address = ""
          } label: {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
          }.buttonStyle(.plain).accessibilityLabel("Clear address")
        }
      }.padding(.horizontal, 14).frame(height: 40)
        .background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 12))
      Group {
        if invalidIP {
          Text("Enter an IPv4 address or leave it blank for LAN discovery.")
        } else if needsSelection {
          Text("Several PCs are ready. Choose one above to pair.")
        } else if let message = app.pairingError {
          Text(message)
        } else if editingAddress {
          Text("Save the address without changing your pairing.")
        } else if selected != nil {
          Text("Only the selected PC will receive the pairing request.")
        } else if app.available {
          Text("LAN discovery stays on. Pairing replaces your saved PC.")
        } else {
          Text("LAN discovery works automatically, even with a saved IP.")
        }
      }
      .font(.system(size: 12)).foregroundStyle(
        invalidIP || app.pairingError != nil ? .orange : Color.white.opacity(0.65)
      )
      .multilineTextAlignment(.center).frame(height: 34)
      HStack(spacing: 12) {
        if app.available {
          Button("Cancel") { app.showingPairing = false }.keyboardShortcut(.cancelAction)
            .buttonStyle(.plain).padding(.horizontal, 12)
        }
        Button {
          Task { await app.connect(code: code, destination: destination, selected: selected) }
        } label: {
          Text(app.pairing ? "Connecting…" : editingAddress ? "Save address" : "Pair devices")
            .fontWeight(.semibold).foregroundStyle(.black)
            .frame(maxWidth: .infinity).frame(height: 38)
            .background(jade, in: RoundedRectangle(cornerRadius: 12))
        }
        .buttonStyle(.plain).keyboardShortcut(.defaultAction)
        .disabled(!canSubmit)
        .opacity(canSubmit ? 1 : 0.75)
      }
    }
    .padding(.horizontal, 30).frame(height: 438)
    .disabled(app.pairing)
    .onAppear { focused = true }
    .task(id: scanning) {
      guard scanning else { return }
      while !Task.isCancelled {
        let devices = await Task.detached(priority: .utility) { Pairing.nearby() }.value
        guard !Task.isCancelled else { return }
        if nearby != devices { nearby = devices }
        try? await Task.sleep(for: .seconds(2))
      }
    }
  }
}

// Draw once per layout, with no animation timer while the window is idle.
private struct WaveArtwork: View {
  var body: some View {
    Canvas { context, size in
      context.blendMode = .plusLighter
      for layer in 0..<2 {
        let gradient = Gradient(
          colors: layer == 0
            ? [.cyan.opacity(0.1), .cyan, jade, .blue, .cyan.opacity(0.25)]
            : [jade.opacity(0.4), jade, .mint, jade, .cyan.opacity(0.5)])
        for line in 0...54 {
          let t = Double(line) / 54
          var path = Path()
          for x in stride(from: 0.0, through: size.width, by: 2.0) {
            let u = x / size.width
            let envelope = 0.28 + 0.72 * sin(.pi * u)
            let phase = 12.4 * u + 2.9 * t
            let y =
              layer == 0
              ? sin(phase + 0.8) * (40 - 24 * t) + 6 * cos(u * 20 + t)
              : cos(phase - 2.6) * (15 + 31 * t) + sin(u * 24 - 3 * t) * 7
            let point = CGPoint(x: x, y: size.height * 0.5 + y * envelope)
            if x == 0 { path.move(to: point) } else { path.addLine(to: point) }
          }
          context.opacity = 0.16 + 0.6 * pow(layer == 0 ? 1 - t : t, 10)
          context.stroke(
            path,
            with: .linearGradient(
              gradient, startPoint: .zero,
              endPoint: CGPoint(x: size.width, y: 0)), lineWidth: 0.65)
        }
      }
    }
  }
}
