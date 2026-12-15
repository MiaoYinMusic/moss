"""Run after build-linux.sh --local. All sockets stay on loopback."""

import json
import os
import shlex
import shutil
import signal
from pathlib import Path
import socket
import socketserver
import ssl
import subprocess
import tempfile
import threading

HERE = Path(__file__).resolve().parent
SERVER = HERE.parents[1] / "target/relay/release/moss-server"
LOOPBACK = "127.0.0.1"
OPENSSL = Path("/opt/homebrew/opt/openssl@3/bin/openssl")


def forward(listener, tls, address):
    with listener.accept()[0] as connection:
        connection.settimeout(5)
        try:
            client = tls.wrap_socket(connection, server_side=True)
        except ssl.SSLError:
            return  # Expected if the certificate does not match.
        with client:
            with client.makefile("rb") as stream:
                header = stream.read(10)
                request = header + stream.read(int.from_bytes(header[6:], "big"))
            if isinstance(address, bytes):
                client.sendall(address)
                return
            with socket.create_connection(address, timeout=5) as server:
                server.sendall(request)
                while data := server.recv(1024):
                    client.sendall(data)


def check(folder, address, valid_name=True):
    cert, key = folder / "cert.pem", folder / "key.pem"
    name = LOOPBACK if valid_name else "wrong.invalid"
    subprocess.run([
        OPENSSL if OPENSSL.exists() else "openssl", "req", "-x509",
        "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
        "-nodes", "-days", "1", "-subj", "/CN=Test", "-addext", f"subjectAltName=DNS:{name}",
        "-out", cert, "-keyout", key,
    ], check=True, stderr=subprocess.DEVNULL)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    with socket.create_server((LOOPBACK, 0)) as listener:
        listener.settimeout(5)
        worker = threading.Thread(target=forward, args=(listener, tls, address))
        worker.start()
        result = subprocess.run(
            [HERE / "check.sh", f"{LOOPBACK}:{listener.getsockname()[1]}"],
            env=dict(os.environ, SSL_CERT_FILE=str(cert)), text=True, capture_output=True, timeout=20,
        )
        worker.join()
    print(result.stdout + result.stderr, end="")
    assert ("certificate valid" in result.stdout) == valid_name
    assert (result.returncode == 0) == (valid_name and isinstance(address, tuple))


class IncompleteServer(socketserver.BaseRequestHandler):
    def handle(self):
        # A listener that greets but never confirms the protocol check.
        self.request.sendall(b"\0\0\0\1\x0f")


def deployment(folder, address, unavailable):
    """Run only the remote bash bodies with fake commands and a disposable HOME."""

    home = folder / "host"
    base = home / "moss-relay"
    binary = base / "bin/moss-server"
    unit = home / ".config/systemd/user/moss-relay.service"
    marker = base / "funnel"
    original = {"TCP": {"8443": {"TCPForward": "127.0.0.1:18795", "TerminateTLS": "host.test"}},
                "AllowFunnel": {"host.test:8443": True}}
    other = {"TCP": {"443": {"HTTPS": True}}}
    # Turning a TCP rule off leaves its permission behind. It forwards nothing.
    leftover = {"AllowFunnel": original["AllowFunnel"]}
    foreign = json.loads(json.dumps(original))
    foreign["TCP"]["8443"]["TCPForward"] = "127.0.0.1:1234"
    foreground = {"Foreground": {"session": original}}
    ownership = "host.test:8443 tcp://127.0.0.1:18795\n"
    renamed = json.loads(json.dumps(original))
    renamed["TCP"]["8443"]["TerminateTLS"] = "new.test"
    renamed["AllowFunnel"] = {"new.test:8443": True}
    mismatch = dict(original, AllowFunnel=renamed["AllowFunnel"])
    second = {"TCP": dict(original["TCP"], **{"10000": original["TCP"]["8443"]}),
              "AllowFunnel": {"host.test:8443": True, "host.test:10000": True}}
    ambiguous = dict(original, AllowFunnel={"host.test:8443": True, "extra.test:8443": True})
    old_unit = ("ExecStart=%h/moss-relay/bin/moss-server %h/moss-relay/data "
                "127.0.0.1:18795 --key-file %h/moss-relay/key\n")

    failures = []
    probe = """#!/bin/bash
version=VERSION
if [[ $# == 0 ]]; then
    if [[ $version == old ]]; then
        echo 'Usage: moss-server <folder> <port or IP:port> [--key-file <file>] [--max-gb <n>] [--reserve-gb <n>] [--project-gb <n>] [--project-changes <n>] [--project-connections <n>]'
        echo '       moss-server --check <IP:port>'
    else
        "$SERVER" 2>&1 | grep -vF 'Landlock'
    fi
    if [[ $MODE != unsafe_new && ( $MODE != unsafe_old || $version != old ) ]]; then
        echo 'On Linux, Moss isolates the server with Landlock and seccomp before starting any threads.'
    fi
    exit 1
fi
if [[ $1 == %h/moss-relay/data ]]; then
    # The 0.2.2 program rejects a unit that passes --direct.
    [[ $version != old || " $* " != *" --direct "* ]] || exit 1
    exit 0
fi
[[ $* == '--check 127.0.0.1:18795' ]] || exit 2
echo "$version" >> "$HOME/probes"
target=$LISTENER
case $MODE in
    slow) [[ $(wc -l < "$HOME/probes") -ge 2 ]] || target=$UNAVAILABLE ;;
    rollback|stopped|unsafe_old) [[ $version != new ]] || target=$UNAVAILABLE ;;
    never|legacy) target=$UNAVAILABLE ;;
esac
"$SERVER" --check "$target" || exit 1
touch "$HOME/ready"
"""

    def reset():
        if home.exists():
            shutil.rmtree(home)
        binary.parent.mkdir(parents=True)
        (base / "data").mkdir()
        (base / "key").write_text("ab" * 32)
        unit.parent.mkdir(parents=True)
        binary.write_text(probe.replace("VERSION", "new"))
        binary.chmod(0o700)
        unit.write_text(old_unit)
        (home / "running").write_text(probe.replace("VERSION", "old"))

    def build(mode=""):
        # Exercise only the remote staging and replacement, with a fake compiler.
        body = (HERE / "build-linux.sh").read_text().split('"channel=$channel;" \'\n')[1].rsplit("\n'", 1)[0]
        body = body.replace("docker", "fake_build").replace('tar -xzf - -C "$work"', ':')
        stubs = """
channel=test
fake_build() {
    printf '%s\\n' "$work" > "$HOME/stage"
    [[ " $* " == *" -v $work:/work "* ]] || return 1
    [[ $MODE != failed_build ]] || return 1
    mkdir -p "$work/target/release"
    cp "$HOME/new" "$work/target/release/moss-server"
}
"""
        result = subprocess.run(["bash", "-s"], input=stubs + body, text=True, timeout=10,
                                env=dict(os.environ, HOME=str(home), MODE=mode))
        stage = Path((home / "stage").read_text().strip())
        if stage.parent != base or not stage.match("build.????????") or stage.exists():
            failures.append(f"wrong build staging or cleanup on {mode}: {stage}")
        assert (result.returncode == 0) == (mode != "failed_build")

    # Service and Funnel commands interrupt in the fakes. For the other steps
    # inject the signal just after the corresponding command in the remote body.
    kill_after = {
        "free": "    require_free_port",
        "unmarked": "    remove_rule",
        "staged": '> "$stage/unit"',
        "unit": 'mv -f "$stage/unit" "$service"',
        "port": "\nrequire_free_port",
        "checked": 'if ready_pid=$(listener_pid) && before_deadline "$server" --check 127.0.0.1:18795; then',
        "verified": "publish() {",
        "marker": 'mv -f "$stage/marker" "$marker"',
        "status": "current=$(funnel_state)",
        "published": 'echo "Funnel forwards $current."',
        "previous": 'rm -f "$previous"',
        "old unit": '        mv -f "$stage/unit" "$service"',
        "reloaded": "        systemctl --user daemon-reload",
        "old staged": 'ln "$backup/server" "$stage/server"',
        "old program": '        mv -f "$stage/server" "$server"',
        "old checked": "systemctl --user restart moss-relay.service && wait_for_server && verify_listener; then",
    }

    def run(script, status, mode="", arg="", interrupt="", retry=False):
        # Only the here-document, never the ssh wrapper.
        body = (HERE / script).read_text().split("<<'REMOTE'\n")[1].split("\nREMOTE")[0]
        body = (HERE / "funnel.sh").read_text() + "\n" + body
        stubs = """
cat() {
    if [[ $1 == /proc/*/task/*/children ]]; then
        if [[ $MODE == wrong_child ]]; then echo 99; else echo "84 "; fi
    else
        command cat "$@"
    fi
}
loginctl() {
    [[ $* == "show-user $(id -un) -p Linger --value" ]] || return 1
    case $MODE in
        no_linger) echo no ;;
        unknown_linger) return 1 ;;
        *) echo yes ;;
    esac
}
systemctl() {
    echo "$*" >> "$HOME/service"
    case "$2" in
        is-active) [[ $MODE != stopped && ( $CONFIG == "$OUR_RULE" || -d $base/rollback ) ]] || return 3 ;;
        daemon-reload|enable)
            if [[ $MODE == "$2" && ! -f $HOME/tried ]]; then
                touch "$HOME/tried"
                return 1
            fi
            if [[ $2 == daemon-reload && -f ${service:-} ]]; then cp "$service" "$HOME/loaded"; fi ;;
        start|restart|stop|disable)
            rm -f "$HOME/ready"
            if [[ $CONFIG == "$OUR_RULE" ]]; then touch "$HOME/exposed"; fi
            if [[ $MODE == restart_error && $2 == restart && ! -f $HOME/tried ]]; then
                touch "$HOME/tried"
                return 1
            fi
            if [[ $2 == start || $2 == restart ]]; then
                local args
                read -ra args <<< "$(grep '^ExecStart=' "$HOME/loaded")"
                [[ ${#args[@]} -gt 1 ]] || return 1
                "$server" "${args[@]:1}" || return 1
                cp "$server" "$HOME/live"
            fi ;;
    esac
    if [[ $INTERRUPT == "$2" ]]; then kill -KILL "$$"; fi
    if [[ $2 == show ]]; then listener; fi
}
listener() {
    if [[ $MODE == replaced && -f $HOME/ready ]]; then echo 43; else echo 42; fi
}
sleep() { SECONDS=$((SECONDS + 5)); }
timeout() {
    if [[ $1 == --kill-after=1 ]]; then
        shift
    else
        touch "$HOME/no-kill"
    fi
    (( $1 > 0 && $1 <= 30 )) || return 1
    echo "$2" >> "$HOME/bounded"
    if [[ $MODE == stall_linger && $2 == loginctl ]]; then return 124; fi
    if [[ $MODE == stall_usage && $2 == "$HOME/moss-relay/bin/moss-server" && $# == 2 ]]; then
        echo "--key-file --check"
        echo 'On Linux, Moss isolates the server with Landlock and seccomp before starting any threads.'
        return 124
    fi
    if [[ $MODE == "stall-$2" ]] && grep -q restart "$HOME/service"; then
        echo "$1" >> "$HOME/budgets"
        return 124
    fi
    if [[ $MODE == late_timeout && $2 == ss && -f $HOME/ready ]] &&
            ! cmp -s "$HOME/running" "$HOME/moss-relay/bin/moss-server"; then
        return 124
    fi
    shift
    "$@"
}
ss() {
    [[ $MODE != both_failed ]] || return 1
    if [[ $MODE == no_listener ]] && grep -q restart "$HOME/service" && ! cmp -s "$HOME/running" "$HOME/moss-relay/bin/moss-server"; then
        return 1
    fi
    local pid=$(listener)
    if grep -q ' --direct ' "$HOME/.config/systemd/user/moss-relay.service"; then
        echo "LISTEN 0 1 127.0.0.1:51000 0.0.0.0:* users:((moss,pid=$pid,fd=3))"
        pid=84
        echo "LISTEN 0 1 127.0.0.1:51001 0.0.0.0:* users:((moss,pid=$pid,fd=4))"
        if [[ $MODE == public_bind ]]; then
            echo "LISTEN 0 1 0.0.0.0:51002 0.0.0.0:* users:((moss,pid=$pid,fd=6))"
        fi
    fi
    echo "LISTEN 0 1 127.0.0.1:18795 0.0.0.0:* users:((moss,pid=$pid,fd=1))"; }
fake_funnel() {
    case "$*" in
        'funnel status --json')
            [[ $MODE != unavailable ]] || return 1
            printf '%s\\n' "$CONFIG"
            if [[ $MODE == late_failure && $CONFIG == "$LEFTOVER" ]]; then return 1; fi ;;
        'funnel --tls-terminated-tcp=8443 off')
            echo off >> "$HOME/calls"
            [[ $MODE != fail ]] || return 1
            if [[ $MODE != stuck ]]; then CONFIG=$LEFTOVER; fi
            if [[ $INTERRUPT == off ]]; then kill -KILL "$$"; fi ;;
        'funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795')
            [[ -f $HOME/ready ]] || touch "$HOME/premature"
            echo on >> "$HOME/calls"
            CONFIG=$OUR_RULE
            if [[ $INTERRUPT == on ]]; then kill -KILL "$$"; fi ;;
        *) echo unexpected >> "$HOME/calls"; return 1 ;;
    esac
}
"""
        stubs += "unit=" + shlex.quote((HERE / "moss-relay.service").read_text()) + "\n"
        if not (home / "live").exists():
            shutil.copy(home / "running", home / "live")
        body = body.replace("/proc/$child/exe", "$HOME/live")
        body = body.replace("tailscale", "fake_funnel").replace("/proc/$pid/exe", "$HOME/live")
        if interrupt in kill_after:
            step = kill_after[interrupt] + "\n"
            assert step in body, step
            body = body.replace(step, step + 'kill -KILL "$$"\n', 1)
        if mode == "missing":
            stubs += "unset -f fake_funnel\n"
        result = subprocess.run(["bash", "-s", "--", arg], input=stubs + body, text=True,
                                capture_output=True, env=dict(os.environ, HOME=str(home), MODE=mode,
                                SERVER=str(SERVER), LISTENER=f"{LOOPBACK}:{address[1]}", INTERRUPT=interrupt,
                                UNAVAILABLE=f"{LOOPBACK}:{unavailable[1]}",
                                CONFIG=json.dumps(status), OUR_RULE=json.dumps(original),
                                LEFTOVER=json.dumps(leftover)), timeout=10)
        if interrupt:
            assert result.returncode == -signal.SIGKILL, (interrupt, result)
        if retry:
            assert result.stderr.count("interrupted installation") == 1, result
        if (home / "premature").exists():
            failures.append(f"published before protocol check on {mode}")
        if mode in ("never", "legacy", "replaced") and "Funnel remains off" not in result.stderr:
            failures.append("did not report Funnel was left off")
        if mode in ("unsafe_new", "unsafe_old") and "Landlock and seccomp" not in result.stderr:
            failures.append(f"missing isolation warning on {mode}")
        if mode.endswith("_linger") and "loginctl enable-linger" not in result.stderr:
            failures.append(f"missing linger instructions on {mode}")
        calls = home / "calls"
        return result.returncode == 0, calls.read_text().splitlines() if calls.exists() else []

    reset()
    binary.rename(home / "new")
    shutil.copy(home / "running", binary)
    binary.chmod(0o700)
    build("failed_build")
    assert binary.read_bytes() == (home / "running").read_bytes()
    build()
    previous = binary.with_suffix(".previous")
    if not previous.exists() or previous.read_bytes() != (home / "running").read_bytes():
        failures.append("build lost the previous server")
    assert binary.read_bytes() == (home / "new").read_bytes()
    build()
    if previous.read_bytes() != (home / "running").read_bytes():
        failures.append("second build overwrote the verified executable")
    ok, calls = run("install.sh", other, "stopped", "--funnel")
    if (ok or calls != ["on"] or binary.read_bytes() != (home / "running").read_bytes()
            or unit.read_text() != old_unit or (home / "probes").read_text().split()[-1] != "old"):
        failures.append("no rollback after building with the service stopped")
    if previous.exists():
        failures.append("left a stale backup after rollback")

    def upgrade():
        reset()
        marker.write_text(ownership)
        shutil.copy(home / "running", previous)
        previous.chmod(0o755)

    for failure in ("daemon-reload", "enable"):
        upgrade()
        ok, calls = run("install.sh", original, failure)
        assert not ok and calls == ["off", "on"], failure
        assert binary.read_bytes() == (home / "running").read_bytes() and unit.read_text() == old_unit
        assert (home / "probes").read_text().split() == ["old"]

    # Kill the remote shell itself. Neither EXIT nor a signal handler gets a turn.
    interruptions = [
        "off", "free", "unmarked", "staged", "unit", "port", "daemon-reload", "enable", "restart",
        "checked", "verified", "marker", "on", "status", "published", "previous",
    ]
    during_rollback = ["old unit", "reloaded", "old staged", "old program", "old checked"]
    for step in interruptions + during_rollback:
        for mode in ("", "rollback"):
            upgrade()
            candidate = binary.read_bytes()
            first = "rollback" if step in during_rollback else ""
            ok, calls = run("install.sh", original, first, interrupt=step)
            assert not ok and calls in (["off"], ["off", "on"]), (step, calls)
            status = original if calls[-1] == "on" else leftover
            (home / "calls").unlink()
            ok, calls = run("install.sh", status, mode, retry=True)
            assert ok == (mode == ""), (step, mode, calls)
            assert calls == (["off", "on"] if status == original else ["on"]), (step, mode, calls)
            assert marker.read_text() == ownership and not (home / "exposed").exists()
            assert not previous.exists() and not (base / "rollback").exists()
            if ok:
                assert binary.read_bytes() == candidate and " --direct " in unit.read_text()
            else:
                assert binary.read_bytes() == (home / "running").read_bytes()
                assert unit.read_text() == old_unit and (home / "probes").read_text().split()[-1] == "old"
    print(f"{len(interruptions)} interrupted upgrades and {len(during_rollback)} interrupted rollbacks "
          "passed both retry paths.")

    reset()
    marker.write_text(ownership)
    ok, calls = run("install.sh", original, "stall_usage")
    if ok or calls or not marker.exists() or (home / "service").exists():
        failures.append("accepted partial usage from a timed-out server")
    reset()
    marker.write_text(ownership)
    ok, calls = run("install.sh", original, "unsafe_new", "--funnel")
    assert not ok and not calls and marker.read_text() == ownership and not (home / "service").exists()
    reset()
    marker.write_text(ownership)
    ok, calls = run("install.sh", original, "unsafe_old")
    assert not ok and calls == ["off"] and not marker.exists()
    assert (home / "probes").read_text().split()[-1] == "old"
    assert (home / "ready").exists() and "stop" not in (home / "service").read_text()
    for mode in ["no_linger", "unknown_linger", "stall_linger"]:
        reset()
        ok, calls = run("install.sh", other, mode, "--funnel")
        if ok or calls or marker.exists():
            failures.append(f"published on {mode}")
        reset()
        marker.write_text(ownership)
        ok, calls = run("install.sh", original, mode)
        if (ok or calls or not marker.exists() or marker.read_text() != ownership
                or (base / "rollback").exists() or unit.read_text() != old_unit):
            failures.append(f"changed a public server before confirming linger on {mode}")
    for mode in ["fail", "missing", "unavailable", "stuck", "late_failure"]:
        reset()
        marker.write_text(ownership)
        ok, calls = run("uninstall.sh", original, mode, "--delete-data")
        kept = [binary, unit, marker, base / "data", base / "key"]
        if ok or not all(path.exists() for path in kept) or (home / "service").exists():
            failures.append(f"service touched on {mode}")
    for rule, owned in [(original, False), (foreign, True), (foreground, True), (other, False), (original, True)]:
        reset()
        if owned:
            marker.write_text(ownership)
        previous.touch()
        ok, calls = run("uninstall.sh", rule)
        allowed = rule == other or (rule == original and owned)
        if (ok != allowed or binary.exists() == allowed or previous.exists() == allowed
                or unit.exists() == allowed
                or calls != (["off"] if owned and rule == original else [])):
            failures.append(f"wrong uninstall for {rule}, marker={owned}")
    reset()
    ok, calls = run("install.sh", other)
    assert ok and not calls and not marker.exists()
    assert " --direct " in unit.read_text()
    previous_direct = unit.read_text().replace(" --direct ", " --direct --direct-lookup none ")
    unit.write_text(previous_direct)
    (home / "live").write_text(probe.replace("VERSION", "prior"))
    marker.write_text(ownership)
    ok, calls = run("install.sh", original, "rollback")
    assert not ok and calls == ["off", "on"] and unit.read_text() == previous_direct
    reset()
    binary.write_text("#!/bin/bash\necho '--key-file --check'\nexit 1\n")
    ok, calls = run("install.sh", other, arg="--funnel")
    assert not ok and not calls and not (home / "service").exists()
    for mode in ("wrong_child", "public_bind"):
        reset()
        ok, calls = run("install.sh", other, mode, "--funnel")
        assert not ok and not calls and not marker.exists()
    reset()
    ok, calls = run("install.sh", other, "never", "--funnel")
    assert not ok and not calls and not marker.exists()
    assert "stop" in (home / "service").read_text()
    for rule in [other, foreign, original, foreground]:
        reset()
        ok, calls = run("install.sh", rule, arg="--funnel")
        if rule == other:
            if not ok or calls != ["on"] or not marker.is_file() or marker.read_text() != ownership:
                failures.append("installation did not record its rule")
        elif calls or marker.exists():
            failures.append("installation took over an existing rule")
    reset()
    marker.write_text(ownership)
    ok, calls = run("install.sh", original, arg="--funnel")
    if not ok or calls != ["off", "on"] or not marker.is_file() or (home / "exposed").exists():
        failures.append("public restart without confirmed removal")
    bounded = home / "bounded"
    checked = set(bounded.read_text().split()) if bounded.exists() else set()
    if (home / "no-kill").exists() or not {"loginctl", "systemctl", "ss", "fake_funnel", str(binary)} <= checked:
        failures.append(f"probes without a deadline or forced kill, bounded commands {checked}")
    (home / "calls").unlink(missing_ok=True)
    ok, calls = run("uninstall.sh", original)
    assert ok and calls == ["off"] and not marker.exists()
    assert (base / "key").exists() and (base / "data").is_dir()
    for rule, record in [(renamed, ownership), (mismatch, ownership), (original, ""),
                         (second, ownership), (ambiguous, ownership),
                         (original, ownership.replace("18795", "18796"))]:
        for script in ["install.sh", "uninstall.sh"]:
            reset()
            marker.write_text(record)
            ok, calls = run(script, rule)
            if ok or calls or (home / "service").exists():
                failures.append(f"{script} accepted changed ownership {rule} {record!r}")
    for mode in ["fail", "missing", "unavailable", "stuck", "late_failure", "no_listener", "restart_error", "late_timeout"]:
        reset()
        marker.write_text(ownership)
        ok, calls = run("install.sh", original, mode)
        service = home / "service"
        actions = service.read_text() if service.exists() else ""
        if ok or (home / "exposed").exists():
            failures.append(f"unsafe public install on {mode}")
        if mode in ("no_listener", "restart_error", "late_timeout"):
            if (binary.read_bytes() != (home / "running").read_bytes()
                    or calls != ["off", "on"] or actions.count("restart") != 2):
                failures.append(f"missing rollback on {mode}")
        elif "restart" in actions or "stop" in actions or "enable" in actions:
            failures.append(f"service changed without confirmed removal on {mode}")
    reset()
    marker.write_text(ownership)
    ok, calls = run("install.sh", original, "both_failed", "--funnel")
    if ok or calls != ["off"] or marker.exists() or (home / "exposed").exists():
        failures.append("reopened Funnel without a working listener")
    for mode in ("stall-systemctl", "stall-ss"):
        reset()
        marker.write_text(ownership)
        ok, calls = run("install.sh", original, mode)
        budgets = home / "budgets"
        waits = list(map(int, budgets.read_text().split())) if budgets.exists() else []
        actions = (home / "service").read_text()
        if (ok or calls != ["off"] or actions.count("restart") != 2 or "stop" not in actions
                or (home / "probes").exists() or not waits or min(waits) > 5):
            failures.append(f"unbounded listener discovery on {mode}, timeouts {waits}")
    for mode in ("slow", "rollback", "never", "legacy", "replaced"):
        reset()
        marker.write_text(ownership)
        if mode == "legacy":
            (home / "running").write_text(
                '#!/bin/bash\nif [[ $# != 0 ]]; then touch "$HOME/unsafe"; fi\necho --key-file\n')
        ok, calls = run("install.sh", original, mode)
        probes = home / "probes"
        attempts = probes.read_text().splitlines() if probes.exists() else []
        if mode == "slow":
            assert ok and attempts == ["new", "new"] and calls == ["off", "on"], attempts
        elif mode == "rollback":
            assert not ok and attempts[-1:] == ["old"] and "new" in attempts and calls == ["off", "on"]
        else:
            assert not ok and calls == ["off"] and not marker.exists()
            if mode == "never":
                assert 2 <= attempts.count("new") <= 6 and 2 <= attempts.count("old") <= 6
            elif mode == "legacy":
                assert not (home / "unsafe").exists()
            elif attempts != ["new", "old"] or binary.read_bytes() != (home / "running").read_bytes():
                failures.append("lost rollback on late PID change")
    assert not failures, failures
    print("Funnel ownership, startup, rollback and shutdown checks passed.")


def key_privacy(address):
    # A real refusal and a successful creation. Check the server log too.
    for byte, result in [(0xab, 1), (0x12, 0)]:
        # Empty person, seen=0, create=true, Some(key).
        hello = bytes(67) + b"\0\1\1" + bytes([byte]) * 32
        with socket.create_connection(address, timeout=5) as client:
            client.sendall(b"MOSS\0\2")
            with client.makefile("rb") as stream:
                assert stream.read(5) == b"\0\0\0\1\x0f"  # Ready
                client.sendall(len(hello).to_bytes(4, "big") + hello)
                reply = stream.read(int.from_bytes(stream.read(4), "big"))
                assert reply[0] == result
                if result == 0:
                    # Wait for presence so the join has been logged before shutdown.
                    assert stream.read(4)
                assert bytes([byte]) * 32 not in reply and f"{byte:02x}".encode() * 32 not in reply


def check_log(log):
    assert "refused" in log and "joined" in log
    assert "ab" * 32 not in log.lower() and "12" * 32 not in log


def main():
    usage = subprocess.run([SERVER], capture_output=True, text=True)
    flags = ("Usage: moss-server", "--key-file", "--max-gb", "--reserve-gb", "--project-gb",
             "--project-connections", "--project-changes", "--check", "--direct", "--direct-lookup")
    assert usage.returncode and all(flag in usage.stderr for flag in flags)
    print(usage.stderr.strip())
    with tempfile.TemporaryDirectory() as folder:
        folder = Path(folder)
        key = folder / "key"
        key.write_text("12" * 32)
        with subprocess.Popen([SERVER, folder / "data", f"{LOOPBACK}:0", "--key-file", key,
                               "--project-changes", "1000000", "--direct", "--direct-lookup", "none"],
                              text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              start_new_session=True) as server:
            try:
                line = server.stdout.readline().strip()
                print(line)
                assert line.startswith(f"Moss listening on {LOOPBACK}:")
                address = (LOOPBACK, int(line.rsplit(":", 1)[1]))
                assert address[1] > 0
                with socketserver.TCPServer((LOOPBACK, 0), IncompleteServer) as unavailable:
                    worker = threading.Thread(target=unavailable.serve_forever)
                    worker.start()
                    try:
                        deployment(folder, address, unavailable.server_address)
                    finally:
                        unavailable.shutdown()
                        worker.join()
                check(folder, address)
                check(folder, address, valid_name=False)
                check(folder, b"Not a Moss reply")
                reason = b"Incompatible Moss protocol version."
                refused = bytes([1, len(reason)]) + reason
                check(folder, len(refused).to_bytes(4, "big") + refused)
                check(folder, b"\0\0\0\1\0")  # Welcome, not Checked.
                check(folder, b"\0\0\0\1\x0d")  # Checked without Ready.
                check(folder, b"\0\0\0\1\x0f\0\0\0\1\0")  # Ready then Welcome.
                key_privacy(address)
            finally:
                # Like the unit, signal both processes. The door inherits stderr,
                # so reaching EOF also checks that it exited within the deadline.
                os.killpg(server.pid, signal.SIGTERM)
                _, log = server.communicate(timeout=5)
            check_log(log)


if __name__ == "__main__":
    main()
