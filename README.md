# Soundhop

Send system audio from an Apple Silicon Mac running macOS 14.2 or later to the default output on a Windows 10 or 11 x64 PC. The Mac background app and Windows tray app use a shared 32-byte pairing key stored in the macOS login Keychain and Windows Credential Manager. No account or server is required.

## Pair a PC

1. On Windows, extract `dist/Soundhop-Windows.zip` to a permanent folder and launch `Soundhop.exe`. Allow incoming UDP on your trusted network. On first launch the PC displays an eight-digit code. Open **Pair with Mac** from the waveform tray icon to generate another one.
2. On the Mac, move `dist/Soundhop.app` into Applications and open it. Allow local network access. Choose **Pair with Windows** if Settings is already open. In **Automatic** mode, Soundhop looks for nearby PCs. Select a specific PC from the menu if several are available, then enter the code displayed on that PC.
3. Click **Pair devices**. Soundhop discovers the PC automatically on the same LAN. In Automatic mode, if you enter a Windows IPv4 or Tailscale address, Soundhop tries it first and adds LAN discovery after 700 ms without a reply. You can leave a Tailscale address saved even when Tailscale is off.
4. Approve system audio recording on the Mac when prompted. Once Windows renders audio, the Mac shows the active route and mutes local playback by default. Turn off **Mute Mac** for simultaneous playback. Turn off **Stream to Windows** to stop capture and discovery.

The Mac looks for names only while the pairing screen is open. Windows replies with the PC name to discovery requests while its code is active. Clear **Share this PC's name during pairing** to hide the name for that session. Automatic pairing still works by code. Selecting a named PC sends the pairing request only to its LAN address. The optional address is saved separately for streaming. Always check the code on the intended PC because discovered names are unverified.

Codes expire after two minutes and accept up to five distinct attempts. Keep the code private. Close the code window on Windows to cancel or use **New code** to start over. The apps use SPAKE2 and derive a new audio key and separate confirmation values with HKDF-SHA256. No long-term key or one-time code is sent over the network or bundled with the apps.

**Reinstalling Windows or changing PCs** — repeat the pairing steps. Pairing replaces the single saved connection on both devices. If either device fails to save, open a fresh code and pair again. No credentials need to be copied or manually removed. To update just the fallback address, open **Pair with Windows**, change the address, leave the code empty, and select **Save address**.

Close the Mac window to keep streaming in the background. Reopen Soundhop from Spotlight or Applications to show Settings on the active display. **Quit Soundhop** stops the app. There is no Mac menu bar or Dock icon.

Launch at login is opt-in on each machine. Anyone with a copy of the pairing key can impersonate either endpoint. The Mac build is ad hoc signed and Keychain may request access again after an update. The Windows executable is unsigned.

## Connection and recovery

The Mac sends authenticated discovery probes over IPv4 LAN broadcast and to the optional Tailscale address. LAN takes precedence. Windows listens on UDP 48573 and replies to the Mac's ephemeral port. After pairing, discovery and audio messages use XChaCha20-Poly1305 with a fresh random nonce. The sender waits for a fresh response before starting capture and for Windows audio callback feedback before suppressing local playback. A lost route expires after 1.1 seconds. Connectivity can briefly interrupt playback during a route change.

While disconnected, discovery backs off to one probe per destination every two seconds. During digital silence, the Mac keeps the tap active to catch the next sound but stops sending PCM after a 200 ms tail. Connection probes continue. Windows releases the playback device after 1.5 seconds without audio and opens it again on the next authenticated audio packet.

Core Audio captures the global stereo mix. Soundhop uses the tap's mute behavior and leaves the system volume untouched. Windows follows the default playback device via WASAPI. The stream uses stereo PCM16 at the capture rate, about 1.54 Mbps of audio at 48 kHz. The receiver reorders packets, fills gaps with silence, adjusts buffering from 24 to 64 ms, and resamples for the output device. Actual latency also depends on the network and hardware.

## Troubleshooting

- **Waiting for Windows** — confirm the Windows tray app is running and the PC has a usable output. If needed, pair again. Allow UDP 48573 for Soundhop on the relevant Windows firewall profile. For Tailscale, check the destination address and tailnet access rules. Wi-Fi client isolation may prevent LAN discovery.
- **Waiting for playback** — check macOS System Settings → Privacy & Security → Screen & System Audio Recording and Local Network. Quit and reopen Soundhop after granting access. Check the default Windows playback device and volume mixer. The app can confirm rendering even when the Windows device itself is muted.
- **Pairing fails** — keep the PC code window open. If several PCs show a code, select the intended PC. If LAN discovery is blocked, choose Automatic and enter its IPv4 address. Generate a fresh code after five attempts.

## Build on Apple Silicon

Use Xcode, Rust via rustup, ImageMagick 7, and cargo-xwin with LLVM and LLD available. The first cross-build downloads Microsoft's SDK and runtime files. The build script pins the Windows SDK selection to 10.0.22621.

```sh
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin --locked
./build.sh
```

The build produces a Mac app and Windows ZIP without credentials or device addresses. Rebuilds leave user settings and OS credentials alone.

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --target x86_64-pc-windows-msvc -- -D warnings
```

The tests cover wrong pairing codes, expiry, retries, a lost confirmation, and encrypted UDP loopback with synthetic audio. For a hardware check, play stereo audio, switch Windows outputs, toggle local playback, then quit and reopen the receiver. Confirm local sound returns on disconnect and the stream reconnects. Repeat with separate LANs over Tailscale.
