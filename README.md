# Soundhop

Send system audio from an Apple Silicon Mac running macOS 14.2 or later to the default output on a Windows 10 or 11 x64 PC. The Mac background app and Windows tray app use a shared 32-byte pairing key stored in the macOS login Keychain and Windows Credential Manager. No account or server is required.

## Updating from 0.1 or 0.2

**Windows** — quit the old receiver from the tray. Extract only `Soundhop.exe` into its existing folder. Leave the original `soundhop.key` beside it for the first launch. Soundhop stores the key in Windows Credential Manager under `Soundhop/Pairing/v1` for the current user on this PC. It reads the saved key back and checks it before removing the file. Conflicting keys are preserved and reported. If the folder is read-only, follow the cleanup message before reopening the app.

**Mac** — keep the original key available until the import succeeds. If your legacy build still occupies `dist`, move that directory outside the checkout first. Build the new app. Import the key using the new executable, then replace the old app.

```sh
./build.sh
dist/Soundhop.app/Contents/MacOS/Soundhop --import-pairing < .pair/soundhop.key
```

The old app also has a copy at `Soundhop.app/Contents/Resources/soundhop.key`. The importer reads binary input, stores it in the login Keychain as `dev.d3oxy.Soundhop` / `pairing-v1`, and checks the saved bytes. Running it again with the same key is safe. A different key never replaces an existing credential. Once both devices reconnect, remove old key files, old app bundles and ZIPs from both machines and any transfer locations. Do not delete the receiver's original key before its first successful import.

## First run

Neither build includes a key. For a new pair, create one 32-byte random key in a private temporary directory with `umask 077` and `openssl rand -out soundhop.key 32`. Use it as the input file to the Mac import command above. Transfer the same file privately to Windows for its one-time import, then remove the temporary copy. Keep the key separate from shared application packages.

1. Extract `dist/Soundhop-Windows.zip` into a permanent folder on the PC and run the receiver as described above. Allow incoming UDP on the trusted network you use. Click the teal waveform in the notification area to enable **Launch at sign-in**.
2. Put `dist/Soundhop.app` in your user Applications folder and open it. Allow local network access and system audio recording when prompted. Recording permission is requested when the paired receiver is found. Turn on **Launch at login** in Settings if desired.
3. Play audio on the Mac. Once the receiver renders the stream, the Settings window shows the active network path and local playback state. Turn off **Mute Mac** for simultaneous playback. Turn off **Stream to Windows** to stop capture and network discovery.

Close the Mac window to keep streaming in the background. Reopen Soundhop from Spotlight or Applications to show Settings on the active display. **Quit Soundhop** stops the app. There is no Mac menu bar or Dock icon.

Launch at login is opt-in on each machine. Anyone with a copy of the pairing key can impersonate either endpoint. The Mac build is ad hoc signed and Keychain may request access again after an update. The Windows executable is unsigned.

## Connection and recovery

The Mac sends authenticated discovery probes over IPv4 LAN broadcast and to the optional Tailscale address. LAN takes precedence. Windows listens on UDP 48573 and replies to the Mac's ephemeral port. All messages use XChaCha20-Poly1305 with a fresh random nonce. The sender waits for a fresh response before starting capture and for Windows audio callback feedback before suppressing local playback. A lost route expires after 1.1 seconds. Connectivity can briefly interrupt playback during a route change.

While disconnected, discovery backs off to one probe per destination every two seconds. During digital silence, the Mac keeps the tap active to catch the next sound but stops sending PCM after a 200 ms tail. Connection probes continue. Windows releases the playback device after 1.5 seconds without audio and opens it again on the next authenticated audio packet.

Core Audio captures the global stereo mix. Soundhop uses the tap's mute behavior and leaves the system volume untouched. Windows follows the default playback device via WASAPI. The stream uses stereo PCM16 at the capture rate, about 1.54 Mbps of audio at 48 kHz. The receiver reorders packets, fills gaps with silence, adjusts buffering from 24 to 64 ms, and resamples for the output device. Actual latency also depends on the network and hardware.

## Troubleshooting

- **Waiting for Windows** — confirm that both devices have imported the same key, the Windows tray app is running, and the PC has a usable output. Allow UDP 48573 for Soundhop on the relevant Windows firewall profile. For Tailscale, check the destination address and tailnet access rules. Wi-Fi client isolation may prevent LAN discovery.
- **Waiting for playback** — check macOS System Settings → Privacy & Security → Screen & System Audio Recording and Local Network. Quit and reopen Soundhop after granting access. Check the default Windows playback device and volume mixer. The app can confirm rendering even when the Windows device itself is muted.
- **Changing PCs or losing a key** — to intentionally replace the pairing, stop both apps, remove only the Soundhop entries in Keychain Access and Credential Manager, and provision a fresh pair. Rebuilding alone never rotates the key.

## Build on Apple Silicon

Use Xcode, Rust via rustup, Python 3, ImageMagick 7, and cargo-xwin with LLVM and LLD available. The first cross-build downloads Microsoft's SDK and runtime files. The build script pins the Windows SDK selection to 10.0.22621.

```sh
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin --locked
./build.sh
```

For Tailscale fallback pass the Windows IPv4 address as the first argument to the build script. It is remembered locally in `.pair/destination`. Empty that file before rebuilding for LAN only. Rebuilds leave the OS credentials alone.

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --target x86_64-pc-windows-msvc -- -D warnings
```

The tests include an encrypted UDP loopback with synthetic input. For a hardware check, play stereo audio, switch Windows outputs, toggle local playback, then quit and reopen the receiver. Confirm local sound returns on disconnect and the stream reconnects. Repeat with separate LANs over Tailscale.
