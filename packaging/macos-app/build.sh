#!/usr/bin/env bash
# Builds lazyfile.app on a Mac with Apple Silicon, signed ad hoc:
# build.sh <aarch64|x86_64> <lazyfile binary> <output folder>
set -euo pipefail
arch=$1 binary=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
mkdir -p "$out" "$work/app/fonts" "$work/trolley" "$work/runtime"

# fetch <url> <sha256> <file>
fetch() {
    curl -fsSL --retry 3 -o "$3" "$1"
    echo "$2  $3" | shasum -a 256 -c -
}
trolley=https://github.com/weedonandscott/trolley/releases/download/v0.12.0
case $arch in
    aarch64) sum=e1d26b477995f8f0543ac9c1e5ab18f29a23241e220bd499cefb2c70b1050a01 ;;
    x86_64) sum=744aa46a8596f1dae219b47f70435f6aecf0ffa4bd07b2cc7a9b1362b6566127 ;;
    *) echo "unknown: $arch" >&2; exit 1 ;;
esac
# (the tool runs here, on Apple Silicon; the runtime goes into the app)
fetch "$trolley/trolley-cli-aarch64-macos.tar.xz" 519e1ca1b6f97efe5e1792b3a750f094668f374e84f168602c1096beda97643d "$work/cli.tar.xz"
fetch "$trolley/trolley-runtime-$arch-macos.tar.xz" "$sum" "$work/runtime.tar.xz"
fetch https://github.com/ryanoasis/nerd-fonts/releases/download/v3.5.1/JetBrainsMono.tar.xz 04d5e8f903693f9dd13e16f867e994834e681eb3c72c0d337a770dcda09010cf "$work/font.tar.xz"
tar xf "$work/cli.tar.xz" -C "$work/trolley"
tar xf "$work/runtime.tar.xz" -C "$work/runtime"
tar xf "$work/font.tar.xz" -C "$work/app/fonts"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../../Cargo.toml" | head -1)
sed "s/^version = \"0.0.0\".*/version = \"$version\"/" "$here/trolley.toml" > "$work/app/trolley.toml"
cp "$here/start.sh" "$here/LICENSES.txt" "$here/../../LICENSE" "$work/app/"
cp "$binary" "$work/app/lazyfile"
chmod +x "$work/app/lazyfile"
TROLLEY_RUNTIME_SOURCE="$work/runtime/trolley" "$work/trolley/trolley" package \
    --config "$work/app/trolley.toml" --target "$arch-macos" --formats mac-app --output "$work/out"
app=$(find "$work/out" -type d -name lazyfile.app -path '*dist*' | head -1)
[ -n "$app" ] || { echo "no app was built" >&2; find "$work/out" >&2; exit 1; }

# why macOS asks before lazyfile may do these
plist="$app/Contents/Info.plist"
say() { /usr/libexec/PlistBuddy -c "Delete :$1" "$plist" 2>/dev/null || true; /usr/libexec/PlistBuddy -c "Add :$1 string $2" "$plist"; }
say NSAppleEventsUsageDescription "lazyfile asks the Finder to put files back from the Trash."
say NSRemovableVolumesUsageDescription "lazyfile shows and copies files on external drives."
say NSNetworkVolumesUsageDescription "lazyfile shows and copies files on network drives."

# ad hoc: runs after it was allowed once (release.yml signs tagged versions)
codesign --force --sign - "$app/Contents/MacOS/lazyfile_core"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
ditto "$app" "$out/lazyfile.app"
du -sh "$out/lazyfile.app"
