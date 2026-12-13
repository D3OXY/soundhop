#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
umask 077
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=14.2

# Keep the same pair across rebuilds. Never distribute the key with the source.
mkdir -p .pair dist/Windows
if [[ ! -f .pair/soundhop.key ]]; then
    openssl rand -out .pair/soundhop.key 32
fi
[[ $(wc -c < .pair/soundhop.key) -eq 32 ]] || { echo "Bad pairing key" >&2; exit 1; }
if [[ -n "${1:-}" ]]; then
    python3 -c 'import ipaddress,sys; print(ipaddress.IPv4Address(sys.argv[1]))' "$1" > .pair/destination.tmp
    mv .pair/destination.tmp .pair/destination
fi
touch .pair/destination

cargo build --release --locked --lib
app="dist/Soundhop.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources"
cp mac/Info.plist "$app/"
icons=target/Soundhop.iconset
mkdir -p "$icons"
for size in 16 32 128 256 512; do
    magick assets/Soundhop.png -resize "${size}x$size" "$icons/icon_${size}x$size.png"
    magick assets/Soundhop.png -resize "$((2*size))x$((2*size))" "$icons/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$icons" -o "$app/Resources/Soundhop.icns"
cp .pair/soundhop.key .pair/destination "$app/Resources/"
swiftc -O -target arm64-apple-macos14.2 -import-objc-header mac/Bridge.h mac/*.swift \
    target/release/libsoundhop.a -o "$app/MacOS/Soundhop"
codesign --force --sign - dist/Soundhop.app
codesign --verify --strict dist/Soundhop.app

target=x86_64-pc-windows-msvc
export XWIN_SDK_VERSION="${XWIN_SDK_VERSION:-10.0.22621}"
export RUSTFLAGS="-C target-feature=+crt-static"
magick assets/Soundhop.png -define icon:auto-resize=256,128,64,48,32,24,16 target/Soundhop.ico
echo '1 ICON "Soundhop.ico"' > target/Soundhop.rc
rc=$(command -v llvm-rc || echo "$(brew --prefix llvm)/bin/llvm-rc")
(cd target && "$rc" /no-preprocess /FO Soundhop.res Soundhop.rc)
cargo xwin rustc --release --locked --target "$target" --bin soundhop -- -C link-arg="$PWD/target/Soundhop.res"
cp "target/$target/release/soundhop.exe" dist/Windows/Soundhop.exe
cp .pair/soundhop.key dist/Windows/
(cd dist/Windows && zip -q -j ../Soundhop-Windows.zip Soundhop.exe soundhop.key)
echo "Built dist/Soundhop.app and dist/Soundhop-Windows.zip. Keep both private."
