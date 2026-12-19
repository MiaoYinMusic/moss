"""Run a check in its own process group. Even a stuck cleanup has a deadline."""

import math
import os
import signal
import subprocess
import sys


def stop(signum, frame):
    raise SystemExit(128 + signum)


story = sys.argv[1] == "story"
limit = float(os.getenv("MOSS_DRIVE_TIMEOUT", "300")) if story else 3600
if not math.isfinite(limit) or limit <= 0:
    sys.exit("Give a positive timeout in seconds.")

for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
    signal.signal(sig, stop)

# Apple's python3 adds these. They name another SDK than the one that Rust chooses.
for name in ("SDKROOT", "CPATH", "LIBRARY_PATH"):
    os.environ.pop(name, None)
child = subprocess.Popen(sys.argv[2:], start_new_session=True)
try:
    try:
        code = child.wait(limit)
    except subprocess.TimeoutExpired:
        print(f"{sys.argv[1]} timed out after {limit:g}s", file=sys.stderr, flush=True)
        child.send_signal(signal.SIGALRM if story else signal.SIGTERM)
        try:
            child.wait(30)
        except subprocess.TimeoutExpired:
            pass
        sys.exit(124)
    sys.exit(code if code >= 0 else 128 - code)
finally:
    # A descendant may still hold a pipe open after the command has exited.
    try:
        os.killpg(child.pid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass  # macOS says the latter if all that is left has exited already.
    if child.poll() is None:
        try:
            child.wait(1)
        except subprocess.TimeoutExpired:
            pass
