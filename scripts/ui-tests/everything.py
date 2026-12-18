"""scripts/ui-tests/run-two-windows.sh target/everything scripts/ui-tests/everything.py

One shared song, built-ins only. All the recordings and the MIDI file are made here.
Run with MOSS_DRIVE_TIMEOUT=300 on a busy machine.
"""

import difflib
import itertools
import json
import math
import os
import select
import struct
import subprocess
import time
import wave


players = anna, ben
rate = 48000
bar = 61440
requests = itertools.count(1)


def both(*commands):
    for command in commands:
        together(command, command)


def check(*expected):
    # agree checks every shared line of state, but e.g. two tracks can have
    # identical names, and two curves can round to the same display values.
    deadline = time.monotonic() + 15
    while True:
        state = agree()
        both("project project.txt")
        a, b = [(p.folder / "project.txt").read_bytes() for p in players]
        if a == b and a.startswith(b"Project {"):
            for part in expected:
                assert part in state, f"Missing {part!r}\n{state}"
            return state
        if time.monotonic() > deadline:
            diff = difflib.unified_diff(a.decode().splitlines(), b.decode().splitlines(),
                                        "anna", "ben", lineterm="")
            raise AssertionError("\n".join(itertools.islice(diff, 100)))
        time.sleep(.05)


def pictures(person, scene):
    for size in ("1440,900", "1120,480"):
        name = f"{scene}-{size.split(',')[0]}"
        person.do("size " + size, "move 465,90", "wait-idle")
        # Keep the comp lanes and the one short bar in the smaller viewport.
        dx, dy = {"comp": (0, -252), "arrangement": (-320, 0)}.get(scene, (0, 0))
        scroll = size == "1120,480" and (dx or dy)
        y = 390 if scene == "arrangement" else 350
        if scroll:
            person.do(f"scroll 700,{y} {dx} {dy}", "wait-idle")
        person.do(f"text {name}.txt", f"shot {name}.png")
        if scroll:
            person.do(f"scroll 700,{y} {-dx} {-dy}", "wait-idle")
    if scene == "pitch":
        person.do("click #audio-snap", "click #audio-snap", "click #audio-menu", "click #audio-Smart")
    if scene == "mixer":
        person.do("scroll 590,249 0 -200", "wait-idle")
        person.slot(3, "send-level")
        person.do("scroll 590,249 0 200")
    person.do("size 1440,900", "wait-idle")


def rpc(method, params, first=False):
    key = next(requests)
    message = dict(jsonrpc="2.0", method=method, params=params)
    if not method.startswith("notifications/"):
        message["id"] = key
    client.stdin.write((json.dumps(message) + "\n").encode())
    client.stdin.flush()
    if "id" not in message:
        return
    if first:
        anna.do('wait-for "wants to work"', "click #agent-allow")
    assert select.select([client.stdout], [], [], 30)[0], method
    reply = json.loads(client.stdout.readline())
    assert reply.get("id") == key and "result" in reply, reply
    return reply["result"]


def tool(name, first=False, **args):
    result = rpc("tools/call", dict(name=name, arguments=args), first)
    data = json.loads(result["content"][0]["text"])
    assert not result.get("isError"), data
    return data


def edit(label, *actions):
    result = tool("do", label=label, actions=actions)
    assert not result.get("left_out"), result
    if "job" not in result:
        return result
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        status = tool("job", job=result["job"])
        if status["finished"]:
            assert not status["error"], status
            return status["result"]
        time.sleep(.05)
    raise TimeoutError(label)


def strip(name):
    return tool("read", kind="strip", track=name)


def region(name):
    return strip(name)["regions"][0]["id"]


def connect():
    rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                           clientInfo=dict(name="Session assistant", version="1")))
    rpc("notifications/initialized", {})
    both("key cmd-,", "wait-idle", "window settings", "click #text-field", "key cmd-a")
    together("type Anna", "type Ben")
    both("key enter")
    ben.do("key cmd-w", "window main")
    anna.do('click "Agents"', "size 640,480",
            "wait-idle", "click #allow-agents", "wait 0.6", "key cmd-w", "window main")
    assert tool("look", first=True)["tracks"]
    for p in players:
        p.until('person "Anna"')
        p.until('person "Ben"')
    check()


def record(person, name, samples):
    with wave.open(str(person.folder / (name + ".wav")), "wb") as f:
        f.setparams((1, 2, rate, 0, "NONE", ""))
        f.writeframes(b"".join(struct.pack("<h", round(x)) for x in samples))


def drums(mic):
    # Same performance with different balances, bleed and arrival times.
    for beat in range(8):
        delay = (0, 180, 510, 85)[beat % 4] + mic * 23
        for frame in range(12000):
            t = max(0, frame - delay) / rate
            kick = math.sin(math.tau * (65 + 40 * math.exp(-35 * t)) * t)
            snare = math.sin(math.tau * 211 * t) * math.sin(math.tau * 879 * t)
            hat = math.sin(math.tau * 4913 * t) * math.exp(-85 * t)
            low = kick * (1 if beat % 4 == 0 else .18)
            mid = snare * (1 if beat % 4 == 2 else .16)
            yield 7500 * (low, mid, hat)[mic] * math.exp(-20 * t) + 2400 * hat


def voice(take):
    # Vowel-like harmonics with a breath between notes and two different tunings.
    for key in [69, 72, 76, 74, 72, 71, 69, 67]:
        hz = 440 * 2 ** ((key + (.23 if take == 1 else -.16) - 69) / 12)
        for i in range(24000):
            t = i / rate
            env = max(0, min(1, (t - .04) * 60, (.44 - t) * 15))
            phase = math.tau * hz * t
            yield env * (6500 * math.sin(phase) + 2200 * math.sin(2 * phase))


def midi():
    body = bytearray(b"\0\xff\x03\x05Glass")
    for chord in [(57, 60, 64), (53, 57, 60), (55, 59, 62), (52, 55, 59)]:
        for key in chord:
            body.extend([0, 0x90, key, 85])
        for i, key in enumerate(chord):
            body.extend([96 if i == 0 else 0, 0x80, key, 0])
    body.extend(b"\0\xff\x2f\0")
    return struct.pack(">4sIHHH4sI", b"MThd", 6, 0, 1, 24, b"MTrk", len(body)) + body


def import_take(person, y, name):
    person.do("key enter", f"click 303,{y}", f"choose {name}.wav", "key cmd-shift-i", "wait-idle")
    for p in players:
        p.until(f'region "{name}"')


def wait_files():
    for p in players:
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            state = p.state()
            files = [line for line in state.splitlines()
                     if line.startswith(("    file ", "    here sample "))]
            # The sound of a comp follows after the files of its takes.
            if (files and all(line.endswith("Ready") for line in files)
                    and "    sound here Some(Loading)" not in state):
                break
            time.sleep(.05)
        else:
            raise AssertionError((p.name, files))


def keys():
    print("1  Ben brings four chords. Anna adds an arpeggiator.")
    (ben.folder / "Glass.mid").write_bytes(midi())
    ben.do("click 267,747", "key enter", "choose Glass.mid", "key cmd-i", "wait-idle")
    assert check('"Glass" Instrument').count("    note ") == 12
    both("key cmd-a", "choose back.mid", "key alt-cmd-e")
    for p in players:
        for _ in range(100):
            if (p.folder / "back.mid").exists():
                break
            time.sleep(.05)
    a, b = [(p.folder / "back.mid").read_bytes() for p in players]
    assert a == b and a.startswith(b"MThd") and b"Glass" in a
    anna.do("click 300,844", "key enter", "click #instrument-slot", "type Synth",
            "key enter", "wait-idle", "click #effect-close", "click #midi-fx-add",
            "type Arpeggiator", "key enter", "wait-idle")
    pictures(anna, "arp")
    anna.do("click #effect-close")
    check('slot "Synth"', 'slot "Arpeggiator"')
    assert strip("Glass")["midi_effects"][0]["name"] == "Arpeggiator"


def microphones():
    print("2  Three microphones. Anna links two strips while Ben renames one.")
    for i, (p, name) in enumerate([(anna, "Close"), (ben, "Snare"), (anna, "Room")]):
        record(p, name, drums(i))
        import_take(p, 243 + 84 * i, name)
    wait_files()
    assert check().count("    file ") == 3
    anna.do("click 267,243", "click 267,327 shift")
    ben.do("click 267,327", "key shift-enter", "key cmd-a", "type Snare")
    together("key m", "key enter")
    assert check('"Snare" Audio').count(" muted") == 2
    anna.do("key m", "key x", "wait-idle", "right 504,881", 'wait-for "Delete 2 Tracks"',
            'click "Track Color…"', 'wait-for "Purple"', 'click "Purple"', "wait-idle")
    colour = strip("Drums")["colour"]
    assert colour == strip("Snare")["colour"] and colour.upper() == "#9874D9", colour
    anna.do("click " + anna.slot(1, "effect-slot"), 'wait-for "Gain"', 'click "Gain"',
            "wait-idle", "click #effect-close", "key x", "wait-idle")
    before = check()
    assert before.count('slot "Gain"') == 2 and " muted" not in before
    anna.do("key cmd-backspace", "wait-idle", "click #confirm-delete")
    deleted = check()
    assert '"Snare" Audio' not in deleted and '"Drums" Audio' not in deleted
    anna.do("key cmd-z")
    assert check() == before
    # Anna's agent has a separate undo history. MCP has no redo tool, so
    # repeat the same musical edit in a fresh request after undo.
    change = dict(do="set_strip", track="Guitar", name="Overhead")
    step = edit("Name the room mic", change)["step"]
    check('"Overhead" Audio')
    tool("undo", step=step)
    assert check() == before
    anna.do("key cmd-shift-z")
    assert check() == deleted
    anna.do("key cmd-z")
    assert check() == before
    edit("Restore the room mic name", change)
    ben.do("key cmd-z")
    check('"Bass" Audio', '"Overhead" Audio')
    ben.do("key cmd-shift-z")
    check('"Snare" Audio')
    tracks = ["Drums", "Snare", "Overhead"]
    # Quantize Locked recognizes a pass by the change that made its recordings.
    # Print the three distinct files together so they belong to one pass.
    printed = edit("Print the mic pass", dict(do="bounce_in_place", tracks=tracks,
                   files="track", include_tail=False))
    assert len(printed["tracks"]) == 3, printed
    edit("Keep the printed kit", dict(do="delete_track", tracks=tracks),
         *[dict(do="set_strip", track=t, name=n, colour="#9874D9")
           for t, n in zip(printed["tracks"], tracks)])
    check('  region "Drums_bip"')
    wait_files()
    parts = [region(t) for t in tracks]
    reply = edit("Swing the three mics as a unit",
                 dict(do="add_group", name="Kit", tracks=tracks, settings={"quantize_locked": True}),
                 dict(do="quantize", regions=parts[0], grid="1/8", swing=61, strength=90))
    moved = reply["done"][-1]
    assert moved["hits_moved"] and set(moved["moved_with"]) == set(parts[1:]), moved
    maps = [tool("read", kind="flex", region=r)["items"] for r in parts]
    assert maps[0] == maps[1] == maps[2] and maps[0], maps
    check('  flex ')


def vocals():
    print("3  Tune the first vocal pass, then comp it with the second.")
    record(anna, "Air", voice(1))
    record(ben, "Reed", voice(2))
    import_take(anna, 495, "Air")
    wait_files()
    anna.do("click 560,510", "key e", "wait-idle", "click #audio-mode", 'click "Flex Pitch"')
    anna.until("here pitch notes 8")
    first = region("Keys")
    edit("Tune the first pass", dict(do="correct_pitch", region=first,
                                     scale="A minor", strength=100))
    pitches = tool("read", kind="pitches", region=first)["items"]
    assert len(pitches) == 8 and all(n["cents"] == 0 for n in pitches)
    assert any(n["shift_cents"] for n in pitches)
    check("    pitch ")
    anna.do("click #pitch-note-2")
    pictures(anna, "pitch")
    anna.do("click #audio-close", "wait-idle")
    import_take(ben, 495, "Reed")
    wait_files()
    anna.do("click 267,495", "key ctrl-cmd-f", "wait-idle")
    assert check("    plays ").count("    take ") == 2
    folder = region("Keys")
    edit("Trade phrases and lift the comp",
         dict(do="comp", region=folder, parts=[["1", "2", 1], ["2", "3", 2]]),
         dict(do="set_region", regions=folder, transpose=2, fade_in_ms=25, fade_out_ms=110),
         dict(do="set_strip", track="Keys", name="Voice"))
    state = check('part "Air"', 'part "Reed"', 'transpose 2', 'fades 25.0')
    assert state.count("    part ") == 2 and state.count("    pitch ") == 8
    pictures(anna, "comp")


def stacks():
    print("4  Ben drags the room mic as Anna edits it, first online and then offline.")
    ben.do("click 267,243", "click 267,327 shift", "key cmd-shift-g", "wait-idle")
    assert check().count('  stack "Sum 1"') == 2
    # Make sure both edits actually reach Ben between mouse down and mouse up.
    ben.do("down 267,495", "move 272,440", "move 287,290")
    anna.do("click 267,495", "key shift-enter", "key cmd-a", "type Far", "key enter")
    edit("Lower the distant mic", dict(do="set_strip", track="Far", volume_db=-3))
    before = check('"Far" Audio -3.0 dB')
    assert before.count('  stack "Sum 1"') == 2
    ben.do("up 287,290", "wait-idle")
    assert check('"Far" Audio -3.0 dB').count('  output "Sum 1"') == 3
    ben.do("key cmd-z")
    assert check() == before
    for p in players:
        p.until(f"sharing Connected host {'true' if p is anna else 'false'} unsent 0")
    anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
    anna.until("sharing not shared")
    anna.do("click #share-close", "click 267,495", "key shift-enter", "key cmd-a", "type Room")
    ben.until("sharing Offline")
    together("key enter", "drag 267,495 287,290 350")
    assert '"Room" Audio' in anna.state()
    offline = ben.state()
    assert '"Far" Audio' in offline and offline.count('  stack "Sum 1"') == 3, offline
    anna.do("click 267,243", "key cmd-shift-h", "wait-idle", "click 239,243")
    anna.do("click #show-share+17,0", "click #share")
    anna.until("sharing Connected host true unsent 0")
    anna.do("click #share-close")
    ben.until("sharing Connected host false unsent 0")
    state = check('  stack "Folder 1"', '"Room" Audio -3.0 dB')
    assert state.count('  stack "Sum 1"') == state.count('  output "Sum 1"') == 3
    bus = strip("Sum 1")
    assert bus["stack"] == strip("Folder 1")["id"]
    for name in ["Room", "Drums", "Snare"]:
        t = strip(name)
        assert t["stack"] == t["output"] == bus["id"], t
    # The same row below Folder 1 is a different track on each screen.
    both("click 280,327")
    assert 'selected track Some("Voice")' in anna.state()
    assert 'selected track Some("Sum 1")' in ben.state()
    pictures(anna, "closed")
    pictures(ben, "open")
    print("5  Ben quits and opens the same local project again.")
    ben.do("key cmd-s", "wait-idle")
    project, = (ben.folder / "settings" / "Projects").glob("*.moss")
    ben.restart(project)
    ben.until("sharing Connected host false unsent 0")
    ben.do("size 1440,900", "wait-idle")
    assert check() == state
    wait_files()


def layers():
    print("6  One keyboard records a phrase on two armed tracks.")
    anna.do("key enter", "click 267,159", "click #instrument-slot", "type Synth", "key enter",
            "wait-idle", "click #effect-close", "click 267,159", "key cmd-d", "wait-idle",
            "click 267,243", "key shift-enter", "key cmd-a", "type Echo", "key enter",
            "click 267,159", "click 267,243 shift", "key ctrl-r")
    assert all(strip(t)["armed"] for t in ("Synth", "Echo"))
    before = check().count("    note ")
    anna.do("key cmd-k", "key r")
    anna.until("recording true")
    ben.until('recording ["Synth", "Echo"]')
    anna.do("wait 2.6", "keydown a", "wait 0.2", "keyup a", "keydown d", "wait 0.25",
            "keyup d", "key space", "key cmd-k", "key enter")
    anna.until("recording false")
    assert check().count("    note ") == before + 4
    events = [tool("read", kind="region", region=region(t))["events"] for t in ("Synth", "Echo")]
    assert events[0] == events[1] and len(events[0]) == 2, events
    anna.do("click 267,159", "click 267,243 shift", "key ctrl-r")
    edit("Separate the two layers", dict(do="set_strip", track="Synth", pan=-35, volume_db=-10),
         dict(do="set_strip", track="Echo", pan=35, volume_db=-12),
         dict(do="add_effect", track="Echo", effect="Delay"))
    check('slot "Delay"')


def sampler():
    print("7  Slice a pulse, then turn the original into a reversed pickup.")
    record(anna, "Pulse", (9000 * math.sin(math.tau * 220 * i / rate)
                           * math.exp(-(i % 12000) / 2300) for i in range(96000)))
    # Import with an instrument selected to make a fresh audio track.
    edit("Clear the unused demo tracks",
         dict(do="delete_track", tracks=["Strings", "Vocals", "FX"]))
    anna.do("click 267,159", "key enter", "choose Pulse.wav", "key cmd-shift-i", "wait-idle")
    for p in players:
        p.until('region "Pulse"')
    wait_files()
    clip = region("Pulse")
    sliced = edit("Play the hits on keys", dict(do="slice_region", region=clip))
    track, part = sliced["tracks"][0], sliced["regions"][0]
    slot = strip(track)["plug_ins"][0]["id"]
    zones = tool("read", kind="zones", slot=slot)["items"]
    notes = tool("read", kind="region", region=part)["events"]
    assert len(zones) >= 8 and [z["root"] for z in zones] == [n[2] for n in notes]
    edit("Lift into the chorus",
         dict(do="set_strip", track=track, name="Slices", volume_db=-12),
         dict(do="set_region", regions=part, loop_until="9"),
         dict(do="move_regions", regions=clip, to="7"),
         dict(do="set_region", regions=clip, reverse=True, stretch_percent=150, mute=False,
              fade_in_ms=90, fade_out_ms=45))
    check(" reverse", " stretch 1.500", " loops until ", "    zone ")
    wait_files()


def arrangement():
    print("8  Move the band entry after the intro and copy it into the second half.")
    mics = [region(t) for t in ("Drums", "Room", "Snare")]
    edit("Mark eight-bar sections",
         dict(do="set_region", regions=mics, follow_tempo=True),
         dict(do="set_region", regions=mics, loop_until="9"),
         dict(do="set_region", regions=region("Glass"), loop_until="9"),
         dict(do="add_marker", at="2", name="Answer"),
         *[dict(do="add_section", name=n, length="8 bars")
           for n in ("Verse", "Intro", "Lift", "Break", "Bridge", "Turn")])
    check(f'marker {bar} "Answer"')
    # Two sections fit after three zoom steps. Ben drags the intro left.
    ben.do("key enter", "key g", "key cmd-left", "key cmd-left", "key cmd-left", "wait-idle",
           "drag 1060,141 490,141 400", "wait-idle")
    check(f'section 0+{8 * bar} "Intro"', f'marker {9 * bar} "Answer"')
    assert strip("Voice")["regions"][0]["at"] == "9"
    edit("Bring back the verse before the bridge",
         dict(do="copy_sections", sections=["Verse"], before="Bridge"))
    assert check(f'marker {33 * bar} "Answer"').count('    plays ') == 2
    assert [r["at"] for r in strip("Voice")["regions"]] == ["9", "33"]
    edit("One short bar into the coda",
         dict(do="set_signature", at="56", signature="3/4"),
         dict(do="set_signature", at="57", signature="4/4"),
         dict(do="set_section", section="Turn", length="31 beats"),
         dict(do="add_section", name="Coda", length="8 bars"),
         dict(do="add_marker", at="56", name="Three beats"),
         dict(do="write_tempo", changes=[dict(at="1", bpm=120), dict(at="17", bpm=120, bend=.4),
                                         dict(at="33", bpm=132), dict(at="49", bpm=132, bend=-.3),
                                         dict(at="57", bpm=112)]))
    check(f'3/4@{55 * bar}', f'4/4@{56 * bar - bar // 4}', "ramp 0.40", "ramp -0.30")
    assert tool("read", kind="sections")["items"][-1]["at"] == "57"
    check(f'section {56 * bar - bar // 4}+{8 * bar} "Coda"')
    ben.do("key g", "key enter", "wait-idle")


def music():
    print("9  Bass, a silent kick trigger and a MIDI alias in the coda.")
    bass = [["1", "1 bar", "A1", 89], ["2", "1 bar", "F1", 82],
            ["3", "1 bar", "G1", 88], ["4", "1 bar", "E1", 78]]
    glass = region("Glass")
    edit("Carry the pulse to bar 65",
         dict(do="add_track", kind="instrument", name="Sub", instrument="Synth",
              preset="Round Sub Bass"),
         dict(do="add_region", track="Sub", at="1", length="4 bars", notes=bass,
              **{"as": "bass"}),
         dict(do="set_region", regions="bass", loop_until="65"),
         dict(do="add_track", kind="instrument", name="Pad", instrument="Synth",
              preset="Warm Pulse Pad"),
         dict(do="set_strip", track="Pad", volume_db=-14),
         *[dict(do="add_region", track="Pad", at=str(start), relative=True,
                length="4 bars", notes=[["1", "2 bars", ["A2", "C3", "E3"], 66],
                                        ["3", "2 bars", ["G2", "B2", "D3"], 62]])
           for start in (5, 17, 21, 25, 29, 41, 45, 49, 57)],
         dict(do="add_track", kind="instrument", name="Trigger", instrument="Drums",
              preset="Deep Room"),
         dict(do="add_region", track="Trigger", at="1", length="1 bar",
              drums={"kick": "X....x..X....x.."}, **{"as": "pulse"}),
         dict(do="set_region", regions="pulse", loop_until="65"),
         dict(do="set_output", track="Trigger", to="No Output"),
         dict(do="copy_regions", regions=glass, to="57", alias=True, **{"as": "last"}),
         dict(do="set_region", regions="last", loop_until="65"),
         dict(do="change_notes", regions="last", choose={"numbers": [1]}, velocity=104))
    items = strip("Glass")["regions"]
    assert items[-1]["at"] == "57" and items[-1]["loops_until"] == "65"
    for r in (items[0], items[-1]):
        assert tool("read", kind="region", region=r["id"])["events"][0][3] == 104
    check('  No Output', f'loops until {64 * bar - bar // 4}')


def mix():
    print("10  Sends, side chain, filter sweep and three kinds of strip automation.")
    synth = strip("Glass")["plug_ins"][0]["id"]
    edit("Make space for the vocal",
         dict(do="add_track", name="Hall", kind="bus"),
         dict(do="add_effect", track="Hall", effect="Reverb"),
         dict(do="add_send", track="Voice", to="Hall", level_db=-15, tap="pre_fader"),
         dict(do="add_send", track="Sum 1", to="Hall", level_db=-20, tap="post_fader"),
         dict(do="add_effect", track="Sub", effect="Compressor",
              knobs={"Threshold": "-32 dB", "Ratio": "5:1"}, **{"as": "duck"}),
         dict(do="set_effect", slot="duck", side_chain="Trigger"),
         dict(do="write_automation", target={"slot": synth, "knob": "Cutoff"},
              **{"from": "9", "to": "17", "line": ["400 Hz", "2600 Hz"]}),
         dict(do="write_automation", target={"track": "Folder 1", "control": "volume"},
              **{"from": "9", "to": "17", "line": [-18, -6]}),
         dict(do="write_automation", target={"track": "Echo", "control": "pan"},
              **{"from": "9", "to": "11", "line": [-50, 50]}),
         dict(do="write_automation", target={"track": "Sub", "control": "mute"},
              **{"from": "25", "to": "29", "hold": "on"}),
         dict(do="add_effect", track="Stereo Out", effect="Gain", knobs={"Gain": "-4 dB"}),
         dict(do="add_effect", track="Stereo Out", effect="Limiter"))
    assert any(p["target"].get("knob") == "Cutoff" and p["value"] == 400
               for p in tool("read", kind="automation", track="Glass")["items"])
    check("PreFader", "PostFader", 'side chain "Trigger"', 'slot "Limiter"',
          'curve "Volume"', 'curve "Pan"', 'curve "Mute"')
    anna.do("key x", "wait-idle")
    pictures(anna, "mixer")
    anna.do("key x", "wait-idle")
    ben.do("key cmd-a", "key z", "wait-idle", "key g", "key a", "wait-idle")
    pictures(ben, "arrangement")
    ben.do("key a", "key g", "wait-idle")


def same_audio(name, minimum_seconds):
    for p in players:
        p.whole(name)
    # Compare whole interleaved PCM frames in blocks. Reading 64 bars into
    # Python lists of ints would cost over a gigabyte across the two windows.
    with wave.open(str(anna.folder / name)) as a, wave.open(str(ben.folder / name)) as b:
        assert a.getparams() == b.getparams(), (a.getparams(), b.getparams())
        assert a.getparams()[:3] == (2, 3, rate)
        frames = a.getnframes()
        assert frames >= minimum_seconds * rate, frames
        loud = 0
        for start in range(0, frames, rate):
            x, y = a.readframes(rate), b.readframes(rate)
            assert len(x) == 6 * min(rate, frames - start)
            assert len(y) == len(x), (name, start)
            if x != y:
                byte = next(i for i in range(len(x)) if x[i] != y[i])
                raise AssertionError(f"{name} differs at frame {start + byte // 6}, channel {byte // 3 % 2}")
            if any(1 < v < 254 for v in x[2::3]):
                loud += 1
        assert loud >= minimum_seconds // 2 and loud > 0, (name, loud)
        print(f"{name} identical over {frames} stereo frames, {loud} audible seconds")


def export():
    print("11  Export both layers, then print the delay in place.")
    ben.do("key z", "wait-idle")
    for p in players:
        # The first shared sections can reveal the global tracks above the layers.
        if "global Arrangement" in p.state():
            p.do("key g", "wait-idle")
        (p.folder / "stems").mkdir()
        p.do("click 267,159", "click 267,243 shift", "key cmd-e", "wait-idle")
    pictures(ben, "export")
    both("choose stems", "click #audio-ok")
    for p in players:
        p.until("Exported 2 audio files.")
    for name in ("Synth", "Echo"):
        same_audio(f"stems/{name}.wav", 0)
    check()
    anna.do("click 267,243", "key ctrl-cmd-b", "wait-idle", "click #audio-ok")
    anna.until('"Echo_bip" Audio')
    check('"Echo_bip" Audio')
    wait_files()


def bounce():
    print("12  Bounce the complete song in both windows.")
    both("key enter", "key cmd-b", "choose Everything.wav", "click #bounce-ok")
    for p in players:
        deadline = time.monotonic() + 90
        while 'Bounced to “Everything.wav”' not in p.state(deadline):
            if time.monotonic() > deadline:
                raise TimeoutError(p.name)
            time.sleep(.1)
    same_audio("Everything.wav", 120)
    check()


both("size 1440,900", "wait-idle")
with subprocess.Popen([anna.child.args[0], "mcp", "--profile", str(anna.folder / "settings")],
                      cwd=anna.folder, env=dict(os.environ, HOME=str(anna.folder)),
                      stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as client:
    try:
        connect()
        keys()
        microphones()
        vocals()
        stacks()
        layers()
        sampler()
        arrangement()
        music()
        mix()
        export()
        bounce()
    finally:
        client.stdin.close()
        try:
            client.wait(3)
        except subprocess.TimeoutExpired:
            client.kill()
