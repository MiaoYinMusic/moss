"""Plugs in each shape of the virtual interface and hears it through the audio engine of Moss."""

import argparse
from datetime import datetime
import json
import math
from pathlib import Path
import signal
import subprocess
import sys
import time
from typing import NamedTuple

RUNS = (
    (48000, 256), (44100, 256), (96000, 256), (192000, 256),
    (48000, 32), (48000, 64), (48000, 1024),
)

HEADERS = (
    "Shape", "Rate (Hz)", "Frames requested", "Channels shown", "Channels opened",
    "Own tone", "Silent", "Another sound", "Torn", "Left out by macOS", "Buffers per second",
    "Frames per buffer", "Longest pause (ms)",
)
MISSING = "—"


class Result(NamedTuple):
    pid: int
    returncode: int
    stdout: str
    stderr: str


def run(program, *args):
    try:
        with subprocess.Popen(
            [program, *map(str, args)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        ) as process:
            try:
                stdout, stderr = process.communicate(timeout=60)
            except BaseException:
                process.kill()
                raise
        return Result(process.pid, process.returncode, stdout, stderr)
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


def count_overloads(hear, pid, started):
    """How many buffers macOS says it left out of this run. Its log needs a moment."""
    count = 0
    for _ in range(10):
        result = run(
            "/usr/bin/log", "show", "--start", started, "--style", "compact", "--predicate",
            'eventMessage CONTAINS "skipping cycle due to overload"',
        )
        if not succeeded(result, "Read the log of macOS"):
            break
        found = result.stdout.count(f" {hear.name}[{pid}:")
        if found and found == count:
            break
        count = found
        time.sleep(0.5)
    return count


def measure(*args):
    """The first run that is right, or the third: a busy computer can tear any of them."""
    for _ in range(3):
        row, right, all_silent, left_out = hear_once(*args)
        if not left_out:
            break
    return row, right, all_silent


def hear_once(interface, hear, name, rate, frames, expected):
    blank = (name, rate, frames, *([MISSING] * (len(HEADERS) - 3)))
    if not succeeded(run(interface, "rate", name, rate), f"Set {name} to {rate} Hz"):
        return blank, False, False, 0
    started = datetime.now().isoformat(" ", timespec="seconds")
    result = run(hear, f"moss-test:{name}", "--buffer", frames)
    if result is None:
        return blank, False, False, 0
    try:
        line = next(line[5:] for line in result.stdout.splitlines() if line.startswith("JSON "))
        report = json.loads(line)
        shown, opened = report["shown"], report["opened"]
        readings = report["channels"]
        own = sum(
            channel["verdict"] in {"right", "torn"}
            and channel["tone_channel"] == channel["channel"]
            for channel in readings
        )
        silent = sum(channel["verdict"] == "silent" for channel in readings)
        wrong = sum(channel["verdict"] == "wrong" for channel in readings)
        torn = sum(channel["verdict"] == "torn" for channel in readings)
        buffers = report["buffers_per_second"]
        frame_count = report["frames_per_buffer"]
        pause = report["longest_pause_ms"]
        lost = report["lost_frames"]
        left_out = 0
        if torn or wrong or lost:
            left_out = count_overloads(hear, result.pid, started)
        row = (name, rate, frames, shown, opened, own, silent, wrong, torn, left_out,
               f"{buffers:.3f}", f"{frame_count:.1f}", f"{pause:.3f}")
        right = (
            report["rate"] == rate and report["connected"] and shown == opened == own == expected
            and sorted(channel["channel"] for channel in readings) == list(range(expected))
            and lost >= 0 and (left_out > 0 or (torn == 0 and lost == 0))
            and buffers > 0 and frame_count > 0 and pause >= 0
            and all(math.isfinite(value) for value in (buffers, frame_count, pause))
        )
        all_silent = opened > 0 and silent == opened
    except (KeyError, TypeError, ValueError, StopIteration) as error:
        if not succeeded(result, f"Read input from {name}"):
            return blank, False, False, 0
        print(f"Invalid or missing JSON for {name} at {rate} Hz ({error}).", file=sys.stderr)
        return blank, False, False, 0
    if not right:
        print(
            f"Input check failed for {name} at {rate} Hz with {frames} frames. "
            f"Opened at {report['rate']} Hz, connected={report['connected']}, "
            f"lost frames={report['lost_frames']}, exit={result.returncode}.",
            file=sys.stderr,
        )
    return row, right, all_silent, left_out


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
    hear = args.hear.absolute()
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
