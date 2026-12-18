"""scripts/ui-tests/run-two-windows.sh target/tracks scripts/ui-tests/tracks.py"""

import math
import re
import struct
import wave


def both(command):
    together(command, command)


def order():
    return re.findall(r'^track \d+ "([^"]+)"', agree(), re.M)


def menu(slot, label):
    anna.do("click " + anna.slot(1, slot), f'wait-for "{label}"', f'click "{label}"', "wait-idle")


def bounce(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f'Bounced to “{name}”')
    _, _, peak, db = compare(name)
    assert peak > 0 and db == -math.inf


def notes(project):
    """How many each track with a synthesizer has."""
    tracks = re.split(r"^track \d+ ", project, flags=re.M)
    return [track.count("    note ") for track in tracks if track.startswith('"Synth" ')]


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
anna.do("click 267,243", "click 267,327 shift", "shot selected.png")
anna.until('regions ["Pulse", "Pulse"]')
ben.do("click 267,327")
ben.until('regions ["Pulse"]')
print("1  Mute the pair. Ben renames just the bass.")
ben.do("key shift-enter", "key cmd-a", "type Low")
together("key m", "key enter")
assert expect('"Low" Audio').count(" muted") == 2
anna.do("key m", "key x", "wait-idle")
assert " muted" not in agree()
anna.do("drag 363,740 363,752 300", "shot faders.png")
volumes = re.findall(r'^track \d+ "[^"]*" \w+ ([-.\d]+) dB', agree(), re.M)
assert float(volumes[1]) < 0 and volumes[1] == volumes[2] and float(volumes[3]) == 0

print("2  One output bus, matching colors and two separate effects")
menu("output-slot", "New Bus")
assert agree().count('  output "Bus 1"') == 2
anna.do("right 504,881", 'wait-for "Delete 2 Tracks"', "shot menu.png",
        'click "Track Color…"', 'wait-for "Purple"', 'click "Purple"')
menu("effect-slot", "Gain")
assert agree().count('slot "Gain"') == 2
anna.do("click #effect-close", "move 540,220", "shot routed.png", "key x", "wait-idle")
ben.do("shot other.png")
bounce("mix.wav")

print("3  Move the pair while Ben holds a fader, then delete and undo")
before = order()
ben.do("down 417,352", "move 409,352")
anna.do("drag 267,243 267,533 350", "wait-idle", "shot moved.png")
ben.do("up 409,352")
changed = dict(re.findall(r'^track \d+ "([^"]+)" \w+ ([-.\d]+) dB', agree(), re.M))
assert changed["Drums"] == volumes[1] and float(changed["Low"]) < float(volumes[2])
moved = order()
assert moved != before and moved.index("Low") == moved.index("Drums") + 1, moved
anna.do("key cmd-backspace", "wait-idle", "shot confirm.png", "click #confirm-delete")
assert "Low" not in order() and "Drums" not in order()
anna.do("key cmd-z")
assert order() == moved
ben.do("key cmd-z")
assert "Bass" in order() and "Low" not in order()
anna.do("key cmd-z")
assert order()[:3] == ["Synth", "Drums", "Bass"]
both("wait-idle")
both("shot restored.png")
bounce("restored.wav")

print("4  Export the selected tracks and bounce each in place")
for player in (anna, ben):
    (player.folder / "stems").mkdir()
    player.do("click 267,243", "click 267,327 shift", "key cmd-e",
              "wait-idle", "shot export.png", "choose stems", "click #audio-ok")
for name in ("Drums", "Bass"):
    path = f"stems/{name}.wav"
    for player in (anna, ben):
        for _ in range(200):
            player.do("wait 0.05")
            if (player.folder / path).exists():
                break
    _, _, peak, db = compare(path)
    assert peak > 0 and db == -math.inf
anna.do("key ctrl-cmd-b", "wait-idle", "click #audio-Files-1", "shot place.png",
        "click #audio-ok")
anna.until('"Bass_bip" Audio')
after = expect('"Bass_bip" Audio')
assert '"Drums_bip" Audio' in after and after.count(" muted") == 2
for player in (anna, ben):
    player.files(4)
anna.do("key cmd-z")
assert "_bip" not in agree()

print("5  Arm two instruments at once and record both with one keyboard")
anna.do("key enter", "click 267,159", "click #instrument-slot", "type Synth", "key enter",
        "wait-idle", "click #effect-close")
expect('slot "Synth" of "everybody"')
anna.do("click 267,159", "key cmd-d", "wait-idle",
        "click 267,159", "click 267,243 shift", "key ctrl-r", "shot armed.png")
silent = agree()
assert len(re.findall(r'^track \d+ "Synth" Instrument', silent, re.M)) == 2, silent
anna.do("key cmd-k", "key r")
anna.until("recording true")
anna.do("wait 2.6", "keydown a", "wait 0.2", "keyup a", "key space", "key cmd-k")
anna.until("recording false")
played = agree()
assert notes(played) == [n + 1 for n in notes(silent)], played
ben.do("shot layers.png")
bounce("layers.wav")
anna.do("key cmd-z")
assert agree().count("    note ") == silent.count("    note ")
