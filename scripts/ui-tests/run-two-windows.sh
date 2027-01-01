#!/bin/bash
# scripts/ui-tests/run-two-windows.sh OUTPUT_DIR STORY.py
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
if [[ $# != 2 || ! -f "$2" ]]; then
    echo "Usage: scripts/ui-tests/run-two-windows.sh OUTPUT_DIR STORY.py" >&2
    exit 2
fi
mkdir -p "$1"
folder=$(cd "$1" && pwd)
story=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
cd "$(dirname "$0")/../.."
if [[ ${MOSS_DRIVE_BUILD:-1} != 0 ]]; then
    build=(nice -n 10 cargo build --offline --locked -j 4 --release -p moss --features drive)
    if [[ ${story##*/} == server.py ]]; then
        build+=(-p moss-sharing --bin moss --bin moss-server)
    fi
    python3 -I scripts/run-limited.py build "${build[@]}"
fi
if [[ ${story##*/} == regions.py && -z ${MOSS_REGION_OWNER:-} ]]; then
    MOSS_REGION_OWNER=$(python3 -I scripts/run-limited.py build bash scripts/ui-tests/build-region-owner.sh)
    export MOSS_REGION_OWNER
fi
umask 077
exec python3 -I scripts/run-limited.py story python3 -I -u - "${CARGO_TARGET_DIR:-target}/release/moss" "$folder" "$story" <<'PY'
from contextlib import contextmanager, suppress
import difflib
import math
import os
from pathlib import Path
import re
import runpy
import select
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import wave

binary, folder, story = sys.argv[1:]
server_story = Path(story).name == "server.py"
# Never reopen the last project or compare yesterday's bounces.
root = Path(tempfile.mkdtemp(prefix="pair-", dir=folder))
print(root)
children = []


def stop(signum, frame):
    if signum == signal.SIGALRM:
        raise SystemExit(124)
    raise SystemExit(128 + signum)


for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGALRM):
    signal.signal(sig, stop)


def reply_line(pipe, deadline, what):
    pending = getattr(pipe, "pending", b"")
    while b"\n" not in pending:
        left = deadline - time.monotonic()
        if left <= 0 or not select.select([pipe], [], [], left)[0]:
            raise TimeoutError(f"Timed out waiting for {what}")
        chunk = os.read(pipe.fileno(), 65536)
        if not chunk:
            raise RuntimeError(f"Stopped before replying to {what}. Check stderr.log.")
        pending += chunk
    line, _, pipe.pending = pending.partition(b"\n")
    return line


@contextmanager
def mcp(**options):
    args = [anna.child.args[0], "mcp", "--profile", str(anna.folder / "settings")]
    child = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             bufsize=0, **options)
    failed = True
    try:
        yield child
        failed = False
    finally:
        try:
            child.stdin.close()
            code = child.wait(15)
            if code:
                raise subprocess.CalledProcessError(code, args)
        except BaseException:
            with suppress(OSError, subprocess.TimeoutExpired):
                child.kill()
                child.wait(3)
            if not failed:
                raise
        finally:
            with suppress(OSError):
                child.stdout.close()


class Player:
    def __init__(self, name, *options):
        self.name = name
        self.folder = root / name
        self.folder.mkdir()
        # Keep the Mac account name out of screenshots and shared project history.
        settings = self.folder / "settings"
        settings.mkdir()
        display = "Demo" if "--demo" in options else name.title()
        (settings / "settings.txt").write_text(f'me.name = "{display}"\n', encoding="utf8")
        self.start("commands.txt", *options)

    def restart(self, project):
        self.do("quit")
        if self.child.wait(15) != 0:
            raise RuntimeError(f"{self.name} failed on exit. Check stderr.log.")
        self.start(f"reopen-{self.child.pid}.txt", str(project))
        self.do("window main")

    def start(self, script, *options):
        self.script = self.folder / script
        self.script.touch(exist_ok=False)
        self.number = 0
        # The pair passes the invite from one copy to the other, so it asks
        # for it in the state that Moss otherwise keeps without the secret.
        env = dict(os.environ, HOME=str(self.folder),
                   MOSS_DRIVE_SETTINGS=str(self.folder / "settings"),
                   MOSS_DRIVE_INCLUDE_INVITE="0" if server_story else "1")
        # One can have plug-ins that the other does not have.
        for what in ("MOSS_DRIVE_PLUGINS", "MOSS_DRIVE_APPLE_AU"):
            env[what] = os.getenv(f"{what}_{self.name.upper()}", "")
        # Every Mac has Apple's Audio Units, so these need no plug-in of others.
        if Path(story).name in ("prints.py", "song.py") and self.name == "anna":
            env["MOSS_DRIVE_APPLE_AU"] = env["MOSS_DRIVE_APPLE_AU"] or "1"
        if server_story or Path(story).name == "everything.py":
            env.update(MOSS_DRIVE_PLUGINS="", MOSS_DRIVE_APPLE_AU="0")
        # Only so does Moss know the instrument that is not finished.
        if Path(story).name == "wave-synth.py":
            env["MOSS_WAVE_SYNTH"] = "1"
        language = os.getenv("MOSS_DRIVE_LANGUAGE")
        if self.name == "anna":
            language = {"languages.py": "zh-Hans",
                        "language-setting.py": "settings"}.get(Path(story).name, language)
        elif Path(story).name in ("instruments.py", "wave-synth.py"):
            language = "zh-Hans"
        if language:
            options += "--language", language
        if size := os.getenv("MOSS_DRIVE_INTERFACE_SIZE"):
            options += "--interface-size", size
        args = [os.path.abspath(binary), "--mute", "--drive-hidden", "--drive-strict",
                "--drive", self.script, *options]
        with (self.folder / "stderr.log").open("ab") as err:
            self.child = subprocess.Popen(args, cwd=self.folder, env=env,
                                          stdout=subprocess.PIPE, stderr=err)
        children.append(self.child)

    def send(self, command):
        if not command.strip() or command.lstrip().startswith("#") or "\n" in command or "\r" in command:
            raise ValueError("Send one drive command at a time.")
        self.number += 1
        with self.script.open("a", encoding="utf8") as out:
            out.write(command + "\n")

    def wait(self):
        what = f"{self.name} command {self.number}"
        try:
            line = reply_line(self.child.stdout, time.monotonic() + 45, what)
            line = line.decode("utf8").rstrip()
        except TimeoutError:
            self.show_where()
            raise
        line = re.sub(r"moss(?:\+tls|\+server)?://\S+", "[private]", line)
        with (self.folder / "stdout.log").open("a", encoding="utf8") as log:
            print(line, file=log)
        if not line.startswith(f"ok {self.number} "):
            raise RuntimeError(f"{self.name} {line or 'stopped. Check stderr.log'}")

    def show_where(self):
        """Prints what a window without an answer is doing, for the log."""
        report = self.folder / "sample.txt"
        with suppress(OSError, subprocess.TimeoutExpired):
            subprocess.run(["/usr/bin/sample", str(self.child.pid), "2", "-mayDie", "-file", report],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
            calls = report.read_text(encoding="utf8").partition("Call graph:")[2]
            print(f"{self.name} stands still:", *calls.splitlines()[1:200], sep="\n")

    def do(self, *commands):
        for command in commands:
            self.send(command)
            self.wait()

    def at_once(self, *commands):
        """Without a pause for this program between them, however busy the Mac is."""
        first = self.number + 1
        for command in commands:
            self.send(command)
        for self.number in range(first, first + len(commands)):
            self.wait()

    def state(self):
        self.send("state state.txt")
        self.wait()
        path = self.folder / "state.txt"
        raw = path.read_text(encoding="utf8")
        self._invite = next((x[7:] for x in raw.splitlines() if x.startswith("invite ")), "")
        state = re.sub(r"^invite .*\n", "", raw, flags=re.M)
        path.write_text(state, encoding="utf8")
        return state

    def slot(self, strip, kind, row=0):
        """The middle of a control in the mixer, for a click: the number of the strip from
        the left, the id of the control and which one of several from the top."""
        deadline = time.monotonic() + 5
        while True:
            self.do("text controls.txt")
            text = (self.folder / "controls.txt").read_text(encoding="utf8")
            found = []
            for line in re.findall(rf'^#{kind}\s+"[^"]*" (.*)$', text, re.M):
                left, top, width, height = map(float, line.split()[:4])
                # The inspector on the left has two strips of its own.
                if 224 + 112 * strip <= left < 336 + 112 * strip:
                    found.append((top, f"{left + width / 2:.0f},{top + height / 2:.0f}"))
            if len(found) > row:
                return sorted(found)[row][1]
            if time.monotonic() >= deadline:
                raise AssertionError(f"No #{kind} {row} in strip {strip} after 5 s. Check controls.txt")

    def exported(self, name):
        path = self.folder / name
        deadline = time.monotonic() + 30
        while not path.is_file():
            if time.monotonic() >= deadline:
                raise AssertionError(f"{self.name} never exported {name}")
            time.sleep(.05)
        return path.read_bytes()

    def agents(self, enabled=True):
        socket = self.folder / "settings/Agents/moss.sock"
        deadline = time.monotonic() + 15
        while True:
            ready = socket.is_socket() if enabled else not socket.exists()
            if ready:
                return
            if time.monotonic() >= deadline:
                raise AssertionError(f"{self.name} agent socket did not change")
            time.sleep(.05)

    def states(self, timeout=45):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            yield self.state()
            time.sleep(.05)

    def until(self, text, timeout=45):
        for state in self.states(timeout):
            if text in state:
                return state
        raise AssertionError(f"{self.name} never showed {text!r}, but this:\n{local(state)}")

    def plugins(self):
        """Wait for the whole list of plug-ins. macOS alone decides how long it takes to name
        its Audio Units, on a busy Mac most of a minute. The window has to answer meanwhile."""
        for state in self.states(120):
            if "\nlooking for plug-ins\n" not in state:
                return
        raise AssertionError(f"{self.name} still looks for plug-ins")

    def files(self, count=1):
        """Wait until the sounds of all regions are here, which are at least so many."""
        for state in self.states():
            found = re.findall("^    file .*$", state, re.M)
            if len(found) >= count and all(line.endswith(" here Ready") for line in found):
                return
        raise AssertionError(f"{self.name} has {found} instead of {count} files")

    def sounds(self, state="UpToDate", count=1):
        """Wait until all regions sound like this here, and they are at least so many."""
        for snapshot in self.states():
            found = re.findall("^    sound here (.*)$", snapshot, re.M)
            if len(found) >= count and set(found) == {f"Some({state})"}:
                return
        raise AssertionError(f"{self.name} hears {found} instead of {count} {state}")

    def whole(self, name, remark=""):
        """Wait for the report of this bounce or export. Moss adds to it what is left out, so it
        must end there, or with the remark that the story expects, a regular expression."""
        file = re.escape(Path(name).name)
        # Silence has no levels.
        levels = r"(?: Loudness \S+ LUFS, true peak \S+ dBTP\.)?"
        chinese = rf"已并轨到“{file}”。(?:响度 \S+ LUFS，真峰值 \S+ dBTP。)?"
        done = (rf"(?:Bounced to “{file}”\.{levels}|{chinese}|Exported “{file}”\.|"
                r"Exported \d+ audio files\.)")
        for state in self.states():
            # The newest one is the first.
            text = re.search(f'^notice "({done}.*)"$', state, re.M)
            if text:
                assert re.fullmatch(done + remark, text[1]), f"{self.name}: {text[1]}"
                return
        raise AssertionError(f"{self.name} never reported {name}, but this:\n{local(state)}")


class Way:
    """Ben's way to the server, which is in Anna's Moss. While it is held, neither hears from the
    other. What they send meanwhile arrives afterward."""

    def __init__(self, server):
        self.server = server
        self.door = socket.create_server(("127.0.0.1", 0))
        self.port = self.door.getsockname()[1]
        self.is_free = threading.Event()
        self.is_free.set()
        threading.Thread(target=self.let_in, daemon=True).start()

    def let_in(self):
        while True:
            guest, _ = self.door.accept()
            try:
                host = socket.create_connection(("127.0.0.1", self.server))
            except OSError:
                # Her Moss is closed. His tries again.
                guest.close()
                continue
            for ends in (guest, host), (host, guest):
                ends[0].setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                threading.Thread(target=self.carry, args=ends, daemon=True).start()

    def carry(self, source, target):
        with suppress(OSError):
            while data := source.recv(65536):
                self.is_free.wait()
                target.sendall(data)
        with suppress(OSError):
            target.shutdown(socket.SHUT_WR)

    @contextmanager
    def held(self):
        self.is_free.clear()
        try:
            yield
        finally:
            self.is_free.set()


def together(first, second):
    anna.send(first)
    ben.send(second)
    anna.wait()
    ben.wait()


def local(state):
    """Not the song, but for example why the window is not connected."""
    return state[state.find("\ntransport ") + 1:]


def shared(state):
    project, _, _ = state.partition("\ntransport ")
    # Keep the file hash before 'here'. Ignore slot status and local render readiness.
    return "\n".join(line.partition(" here ")[0] if line.startswith("    file ") else line
                     for line in project.splitlines()
                     if not line.startswith(("    here ", "    sound here ")))


def agree(*wanted):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        a, b = shared(anna.state()), shared(ben.state())
        if a == b and a.startswith("project ") and all(part in a for part in wanted):
            return a
        time.sleep(.05)
    if a == b:
        for part in wanted:
            if part not in a:
                raise AssertionError(f"Missing {part!r}\n{a}")
    diff = difflib.unified_diff(a.splitlines(), b.splitlines(), "anna", "ben", lineterm="")
    raise AssertionError("No agreement within 45 s\n" + "\n".join(diff))


def expect(text):
    return agree(text)


def samples(data):
    return [int.from_bytes(data[i:i + 3], "little", signed=True)
            for i in range(0, len(data), 3)]


def compare(name, may_ring=False, remark=""):
    """Both bounces of this name: their left and right samples, peak and the largest
    difference in dBFS. A plug-in can ring on inaudibly, which a file does not keep."""
    read = []
    for player in (anna, ben):
        player.whole(name, remark)
        with wave.open(str(player.folder / name)) as file:
            assert file.getnchannels() == 2 and file.getsampwidth() == 3, file.getparams()
            assert file.getframerate() == 48_000, file.getparams()
            read.append(samples(file.readframes(file.getnframes())))
    x, y = read
    frames = [len(x) // 2, len(y) // 2]
    assert may_ring or len(x) == len(y), frames
    longest = max(len(x), len(y))
    for side in read:
        side.extend([0] * (longest - len(side)))
    peak = max(map(abs, x)) / 2**23
    error = max(abs(l - r) for l, r in zip(x, y)) / 2**23
    db = 20 * math.log10(error) if error else -math.inf
    print(f"{name}: {frames} frames, peak {peak:.4f}, maximum difference {db:.2f} dBFS")
    return x[::2], x[1::2], peak, db


def join(can_be_held):
    """Anna shares her song, and Ben comes in. Returns his way to her if a story can hold it."""
    anna.do("choose Song.moss", "key cmd-shift-s")
    anna.until('project "Song"')
    # Without a server, the settings open in front of the dialog.
    anna.do("click #show-share", "wait-idle", "window settings", "wait-for #server-guide",
            "key cmd-w", "window main", "click #share")
    anna.until("sharing Connected host true unsent 0")
    invite = anna._invite
    local = re.fullmatch(r"moss://127\.0\.0\.1:(\d+)(/\S+)", invite)
    if not local:
        raise RuntimeError("Expected a local invitation.")
    way = None
    if can_be_held:
        way = Way(int(local[1]))
        invite = f"moss://127.0.0.1:{way.port}{local[2]}"
    anna.do("click #share-close")
    ben.do("window start", "click #join-invite", "click #text-field")
    # Overwrite just the secret in place. Moss is still reading at EOF.
    offset = ben.script.stat().st_size
    try:
        ben.do("type " + invite)
    finally:
        with ben.script.open("r+b") as script:
            script.seek(offset + len("type "))
            script.write(b"*" * len(invite.encode()))
    ben.do("click #continue-link", "wait-for #back-to-invite", "click #choose-project")
    ben.until("sharing Connected host false")
    ben.do("window main")
    agree()
    return way


try:
    anna = Player("anna") if server_story else Player("anna", "--demo", "--clips", "0")
    # If two programs open the system's cache of shaders in the same moment, macOS 15 can let
    # one of them wait until the other quits. Once Anna has a window, she has opened it.
    anna.do("window start" if server_story else "window main")
    ben = Player("ben")
    way = None
    if not server_story:
        way = join(can_be_held=Path(story).name == "pending-take-back.py")
    runpy.run_path(story, dict(anna=anna, ben=ben, agree=agree, compare=compare, expect=expect,
                               together=together, way=way, mcp=mcp, reply_line=reply_line),
                   run_name="__main__")
    together("quit", "quit")
    for child in children:
        if child.wait(15) != 0:
            raise RuntimeError("Moss failed on exit. Check stderr.log.")
finally:
    for child in reversed(children):
        if child.poll() is None:
            child.terminate()
    for child in children:
        try:
            child.wait(3)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(3)
PY
