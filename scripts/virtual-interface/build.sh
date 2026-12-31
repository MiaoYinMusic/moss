#!/bin/bash
# build.sh OUTDIR: builds the driver and its command for tests. Installs nothing.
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
mkdir -p -- "$bundle/Contents/MacOS" "$bundle/Contents/Helpers"
cp -- "$source_dir/Info.plist" "$bundle/Contents/Info.plist"
flags=(-arch arm64 -std=c17 -O2 -Wall -Wextra -Werror -mmacosx-version-min=14.0
       -framework CoreAudio -framework CoreFoundation)
clang "${flags[@]}" -bundle "$source_dir/driver.c" -o "$bundle/Contents/MacOS/MossTestInterface"
clang "${flags[@]}" "$source_dir/interface.c" -o "$bundle/Contents/Helpers/interface"
codesign --force --sign - "$bundle/Contents/Helpers/interface"
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
cp -- "$bundle/Contents/Helpers/interface" "$out_dir/interface"
trap - EXIT
