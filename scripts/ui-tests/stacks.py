"""scripts/ui-tests/run-two-windows.sh target/stacks scripts/ui-tests/stacks.py"""

import math
import json
import re
import select
import subprocess
import struct
import wave


def both(command):
    together(command, command)


binary = anna.child.args[0]
profile = anna.folder / "settings"
number = 0
progress = []


def send(method, params, notify=False):
    global number
    number += 1
    msg = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        msg["id"] = number
    client.stdin.write((json.dumps(msg) + "\n").encode())
    client.stdin.flush()
    return number


def receive(key):
    while True:
        assert select.select([client.stdout], [], [], 30)[0], f"No reply to {key}"
        msg = json.loads(client.stdout.readline())
        if msg.get("method") == "notifications/progress":
            progress.append(msg["params"]["progressToken"])
            continue
        assert msg.get("id") == key and "result" in msg, msg
        return msg["result"]


def tool(name, **args):
    key = send("tools/call", {"name": name, "arguments": args,
                              "_meta": {"progressToken": name}})
    result = receive(key)
    data = json.loads(result["content"][0]["text"])
    assert not result.get("isError"), data
    return data


def bounce(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f'Bounced to “{name}”')
    left, right, peak, db = compare(name)
    assert peak > 0 and db == -math.inf
    return left, right


both("size 1440,900")
with wave.open(str(anna.folder / "Pulse.wav"), "wb") as wav:
    wav.setparams((1, 2, 48000, 0, "NONE", ""))
    wav.writeframes(b"".join(struct.pack("<h", int(7000 * math.sin(i * math.tau / 240)))
                             for i in range(96000)))
for y in (243, 327):
    anna.do(f"click 303,{y}", "choose Pulse.wav", "key cmd-shift-i", "wait-idle")
for player in (anna, ben):
    player.files(2)
assert agree().count("    file ") == 2
anna.do("key enter", "click 267,159", "wait-idle", "click #instrument-slot", "type Synth", "key enter",
        "wait-idle", "click #effect-close")
expect('slot "Synth" of "everybody"')

print("1  Anna closes her folder while Ben adds the bass")
anna.do("click 267,243", "key cmd-shift-d", "wait-idle", "shot dialog.png",
        "click #folder-stack", "wait-idle", "shot open.png")
expect('  stack "Folder 1"')
both("wait-idle")
together("click 239,243", "drag 267,411 267,290 350")
assert agree().count('  stack "Folder 1"') == 2
anna.do("move 850,325", "shot closed.png")
ben.do("shot expanded.png")

print("2  Ben records as Anna nests the folder")
ben.do("click 267,159", "key cmd-k", "key r")
ben.until("recording true")
ben.do("wait 2.6", "keydown a")
anna.do("click 267,243", "key cmd-shift-g")
ben.do("keyup a", "key space", "key cmd-k")
ben.do("wait-recorded")
ben.until("recording false")
nested = expect('  stack "Sum 1"')
assert nested.count("    note ") == 1 and nested.count('  output "Sum 1"') == 2, nested
ben.do("drag 417,352 400,352 300", "wait-idle", "move 850,325", "shot nested.png")
assert re.search(r'"Folder 1" Folder -[0-9]', agree())
anna.do("move 850,325", "key x", "wait-idle", "shot mixer.png", "key x")
ben.do("key x", "wait-idle", "shot strips.png", "key x")
bounce("layers.wav")

print("3  The local agent creates and flattens a stack")
anna.do("key cmd-,", "wait-idle", "window settings", 'click "Agents"', "size 640,480",
        "wait-idle", "click #allow-agents", "key cmd-w", "window main")
anna.agents()
with subprocess.Popen([binary, "mcp", "--profile", str(profile)], stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE, bufsize=0) as client:
    try:
        receive(send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                    "clientInfo": {"name": "Stack test", "version": "1"}}))
        send("notifications/initialized", {}, True)
        first = send("tools/call", {"name": "look"})
        anna.do('wait-for "wants to work"', "click #agent-allow")
        assert not receive(first).get("isError")
        result = tool("do", label="Group synth", actions=[
            dict(do="create_track_stack", tracks=["Synth"], kind="folder", name="Keyboard layers")])
        expect('  stack "Keyboard layers"')
        folder = result["done"][0]["track"]
        tracks = tool("look")["tracks"]
        synth = next(t for t in tracks if t["name"] == "Synth")
        assert synth["stack"] == folder and "effective_volume_db" in synth
        ben.do("wait-idle", "shot agent.png")
        tool("do", label="Ungroup synth", actions=[dict(do="flatten_track_stack", track=folder)])
        assert '"Keyboard layers"' not in agree()
        bounce("final.wav")
        assert (anna.folder / "layers.wav").read_bytes() == (anna.folder / "final.wav").read_bytes()

        print("4  Anna wraps the folder while Ben moves Synth into it")
        tool("do", label="Prepare the folder", actions=[
            dict(do="flatten_track_stack", track="Sum 1"),
            dict(do="set_strip", track="Folder 1", volume_db=0)])
        assert '  stack "Sum 1"' not in agree()
        dry = bounce("dry.wav")

        # Neither side can see the other edit until both gestures finish.
        anna.until("sharing Connected host true unsent 0")
        ben.until("sharing Connected host false unsent 0")
        anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
        anna.until("sharing not shared")
        anna.do("click #share-close", "click 267,243")
        ben.until("sharing Offline")
        together("key cmd-shift-g", "drag 267,159 287,290 350")
        assert '  stack "Sum 1"' in anna.state()
        assert ben.state().count('  stack "Folder 1"') == 3
        # The agent badge occupies the left half of the unshared button.
        anna.do("click #show-share+17,0", "click #share")
        anna.until("sharing Connected host true unsent 0")
        anna.do("click #share-close")
        ben.until("sharing Connected host false unsent 0")
        project = agree()
        assert project.count('  stack "Folder 1"') == 3, project
        assert project.count('  output "Sum 1"') == 3, project
        tracks = tool("look")["tracks"]
        bus = next(t for t in tracks if t["name"] == "Sum 1")
        layers = next(t for t in tracks if t["name"] == "Folder 1")
        assert layers["stack"] == bus["id"]
        for t in tracks:
            if t["name"] in ("Synth", "Bass", "Drums"):
                assert t["stack"] == layers["id"] and t["output"] == bus["id"], t

        # Agreement alone would miss two copies bypassing the same bus.
        tool("do", label="Lower the whole stack", actions=[
            dict(do="set_strip", track="Sum 1", volume_db=-6)])
        expect('"Sum 1" Bus -6.0 dB')
        wet = bounce("merged.wav")
        for original, lowered in zip(dry, wet):
            assert len(original) == len(lowered)
            error = max(abs(x * 10 ** (-6 / 20) - y) for x, y in zip(original, lowered))
            assert error < 4, error
    finally:
        client.stdin.close()
        try:
            client.wait(15)
        except subprocess.TimeoutExpired:
            client.kill()

print("5  Fold Sum 1 above Guitar's open takes and Pan lane")
# Pack two copies of the imported sound. Folder 1 is still closed on Anna's side.
anna.do("key enter", "click 267,327", "choose Pulse.wav", "key cmd-shift-i", "wait-idle",
        "click 267,327", "key cmd-r", "click 267,327", "key ctrl-cmd-f", "wait-idle")
assert expect("    plays ").count("    take ") == 2
anna.do("key a", "click 241,361", "wait-idle")
for width, height, arrow in [(1440, 900, 159), (1120, 480, 156)]:
    if width == 1120:
        anna.do("key cmd-up", "key cmd-up", f"size {width},{height}", "wait-idle")
    for state in ("folded", "reopened"):
        anna.do(f"click 239,{arrow}", "move 850,325", "wait-idle")
        if width == 1440:
            y = 397 if state == "folded" else 500
            anna.do(f"double {560 if state == 'folded' else 660},{y}", "wait-idle")
            guitar = expect('  curve "Pan"').split('"Guitar" Audio')[1].split("\ntrack ")[0]
            curve = next(line for line in guitar.splitlines() if '  curve "Pan"' in line)
            assert curve.count(",") == (1 if state == "folded" else 2), guitar
            assert "    plays " in guitar, guitar
        anna.do(f"shot lanes-{width}-{state}.png")
