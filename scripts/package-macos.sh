#!/usr/bin/env bash
# Local macOS build for the current CPU. Install Xcode Command Line Tools,
# Rust stable, Python 3 and Homebrew's sdl2 and molten-vk before running.
# The ad-hoc signed app still needs those libraries on the destination Mac.
set -euo pipefail
[[ $(uname -s) == Darwin ]] || { echo 'Run on a Mac.' >&2; exit 1; }
cd "$(dirname "$0")/.."
root=$PWD
name="ModernBVE-v1.14.1.4rs-beta4-hotfix1-macos-$(uname -m)"
sdl="$(brew --prefix sdl2)/lib"
mvk="$(brew --prefix molten-vk)/lib"
if [[ ! -f "$sdl/libSDL2.dylib" || ! -f "$mvk/libMoltenVK.dylib" ]]; then
    echo 'Install the native libraries with brew install sdl2 molten-vk' >&2
    exit 1
fi
mkdir -p dist
tmp=$(mktemp -d "$root/dist/.macos-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
app="$tmp/ModernBVE.app"
resources="$app/Contents/Resources"
exe="$app/Contents/MacOS/ModernBVE"
mkdir -p "$app/Contents/MacOS"
export LIBRARY_PATH="$sdl${LIBRARY_PATH:+:$LIBRARY_PATH}"
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=ModernBVE"$'\x1f'"--remap-path-prefix=$HOME=build"
cargo build --release --locked -p openbve-app --message-format=json-render-diagnostics > "$tmp/build.json"
install -m755 "${CARGO_TARGET_DIR:-target}/release/ModernBVE" "$exe"
python3 scripts/stage-unix-assets.py "$resources"
"${CARGO_TARGET_DIR:-target}/release/modernbve-shader-bake" --spirv-only --out "$resources/assets/shaders-bin"

# Use the same white-frame alpha coverage as the launcher. Cargo reports the
# exact build directory, including when it reused a previous build.
branding=$(python3 -c '
import json, sys
from pathlib import Path
print(next(item["out_dir"] for item in map(json.loads, sys.stdin)
           if item["reason"] == "build-script-executed"
           and (Path(item["out_dir"]) / "ModernBVE.png").is_file()))
' < "$tmp/build.json")
cp "$branding/ModernBVE.png" "$branding/ModernBVE-128.png" "$resources/assets/"
icons="$tmp/ModernBVE.iconset"
mkdir -p "$icons"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        px=$((size * scale))
        suffix=''
        if [[ $scale == 2 ]]; then suffix='@2x'; fi
        sips -z "$px" "$px" "$branding/ModernBVE.png" \
            --out "$icons/icon_${size}x${size}${suffix}.png" >/dev/null
    done
done
iconutil -c icns "$icons" -o "$resources/ModernBVE.icns"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.EFour4.ModernBVE</string>
    <key>CFBundleExecutable</key><string>ModernBVE</string>
    <key>CFBundleIconFile</key><string>ModernBVE.icns</string>
    <key>CFBundleName</key><string>ModernBVE</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>1.14.1</string>
    <key>CFBundleVersion</key><string>4b4</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
(
    cd "$tmp"
    "$exe" --version
    if [[ ${GITHUB_ACTIONS:-} == true ]]; then
        echo "Hosted build checks packaging only. No Metal GPU smoke test."
    else
        "$exe" --backend vulkan --rt off --headless-frames 1 --preview hud --dump-frame "$tmp/smoke.png"
        test -s "$tmp/smoke.png"
    fi
    ditto -c -k --keepParent ModernBVE.app "$name.zip"
    shasum -a 256 "$name.zip" > "$name.zip.sha256"
)
if [[ -e dist/ModernBVE.app ]]; then
    previous=$(mktemp -d "$root/dist/previous-macos-XXXXXXXX")
    mv dist/ModernBVE.app "$previous/"
    echo "Preserved previous app at $previous"
fi
mv "$app" "$tmp/$name.zip" "$tmp/$name.zip.sha256" dist/
echo "Created dist/ModernBVE.app, dist/$name.zip and checksum"
