#!/usr/bin/env sh
# Install the Vice250 Vulkan layer manifest for the current user.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
manifest="$here/layer/VK_LAYER_VICE250_overlay.json"

[ -f "$manifest" ] || { echo "missing $manifest" >&2; exit 1; }

so=$(find "$here/target/release" -maxdepth 1 -name 'libvice250*.so' 2>/dev/null | head -1 || true)
if [ -z "$so" ]; then
  echo 'build first: cargo build --release' >&2
  exit 1
fi

dest="${XDG_DATA_HOME:-$HOME/.local/share}/vulkan/implicit_layer.d"
mkdir -p "$dest"
sed "s|@LIB@|$so|g" "$manifest" > "$dest/VK_LAYER_VICE250_overlay.json"

echo "installed $dest/VK_LAYER_VICE250_overlay.json -> $so"
echo "enable with: VK_LAYER_PATH=\"$here/target/release\" VK_INSTANCE_LAYERS=VK_LAYER_VICE250_overlay"