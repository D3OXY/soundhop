# Security and privacy

## Report a vulnerability

[Report privately through GitHub](https://github.com/D3OXY/soundhop/security/advisories/new). Please include the Soundhop version, operating systems, network setup, steps to reproduce and expected impact. Use synthetic audio and a test pair. Keep real pairing codes, keys, recordings, personal addresses and device names out of reports.

Please use public issues only for non-sensitive bugs. Security fixes target the latest release. Soundhop is beta software and has not had an independent security audit.

## What leaves each device

- The Mac captures system audio, including sounds from other apps, calls and notifications. **Mute Mac** affects local playback. To stop transmission, turn off **Stream to Windows** or quit Soundhop.
- Microphone sharing starts off. Windows requires local permission in the tray and a fresh encrypted challenge response from the paired Mac before opening the input. The Mac requests audio while **Use Windows microphone** is on and a client has the virtual input open. Windows renews access for 1.1 seconds per exchange. Turning off permission on the PC revokes access locally. Windows saves permission and the selected input together in the current user’s registry, scoped to a fingerprint of the pairing key. Permission survives restarts. Pairing again requires fresh consent.
- Windows retains up to 512 encrypted microphone packets in memory for retries, with a two-second resend limit. Only the current authorized peer and session can request retries. They do not renew microphone access. On a disrupted stream the Mac logs aggregate timing and packet counts locally without audio content.
- **Stream to Windows** and **Mute Mac** have no effect on the Windows microphone. A muted call or a background app can keep the input open. The virtual microphone is system-wide. Other local recording clients with input access can also use it, and the hidden feed is a routing device, not an access control boundary.
- While the Mac pairing screen is visible, it sends LAN discovery requests. Windows replies with its PC name only while an invitation is active and name sharing is enabled. Clear **Share this PC’s name during pairing** for that session to suppress the name. Discovery messages are unauthenticated. Confirm the code on the intended PC.
- Soundhop uses IPv4 UDP port 48573 on Windows. Restrict inbound access to trusted networks or authorized tailnet peers. Avoid exposing the port to the public internet. Other devices on the network may observe traffic timing, addresses and packet sizes.
- The apps have no Soundhop backend or analytics. An optional receiver address is kept in Mac preferences.

## Pairing and key storage

The PC generates an eight-digit invitation that lasts two minutes and permits up to five distinct pairing exchanges. Closing the dialog cancels an unused code. Generating a new code replaces the previous one.

The apps use SPAKE2 and derive a 32-byte audio key and separate confirmation values with HKDF-SHA256. They exchange proofs without sending the code or audio key directly. After pairing, audio and connection messages use XChaCha20-Poly1305 with random nonces. Long-term keys are stored in the macOS login Keychain and Windows Credential Manager.

A compromised endpoint or a copy of the shared key can expose audio and allow impersonation. If a key may have leaked, stop streaming and pair again on trusted devices to replace it. If pairing fails after one device saves the new key, generate another code and repeat pairing.
