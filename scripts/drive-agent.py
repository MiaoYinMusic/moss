#!/usr/bin/env python3
"""Run directly or as a story for drive-pair.sh. No real agent or plug-in."""

import json
import math
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import time
import tempfile
import wave

if "anna" not in globals():
    pair = Path(__file__).with_name("drive-pair.sh")
    os.environ["MOSS_DRIVE_PLUGINS_ANNA"] = os.environ["MOSS_DRIVE_PLUGINS_BEN"] = ""
    os.execv(pair, [str(pair), sys.argv[1] if len(sys.argv) > 1 else "target/agent", __file__])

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
        assert select.select([client.stdout], [], [], 10)[0], f"No reply to {key}"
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


def complete(answer):
    for _ in range(500):
        state = tool("job", job=answer["job"])
        if state["finished"]:
            assert not state["error"], state
            return state["result"]
        time.sleep(.02)
    raise AssertionError(f"Job did not finish: {answer}")


def edit(label, *actions):
    print(label)
    return tool("do", label=label, actions=actions)


def track(name, alias):
    return dict(do="add_track", kind="instrument", name=name, **{"as": alias})


def region(alias, **part):
    return dict(do="add_region", track=alias, at="1", length="8 bars", repeat_bars=8,
                **{"as": alias + "Part"}, **part)


def other_desk(step):
    # A second instance may have the same name. It has a fresh Desk.
    with subprocess.Popen([binary, "mcp", "--profile", str(profile)], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, bufsize=0) as other:
        for key, method, params in [
            (1, "initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                               "clientInfo": {"name": "Claude Code", "version": "test"}}),
            (2, "tools/call", {"name": "look"}),
            (3, "tools/call", {"name": "undo", "arguments": {"step": step}}),
        ]:
            rpc = dict(jsonrpc="2.0", id=key, method=method, params=params)
            other.stdin.write((json.dumps(rpc) + "\n").encode())
            assert select.select([other.stdout], [], [], 5)[0], "Second desk did not answer"
            result = json.loads(other.stdout.readline())["result"]
            assert bool(result.get("isError")) == (key == 3), result
        batch = [dict(jsonrpc="2.0", id=4, method="ping"),
                 dict(jsonrpc="2.0", method="notifications/initialized"),
                 dict(jsonrpc="2.0", id=5, method="tools/call", params={"name": "look"})]
        other.stdin.write((json.dumps(batch) + "\n").encode())
        assert select.select([other.stdout], [], [], 5)[0], "No batch response"
        replies = {reply["id"]: reply["result"] for reply in json.loads(other.stdout.readline())}
        assert replies[4] == {} and not replies[5]["isError"], replies
        other.stdin.close()
        other.wait(3)


def story():
    for malformed in [b"{", b" " * (1024 * 1024 + 1)]:
        client.stdin.write(malformed + b"\n")
        assert select.select([client.stdout], [], [], 5)[0]
        assert json.loads(client.stdout.readline())["error"]["code"] == -32700
    send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": {"name": "Claude Code", "version": "test"}})
    assert receive(number)["protocolVersion"] == "2025-06-18"
    send("notifications/initialized", {}, True)
    assert len(receive(send("tools/list", {}))["tools"]) == 8
    key = send("tools/call", {"name": "look"})
    assert receive(key)["isError"], "Off by default"
    anna.do("size 1560,900", "key cmd-,", "wait-idle", "window settings",
            'click "Agents"', "size 640,480", "wait-idle", "click #allow-agents", "wait 0.6",
            "text settings.txt", "shot agents.png", "key cmd-w", "window main")
    assert (profile / "Agents/moss.sock").is_socket()
    first = send("tools/call", {"name": "look"})
    anna.do('wait-for "wants to work"', "shot question.png")
    assert not select.select([client.stdout], [], [], .1)[0], "Read before Allow"
    anna.do("click #agent-decline")
    refused = receive(first)
    assert refused["isError"] and "declined" in refused["content"][0]["text"], refused
    first = send("tools/call", {"name": "look"})
    anna.do('wait-for "wants to work"')
    send("notifications/cancelled", {"requestId": first}, True)
    pending = send("tools/call", {"name": "look"})
    ping = send("ping", {})
    assert receive(ping) == {}
    anna.do("click #agent-allow", 'wait-for "AI"', "move 500,450", "shot connected.png")
    assert "tracks" in json.loads(receive(pending)["content"][0]["text"])
    initial = tool("look")
    assert not any(t.get("regions") for t in initial["tracks"])
    assert "swing" in tool("find_actions")
    assert tool("find_actions", words="align")[0]["name"] == "align"

    # An audible source for the comparison, without requiring an instrument.
    path = Path(source) / "Pulse.wav"
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, 48000, 0, "NONE", ""))
        wav.writeframes(b"".join(struct.pack("<h", round(
            10000 * math.sin(math.tau * 220 * i / 48000) * math.exp(-(i % 24000) / 6000)
        )) for i in range(96000)))
    pulse = complete(edit("Import the pulse", dict(do="import_audio", path=str(path), at="1")))
    audio, clip = pulse["tracks"][0], pulse["regions"][0]
    for person in (anna, ben):
        person.until(" here Ready")
    anna.do("key cmd-a")
    assert tool("read", kind="pointing")["regions"] == [clip]
    meter = complete(tool("measure", region=clip))
    assert meter["region"] == clip and meter["loudness_lufs"] < meter["peak_dbfs"]
    made = edit("Arrange an eight-bar verse and build",
                dict(do="set_tempo", bpm=112, at="1"),
                dict(do="add_section", name="Verse", length="4 bars"),
                dict(do="add_section", name="Build", length="4 bars"),
                dict(do="set_region", regions=clip, loop_until="9"),
                track("Kick", "kick"), region("kick", drums={"kick": "X....x..X....x.."}),
                track("Snare and hats", "kit"),
                region("kit", drums={"snare": "....x.......x...", "hat": "x.x.x.x.x.x.x.x."}),
                dict(do="swing", regions=["kickPart", "kitPart"], grid="1/16", amount=60),
                track("Low bass", "bass"),
                region("bass", notes=[["1.1.1.21", "1/8", "C1", 100],
                                      ["1.2.2", "1/8", "G1", 80], ["1.3", "1/4", "C1", 90]]),
                dict(do="align", regions="bassPart", to="kickPart", within="1/16"),
                track("Chords", "chords"),
                region("chords", notes=[["1", "2 beats", ["C3", "Eb3", "G3"], 88],
                                        ["1.3", "2 beats", ["Ab2", "C3", "Eb3"], 72]]),
                dict(do="add_track", name="Hall", kind="bus", **{"as": "hall"}),
                dict(do="add_effect", track="hall", effect="Reverb"),
                dict(do="add_send", track=audio, to="hall", level_db=-15),
                dict(do="write_automation", target={"track": audio, "control": "volume"},
                     **{"from": "5", "to": "9", "line": [-12, -2]}))
    assert made["done"][11]["with_counterpart"] >= 16
    assert tool("read", kind="history")["items"][0]["agent"] == "Claude Code"
    assert "Build" in expect('slot "Reverb"')
    anna.do("shot working.png")
    other_desk(made["step"])
    trial = dict(label="Try a quiet Synth", id="voice", actions=[
        dict(do="add_effect", track="Low bass", effect="Synth", knobs={"Level": "-30 dB"},
             **{"as": "voice"}),
        dict(do="write_automation", target={"slot": "voice", "knob": "Cutoff"},
             **{"from": "1", "to": "5", "line": ["400 Hz", "1200 Hz"]})])
    voice = tool("do", **trial)
    assert tool("do", **trial) == voice
    reused = dict(trial, label="A different request")
    conflict = receive(send("tools/call", {"name": "do", "arguments": reused}))
    assert conflict["isError"] and "new id" in conflict["content"][0]["text"]
    knobs = tool("read", kind="knobs", slot=voice["done"][0]["slot"])["items"]
    assert any(k["name"] == "Level" and k["fixed"] == -30 for k in knobs)
    points = tool("read", kind="automation", track="Low bass")["items"]
    assert any(p["target"].get("knob") == "Cutoff" and p["value"] == 400 for p in points)
    expect('slot "Synth" of "everybody"')
    tool("undo", step=voice["step"])
    assert tool("read", kind="history")["items"][0]["agent"] == "Claude Code"
    levels = complete(tool("measure", **{"from": "1", "to": "9"}))
    assert any("Low bass" in remark for remark in levels["remarks"]), levels
    assert 'Bounced to “Mix.wav”' not in anna.state()
    assert levels["loudness_lufs"] < 0 and levels["peak_dbfs"] < 0, levels
    print("Measured", levels)
    gain = max(-12, min(6, -22 - levels["loudness_lufs"]))
    edit("Adjust pulse gain after measuring", dict(do="set_region", regions=clip, gain_db=gain))
    before = agree()
    trial = edit("Try the pulse on the right", dict(do="set_strip", track=audio, pan=50))
    assert agree() != before
    tool("undo", step=trial["step"])
    assert agree() == before
    anna.do("key cmd-z", "wait 0.2")
    assert agree() == before, "Manual undo removed an agent edit"
    for cmd in ("key cmd-b", "choose mix.wav", "click #bounce-ok"):
        together(cmd, cmd)
    for person in (anna, ben):
        person.until('Bounced to “mix.wav”')
    _, _, peak, db = compare("mix.wav")
    assert peak > 0 and db == -math.inf
    assert "do" in progress and "measure" in progress
    anna.do("click #agents-sign", "wait-idle", "window settings", "size 640,480",
            'wait-for "Claude Code"', "shot clients.png", 'click "Disconnect"', "wait 0.2")
    assert receive(send("tools/call", {"name": "look"}))["isError"]
    anna.do("click #allow-agents", "wait 0.3")
    assert not (profile / "Agents/moss.sock").exists()
    assert len(receive(send("tools/list", {}))["tools"]) == 8
    print("Shared song, local undo, identical bounces and disconnect verified.")


with subprocess.Popen([binary, "mcp", "--profile", str(profile)], stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE, bufsize=0) as client:
    try:
        with tempfile.TemporaryDirectory(prefix="moss-pulse-") as source:
            story()
    finally:
        client.stdin.close()
        try:
            client.wait(3)
        except subprocess.TimeoutExpired:
            client.kill()
