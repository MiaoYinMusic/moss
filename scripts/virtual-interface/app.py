"""Works a visible, muted Moss while the virtual interface is plugged in, changed and pulled out."""

import argparse
from contextlib import suppress
import math
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import time
import wave


STOPPED = "transport playing false recording false"
RECORDING = "transport playing true recording true"
CONTROL = re.compile(r'^#(\S+)\s+"((?:[^"\\]|\\.)*)" (.*)$', re.M)
INTERRUPTED = 0


def interrupt(number, _frame):
    global INTERRUPTED
    INTERRUPTED = INTERRUPTED or number


def check_interrupt():
    if INTERRUPTED:
        raise KeyboardInterrupt


def require(condition, expected, actual):
    if not condition:
        raise RuntimeError(f"expected {expected}, saw {actual}")


def left(deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("the time limit expired")
    return remaining


def poll(deadline):
    while time.monotonic() < deadline:
        check_interrupt()
        yield
        time.sleep(min(0.05, max(0, deadline - time.monotonic())))


def interface(program, *args, deadline=None):
    limit = 15 if deadline is None else min(15, left(deadline))
    return subprocess.run([program, *map(str, args)], capture_output=True, text=True, timeout=limit)


def device(program, *args, deadline=None):
    reply = interface(program, *args, deadline=deadline)
    require(reply.returncode == 0, f"interface {' '.join(map(str, args))} to succeed",
            reply.stderr.strip() or reply.stdout.strip() or f"exit {reply.returncode}")
    return reply.stdout


class Moss:
    def __init__(self, binary, out, name, program, findings):
        self.out = out
        self.name = name
        self.program = program
        self.findings = findings
        self.folder = Path(tempfile.mkdtemp(prefix=f"{name}-run-", dir=out))
        settings = self.folder / "settings"
        settings.mkdir()
        (settings / "settings.txt").write_text(
            'me.name = "Demo"\nupdates.automatic = false\nrecording.count_in_bars = 0\n'
            'recording.metronome = false\n', encoding="utf8",
        )
        self.script = self.folder / "commands.txt"
        self.script.touch()
        self.number = 0
        self.pending = b""
        self.reading = True
        env = dict(os.environ, HOME=str(self.folder), TMPDIR=str(self.folder),
                   MOSS_DRIVE_SETTINGS=str(settings), MOSS_DRIVE_REAL_INPUT="1",
                   MOSS_DRIVE_PLUGINS="", MOSS_DRIVE_APPLE_AU="0", MOSS_DRIVE_INCLUDE_INVITE="0")
        with (self.folder / "stderr.log").open("wb") as err:
            self.child = subprocess.Popen(
                [binary, "--mute", "--demo", "--clips", "0", "--drive", self.script],
                cwd=self.folder, env=env, stdout=subprocess.PIPE, stderr=err,
            )

    def do(self, *commands, deadline=None):
        for command in commands:
            check_interrupt()
            limit = time.monotonic() + (180 if self.number == 0 else 60)
            end = limit if deadline is None else min(limit, deadline)
            left(end)
            self.number += 1
            with self.script.open("a", encoding="utf8") as out:
                out.write(command + "\n")
            self.reading = False
            try:
                while b"\n" not in self.pending:
                    check_interrupt()
                    if select.select([self.child.stdout], [], [], min(0.2, left(end)))[0]:
                        chunk = os.read(self.child.stdout.fileno(), 65536)
                        if not chunk:
                            break
                        self.pending += chunk
            except TimeoutError:
                # What it is doing instead.
                subprocess.run(["/usr/bin/sample", str(self.child.pid), "2", "-mayDie", "-file",
                                self.folder / "sample.txt"], capture_output=True, timeout=60)
                raise TimeoutError(f"expected a reply to {command!r}, saw none. "
                                   f"See {self.folder.name}/sample.txt") from None
            line, newline, self.pending = self.pending.partition(b"\n")
            reply = line.decode("utf8", errors="replace")
            with (self.folder / "stdout.log").open("a", encoding="utf8") as log:
                print(time.strftime("%T"), reply, file=log)
            require(newline and reply.startswith((f"ok {self.number} ", f"failed {self.number} ")),
                    f"Moss to answer {command!r}",
                    reply or f"Moss closed stdout. See {self.folder.name}/stderr.log")
            self.reading = True
            require(reply.startswith("ok "), f"{command!r} to succeed", reply)

    def close(self):
        try:
            if not INTERRUPTED and self.reading:
                require(self.child.poll() is None, "Moss to stay open until Quit",
                        f"exit {self.child.returncode}")
                self.do("quit", deadline=time.monotonic() + 5)
                self.child.wait(timeout=5)
                require(self.child.returncode == 0, "Moss to quit", f"exit {self.child.returncode}")
        finally:
            try:
                if self.child.poll() is None:
                    self.child.terminate()
                    try:
                        self.child.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        self.child.kill()
                        self.child.wait(timeout=3)
            finally:
                self.child.stdout.close()

    def save(self, kind, name, deadline=None):
        tag = {"shot": ".png", "text": "-text.txt", "state": "-state.txt"}[kind]
        file = f"{name}{tag}"
        self.do(f"{kind} ../{file}", deadline=deadline)
        return self.out / file

    def state(self, name, deadline=None):
        return self.save("state", name, deadline).read_text(encoding="utf8")

    def controls(self, name, deadline=None):
        dump = self.save("text", name, deadline).read_text(encoding="utf8")
        return [(id_, label, tuple(map(float, bounds.split())))
                for id_, label, bounds in CONTROL.findall(dump)]

    def device(self, *args, deadline=None):
        return device(self.program, *args, deadline=deadline)

    def note(self, text):
        self.findings.append(f"- **{self.name}**. {text}")


def label(controls, id_):
    return next((text for id_found, text, _ in controls if id_found == id_), "")


def notices(state):
    return [line[7:] for line in state.splitlines() if line.startswith("notice ")]


def audio_settings(moss):
    moss.do("window main", "key cmd-,", "window settings", 'click "Audio"',
            "size 720,600", "wait-idle")


def choose_device(moss, shape):
    name = f"Test Interface {shape}"
    moss.device("remove", "all")
    moss.device("add", shape)
    # macOS remembers the rate that a device had before it was unplugged.
    moss.device("rate", shape, 48000)
    audio_settings(moss)
    moss.do("click #input", f'click "{name}"', f'wait-for #input "{name}"')
    settings = moss.controls(moss.name + "-device")
    require(label(settings, "input") == name and label(settings, "input-details") == "48 kHz",
            f"{name} at 48 kHz",
            f"{label(settings, 'input')!r} at {label(settings, 'input-rate')!r}")


def close_settings(moss):
    moss.do("key cmd-w", "window main")


def input_track(moss, channel):
    # A small window, because a virtual Mac draws slowly.
    moss.do("size 1300,700", "wait-idle", "click 303,272",
            "click #input-slot", f'click "Input {channel}"',
            f'wait-for #input-slot "Input {channel}"', "key ctrl-r")
    controls = moss.controls(moss.name + "-track")
    require(label(controls, "input-slot") == f"Input {channel}", f"mono input {channel}",
            repr(label(controls, "input-slot")))
    moss.do('wait-state "R true" 5')


def meters(moss, name, count, rate, deadline):
    """Waits until so many meters show the tones, whose peak is 0.25, and no other ones."""
    levels, test, hz = {}, "", ""
    with suppress(TimeoutError):
        for _ in poll(deadline):
            controls = moss.controls(name, deadline)
            levels = {id_: float(level) for id_, level, _ in controls
                      if id_.startswith("input-meter-")}
            test, hz = label(controls, "test-input"), label(controls, "input-details")
            if len(levels) == count and min(levels.values()) > 0.1 and test == "Stop Test" \
                    and hz == f"{rate // 1000} kHz":
                moss.save("shot", name)
                return
    if not moss.reading:
        raise TimeoutError(f"expected {count} meters, saw no reply of Moss")
    lit = sum(level > 0.1 for level in levels.values())
    raise RuntimeError(f"expected {count} lit meters at {rate} Hz, saw {lit} lit of "
                       f"{len(levels)} at {hz or 'an unknown rate'} ({test or 'no button'})")


def start_test(moss, name, count):
    moss.do("click #test-input")
    meters(moss, name, count, 48000, time.monotonic() + 10)
    moss.state(name)


def share(values, hz, rate):
    """How much of the energy is this tone."""
    angle = math.tau * hz / rate
    sine = sum(x * math.sin(i * angle) for i, x in enumerate(values))
    cosine = sum(x * math.cos(i * angle) for i, x in enumerate(values))
    return 2 * (sine * sine + cosine * cosine) / len(values) / (sum(x * x for x in values) or 1)


def check_tone(path, channel, seconds):
    with wave.open(str(path), "rb") as sound:
        rate, frames, width = sound.getframerate(), sound.getnframes(), sound.getsampwidth()
        step = width * sound.getnchannels()
        sound.setpos(max(0, frames - rate) // 2)
        raw = sound.readframes(rate)
    # The left side of a second in the middle.
    values = [int.from_bytes(raw[i:i + width], "little", signed=True) / (1 << (8 * width - 1))
              for i in range(0, len(raw), step)]
    hz = 400 + 50 * (channel - 1)
    peak = max(map(abs, values), default=0)
    if peak < 0.01 or frames < (seconds - 0.35) * rate or share(values, hz, rate) < 0.95:
        tone = max(range(400, 1500, 50), key=lambda hz: share(values, hz, rate)) if values else 0
        raise RuntimeError(f"expected {hz} Hz for {seconds} s, saw {frames / rate:.2f} s with the "
                           f"peak {peak:.3f}, the strongest tone {tone} Hz")


def record(moss, seconds):
    moss.do("key enter", "key r", f'wait-state "{RECORDING}" 5', f"wait {seconds}")


def stop_recording(moss, name):
    state = moss.state(name + "-before-stop")
    if "transport playing true" in state:
        moss.do("key space")
    moss.do(f'wait-state "{STOPPED}" 5', "wait-recorded")


def bounce_take(moss, name, channel, seconds):
    moss.do('wait-state " here Ready" 15')
    state = moss.state(name)
    require("\n  region " in state, "a recorded region", "no regions")
    moss.save("shot", name)
    filename = name + ".wav"
    moss.do("key cmd-b", "click #bounce-selected", f"choose ../{filename}", "click #bounce-ok",
            f'wait-state "Bounced to “{filename}”" 55')
    check_tone(moss.out / filename, channel, seconds)


def record_take(moss, name, channel, seconds):
    record(moss, seconds)
    stop_recording(moss, name)
    bounce_take(moss, name, channel, seconds)


def meters_step(moss, shape, count):
    choose_device(moss, shape)
    start_test(moss, moss.name, count)


def record_last(moss, shape, channel):
    choose_device(moss, shape)
    close_settings(moss)
    input_track(moss, channel)
    record_take(moss, moss.name, channel, 3)
    # Once the input was open, 0.2.14 offered only the channels of the first stream.
    moss.do("click #input-slot", f'wait-for "Input {channel}"', "key escape")


def pull_out_test(moss, count):
    choose_device(moss, "six-pairs")
    start_test(moss, moss.name + "-before", count)
    moss.device("remove", "six-pairs")
    name = moss.name + "-without"
    for _ in poll(time.monotonic() + 5):
        settings = moss.controls(name)
        if not label(settings, "input-details"):
            break
    moss.save("shot", name)
    state = moss.state(name)
    settings = [(id_, text) for id_, text, _ in settings if text]
    moss.note(f"Without the device, Settings showed {settings!r}. Notices: {notices(state)!r}.")
    deadline = time.monotonic() + 10
    moss.device("add", "six-pairs", deadline=deadline)
    meters(moss, moss.name + "-after", count, 48000, deadline)
    moss.state(moss.name + "-after")


def pull_out_recording(moss, channel):
    choose_device(moss, "six-pairs")
    close_settings(moss)
    input_track(moss, channel)
    record(moss, 2)
    moss.device("remove", "six-pairs")
    name = moss.name + "-without"
    for _ in poll(time.monotonic() + 5):
        if STOPPED in moss.state(name):
            break
    stop_recording(moss, name)
    state = moss.state(name)
    require(any("The input was disconnected" in message for message in notices(state)),
            "a notice about the disconnected input", notices(state))
    bounce_take(moss, name, channel, 2)
    clear_take(moss)
    moss.device("add", "six-pairs")
    wait_for_input(moss, 48000, time.monotonic() + 10)
    record_take(moss, moss.name + "-after", channel, 3)


def input_buffers(moss, rate, deadline):
    status = moss.device("list", deadline=deadline)
    row = re.search(rf"^six-pairs {rate} (\d+) (\d+) \|", status, re.M)
    return (int(row[2]) if row and int(row[1]) else 0), status.strip()


def wait_for_input(moss, rate, deadline, after=0):
    status = ""
    for _ in poll(deadline):
        buffers, status = input_buffers(moss, rate, deadline)
        if buffers > after:
            return
    raise RuntimeError(f"expected new input buffers at {rate} Hz, saw {status!r}")


def rate_during_test(moss, count):
    choose_device(moss, "six-pairs")
    start_test(moss, moss.name + "-before", count)
    deadline = time.monotonic() + 10
    moss.device("rate", "six-pairs", 96000, deadline=deadline)
    buffers, _ = input_buffers(moss, 96000, deadline)
    wait_for_input(moss, 96000, deadline, after=buffers)
    meters(moss, moss.name + "-after", count, 96000, deadline)
    moss.state(moss.name + "-after")
    close_settings(moss)
    input_track(moss, count)
    record_take(moss, moss.name + "-recorded", count, 3)


def fewer_channels(moss, channel):
    choose_device(moss, "fewer-pairs")
    close_settings(moss)
    input_track(moss, channel)
    moss.device("rate", "fewer-pairs", 192000)
    # Otherwise the recording still begins with the old channels.
    moss.do("wait 3")
    if any(id_ == "dismiss-notice" for id_, _, _ in moss.controls(moss.name + "-before")):
        moss.do("click #dismiss-notice")
    moss.do("key r")
    name = moss.name
    controls = []
    deadline = time.monotonic() + 10
    for _ in poll(deadline):
        controls = moss.controls(name, deadline)
        if label(controls, "notice-text"):
            break
    state = moss.state(name)
    moss.save("shot", name)
    shown = label(controls, "input-slot")
    message = label(controls, "notice-text")
    text = f"Track input {shown!r}. Notice {message or 'none'}. State notices {notices(state)!r}."
    moss.note(text)
    print(f"{name}: {text}", file=sys.stderr, flush=True)
    require(message, "a notice after pressing Record", "none")
    stop_recording(moss, name)


def clear_take(moss):
    moss.do("key cmd-z", 'wait-state 0 "  region " 5')


def choose_buffer(moss, number):
    moss.do("click #buffer", f"click #buffer-{number}", "wait-idle")
    return label(moss.controls(f"{moss.name}-{number}"), "buffer")


def buffer_sizes(moss, channel):
    choose_device(moss, "six-pairs")
    seen = []
    for number in range(6):
        size = choose_buffer(moss, number)
        require(size not in seen, "another buffer size", size)
        seen.append(size)
        close_settings(moss)
        if number == 0:
            input_track(moss, channel)
        else:
            moss.do("key ctrl-r", 'wait-state "R true" 5')
        record_take(moss, f"{moss.name}-{size.split()[0]}", channel, 2)
        clear_take(moss)
        # The next size only when the input is closed, see buffer_size_while_open.
        moss.do("key ctrl-r", 'wait-state 0 "R true" 5')
        audio_settings(moss)


def buffer_size_while_open(moss, count):
    choose_device(moss, "six-pairs")
    start_test(moss, moss.name, count)
    for _ in range(10):
        for number in (0, 5, 2):
            choose_buffer(moss, number)
    meters(moss, moss.name, count, 48000, time.monotonic() + 10)


def steps(layouts):
    result = {f"meters-{shape}": (meters_step, shape, rates[48000])
              for shape, rates in layouts.items()}
    for shape in ("six-pairs", "eight-and-ten", "four-mono"):
        result[f"record-last-{shape}"] = (record_last, shape, layouts[shape][48000])
    six_pairs = layouts["six-pairs"][48000]
    return result | {
        "pull-out-during-test": (pull_out_test, six_pairs),
        "pull-out-during-recording": (pull_out_recording, six_pairs),
        "rate-during-test": (rate_during_test, six_pairs),
        "fewer-channels-at-a-high-rate": (fewer_channels, layouts["fewer-pairs"][48000]),
        "buffer-sizes": (buffer_sizes, six_pairs),
        "buffer-size-while-open": (buffer_size_while_open, six_pairs),
    }


def one_line(error):
    return " ".join(str(error).split())


def run_step(name, action, binary, out, program, findings):
    moss, failures = None, []
    try:
        check_interrupt()
        moss = Moss(binary, out, name, program, findings)
        moss.do("window main")
        work, *args = action
        work(moss, *args)
    except KeyboardInterrupt:
        pass
    except Exception as error:
        failures.append(one_line(error))
        if moss is not None and moss.reading and moss.child.poll() is None:
            deadline = time.monotonic() + 5
            for kind in ("state", "text", "shot"):
                with suppress(RuntimeError, OSError):
                    moss.save(kind, name + "-failed", deadline)
    finally:
        try:
            if moss is not None:
                moss.close()
        except KeyboardInterrupt:
            pass
        except (RuntimeError, OSError, subprocess.TimeoutExpired) as error:
            failures.append(one_line(error))
        finally:
            for _ in range(2):
                try:
                    device(program, "remove", "all")
                    remaining = device(program, "list").strip()
                    require(not remaining, "no test devices after cleanup", remaining)
                    break
                except (RuntimeError, OSError, subprocess.TimeoutExpired) as error:
                    cleanup_error = one_line(error)
            else:
                failures.append(cleanup_error)
    if INTERRUPTED:
        failures.append(f"expected the step to finish, interrupted by signal {INTERRUPTED}")
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tools", type=Path, required=True, metavar="OUTDIR")
    parser.add_argument("--moss", type=Path, required=True, metavar="PATH")
    parser.add_argument("--out", type=Path, required=True, metavar="FOLDER")
    parser.add_argument("--only", metavar="STEP")
    args = parser.parse_args()
    program = args.tools.resolve() / "interface"
    reply = interface(program, "list")
    if reply.returncode == 3:
        print("The test interface driver is not loaded.", file=sys.stderr)
        return 3
    require(reply.returncode == 0, "a list of test devices", reply.stderr.strip())
    require(not reply.stdout.strip(), "no test devices at the start", reply.stdout.strip())
    layouts = {}
    for line in device(program, "shapes").splitlines():
        shape, rate, streams = line.split()
        layouts.setdefault(shape, {})[int(rate)] = sum(map(int, streams.split(",")))
    selected = steps(layouts)
    if not args.only:
        # Moss can stand still there for good, which nobody has repaired yet.
        del selected["buffer-size-while-open"]
    else:
        wanted = args.only.replace(" ", "-")
        selected = {name: action for name, action in selected.items()
                    if name == wanted
                    or (wanted in ("meters", "record-last") and name.startswith(wanted + "-"))}
        if not selected:
            parser.error(f"unknown step {args.only!r}")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    binary = args.moss.resolve()
    findings = []
    status = 0
    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, interrupt)
    try:
        for name, action in selected.items():
            failures = run_step(name, action, binary, out, program, findings)
            if failures:
                status = 1
                reason = "; ".join(failures)
                findings.append(f"- **{name} failed**. {reason}")
                print(f"FAILED {name}: {reason}", flush=True)
            else:
                print(f"ok {name}", flush=True)
            check_interrupt()
    except KeyboardInterrupt:
        status = 128 + (INTERRUPTED or signal.SIGINT)
    finally:
        (out / "found.md").write_text("\n".join(["# Findings", "", *findings, ""]), encoding="utf8")
    return status


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        print(one_line(error), file=sys.stderr)
        sys.exit(1)
