#!/bin/bash
# build.sh OUTDIR: builds and signs the virtual audio interface for tests. Installs nothing.
set -euo pipefail

if [[ $# -ne 1 || -z ${1-} ]]; then
    printf 'Usage: %s OUTDIR\n' "$0" >&2
    exit 2
fi

source_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
mkdir -p -- "$1"
out_dir=$(cd -- "$1" && pwd -P)
bundle="$out_dir/MossTestInterface.driver"

# An exclusive directory keeps cleanup from removing an earlier build.
mkdir -- "$bundle"
trap 'rm -rf -- "$bundle"' EXIT
mkdir -p -- "$bundle/Contents/MacOS"
cp -- "$source_dir/Info.plist" "$bundle/Contents/Info.plist"
clang -arch arm64 -std=c17 -O2 -Wall -Wextra -Werror -bundle \
    -mmacosx-version-min=14.0 -framework CoreAudio -framework CoreFoundation \
    "$source_dir/driver.c" -o "$bundle/Contents/MacOS/MossTestInterface"
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
trap - EXIT
