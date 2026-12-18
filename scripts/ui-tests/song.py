"""Two people work on a song with notes and a voice. Only Anna has the synthesizer:

scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py

It is Apple's. For another one:

MOSS_INSTRUMENT="Some Instrument" MOSS_DRIVE_PLUGINS_ANNA=... scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
"""

import math
import os
import struct
import wave

INSTRUMENT = os.getenv("MOSS_INSTRUMENT", "DLSMusicDevice")
BEAT = 15_360


def both(command):
    together(command, command)


def strip(state, name):
    project = state.partition("\ntransport ")[0]
    return next(section for section in project.split("\ntrack ")
                if section.split('"')[1] == name)


def lines(text, kind):
    start = f"    {kind} "
    return [line[len(start):] for line in text.splitlines() if line.startswith(start)]


def heard(player, name):
    """Wait until this computer plays the newest sound of every region of the track."""
    # A plug-in has to start, and renders wait for some seconds of rest.
    for _ in range(600):
        found = lines(strip(player.state(), name), "sound here")
        if found and all(line in ("Some(UpToDate)", "None") for line in found):
            return
    raise AssertionError(f"{player.name} hears {found} of {name}")


def bounce(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    return compare(name, may_ring=True,
                   remark=" “Bass Line”: No instrument. Add one to hear the notes.")


def loudness(player, name):
    """The level of each fifth of a second."""
    with wave.open(str(player.folder / name)) as file:
        data = file.readframes(file.getnframes())
    left = [int.from_bytes(data[i:i + 3], "little", signed=True) / 2**23
            for i in range(0, len(data), 6)]
    return [math.sqrt(sum(x * x for x in left[i:i + 9600]) / 9600)
            for i in range(0, len(left), 9600)]


def riff():
    """A lead with a bend and a pedal, and a bass, at 100 bpm."""
    def track(name, *events):
        body, last = b"\x00\xff\x03" + bytes([len(name)]) + name.encode(), 0
        for at, *event in sorted(events, key=lambda event: event[0]):
            body += bytes([at - last]) + bytes(event)
            last = at
        body += b"\x00\xff\x2f\x00"
        return b"MTrk" + struct.pack(">I", len(body)) + body

    conductor = b"\x00\xff\x51\x03" + (600_000).to_bytes(3, "big") + b"\x00\xff\x2f\x00"
    lead = track("Lead", (0, 0xB0, 64, 127), (0, 0x90, 60, 100), (24, 0xE0, 0, 0x50),
                 (48, 0xE0, 0, 0x40), (48, 0x80, 60, 0), (48, 0x90, 67, 90),
                 (96, 0x80, 67, 0), (96, 0xB0, 64, 0))
    bass = track("Bass Line", (0, 0x91, 36, 110), (96, 0x81, 36, 0))
    return (b"MThd" + struct.pack(">IHHH", 6, 1, 3, 48)
            + b"MTrk" + struct.pack(">I", len(conductor)) + conductor + lead + bass)


print("1  Anna imports a MIDI file")
both("size 1600,960")
(anna.folder / "riff.mid").write_bytes(riff())
anna.do("key enter", "choose riff.mid", "key cmd-i")
project = expect('"Bass Line" Instrument')
assert "\ntempo 100 " in project, project
lead = strip(project, "Lead")
assert lines(lead, "note") == [f"0+{BEAT} key 60 velocity 100", f"{BEAT}+{BEAT} key 67 velocity 90"]
assert [line.split()[:2] for line in lines(lead, "control")] == [
    ["0", "Controller(64)"], [str(BEAT // 2), "PitchBend"], [str(BEAT), "PitchBend"],
    [str(2 * BEAT), "Controller(64)"]], lead
assert len(lines(strip(project, "Bass Line"), "note")) == 1
ben.do("shot imported.png")

print("2  Both export it again, the same file")
both("key cmd-a")
both("choose again.mid")
both("key alt-cmd-e")
for player in (anna, ben):
    for _ in range(100):
        player.do("wait 0.05")
        if (player.folder / "again.mid").exists():
            break
written = [(player.folder / "again.mid").read_bytes() for player in (anna, ben)]
assert written[0] == written[1] and written[0].startswith(b"MThd"), "Different files"
# The lead in 960 parts of a beat: time, event, time, event...
assert bytes.fromhex("00 B0407F 00 903C64 8360 E00050 8360 803C00 00 E00040 00 90435A"
                     "8740 804300 00 B04000") in written[0], written[0].hex()

print("3  Anna gives the lead a synthesizer that Ben does not have")
# At 1600 x 960 the tracks begin at 130 and are 84 high. Lead is the ninth.
LEAD, VOCALS = "300,844", "300,676"
# The list can still be filling.
anna.do("click " + LEAD, "key enter", 'click "Instrument"', "wait 8",
        "type " + INSTRUMENT, "wait-idle", "key enter")
slot = f'slot "{INSTRUMENT}" of "Demo"'
expect(slot)
anna.until("here Ready, window open")
assert '    here SomebodyElses("Demo")' in strip(ben.state(), "Lead"), "Ben has it, too"
heard(ben, "Lead")
together("click " + LEAD, "click " + LEAD)
straight, _, peak, db = bounce("lead.wav")
assert peak > 0.01, "Silence"
assert db <= -50, "Ben hears something else"

print("4  She draws a longer bend over it, and Ben hears that")
# The region begins where the tracks area does, and shows up in the Piano Roll.
anna.do("double 490,860", "wait-idle", "click #roll-strip", "wait-idle",
        "click #roll-show-pitch-bend", "wait-idle", "click #roll-pencil",
        "drag #roll-strip+90,30 #roll-strip+260,10", "click #roll-pointer", "wait-idle",
        "shot bend.png", "key p", "key enter")
project = agree()
bends = [line for line in lines(strip(project, "Lead"), "control") if "PitchBend" in line]
assert len(bends) > 3, bends
heard(ben, "Lead")
together("click " + LEAD, "click " + LEAD)
bent, _, peak, db = bounce("bend.wav")
assert peak > 0.01 and db <= -50, "Ben hears something else"
assert max(abs(a - b) for a, b in zip(straight, bent)) > 0.02 * 2**23, "The bend does nothing"

print("5  She plays, with a bend and the pedal, and sings at the same time")
anna.do("click 359,688", "microphone 330", "key enter", "key .", "key .", "key cmd-k", "key r")
anna.until("recording true")
ben.until('recording ["Lead", "Vocals"]')
anna.do("wait 3", "keydown tab", "keydown a", "wait 0.4", "keydown 2", "wait 0.3", "keyup 2",
        "wait 0.3", "keyup a", "keydown g", "wait 0.4", "keyup g", "keyup tab", "wait 0.6",
        "shot playing.png")
ben.do("shot watching.png")
anna.do("key space", "microphone off", "key cmd-k", "key enter")
anna.until("recording false")
project = agree()
lead = strip(project, "Lead")
take = lead.split('  region ')[2]
assert len(lines(take, "note")) == 2, take
kinds = {line.split()[1] for line in lines(take, "control")}
assert {"PitchBend", "Controller(64)"} <= kinds, take
assert "    file " in strip(project, "Vocals")
heard(ben, "Lead")
heard(ben, "Vocals")
bounce("both.wav")
# The oscillators run freely. In the mix of Anna they have done so since the first bar, in
# what Ben has since the beginning of the region. So only the levels are the same there.
levels = [loudness(player, "both.wav") for player in (anna, ben)]
for at, (x, y) in enumerate(zip(*levels)):
    assert abs(x - y) < 0.3 * max(x, y) + 0.001, f"At {at / 5} s: {x:.3f} and {y:.3f}"
# The voice alone has a level of 0.18. The notes of the file come before it.
assert sum(x > 0.1 for x in levels[0]) >= 10, "Too little of the voice"
assert max(levels[0][:10]) > 0.01, "Too little of the synthesizer"
anna.do("click " + VOCALS, "key m")
expect('"Vocals" Audio 0.0 dB pan 0.00 muted')
bounce("keys.wav")
# The notes of the file end after 1.2 s, and the take begins with bar 3.
for player in (anna, ben):
    assert max(loudness(player, "keys.wav")[24:], default=0) > 0.01, "The take is silent"
anna.do("key m")
assert " muted" not in agree()
anna.do("key cmd-z")
project = agree()
assert "    file " not in project and len(strip(project, "Lead").split("  region ")) == 2, project
anna.do("key cmd-shift-z")
assert "    file " in agree()
