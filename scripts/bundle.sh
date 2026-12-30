#!/bin/bash
# Builds Moss.app into target/. macOS asks for the microphone only on behalf of
# an app that says what it is for, so recording needs this and not `cargo run`.
#
#   scripts/bundle.sh          build
#   scripts/bundle.sh --open   build and start it
#
# It is signed ad hoc, which is enough for this Mac. With a certificate in
# MOSS_SIGN_WITH (its SHA-1 or its name), macOS recognizes the next build as the
# same app and does not ask for the microphone again.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"

# Keep source locations in panics without naming the person who built Moss.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~"
cargo build --offline --locked --release -p moss
# For those who share from this Mac: see docs/en/guide/sharing-server.md. All its parts are in
# Moss, too, so they are in the list of licences.
cargo build --offline --locked --release -p moss-sharing --bin moss-server
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# The oldest macOS on which Moss starts. On an older one, macOS does not find
# os_sync_wait_on_address_with_timeout and ends Moss at once.
macos=14.4
source scripts/symbols.sh
app=target/Moss.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
for name in moss moss-server; do
    binary="$app/Contents/MacOS/$name"
    # dsymutil only warns when object files are gone, and leaves their lines out.
    dsymutil "target/release/$name" -o "target/$name.dSYM" 2> "target/$name.dsymutil.txt" || {
        cat "target/$name.dsymutil.txt" >&2
        exit 1
    }
    if grep -q 'unable to open object file' "target/$name.dsymutil.txt"; then
        echo "Some object files of $name are gone, so its dSYM would miss lines. Build again." >&2
        exit 1
    fi
    /bin/cp -f "target/release/$name" "$binary"
    # The Mach-O debug map contains absolute object paths. Keep it in the local
    # build and keep function symbols in both copies for crash reports.
    strip -S "$binary"
    check_symbols "$binary" "target/$name.dSYM" > /dev/null

    # Nothing that names the person who built it may ship.
    if LC_ALL=C grep -a -q '/Users/' "$binary"; then
        echo "$name still contains a /Users/ path. Check the build flags before distributing it." >&2
        exit 1
    fi
done

# Nothing that the programs are linked with may be newer than this macOS. Apple's headers say when
# it came. If clang does not know a name, add its header. Not looked at: weak names, which macOS may
# lack, names that begin with an underscore, such as all of C++, what the compiler calls in
# Objective-C, and two old functions of pthread.
names=$(nm -mu "$app"/Contents/MacOS/* | sed -nE '/ weak | _objc_| _pthread_f?chdir_np /d
    s/.* external _([A-Za-z][A-Za-z0-9_]*).*/(void)\&\1;/p')
[ -n "$names" ] || { echo "nm names nothing that Moss is linked with." >&2; exit 1; }
{
    printf '#import <%s>\n' Cocoa/Cocoa.h Carbon/Carbon.h AudioToolbox/AudioToolbox.h \
        AVFoundation/AVMediaFormat.h CommonCrypto/CommonRandom.h CoreAudio/AudioHardwareTapping.h \
        CoreMIDI/CoreMIDI.h CoreVideo/CoreVideo.h Metal/Metal.h Security/Security.h \
        SystemConfiguration/SystemConfiguration.h UniformTypeIdentifiers/UTCoreTypes.h \
        UserNotifications/UNNotificationResponse.h objc/runtime.h os/os_sync_wait_on_address.h \
        os/workgroup.h mach/mach_time.h sys/{clonefile,event,ioctl,random,statvfs,sysctl,uio,xattr}.h \
        {copyfile,dirent,dlfcn,ifaddrs,libproc,poll,pthread,pwd,spawn}.h
    echo "void uses(void) { $names }"
} | clang -x objective-c -fsyntax-only "-mmacosx-version-min=$macos" -Wno-everything \
    -Werror=unguarded-availability - || { echo "So Moss may not start on macOS $macos." >&2; exit 1; }

# Include licences for the exact dependency tree built above.
python3 scripts/notices.py --output "$app/Contents/Resources/THIRD_PARTY_NOTICES.md"
[ -f assets/Moss.icns ] && /bin/cp -f assets/Moss.icns "$app/Contents/Resources/Moss.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleExecutable</key><string>moss</string>
    <key>CFBundleIdentifier</key><string>com.miaoyinmusic.moss</string>
    <key>CFBundleName</key><string>Moss</string>
    <key>CFBundleDisplayName</key><string>Moss</string>
    <key>NSHumanReadableCopyright</key><string>Copyright © 2026 Moss contributors</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleIconFile</key><string>Moss</string>
    <key>LSMinimumSystemVersion</key><string>$macos</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppleEventsUsageDescription</key><string>Some plug-ins control other apps, for example to open a folder in the Finder.</string>
    <key>NSLocalNetworkUsageDescription</key><string>Moss connects directly to your sharing server when it is in the same network.</string>
    <key>NSMicrophoneUsageDescription</key><string>Moss records what you sing or play into the tracks that you arm. In a shared project, the others hear you while your microphone is on.</string>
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
python3 scripts/app-languages.py "$app"

# This comes last, because it seals everything above. Every build has the same
# limits as a release, so that a plug-in does not fail only in the release.
signer=${MOSS_SIGN_WITH:--}
timestamp=--timestamp
[ "$signer" = - ] && timestamp=--timestamp=none
# The server needs no rights of its own.
codesign --force --options runtime --identifier com.miaoyinmusic.moss-server \
    "$timestamp" --sign "$signer" "$app/Contents/MacOS/moss-server"
codesign --force --options runtime --entitlements scripts/moss.entitlements \
    "$timestamp" --sign "$signer" "$app"
echo "$app"
if [ "${1:-}" = "--open" ]; then open -n "$app"; fi
