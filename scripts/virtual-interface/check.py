"""Check every test interface shape through Core Audio and the Moss input path."""

import argparse
import json
import math
from pathlib import Path
import signal
import subprocess
import sys

RUNS = (
    (48000, 256), (44100, 256), (96000, 256), (192000, 256),
    (48000, 32), (48000, 64), (48000, 1024),
)

HEADERS = (
    "Shape", "Rate (Hz)", "Frames requested", "Channels shown", "Channels opened",
    "Own tone", "Silent", "Torn or wrong", "Buffers per second",
    "Frames per buffer", "Longest pause (ms)",
)
MISSING = "—"


def run(program, *args):
    try:
        return subprocess.run(
            [program, *map(str, args)], capture_output=True, text=True, timeout=60,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return None


def succeeded(result, description):
    if result is None:
        return False
    if result.returncode == 0:
        return True
    details = result.stderr.strip() or result.stdout.strip()
    print(f"{description} failed (exit {result.returncode}).", file=sys.stderr)
    if details:
        print(details, file=sys.stderr)
    return False


def read_shapes(result):
    layouts = {}
    for line in result.stdout.splitlines():
        name, rate, channels = line.split()
        count = sum(int(part) for part in channels.split(","))
        rates = layouts.setdefault(name, {})
        hz = int(rate)
        if hz in rates or count <= 0:
            raise ValueError("The shape table has a duplicate rate or an empty layout.")
        rates[hz] = count
    if not layouts or any(
        set(rates) != {44100, 48000, 88200, 96000, 176400, 192000}
        for rates in layouts.values()
    ):
        raise ValueError("The shape table does not give all six rates for each shape.")
    return layouts


def measure(interface, hear, name, rate, frames, expected):
    blank = (name, rate, frames, *([MISSING] * (len(HEADERS) - 3)))
    if not succeeded(run(interface, "rate", name, rate), f"Set {name} to {rate} Hz"):
        return blank, False, False
    result = run(hear, f"moss-test:{name}", "--buffer", frames)
    if result is None:
        return blank, False, False
    try:
        line = next(line[5:] for line in result.stdout.splitlines() if line.startswith("JSON "))
        report = json.loads(line)
        shown, opened = report["shown"], report["opened"]
        readings = report["channels"]
        own = sum(channel["verdict"] == "right" and channel["tone_channel"] == channel["channel"]
                  for channel in readings)
        silent = sum(channel["verdict"] == "silent" for channel in readings)
        bad = sum(channel["verdict"] in {"torn", "wrong"} for channel in readings)
        buffers = report["buffers_per_second"]
        frame_count = report["frames_per_buffer"]
        pause = report["longest_pause_ms"]
        row = (name, rate, frames, shown, opened, own, silent, bad,
               f"{buffers:.3f}", f"{frame_count:.1f}", f"{pause:.3f}")
        right = (
            result.returncode == 0 and report["rate"] == rate and report["connected"]
            and report["lost_frames"] == 0 and shown == opened == own == expected
            and sorted(channel["channel"] for channel in readings) == list(range(expected))
            and buffers > 0 and frame_count > 0 and pause >= 0
            and all(math.isfinite(value) for value in (buffers, frame_count, pause))
        )
        all_silent = opened > 0 and silent == opened
    except (KeyError, TypeError, ValueError, StopIteration) as error:
        if not succeeded(result, f"Read input from {name}"):
            return blank, False, False
        print(f"Invalid or missing JSON for {name} at {rate} Hz ({error}).", file=sys.stderr)
        return blank, False, False
    if not right:
        print(
            f"Input check failed for {name} at {rate} Hz with {frames} frames. "
            f"Opened at {report['rate']} Hz, connected={report['connected']}, "
            f"lost frames={report['lost_frames']}, exit={result.returncode}.",
            file=sys.stderr,
        )
    return row, right, all_silent


def empty_list(interface):
    result = run(interface, "list")
    if not succeeded(result, "List devices"):
        return False
    if result.stdout.strip():
        print("Expected an empty test interface list.", file=sys.stderr)
        print(result.stdout.strip(), file=sys.stderr)
        return False
    return True


def markdown(rows, right, total):
    lines = ["| " + " | ".join(HEADERS) + " |", "| " + " | ".join(["---"] * len(HEADERS)) + " |"]
    lines.extend("| " + " | ".join(map(str, row)) + " |" for row in rows)
    lines.extend(("", f"{right} of {total} audio runs right.", ""))
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tools", type=Path, required=True, metavar="OUTDIR")
    parser.add_argument("--hear", type=Path, required=True, metavar="PATH")
    parser.add_argument("--only", metavar="SHAPE")
    parser.add_argument("--table", type=Path, metavar="FILE")
    args = parser.parse_args()
    interface = args.tools.resolve() / "interface"
    hear = args.hear.resolve()
    result = run(interface, "list")
    if result is not None and result.returncode == 3:
        print(result.stderr.strip() or "The test interface driver is not loaded.", file=sys.stderr)
        return 3
    if not succeeded(result, "List devices"):
        return 1
    if result.stdout.strip():
        print("Remove existing test devices before running the sweep.", file=sys.stderr)
        return 1

    shape_result = run(interface, "shapes")
    if not succeeded(shape_result, "Read the shape table"):
        return 1
    try:
        layouts = read_shapes(shape_result)
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    if args.only is not None and args.only not in layouts:
        parser.error(f"unknown shape {args.only}")
    names = [args.only] if args.only is not None else list(layouts)

    rows = []
    right = 0
    commands_ok = True
    explained_silence = False
    interrupted = 0
    cleaning = False
    active = None

    def interrupt(number, _frame):
        nonlocal interrupted
        if not interrupted:
            interrupted = number
            if not cleaning:
                raise KeyboardInterrupt

    def remove_active():
        nonlocal active, cleaning, commands_ok
        if active is None:
            return
        cleaning = True
        try:
            removed = succeeded(run(interface, "remove", active), f"Remove {active}")
            if not removed:
                removed = succeeded(run(interface, "remove", active), f"Retry removal of {active}")
            empty = empty_list(interface)
            commands_ok &= removed and empty
            active = None
        finally:
            cleaning = False

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, interrupt)

    try:
        for name in names:
            active = name
            try:
                added = succeeded(run(interface, "add", name), f"Add {name}")
                commands_ok &= added
                if added:
                    commands_ok &= succeeded(run(interface, "check", name), f"Check {name}")
                for rate, frames in RUNS:
                    if added:
                        row, good, all_silent = measure(
                            interface, hear, name, rate, frames, layouts[name][rate],
                        )
                        if all_silent and not explained_silence:
                            print("macOS gives zeros when the program may not use the microphone.",
                                  file=sys.stderr)
                            explained_silence = True
                        right += good
                    else:
                        row = (name, rate, frames, *([MISSING] * (len(HEADERS) - 3)))
                    rows.append(row)
            finally:
                remove_active()
            if interrupted:
                break
    except KeyboardInterrupt:
        pass
    finally:
        remove_active()

    total = len(names) * len(RUNS)
    report = markdown(rows, right, total)
    print(report, end="")
    if args.table:
        try:
            args.table.write_text(report, encoding="utf-8")
        except OSError as error:
            print(error, file=sys.stderr)
            commands_ok = False
    if interrupted:
        print("The sweep was interrupted.", file=sys.stderr)
        return 128 + interrupted
    return 0 if commands_ok and right == total else 1


if __name__ == "__main__":
    sys.exit(main())
