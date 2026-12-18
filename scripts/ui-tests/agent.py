#!/usr/bin/env python3
"""Run directly or as a story for run-two-windows.sh. No real agent or plug-in."""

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
    pair = Path(__file__).with_name("run-two-windows.sh")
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


def complete(answer):
    # What is ready at once comes without a job.
    if "job" not in answer:
        return answer
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        state = tool("job", job=answer["job"])
        if state["finished"]:
            assert not state["error"], state
            return state["result"]
        time.sleep(.02)
    raise AssertionError(f"Job did not finish: {answer}")


def edit(label, *actions):
    print(label)
    return tool("do", label=label, actions=actions)


def track(name, alias, instrument, preset):
    return dict(do="add_track", kind="instrument", name=name, instrument=instrument,
                preset=preset, **{"as": alias})


def region(alias, **part):
    return dict(do="add_region", track=alias, at="1", length="16 bars", repeat_bars=16,
                **{"as": alias + "Part"}, **part)


def other_desk(step):
    # A second instance may have the same name. It has a fresh ActionRunner.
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
            assert select.select([other.stdout], [], [], 15)[0], "Second desk did not answer"
            result = json.loads(other.stdout.readline())["result"]
            assert bool(result.get("isError")) == (key == 3), result
        batch = [dict(jsonrpc="2.0", id=4, method="ping"),
                 dict(jsonrpc="2.0", method="notifications/initialized"),
                 dict(jsonrpc="2.0", id=5, method="tools/call", params={"name": "look"})]
        other.stdin.write((json.dumps(batch) + "\n").encode())
        assert select.select([other.stdout], [], [], 15)[0], "No batch response"
        replies = {reply["id"]: reply["result"] for reply in json.loads(other.stdout.readline())}
        assert replies[4] == {} and not replies[5]["isError"], replies
        assert "still open" in result["content"][0]["text"]
        # Reverse the roles so the main connection can continue the song.
        trial = dict(label="Check reconnect", actions=[
            dict(do="add_marker", at="1", name="Temporary cue")])
        rpc = dict(jsonrpc="2.0", id=6, method="tools/call",
                   params={"name": "do", "arguments": trial})
        other.stdin.write((json.dumps(rpc) + "\n").encode())
        assert select.select([other.stdout], [], [], 15)[0]
        made = json.loads(other.stdout.readline())["result"]
        temporary = json.loads(made["content"][0]["text"])["step"]
        denied = receive(send("tools/call", {"name": "undo", "arguments": {"step": temporary}}))
        assert denied["isError"] and "still open" in denied["content"][0]["text"]
        other.stdin.close()
        other.wait(15)
    assert tool("undo", step=temporary)["undone"] == temporary


def story():
    for malformed in [b"{", b" " * (1024 * 1024 + 1)]:
        client.stdin.write(malformed + b"\n")
        assert select.select([client.stdout], [], [], 15)[0]
        assert json.loads(client.stdout.readline())["error"]["code"] == -32700
    send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": {"name": "Claude Code", "version": "test"}})
    assert receive(number)["protocolVersion"] == "2025-06-18"
    send("notifications/initialized", {}, True)
    tools = receive(send("tools/list", {}))["tools"]
    assert len(tools) == 10
    read = next(t for t in tools if t["name"] == "read")
    assert {"keys", "chords"} <= set(read["inputSchema"]["properties"]["kind"]["enum"])
    key = send("tools/call", {"name": "look"})
    assert receive(key)["isError"], "Off by default"
    anna.do("size 1560,900", "key cmd-,", "wait-idle", "window settings",
            'click "Agents"', "size 640,480", "wait-idle", "click #allow-agents",
            "text settings.txt", "shot agents.png", "key cmd-w", "window main")
    anna.agents()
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
    empty = [dict(do="delete_track", track=t["id"]) for t in initial["tracks"]
             if t["kind"] != "main output"]
    if empty:
        edit("Clear the empty demo tracks", *empty)
    actions = tool("find_actions")["actions"]
    assert "swing" in actions and "slice_region" in actions and "correct_pitch" in actions
    for action, field in [("set_effect", "side_chain"), ("set_zone", "loop_seconds"),
                          ("set_group", "settings"), ("set_pitch", "shift_cents")]:
        found = tool("find_actions", words=action)["actions"][0]
        assert found["name"] == action and field in found["schema"]["properties"], found
    assert tool("find_actions", words="align")["actions"][0]["name"] == "align"

    # Two generated recordings. The first has eight attacks per bar.
    path = Path(source) / "Pulse.wav"
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, 48000, 0, "NONE", ""))
        wav.writeframes(b"".join(struct.pack("<h", round(
            10000 * math.sin(math.tau * 220 * i / 48000) * math.exp(-(i % 12000) / 2300)
        )) for i in range(96000)))
    pulse = complete(edit("Import the pulse", dict(do="import_audio", path=str(path), at="1")))
    audio, clip = pulse["tracks"][0], pulse["regions"][0]
    for person in (anna, ben):
        person.files()
    anna.do("key cmd-a")
    assert tool("read", kind="pointing")["regions"] == [clip]
    meter = complete(tool("measure", region=clip))
    assert meter["region"] == clip and meter["loudness_lufs"] < meter["peak_dbfs"]
    sliced = complete(edit("Play the pulse on keys", dict(do="slice_region", region=clip)))
    sampler, part = sliced["tracks"][0], sliced["regions"][0]
    slot = tool("read", kind="strip", track=sampler)["plug_ins"][0]["id"]
    zones = tool("read", kind="zones", slot=slot)["items"]
    events = tool("read", kind="region", region=part)["events"]
    assert len(zones) >= 8 and [z["root"] for z in zones] == [n[2] for n in events]
    for person in (anna, ben):
        person.until("here sample Ready")

    path = Path(source) / "Melody.wav"
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, 48000, 0, "NONE", ""))
        for key in [69, 72, 76, 74, 72, 71, 69, 67]:
            hz = 440 * 2 ** ((key + .23 - 69) / 12)
            frames = bytearray()
            for i in range(24000):
                t = i / 48000
                env = max(0, min(1, (t - .04) * 60, (.44 - t) * 15))
                phase = math.tau * hz * t
                frames.extend(struct.pack("<h", round(env * (6500 * math.sin(phase)
                                                             + 2200 * math.sin(2 * phase)))))
            wav.writeframes(frames)
    melody = complete(edit("Import the melody", dict(do="import_audio", path=str(path), at="1")))
    lead, voice_part = melody["tracks"][0], melody["regions"][0]
    for person in (anna, ben):
        person.files(2)
    edit("Tune the melody to A minor", dict(do="set_strip", track=lead, flex="pitch"),
         dict(do="correct_pitch", region=voice_part, scale="A minor", strength=100))
    notes = tool("read", kind="pitches", region=voice_part)["items"]
    assert len(notes) >= 8 and all(n["cents"] == 0 for n in notes), notes
    assert any(n["shift_cents"] for n in notes)

    # Use separate placements for the four chords. Change the voicing in the second half.
    chords = []
    bass = []
    for bar in range(16):
        triad = [["A2", "C3", "E3"], ["F2", "A2", "C3"],
                 ["G2", "B2", "D3"], ["E2", "G2", "B2"]][bar % 4]
        voicing = triad + (["A3"] if bar >= 8 else [])
        chords.append([str(bar + 1), "1 bar", voicing, 75 + bar])
        bass.append([str(bar + 1), "1 bar", [k[0] + "1" for k in triad], 92])
    made = edit("Arrange sixteen bars in A minor",
                dict(do="add_section", name="Verse", length="8 bars"),
                dict(do="add_section", name="Build", length="8 bars"),
                dict(do="set_region", regions=part, loop_until="17"),
                dict(do="set_strip", track=sampler, name="Pulse slices", volume_db=-12),
                dict(do="set_region", regions=voice_part, loop_until="17"),
                track("Kick", "kick", "Drums", "Deep Room"),
                region("kick", drums={"kick": "X....x..X....x.."}),
                track("Snare and hats", "kit", "Drums", "Dry Pocket"),
                region("kit", drums={"snare": "....x.......x...", "hat": "x.x.x.x.x.x.x.x."}),
                dict(do="add_group", name="Drum kit", tracks=["kick", "kit"]),
                dict(do="set_strip", track="kick", volume_db=-5),
                track("Low bass", "bass", "Synth", "Round Sub Bass"),
                dict(do="add_effect", track="bass", effect="Arpeggiator",
                     knobs={"Rate": "1/16", "Swing": "60%", "Length": "70%"}),
                dict(do="add_region", track="bass", at="1", length="16 bars", notes=bass),
                track("Chords", "chords", "Synth", "Warm Pulse Pad"),
                dict(do="add_region", track="chords", at="1", length="16 bars", notes=chords),
                dict(do="add_effect", track="chords", effect="Compressor",
                     knobs={"Threshold": "-26 dB", "Ratio": "5:1"}, **{"as": "duck"}),
                dict(do="set_effect", slot="duck", side_chain="kick"),
                dict(do="add_track", name="Hall", kind="bus", **{"as": "hall"}),
                dict(do="add_effect", track="hall", effect="Reverb"),
                dict(do="add_send", track=lead, to="hall", level_db=-15),
                dict(do="write_automation", target={"track": lead, "control": "volume"},
                     **{"from": "9", "to": "17", "line": [-9, -2]}),
                dict(do="swing", regions="all", grid="1/16", amount=60),
                dict(do="add_effect", track="Stereo Out", effect="Gain"),
                dict(do="add_effect", track="Stereo Out", effect="Limiter"))
    kick = tool("read", kind="strip", track="Kick")
    kit = tool("read", kind="strip", track="Snare and hats")
    group = tool("read", kind="groups")["items"][0]
    assert set(group["tracks"]) == {kick["id"], kit["id"]}
    assert made["done"][10]["moved_with"] == [kit["id"]]
    assert kick["volume_db"] == kit["volume_db"] == -5
    pad = tool("read", kind="strip", track="Chords")
    assert any(fx.get("side_chain") == kick["id"] for fx in pad["plug_ins"])
    arp = tool("read", kind="strip", track="Low bass")["midi_effects"][0]
    assert arp["name"] == "Arpeggiator" and not arp["bypassed"]
    assert made["done"][-3]["notes_moved"] > 0 and not made["done"][-3].get("left_out")
    assert tool("read", kind="history")["items"][0]["agent"] == "Claude Code"
    assert "Build" in expect('side chain "Kick"')
    verse, build = tool("read", kind="sections")["items"]
    assert verse["name"] == "Verse" and build["name"] == "Build"
    before = agree()
    symbols = ["Am", "F", "G", "Em"] * 2
    rows = [[str(i), symbol] for i, symbol in enumerate(symbols, int(verse["at"]))]
    edit("Write the verse chords", dict(do="write_chords", to=build["at"], chords=rows,
                                         **{"from": verse["at"]}))
    written = tool("read", kind="chords")["items"]
    assert [[c["at"], c["symbol"]] for c in written] == rows
    assert all(c["length"] == "1 bar" for c in written)
    assert agree().count("\nchord ") == len(rows)
    print("Anna undoes the verse chords in one step")
    anna.do("key ctrl-alt-cmd-z", 'wait-for "Write the verse chords"',
            'move "Write the verse chords"', "wait-idle", 'click "Undo"', "wait-idle",
            "key ctrl-alt-cmd-z", "wait-idle")
    assert not tool("read", kind="chords")["items"]
    assert agree() == before
    gain_slot = made["done"][-2]["slot"]
    for person in (anna, ben):
        person.do("size 1560,900", "key cmd-a", "key z", "wait-idle", "shot working.png")
    other_desk(made["step"])
    trial = dict(label="Try a quiet Synth", id="voice", actions=[
        dict(do="add_effect", track="Low bass", effect="Synth", knobs={"Level": "-30 dB"},
             **{"as": "voice"}),
        dict(do="write_automation", target={"slot": "voice", "knob": "Cutoff"},
             **{"from": "1", "to": "5", "line": ["400 Hz", "1200 Hz"]})])
    voice = tool("do", **trial)
    again = tool("do", **trial)
    assert again["repeated"] and all(again[k] == voice[k] for k in ("done", "step")), (again, voice)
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
    gain = 0
    for _ in range(4):
        levels = complete(tool("measure", **{"from": "1", "to": "17"}))
        print("Measured", levels)
        assert not levels["remarks"], levels
        if abs(levels["loudness_lufs"] + 16) <= 1:
            break
        gain += -16 - levels["loudness_lufs"]
        edit("Set the measured mix to −16 LUFS",
             dict(do="set_effect", slot=gain_slot, knobs={"Gain": gain}))
    assert abs(levels["loudness_lufs"] + 16) <= 1 and levels["peak_dbfs"] < 0, levels
    assert 'Bounced to “Mix.wav”' not in anna.state()
    for person in (anna, ben):
        person.do("key x", "wait-idle", "shot mixer.png", "key x")
    before = agree()
    trial = edit("Try the pulse on the right", dict(do="set_strip", track=audio, pan=50))
    assert agree() != before
    tool("undo", step=trial["step"])
    assert agree() == before
    anna.do("key cmd-z", "wait-idle")
    assert agree() == before, "Manual undo removed an agent edit"
    for cmd in ("key cmd-b", "choose mix.wav", "click #bounce-ok"):
        together(cmd, cmd)
    for person in (anna, ben):
        person.until('Bounced to “mix.wav”')
    _, _, peak, db = compare("mix.wav")
    assert peak > 0 and db == -math.inf
    assert "do" in progress and "measure" in progress
    anna.do("click #agents-sign", "wait-idle", "window settings", "size 640,480",
            'wait-for "Claude Code"', "shot clients.png", 'click "Disconnect"', "wait-idle")
    assert receive(send("tools/call", {"name": "look"}))["isError"]
    anna.do("click #allow-agents")
    anna.agents(False)
    assert not (profile / "Agents/moss.sock").exists()
    assert len(receive(send("tools/list", {}))["tools"]) == 10
    print("Shared song, local undo, identical bounces and disconnect verified.")


with subprocess.Popen([binary, "mcp", "--profile", str(profile)], stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE, bufsize=0) as client:
    try:
        with tempfile.TemporaryDirectory(prefix="moss-pulse-") as source:
            story()
    finally:
        client.stdin.close()
        try:
            client.wait(15)
        except subprocess.TimeoutExpired:
            client.kill()
