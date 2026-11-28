#!/usr/bin/env bash
# Package a macOS build of the terminal as an ad-hoc signed app bundle.
#
# Usage: scripts/bundle-macos.sh <binary> <Terminal.app> [version]
# The version defaults to the one in Cargo.toml.
set -euo pipefail

if (( $# < 2 )); then
  echo "usage: $0 <binary> <Terminal.app> [version]" >&2
  exit 2
fi
binary="$1"
app="$2"
root="$(cd "$(dirname "$0")/.." && pwd)"
version="${3:-$(cargo metadata --manifest-path "$root/Cargo.toml" --no-deps --format-version 1 \
  | jq -r '.packages[] | select(.name == "terminal") | .version')}"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/terminal"

# assets/terminal.png is 512px, so the iconset stops at 512x512.
iconset="$(mktemp -d)/terminal.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$root/assets/terminal.png" \
    --out "$iconset/icon_${size}x${size}.png" > /dev/null
  if (( size * 2 <= 512 )); then
    sips -z "$((size * 2))" "$((size * 2))" "$root/assets/terminal.png" \
      --out "$iconset/icon_${size}x${size}@2x.png" > /dev/null
  fi
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/terminal.icns"
rm -rf "$(dirname "$iconset")"

# The document types are the ones macOS Terminal claims, so Launch Services
# can make this app the default for scripts (.command, .tool) and Unix
# executables, and offer it in "Open With" for folders.
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Terminal</string>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Terminal shell script</string>
      <key>CFBundleTypeRole</key><string>Shell</string>
      <key>LSItemContentTypes</key>
      <array><string>com.apple.terminal.shell-script</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Unix executable</string>
      <key>CFBundleTypeRole</key><string>Shell</string>
      <key>LSItemContentTypes</key>
      <array><string>public.unix-executable</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Folder</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array><string>public.directory</string></array>
    </dict>
  </array>
  <key>CFBundleExecutable</key><string>terminal</string>
  <key>CFBundleIconFile</key><string>terminal</string>
  <key>CFBundleIdentifier</key><string>io.github.mioyisama.terminal</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Terminal</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist"

# Ad-hoc sign the bundle so the signature seals Info.plist and the icon.
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"
