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
    "Own tone", "Silent", "Another sound", "Torn", "Tries", "Buffers per second",
    "Frames per buffer", "Longest pause (ms)",
)
TRIES = 10
# How loud the driver plays each tone.
PEAK = 0.25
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


def was_overloaded(hear, pid, started):
    """Whether macOS says that it left out a buffer of this run. Its log needs a moment."""
    for _ in range(10):
        result = run(
            "/usr/bin/log", "show", "--start", started, "--style", "compact", "--predicate",
            'eventMessage CONTAINS "skipping cycle due to overload"',
        )
        if not succeeded(result, "Read the log of macOS"):
            return False
        if f" {hear.name}[{pid}:" in result.stdout:
            return True
        time.sleep(0.5)
    return False


def measure(interface, hear, name, rate, frames, expected):
    """A busy computer can tear any run. Only then is it repeated, and only a whole one is right."""
    row = (name, rate, frames, *([MISSING] * (len(HEADERS) - 3)))
    if not succeeded(run(interface, "rate", name, rate), f"Set {name} to {rate} Hz"):
        return row, False, False
    for tries in range(1, TRIES + 1):
        # What keeps the computer busy may end soon.
        time.sleep(tries - 1)
        started = datetime.now().isoformat(" ", timespec="seconds")
        result = run(hear, f"moss-test:{name}", "--buffer", frames)
        if result is None:
            return row, False, False
        try:
            report = json.loads(result.stdout)
            row, right, all_silent, is_torn = judge(name, rate, frames, expected, tries, report)
        except (KeyError, TypeError, ValueError) as error:
            if succeeded(result, f"Read input from {name}"):
                print(f"Invalid report for {name} at {rate} Hz ({error!r}).", file=sys.stderr)
            return row, False, False
        right = right and result.returncode == 0
        if right or not is_torn or not was_overloaded(hear, result.pid, started):
            break
    if not right:
        why = " macOS was overloaded in each try." if is_torn and tries == TRIES else ""
        print(
            f"Input check failed for {name} at {rate} Hz with {frames} frames.{why} "
            f"Opened at {report['rate']} Hz, {report['frames_per_second']:.0f} frames per second, "
            f"connected={report['connected']}, lost frames={report['lost_frames']}, "
            f"peaks={sorted({channel['peak'] or 0 for channel in report['channels']})}, "
            f"exit={result.returncode}.",
            file=sys.stderr,
        )
    return row, right, all_silent


def judge(name, rate, frames, expected, tries, report):
    readings = report["channels"]
    verdicts = [channel["verdict"] for channel in readings]
    silent, wrong, torn = map(verdicts.count, ("silent", "wrong", "torn"))
    own = verdicts.count("right") + torn
    shown, opened = report["shown"], report["opened"]
    buffers, frame_count = report["buffers_per_second"], report["frames_per_buffer"]
    row = (name, rate, frames, shown, opened, own, silent, wrong, torn, tries,
           f"{buffers:.3f}", f"{frame_count:.1f}", f"{report['longest_pause_ms']:.3f}")
    right = (
        report["rate"] == rate and report["connected"] and report["lost_frames"] == 0
        and shown == opened == expected and verdicts == ["right"] * expected
        and all(math.isclose(channel[key], PEAK, rel_tol=0.02)
                for channel in readings for key in ("peak", "meter"))
        # All of the two seconds, in the buffers that were asked for.
        and math.isclose(report["frames_per_second"], rate, rel_tol=0.02)
        and math.isclose(frame_count, frames, rel_tol=0.02)
    )
    is_torn = bool(torn or wrong or report["lost_frames"])
    return row, right, opened > 0 and silent == opened, is_torn


def pull_out_all(interface):
    for _ in range(2):
        run(interface, "remove", "all")
        result = run(interface, "list")
        if succeeded(result, "List devices") and not result.stdout.strip():
            return True
    print("A test device could not be removed.", file=sys.stderr)
    return False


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

    def interrupt(number, _frame):
        nonlocal interrupted
        if not interrupted:
            interrupted = number
            if not cleaning:
                raise KeyboardInterrupt

    def clean_up():
        nonlocal cleaning, commands_ok
        cleaning = True
        commands_ok &= pull_out_all(interface)
        cleaning = False

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, interrupt)

    try:
        for name in names:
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
                            print("All opened channels were silent. That is a fault of the input, "
                                  "or macOS does not let the program use the microphone.",
                                  file=sys.stderr)
                            explained_silence = True
                        right += good
                    else:
                        row = (name, rate, frames, *([MISSING] * (len(HEADERS) - 3)))
                    rows.append(row)
            finally:
                clean_up()
            if interrupted:
                break
    except KeyboardInterrupt:
        pass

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
