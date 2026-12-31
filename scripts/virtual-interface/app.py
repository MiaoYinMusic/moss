"""Drive a visible, muted Moss against the test interface in a virtual Mac."""

import argparse
from contextlib import suppress
import math
import os
from pathlib import Path
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import time
import wave
import zlib


SETTINGS_WIDTH = 720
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
                raise TimeoutError(f"expected a reply to {command!r}, saw none") from None
            line, newline, self.pending = self.pending.partition(b"\n")
            reply = line.decode("utf8", errors="replace")
            with (self.folder / "stdout.log").open("a", encoding="utf8") as log:
                print(reply, file=log)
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
            f"size {SETTINGS_WIDTH},600", "wait-idle")


def choose_device(moss, shape):
    name = f"Test Interface {shape}"
    moss.device("remove", "all")
    moss.device("add", shape)
    audio_settings(moss)
    moss.do("click #input", f'click "{name}"', f'wait-for #input "{name}"')
    settings = moss.controls(moss.name + "-device")
    require(label(settings, "input") == name and label(settings, "input-details") == "48 kHz",
            f"{name} at 48 kHz",
            f"{label(settings, 'input')!r} at {label(settings, 'input-rate')!r}")


def close_settings(moss):
    moss.do("key cmd-w", "window main")


def input_track(moss, channel):
    # The same audio track and header position as in monitor.txt.
    moss.do("size 1600,988", "wait-idle", "click 303,271",
            "click #input-slot", f'click "Input {channel}"',
            f'wait-for #input-slot "Input {channel}"', "key ctrl-r")
    controls = moss.controls(moss.name + "-track")
    require(label(controls, "input-slot") == f"Input {channel}", f"mono input {channel}",
            repr(label(controls, "input-slot")))
    moss.do('wait-state "R true" 5')


def paeth(a, b, c):
    p = a + b - c
    da, db, dc = abs(p - a), abs(p - b), abs(p - c)
    if da <= db and da <= dc:
        return a
    return b if db <= dc else c


def png_pixels(path, points):
    data = path.read_bytes()
    require(data[:8] == b"\x89PNG\r\n\x1a\n", "a PNG", path.name)
    offset, compressed = 8, []
    while offset < len(data):
        length, kind = struct.unpack_from(">I4s", data, offset)
        chunk = data[offset + 8:offset + 8 + length]
        if kind == b"IHDR":
            width, height, depth, color, compression, filtering, interlace = struct.unpack(">IIBBBBB", chunk)
            require((depth, compression, filtering, interlace) == (8, 0, 0, 0) and color in (2, 6),
                    "an 8-bit RGB or RGBA PNG", (depth, color, compression, filtering, interlace))
            bpp = 3 if color == 2 else 4
        if kind == b"IDAT":
            compressed.append(chunk)
        offset += length + 12

    # GPUI reports points, while the PNG has the resized window's full pixel width.
    scale = width / SETTINGS_WIDTH
    wanted = {}
    for index, (x, y) in points.items():
        x, y = int(x * scale), int(y * scale)
        require(0 <= x < width and 0 <= y < height, "a meter inside the image", (x, y, width, height))
        wanted.setdefault(y, []).append((index, x * bpp))
    if not wanted:
        return {}

    data = zlib.decompress(b"".join(compressed))
    stride = width * bpp
    previous = bytes(stride)
    colors = {}
    for y in range(max(wanted) + 1):
        start = y * (stride + 1)
        filter_ = data[start]
        row = bytearray(data[start + 1:start + 1 + stride])
        if filter_:
            require(1 <= filter_ <= 4, "a PNG row filter", filter_)
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = previous[i]
                c = previous[i - bpp] if i >= bpp else 0
                if filter_ == 1:
                    add = a
                elif filter_ == 2:
                    add = b
                elif filter_ == 3:
                    add = (a + b) // 2
                else:
                    add = paeth(a, b, c)
                row[i] = (row[i] + add) & 255
        for index, x in wanted.get(y, ()):
            colors[index] = tuple(row[x:x + 3])
        previous = row
    return colors


def lit(color):
    r, g, b = color
    return (g > 115 and g > r + 25 and g > b + 40) or (r > 150 and r > max(g, b) + 65)


def meters(moss, name, count, rate, deadline):
    expected = set(range(count))
    found, alive, test, hz = set(), set(), "", ""
    try:
        for _ in poll(deadline):
            controls = moss.controls(name, deadline)
            points = {
                int(id_.removeprefix("input-meter-")): (x + w / 2, y + h - 3)
                for id_, _, (x, y, w, h) in controls if id_.startswith("input-meter-")
            }
            found = set(points)
            test, hz = label(controls, "test-input"), label(controls, "input-details")
            path = moss.save("shot", name, deadline)
            alive = {i for i, color in png_pixels(path, points).items() if lit(color)}
            if found == alive == expected and test == "Stop Test" and hz == f"{rate // 1000} kHz":
                return
    except TimeoutError:
        if not moss.reading:
            raise
    raise RuntimeError(f"expected {count} lit meters at {rate} Hz, saw {len(alive)} lit of "
                       f"{len(found)} at {hz or 'an unknown rate'} ({test or 'no Test Input button'})")


def start_test(moss, name, count):
    moss.do("click #test-input")
    meters(moss, name, count, 48000, time.monotonic() + 10)
    moss.state(name)


def strongest(samples, rate):
    # Zero padding gives the peak a frequency even if it sits between whole Hz bins.
    size = 1 << (len(samples) - 1).bit_length()
    values = [complex(sample) for sample in samples] + [0j] * (size - len(samples))
    j = 0
    for i in range(1, size):
        bit = size >> 1
        while j & bit:
            j ^= bit
            bit >>= 1
        j ^= bit
        if i < j:
            values[i], values[j] = values[j], values[i]
    span = 2
    while span <= size:
        half = span // 2
        for i in range(half):
            angle = -math.tau * i / span
            phase = complex(math.cos(angle), math.sin(angle))
            for j in range(i, size, span):
                a, b = values[j], phase * values[j + half]
                values[j], values[j + half] = a + b, a - b
        span *= 2
    peak = max(range(size // 2 + 1), key=lambda i: abs(values[i]))
    return abs(values[peak]), peak * rate / size


def check_tone(path, channel, seconds):
    expected = 400 + 50 * (channel - 1)
    with wave.open(str(path), "rb") as sound:
        rate, frames = sound.getframerate(), sound.getnframes()
        width, channels = sound.getsampwidth(), sound.getnchannels()
        length = min(frames, rate)
        require(length > 0, f"{expected} Hz", "an empty WAV with no strongest frequency")
        sound.setpos((frames - length) // 2)
        raw = sound.readframes(length)
    samples = [int.from_bytes(raw[i:i + width], "little", signed=True)
               for i in range(0, len(raw), width)]
    energy, tone = 0, 0
    angle = math.tau * expected / rate
    for side in range(channels):
        values = samples[side::channels]
        sine = sum(x * math.sin(i * angle) for i, x in enumerate(values))
        cosine = sum(x * math.cos(i * angle) for i, x in enumerate(values))
        energy += sum(x * x for x in values)
        tone += 2 * (sine * sine + cosine * cosine) / length
    ratio = tone / energy if energy else 0
    rms = math.sqrt(energy / (length * channels)) / (1 << (8 * width - 1))
    duration = frames / rate
    if ratio < 0.95 or rms < 0.001 or duration < seconds - 0.35:
        _, peak = max(strongest(samples[side::channels], rate) for side in range(channels))
        heard = f"strongest {peak:.1f} Hz" if energy else "silence"
        raise RuntimeError(f"expected {expected} Hz with at least 95% of the energy and about "
                           f"{seconds} s of audio, saw {heard}, {ratio:.1%} at {expected} Hz, "
                           f"RMS {rms:.4f}, {duration:.2f} s")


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
    moss.note(f"With the device removed, Settings showed {settings!r}. Notices: {notices(state)!r}.")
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


def buffer_sizes(moss, channel):
    choose_device(moss, "six-pairs")
    moss.do("click #buffer")
    choices = [(id_, label_) for id_, label_, _ in moss.controls(moss.name + "-choices")
               if re.fullmatch(r"buffer-\d+", id_)]
    require(choices, "buffer sizes in Audio settings", "no choices")
    errors = []
    for i, (id_, size) in enumerate(choices):
        if i:
            audio_settings(moss)
            moss.do("click #buffer")
        moss.do(f"click #{id_}", f'wait-for #buffer "{size}"')
        name = f"{moss.name}-{size.split()[0]}"
        settings = moss.controls(name + "-settings")
        require(label(settings, "buffer") == size, size, repr(label(settings, "buffer")))
        close_settings(moss)
        if i == 0:
            input_track(moss, channel)
        try:
            record_take(moss, name, channel, 2)
        except (RuntimeError, OSError, wave.Error) as error:
            if not moss.reading:
                raise
            errors.append(f"{size}: {error}")
            moss.do("key escape")
            stop_recording(moss, name)
        if "\n  region " in moss.state(name + "-before-clear"):
            clear_take(moss)
    if errors:
        raise RuntimeError("; ".join(errors))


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
    require(reply.returncode == 0, "a list of test devices", reply.stderr.strip() or reply.returncode)
    require(not reply.stdout.strip(), "an empty test device list at the start", reply.stdout.strip())
    layouts = {}
    for line in device(program, "shapes").splitlines():
        shape, rate, streams = line.split()
        layouts.setdefault(shape, {})[int(rate)] = sum(map(int, streams.split(",")))
    selected = steps(layouts)
    if args.only:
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
        (out / "found.md").write_text("# Findings\n\n" + "\n".join(findings) + "\n", encoding="utf8")
    return status


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        print(one_line(error), file=sys.stderr)
        sys.exit(1)
