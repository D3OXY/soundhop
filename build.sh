#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
umask 077
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=14.2

if [[ $# -gt 1 || ( $# -eq 1 && $1 != --mac-only ) ]]; then
    echo "Usage: ./build.sh [--mac-only]" >&2
    exit 2
fi

# Omit the builder's home directory from Rust panic locations.
export RUSTFLAGS="--remap-path-prefix=$HOME=/builder"
mkdir -p dist
stage=$(mktemp -d dist/.build.XXXXXX)
trap 'rm -rf "$stage"' EXIT

cargo build --release --locked --lib
app="$stage/Soundhop.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources"
cp mac/Info.plist "$app/"
icons=target/Soundhop.iconset
mkdir -p "$icons"
for size in 16 32 128 256 512; do
    magick assets/Soundhop.png -resize "${size}x$size" "$icons/icon_${size}x$size.png"
    magick assets/Soundhop.png -resize "$((2*size))x$((2*size))" "$icons/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$icons" -o "$app/Resources/Soundhop.icns"
swiftc -O -target arm64-apple-macos14.2 -import-objc-header mac/Bridge.h mac/*.swift \
    target/release/libsoundhop.a -o "$app/MacOS/Soundhop"
strip -S "$app/MacOS/Soundhop"
codesign --force --sign - "$stage/Soundhop.app"
codesign --verify --strict "$stage/Soundhop.app"

if [[ ${1:-} != --mac-only ]]; then
    target=x86_64-pc-windows-msvc
    export XWIN_SDK_VERSION="${XWIN_SDK_VERSION:-10.0.22621}"
    export RUSTFLAGS="$RUSTFLAGS -C target-feature=+crt-static"
    magick assets/Soundhop.png -define icon:auto-resize=256,128,64,48,32,24,16 target/Soundhop.ico
    cp windows/Soundhop.rc target/Soundhop.rc
    rc=$(command -v llvm-rc || echo "$(brew --prefix llvm)/bin/llvm-rc")
    (cd target && "$rc" /no-preprocess /FO Soundhop.res Soundhop.rc)
    cargo xwin rustc --release --locked --target "$target" --bin soundhop -- -C link-arg="$PWD/target/Soundhop.res"
    cp "target/$target/release/soundhop.exe" "$stage/Soundhop.exe"
    zip -q -j "$stage/Soundhop-Windows.zip" "$stage/Soundhop.exe"
    mv "$stage/Soundhop-Windows.zip" dist/
    echo "Built dist/Soundhop-Windows.zip."
fi
if [[ -e dist/Soundhop.app ]]; then mv dist/Soundhop.app "$stage/previous.app"; fi
mv "$stage/Soundhop.app" dist/
echo "Built dist/Soundhop.app."
