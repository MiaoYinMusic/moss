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
    nice -n 10 cargo build --offline --locked --release -p moss --features drive
fi
binary=${CARGO_TARGET_DIR:-target}/release/moss
export MOSS_DRIVE_SETTINGS="$folder/settings"
exec python3 - "$binary" "$folder" "$script" "$@" <<'PY'
import os, signal, subprocess, sys

binary, folder, script, *options = sys.argv[1:]
args = [os.path.abspath(binary), "--mute", "--drive", script, *options]
if os.getenv("MOSS_DRIVE_VISIBLE") != "1":
    args.append("--drive-hidden")
if os.getenv("MOSS_DRIVE_STRICT", "1") != "0":
    args.append("--drive-strict")
timeout = float(os.getenv("MOSS_DRIVE_TIMEOUT", "300"))
os.chdir(folder)

def stop(signum, frame):
    raise SystemExit(128 + signum)

signal.signal(signal.SIGTERM, stop)
signal.signal(signal.SIGHUP, stop)
with open("stdout.log", "wb") as out, open("stderr.log", "wb") as err:
    with subprocess.Popen(args, stdout=out, stderr=err) as child:
        try:
            sys.exit(child.wait(timeout))
        except subprocess.TimeoutExpired:
            print(f"Moss timed out after {timeout:g}s", file=sys.stderr)
            sys.exit(124)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
PY
