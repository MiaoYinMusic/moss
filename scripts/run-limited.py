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

signals = (signal.SIGTERM, signal.SIGHUP, signal.SIGINT)
for sig in signals:
    signal.signal(sig, stop)

# Apple's python3 adds these. They name another SDK than the one that Rust chooses.
for name in ("SDKROOT", "CPATH", "LIBRARY_PATH"):
    os.environ.pop(name, None)
# A signal waits until the child is sure to be stopped.
signal.pthread_sigmask(signal.SIG_BLOCK, signals)
child = subprocess.Popen(sys.argv[2:], start_new_session=True,
                         preexec_fn=lambda: signal.pthread_sigmask(signal.SIG_UNBLOCK, signals))
late = False
try:
    signal.pthread_sigmask(signal.SIG_UNBLOCK, signals)
    code = child.wait(limit)
except subprocess.TimeoutExpired:
    late = True
    child.send_signal(signal.SIGALRM if story else signal.SIGTERM)
    try:
        child.wait(30)
    except subprocess.TimeoutExpired:
        pass
finally:
    signal.pthread_sigmask(signal.SIG_BLOCK, signals)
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
if late:
    # Only now, because nobody may be reading this.
    print(f"{sys.argv[1]} timed out after {limit:g}s", file=sys.stderr, flush=True)
    sys.exit(124)
sys.exit(code if code >= 0 else 128 - code)
