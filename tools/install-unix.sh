#!/usr/bin/env bash
# Install the sorsa-lens CLI and copy the extension to ~/Downloads/Sorsa-Extension.
# No admin rights and no secrets. Safe to run again.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN_DIR="${SORSA_LENS_BIN_DIR:-$HOME/.local/bin}"
EXT_DIR="${SORSA_EXTENSION_DIR:-$HOME/Downloads/Sorsa-Extension}"
BIN_NAME="sorsa-lens"

find_binary() {
  if [[ -n "${SORSA_LENS_BIN:-}" && -x "${SORSA_LENS_BIN}" ]]; then
    printf '%s\n' "$SORSA_LENS_BIN"
    return
  fi
  local candidate
  for candidate in \
    "$ROOT/cli/target/release/sorsa-lens" \
    "$ROOT/sorsa-lens-linux-x64" \
    "$ROOT/sorsa-lens-macos-arm64" \
    "$ROOT/sorsa-lens-macos-x64" \
    "$ROOT/sorsa-lens"
  do
    if [[ -x "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return
    fi
  done
  if command -v cargo >/dev/null 2>&1; then
    echo "Building sorsa-lens from source..." >&2
    (cd "$ROOT/cli" && cargo build --release --locked)
    printf '%s\n' "$ROOT/cli/target/release/sorsa-lens"
    return
  fi
  echo "No sorsa-lens binary found. Download a release binary or install Rust, then run this script again." >&2
  exit 1
}

copy_extension() {
  local files=(
    manifest.json
    background.js
    content.js
    content.css
    popup.html
    popup.js
    popup.css
    rules.json
    lib/core.js
    lib/selectors.js
    lib/session.js
    icons/icon-16.png
    icons/icon-32.png
    icons/icon-48.png
    icons/icon-128.png
  )
  rm -rf "$EXT_DIR"
  mkdir -p "$EXT_DIR/lib" "$EXT_DIR/icons"
  local file
  for file in "${files[@]}"; do
    if [[ ! -f "$ROOT/extension/$file" ]]; then
      echo "Missing extension file: extension/$file" >&2
      exit 1
    fi
    cp "$ROOT/extension/$file" "$EXT_DIR/$file"
  done
  if [[ ! -f "$EXT_DIR/manifest.json" ]]; then
    echo "Install failed: $EXT_DIR/manifest.json is missing." >&2
    exit 1
  fi
}

BINARY="$(find_binary)"
mkdir -p "$BIN_DIR"
cp "$BINARY" "$BIN_DIR/$BIN_NAME"
chmod +x "$BIN_DIR/$BIN_NAME"
copy_extension

echo
echo "CLI installed: $BIN_DIR/$BIN_NAME"
if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
  echo "Add this directory to PATH, then open a new terminal:"
  echo "  export PATH=\"$BIN_DIR:\$PATH\""
fi
echo
echo "Extension folder: $EXT_DIR"
echo "manifest.json is at the root of that folder."
echo
echo "Load unpacked:"
echo "  1. Open brave://extensions or chrome://extensions"
echo "  2. Turn on Developer mode"
echo "  3. Click Load unpacked"
echo "  4. Select this folder, the one that directly contains manifest.json:"
echo "     $EXT_DIR"
echo "  5. Do not select Downloads, the repo root, or any parent folder."
echo
echo "To update later, run this script again, then click Reload on the Sorsa Lens card."

if [[ "$(uname -s)" == "Darwin" ]]; then
  open "$EXT_DIR" >/dev/null 2>&1 || true
elif command -v xdg-open >/dev/null 2>&1; then
  xdg-open "$EXT_DIR" >/dev/null 2>&1 || true
fi
