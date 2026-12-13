# Soundhop

Send system audio from an Apple Silicon Mac running macOS 14.2 or later to the default output on a Windows 10 or 11 x64 PC. The Mac background app and Windows tray app are paired when built. No account or server is required.

## First run

1. Transfer `dist/Soundhop-Windows.zip` privately to the PC. Extract both files into a permanent folder. Run `Soundhop.exe` with `soundhop.key` beside it. Allow incoming UDP on the trusted network you use. Click the teal waveform in the notification area to enable **Launch at sign-in**.
2. Put `dist/Soundhop.app` in your user Applications folder and open it. Allow local network access and system audio recording when prompted. Recording permission is requested when the paired receiver is found. Turn on **Launch at login** in Settings if desired.
3. Play audio on the Mac. Once the receiver renders the stream, the Settings window shows the active network path and local playback state. Turn off **Mute Mac** for simultaneous playback. Turn off **Stream to Windows** to stop capture and network discovery.

Close the Mac window to keep streaming in the background. Reopen Soundhop from Spotlight or Applications to show Settings on the active display. **Quit Soundhop** stops the app. There is no Mac menu bar or Dock icon.

Launch at login is opt-in on each machine. Keep both builds private. Each contains the same secret, and anyone who has it can impersonate either endpoint. The Mac build is ad hoc signed. The Windows executable is unsigned.

## Connection and recovery

The Mac sends authenticated discovery probes over IPv4 LAN broadcast and to the optional Tailscale address. LAN takes precedence. Windows listens on UDP 48573 and replies to the Mac's ephemeral port. All messages use XChaCha20-Poly1305 with a fresh random nonce. The sender waits for a fresh response before starting capture and for Windows audio callback feedback before suppressing local playback. A lost route expires after 1.1 seconds. Connectivity can briefly interrupt playback during a route change.

While disconnected, discovery backs off to one probe per destination every two seconds. During digital silence, the Mac keeps the tap active to catch the next sound but stops sending PCM after a 200 ms tail. Connection probes continue. Windows releases the playback device after 1.5 seconds without audio and opens it again on the next authenticated audio packet.

Core Audio captures the global stereo mix. Soundhop uses the tap's mute behavior and leaves the system volume untouched. Windows follows the default playback device via WASAPI. The stream uses stereo PCM16 at the capture rate, about 1.54 Mbps of audio at 48 kHz. The receiver reorders packets, fills gaps with silence, adjusts buffering from 24 to 64 ms, and resamples for the output device. Actual latency also depends on the network and hardware.

## Troubleshooting

- **Waiting for Windows** — confirm that both builds are from the same pair, the Windows tray app is running, and the PC has a usable output. Allow UDP 48573 for Soundhop on the relevant Windows firewall profile. For Tailscale, check the destination address and tailnet access rules. Wi-Fi client isolation may prevent LAN discovery.
- **Waiting for playback** — check macOS System Settings → Privacy & Security → Screen & System Audio Recording and Local Network. Quit and reopen Soundhop after granting access. Check the default Windows playback device and volume mixer. The app can confirm rendering even when the Windows device itself is muted.
- **Changing PCs or losing a key** — move the local `.pair` directory aside, then build and replace both apps. Keep the new key off GitHub. Previously distributed builds still trust the old key.

## Build on Apple Silicon

Use Xcode, Rust via rustup, Python 3, ImageMagick 7, and cargo-xwin with LLVM and LLD available. The first cross-build downloads Microsoft's SDK and runtime files. The build script pins the Windows SDK selection to 10.0.22621.

```sh
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin --locked
./build.sh
```

For Tailscale fallback pass the Windows IPv4 address as the first argument to the build script. It is remembered locally in `.pair/destination`. Empty that file before rebuilding for LAN only. Subsequent builds reuse `.pair/soundhop.key`.

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --target x86_64-pc-windows-msvc -- -D warnings
```

The tests include an encrypted UDP loopback with synthetic input. For a hardware check, play stereo audio, switch Windows outputs, toggle local playback, then quit and reopen the receiver. Confirm local sound returns on disconnect and the stream reconnects. Repeat with separate LANs over Tailscale.
