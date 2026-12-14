#!/bin/bash
# Builds Moss.app into target/. macOS asks for the microphone only on behalf of
# an app that says what it is for, so recording needs this and not `cargo run`.
#
#   scripts/bundle.sh          build
#   scripts/bundle.sh --open   build and start it
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"

cargo build --release -p moss
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=target/Moss.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
/bin/cp -f target/release/moss "$app/Contents/MacOS/moss"
[ -f assets/Moss.icns ] && /bin/cp -f assets/Moss.icns "$app/Contents/Resources/Moss.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>moss</string>
    <key>CFBundleIdentifier</key><string>com.miaoyinmusic.moss</string>
    <key>CFBundleName</key><string>Moss</string>
    <key>CFBundleDisplayName</key><string>Moss</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleIconFile</key><string>Moss</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Moss records what you sing or play into the tracks that you arm.</string>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>Moss Project</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Owner</string>
            <key>LSItemContentTypes</key><array><string>com.miaoyinmusic.moss.project</string></array>
        </dict>
    </array>
    <key>UTExportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key><string>com.miaoyinmusic.moss.project</string>
            <key>UTTypeDescription</key><string>Moss Project</string>
            <key>UTTypeConformsTo</key><array><string>com.apple.package</string></array>
            <key>UTTypeTagSpecification</key>
            <dict><key>public.filename-extension</key><array><string>moss</string></array></dict>
        </dict>
    </array>
</dict>
</plist>
PLIST

# Without an Apple Developer account. macOS therefore takes each build for a new
# app, which may ask for the microphone again, and does not open one that a
# browser has downloaded.
codesign --force --sign - "$app"
echo "$app"
if [ "${1:-}" = "--open" ]; then open -n "$app"; fi
