<p align="center">
  <img src="assets/Soundhop.png" alt="" width="100">
</p>

<h1 align="center">Soundhop</h1>

<p align="center">
  Play your Mac’s system audio through your Windows PC.<br>
  Use the speakers or headphones already connected to your PC.
</p>

<p align="center">
  <a href="https://github.com/D3OXY/soundhop/releases/tag/v0.4.1">Download 0.4.1 Beta</a> ·
  <a href="#pair-your-devices">Pair your devices</a> ·
  <a href="CONTRIBUTING.md">Build from source</a> ·
  <a href="LICENSE">MIT license</a>
</p>

<p align="center">
  <img src="docs/streaming.png" alt="Soundhop streaming over LAN with local playback muted" width="45%">
  &nbsp;
  <img src="docs/pairing.png" alt="Soundhop looking for a Windows PC on the local network" width="45%">
</p>

Soundhop sends the full stereo mix from one Mac to one Windows PC. It finds your PC on the local network, reconnects after sleep, and follows the default Windows playback device. Audio travels directly between the two apps. Mac-to-Windows playback needs no account, driver or server. The [optional microphone](#use-a-windows-microphone-on-mac) sends audio the other way.

## Install

Download both ZIPs from the [GitHub release](https://github.com/D3OXY/soundhop/releases/tag/v0.4.1). The source archives on that page are for developers.

| Device | Download | Setup |
| --- | --- | --- |
| Apple silicon Mac · macOS 14.2 or later | [Mac app](https://github.com/D3OXY/soundhop/releases/download/v0.4.1/Soundhop-macOS-arm64.zip) | Unzip, move `Soundhop.app` to Applications, and open it. |
| Windows 10 or 11 · x64 | [Windows app](https://github.com/D3OXY/soundhop/releases/download/v0.4.1/Soundhop-Windows-x64.zip) | Extract the ZIP to a permanent folder and run `Soundhop.exe`. Look for the waveform in the system tray. |

**Beta builds** use an ad hoc Mac signature and an unsigned Windows executable. The Mac app is not notarized. Both systems may show a warning. Check the [SHA-256 checksums](https://github.com/D3OXY/soundhop/releases/download/v0.4.1/SHA256SUMS.txt) and the download source before opening. See [Apple’s guidance](https://support.apple.com/en-us/102445) for Mac app warnings.

## Pair your devices

1. **On Windows**, choose **Pair with Mac** from the tray. The code window opens automatically on first launch. Allow Soundhop through the firewall on your trusted network.
2. **On the Mac**, open **Pair with Windows**. Leave **Automatic** selected and the address blank for LAN discovery. If you see several PCs, select the intended one by name.
3. **Enter the eight-digit code** displayed on that PC and click **Pair devices**. A code lasts two minutes and allows five distinct attempts. Use **New code** to start again.
4. **Play something on your Mac.** Allow Local Network and system audio recording when macOS asks. Once Windows starts rendering audio, the Mac mutes its own speakers by default.

### Everyday controls

- **Mute Mac** controls whether you hear both devices. Local playback resumes if the connection drops. Soundhop leaves your system volume alone.
- **Stream to Windows** pauses or resumes capture and streaming. Soundhop sends the system mix, including notifications and calls.
- **Close the Mac window** to keep streaming. Reopen Soundhop from Spotlight or Applications for Settings. There’s no Mac menu bar or Dock icon. **Quit Soundhop** stops it.
- **Launch at login** on Mac and **Launch at sign-in** on Windows are optional. Enable each on its own device.

### Use a Windows microphone on Mac

**Available in source builds of both apps.** The 0.4.1 downloads above support playback only. Existing pairs can keep their keys.

1. On the Mac, run `SoundhopMicrophone.pkg` from the build, approve the system-wide installation and restart the Mac. The installer is unsigned and the native Core Audio plug-in is ad hoc signed. Install only a build you trust.
2. In the Windows tray, choose **Microphone** → **Windows default** or select a specific input. Turn on **Allow microphone sharing**. While sharing is allowed, Soundhop remembers your permission and chosen input across app and PC restarts. Pairing again turns sharing off.
3. In Mac Soundhop, enable **Use Windows microphone**. In your call or recording app, select **Soundhop Microphone** as the input. Your Mac’s default input stays unchanged.
4. The Windows waveform turns orange during capture. To stop sharing immediately on the PC, clear **Allow microphone sharing**. Muting inside a call may leave the input open.

The microphone works with **Stream to Windows** on or off. Use headphones to avoid acoustic echo. Soundhop sends the first input channel as encrypted mono audio and exposes a 48 kHz microphone on the Mac. If the selected PC input disappears, Soundhop waits for it instead of switching to another microphone. For access errors, check that Windows allows desktop apps to access the microphone.

Use matching builds on both devices for dropout recovery. The Mac starts with a 50 ms mic buffer and asks Windows to resend missing packets. After a network stall, you may hear a pause followed by slightly faster speech while it catches up. If Windows stops capturing or the recording ends before recovery, some words can still be lost.

To uninstall, turn off **Use Windows microphone**, move only `/Library/Audio/Plug-Ins/HAL/SoundhopMicrophone.driver` to the Trash in Finder and restart the Mac.

### Tailscale or a different subnet

Enter the PC’s IPv4 address in **Automatic** mode. Use its Tailscale IPv4 address when the devices are on separate networks and connected to the same tailnet. Pairing tries the address first and adds LAN discovery after about 700 ms without a reply. During playback, the local route takes priority. You can leave a Tailscale address saved while Tailscale is off.

To update only the saved address, open **Pair with Windows**, change or clear the address, leave the code empty and choose **Save address**. Selecting a specific PC from the menu directs pairing only to that PC.

### Updates and reinstalls

Quit Soundhop on the device you’re updating and replace the app in the same location. Keys stay in macOS Keychain and Windows Credential Manager. macOS may ask for access again. After reinstalling Windows or changing PCs, pair with a fresh code. Pairing replaces the previous connection.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| PC missing from the list | Open the Windows code window. Enable **Share this PC’s name during pairing** or use Automatic and enter the code directly. Guest Wi-Fi can block connections between devices. |
| No PC replied | Keep the code window open. Allow inbound UDP **48573** for Soundhop on the trusted Windows network. Check the Mac’s Local Network permission and any tailnet access rules. |
| Code expired or pairing interrupted | Choose **New code** and pair again. If either OS couldn’t save the key, check access to its credential store first. |
| Waiting for Windows | Check the Windows tray, confirm the PC has a usable output, and verify the saved address if using Tailscale. |
| Waiting for playback or no sound | Check **System Settings → Privacy & Security → Screen & System Audio Recording** on the Mac, then reopen the app. Check the default Windows output, volume mixer and mute state. |

## How it works

Core Audio captures the Mac’s stereo output. The sender transmits encrypted PCM16 over UDP. At 48 kHz the audio payload uses about 1.54 Mbps. Windows plays through WASAPI, reorders packets, fills gaps with silence and resamples to the output device’s rate. The adaptive buffer ranges from 24 to 64 ms. Total latency also depends on the network and hardware.

During digital silence on the Mac, system audio packets stop after a 200 ms tail. Connection probes continue and Windows releases the playback device after 1.5 seconds without audio. A lost route expires after 1.1 seconds. While disconnected, discovery backs off to one probe per destination every two seconds.

See [Security and privacy](SECURITY.md) for pairing, encryption and private reporting. For build instructions and hardware tests, see [Contributing](CONTRIBUTING.md).

## License

Soundhop is available under the [MIT License](LICENSE). Release ZIPs include separate notices for third-party software.
