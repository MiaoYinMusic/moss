#!/bin/bash
# Builds Moss and publishes it as a release on GitHub. Every Moss that was
# installed from a release finds it there within an hour and updates itself.
#
#   scripts/release.sh NOTES.md            build, check and publish
#   scripts/release.sh NOTES.md --draft    the same, but nobody gets it yet
#
# Before: give the workspace a higher version in Cargo.toml, commit and push.
# NOTES.md is a file outside of the repository that says what is new, in a few
# lines. Moss shows it after the update.
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
repository=MiaoYinMusic/moss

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

MOSS_RELEASE=${commit:0:7} scripts/bundle.sh
zip="target/Moss-$version-arm64.zip"
rm -f "$zip"
ditto -c -k --norsrc --noextattr --keepParent target/Moss.app "$zip"

# What arrives is what matters, so look at that.
check=$(mktemp -d)
trap 'rm -rf "$check"' EXIT
ditto -x -k "$zip" "$check"
codesign --verify --deep --strict "$check/Moss.app"
said=$("$check/Moss.app/Contents/MacOS/moss" --version | head -1)
[ "$said" = "Moss $version (${commit:0:7})" ] || stop "The app says that it is $said."
[ "$(lipo -archs "$check/Moss.app/Contents/MacOS/moss")" = arm64 ] || stop "It is not for Apple silicon."

gh release create "v$version" "$zip" -R "$repository" --target "$commit" \
    --title "Moss $version" --notes-file "$notes" ${draft[@]+"${draft[@]}"}
