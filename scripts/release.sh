#!/bin/bash
# Builds Moss and publishes it as a release on GitHub. Every Moss that was
# installed from a release and updates automatically finds it there within an hour.
#
#   scripts/release.sh NOTES.md            build, check and publish
#   scripts/release.sh NOTES.md --draft    the same, but nobody gets it yet
#
# Before: give the workspace a higher version in Cargo.toml, commit and push.
# This Mac needs the certificate "Developer ID Application" of the team below,
# and the password for Apple's notary service, which is stored once with
#
#   xcrun notarytool store-credentials moss-notary --team-id 4SXK77MBVA
#
# Keep NOTES.md outside the repository. GitHub displays it as Markdown.
# Moss shows the full formatted notes in a scrollable window. It understands
# headings (# through ### or a line in bold), paragraphs, bullets (-, *, +),
# numbered items (1.), one level of nesting, fenced code blocks, bold, italics,
# inline code and HTTP or HTTPS links. It hides HTML tags and comments.
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
repository=MiaoYinMusic/moss
team=4SXK77MBVA
notary=moss-notary
# Moss installs an update only if it meets this.
signer=crates/app/src/updates/signer.txt

stop() { echo "$1" >&2; exit 1; }
notes=${1:-}
[ -s "$notes" ] || stop "usage: scripts/release.sh NOTES.md [--draft]"
notes=$(cd "$(dirname "$notes")" && pwd)/$(basename "$notes")
draft=()
case "${2:-}" in
    "") ;;
    --draft) draft=(--draft) ;;
    *) stop "usage: scripts/release.sh NOTES.md [--draft]" ;;
esac

cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || stop "The version $version is not three numbers."
[ -z "$(git status --porcelain)" ] || stop "Commit your changes first."
commit=$(git rev-parse HEAD)
gh api "repos/$repository/commits/$commit" --silent 2>/dev/null ||
    stop "GitHub does not have this commit. Push it first."
# Drafts are in this list too.
tags=$(gh release list -R "$repository" --limit 1000 --json tagName --jq '.[].tagName') ||
    stop "GitHub does not say which versions there are."
newest=$(printf '%s\n' "$tags" | sed 's/^v//' | sort -V | tail -1)
if [ "$newest" = "$version" ]; then
    stop "Moss $version is on GitHub already. Raise the version in Cargo.toml."
fi
if [ "$(printf '%s\n' "$newest" "$version" | sort -V | tail -1)" != "$version" ]; then
    stop "Moss $newest is newer than $version, so nobody would get it."
fi

# These take a second, and the build takes minutes.
certificate=$(security find-identity -v -p codesigning |
    sed -n "s/^ *[0-9]*) \([0-9A-F]*\) \"Developer ID Application: .* ($team)\"\$/\1/p" | head -1)
[ -n "$certificate" ] || stop "This Mac does not have the certificate of the team $team."
xcrun notarytool history --keychain-profile "$notary" > /dev/null ||
    stop "Apple's notary service does not let you in. See the top of this script."

MOSS_RELEASE=${commit:0:7} MOSS_SIGN_WITH=$certificate scripts/bundle.sh
zip="target/Moss-$version-arm64.zip"
pack() {
    rm -f "$zip"
    ditto -c -k --norsrc --noextattr --keepParent target/Moss.app "$zip"
}

# Apple looks for malware in it. That takes a minute, and for the first version of
# a new team it can take days. The ticket in the app lets it start on a Mac that is
# offline. If Apple has accepted this build before, the ticket is there already.
if ! xcrun stapler staple target/Moss.app > /dev/null 2>&1; then
    pack
    id=$(xcrun notarytool submit "$zip" --keychain-profile "$notary" --output-format json |
        plutil -extract id raw -o - -) || stop "Apple did not get Moss."
    echo "Apple has Moss and calls it $id."
    echo "If this takes hours, stop it, and run the script again when this says Accepted:"
    echo "  xcrun notarytool info $id --keychain-profile $notary"
    status=$(xcrun notarytool wait "$id" --keychain-profile "$notary" --output-format json |
        plutil -extract status raw -o - -) || stop "Apple has not answered yet."
    if [ "$status" != Accepted ]; then
        xcrun notarytool log "$id" --keychain-profile "$notary" >&2 || true
        stop "Apple did not accept Moss: $status."
    fi
    xcrun stapler staple target/Moss.app ||
        stop "Apple accepted Moss, but the ticket is not there yet. Run the script again."
fi
pack

# What arrives is what matters, so look at that.
check=$(mktemp -d)
trap 'rm -rf "$check"' EXIT
ditto -x -k "$zip" "$check"
codesign --verify --deep --strict -R "$signer" "$check/Moss.app"
xcrun stapler validate "$check/Moss.app"
spctl --assess --type execute "$check/Moss.app"
said=$("$check/Moss.app/Contents/MacOS/moss" --version | head -1)
[ "$said" = "Moss $version (${commit:0:7})" ] || stop "The app says that it is $said."
for name in moss moss-server; do
    [ "$(lipo -archs "$check/Moss.app/Contents/MacOS/$name")" = arm64 ] || stop "$name is not for Apple silicon."
done

source scripts/symbols.sh
keep_symbols "$version" "$commit" "$check/Moss.app"

gh release create "v$version" "$zip" -R "$repository" --target "$commit" \
    --title "Moss $version" --notes-file "$notes" ${draft[@]+"${draft[@]}"}
