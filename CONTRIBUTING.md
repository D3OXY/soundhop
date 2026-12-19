# Contributing to Soundhop

Start with a [bug report or feature request](https://github.com/D3OXY/soundhop/issues/new/choose) for a change that affects pairing, the wire format or audio routing. For vulnerabilities, use [private reporting](SECURITY.md).

## Build on Apple silicon

Install Xcode and a stable Rust toolchain via rustup. Use ImageMagick 7 for the app icons. The Windows cross-build also uses LLVM, LLD and cargo-xwin.

```sh
brew install imagemagick llvm lld
rustup component add rustfmt clippy
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin --locked
./build.sh
```

The first Windows build downloads Microsoft SDK and runtime files. The script defaults to SDK 10.0.22621. It produces `dist/Soundhop.app`, `dist/SoundhopMicrophone.pkg` and `dist/Soundhop-Windows.zip`. The build loads the driver in an isolated test process and checks sample transfer, underruns and restarts without installing it. For just the Mac app and optional driver, run `./build.sh --mac-only` with Xcode, Rust and ImageMagick installed.

## Run checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

On a Mac with the Windows target installed, also run `cargo clippy --locked --target x86_64-pc-windows-msvc --all-targets -- -D warnings`. CI runs the tests and builds each app on its native OS. On Windows, follow the [CI resource compilation step](.github/workflows/ci.yml) to include the icon and pairing dialog in the executable.

The tests use synthetic audio and loopback sockets. For changes that affect the apps, include the hardware checks you ran in your pull request.

1. Use test devices. Pair on LAN, then repeat with a saved address that doesn’t answer. Check cancellation and expired codes.
2. Play stereo audio, switch the Windows output and toggle local playback.
3. Stop audio, resume it and check the start of the next sound. Quit Windows Soundhop while playing and check that local sound returns.
4. Reopen the receiver, test sleep and wake, then try separate LANs with Tailscale if available.
5. On a test Mac, install the microphone package and restart. Select **Soundhop Microphone** in a recording app. Check silence before Windows consent, then check voice with Mac playback paused and with both directions active. Verify the Windows tray indicator, input changes, unplugging a pinned mic and closing the recording app. Restart Soundhop with sharing on and off, check the pinned input while enabled and confirm re-pairing clears permission. Check that speech is absent from the return mix with headphones.

## Source map

| Path | Responsibility |
| --- | --- |
| `mac/` | SwiftUI settings, Core Audio tap, Keychain and app lifecycle |
| `windows/` | Tray menu, pairing dialog, Credential Manager and WASAPI input and output |
| `mac/driver/` | Native Core Audio microphone, hidden feed and plug-in test |
| `src/mic_input.rs` | Mac microphone requests and rendering into the hidden feed |
| `src/pairing.rs` and `src/discovery.rs` | Code exchange and discovery of nearby PCs |
| `src/sender.rs`, `src/receiver.rs` and `src/wire.rs` | Routing, authenticated messages and session state |
| `src/playback.rs` | Buffering, sample conversion and resampling |

Keep pull requests focused. Explain what changed, how you tested it and any platform you couldn’t test. Use sample data in screenshots. Never include pairing secrets, real device addresses or packaged builds.

## Prepare a release

On an Apple silicon Mac, check that the versions in `Cargo.toml` and `mac/Info.plist` match. Install Python 3 and the Rust documentation component with `rustup component add rust-docs`. From a clean checkout run the checks above, then run the following commands.

```sh
python3 scripts/package-release.py
(cd dist/release && shasum -a 256 -c SHA256SUMS.txt)
```

The script rebuilds both apps and writes two ZIPs and a checksum file under `dist/release/`. It packages an explicit list of app files, the optional microphone installer, the MIT license, dependency notices and Rust library notices. Review license changes when updating dependencies. Extract the packages, verify the Mac signature with `codesign --verify --strict Soundhop.app` and test both apps before publishing. Attach only those three release files to the matching GitHub tag.
