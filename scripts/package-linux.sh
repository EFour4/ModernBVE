#!/usr/bin/env bash
# Native Linux build. Requires Rust, Python 3, SDL2 development files and Vulkan 1.3.
set -euo pipefail
[[ $(uname -s) == Linux ]] || { echo 'Run on a Linux host.' >&2; exit 1; }
cd "$(dirname "$0")/.."
root=$PWD
name="ModernBVE-v1.14.1.4rs-beta4-hotfix1-linux-$(uname -m)"
mkdir -p dist
tmp=$(mktemp -d "$root/dist/.linux-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
stage="$tmp/$name"

# Use a fresh stage so local Settings, logs and trains cannot enter the archive.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=ModernBVE"$'\x1f'"--remap-path-prefix=$HOME=build"
cargo build --release --locked -p openbve-app
python3 scripts/stage-unix-assets.py "$stage"
"${CARGO_TARGET_DIR:-target}/release/modernbve-shader-bake" --spirv-only --out "$stage/assets/shaders-bin"
install -m755 "${CARGO_TARGET_DIR:-target}/release/ModernBVE" "$stage/"
(
    cd "$tmp"
    "$stage/ModernBVE" --version
)
tar -C "$tmp" -czf "$tmp/$name.tar.gz" "$name"
(cd "$tmp" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
mv -f -- "$tmp/$name.tar.gz" "$tmp/$name.tar.gz.sha256" dist/
echo "Created dist/$name.tar.gz and checksum"
