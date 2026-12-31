#!/bin/bash
# scripts/ui-tests/run-one-window.sh OUTPUT_DIR SCRIPT [options of Moss]
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
if [[ $# -lt 2 || ! -f "$2" ]]; then
    echo "Usage: scripts/ui-tests/run-one-window.sh OUTPUT_DIR SCRIPT [options of Moss] (create the script first)" >&2
    exit 2
fi
mkdir -p "$1"
folder=$(cd "$1" && pwd)
script=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
shift 2
cd "$(dirname "$0")/../.."
if [[ ${MOSS_DRIVE_BUILD:-1} != 0 ]]; then
    python3 -I scripts/run-limited.py build nice -n 10 cargo build --offline --locked --release -p moss --features drive
fi
binary=${CARGO_TARGET_DIR:-target}/release/moss
export MOSS_DRIVE_SETTINGS="$folder/settings"
exec python3 -I scripts/run-limited.py story python3 -I -u - "$binary" "$folder" "$script" "$@" <<'PY'
import os
import subprocess
import sys

binary, folder, script, *options = sys.argv[1:]
if language := os.getenv("MOSS_DRIVE_LANGUAGE"):
    options += ["--language", language]
if size := os.getenv("MOSS_DRIVE_INTERFACE_SIZE"):
    options += ["--interface-size", size]
args = [os.path.abspath(binary), "--mute", "--drive", script, *options]
if os.getenv("MOSS_DRIVE_VISIBLE") != "1":
    args.append("--drive-hidden")
if os.getenv("MOSS_DRIVE_STRICT", "1") != "0":
    args.append("--drive-strict")
os.chdir(folder)
# Moss adds to it, because a story can start it more than once.
if os.path.exists("unmarked.txt"):
    os.remove("unmarked.txt")
with open("stdout.log", "wb") as out, open("stderr.log", "wb") as err:
    child = subprocess.Popen(args, stdout=out, stderr=err)
    try:
        code = child.wait(float(os.getenv("MOSS_DRIVE_TIMEOUT", "300")))
    except subprocess.TimeoutExpired:
        sys.exit(124)
    sys.exit(code if code >= 0 else 128 - code)
PY
