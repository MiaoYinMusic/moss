"""scripts/ui-tests/run-two-windows.sh target/flexpitch scripts/ui-tests/flexpitch.py"""

import math
import struct
import time
import wave


def solo(path):
    # A short melody with a little vibrato, a breath between notes and a
    # different level on each attack. No device or installed voice required.
    data = bytearray()
    phase = 0
    for i, key in enumerate([60.21, 62.12, 64.36, 67.10, 65.15, 64.18, 62.27, 60.12]):
        for frame in range(24000):
            t = frame / 48000
            cents = 24 * math.sin(math.tau * 5 * t) - 40 * math.exp(-30 * t)
            phase += math.tau * 440 * 2 ** ((key + cents / 100 - 69) / 12) / 48000
            envelope = max(0, min(1, 45 * (t - .035), 30 * (.46 - t)))
            tone = sum(math.sin(k * phase) / k for k in range(1, 5))
            x = int((7000 + 650 * i) * envelope * tone)
            data.extend(struct.pack("<hh", x, x))
    with wave.open(str(path), "wb") as f:
        f.setparams((2, 2, 48000, 0, "NONE", ""))
        f.writeframes(data)


together("size 1600,960", "size 1600,960")
solo(anna.folder / "Solo.wav")
anna.do("click 303,243", "choose Solo.wav", "key cmd-shift-i")
for player in (anna, ben):
    player.files()
    player.do("click 560,260", "key e", "wait-idle")

anna.do("click #audio-mode", 'click "Flex Pitch"')
for player in (anna, ben):
    player.until("here pitch notes 8")
    player.do("click #pitch-note-2", "shot editor.png", "text editor.txt")

print("Edit pitch and gain on the same note")
together("drag #pitch-note-2 #pitch-note-2+0,-25", "drag #pitch-2-Gain #pitch-2-Gain+0,15")
state = expect("gain -30 formant")
assert "shift 100 drift" in state, state
ben.do("shot handles.png")
anna.do("key cmd-z")
assert "shift 0 drift" in expect("gain -30 formant")

print("Fine pitch, other handles, and Option-click reset")
anna.do("drag #pitch-note-2 #pitch-note-2+0,-17 alt-shift")
expect("shift 17 drift")
anna.do("click #pitch-2-Fine alt")
expect("shift 0 drift")
for handle, changed, reset in [
    ("In", "drift 20 0", "drift 0 0"),
    ("Out", "drift 0 20", "drift 0 0"),
    ("Vibrato", "vibrato 120", "vibrato 100"),
    ("Formant", "formant 50", "formant 0"),
]:
    target = f"#pitch-2-{handle}"
    anna.do(f"drag {target} {target}+0,-10")
    expect(changed)
    anna.do(f"click {target} alt")
    expect(reset)
anna.do("key alt-up")
expect("shift 100 drift")
anna.do("key alt-down")
expect("shift 0 drift")

def note_bounds(player, index=2):
    player.do(f"wait-for #pitch-note-{index}", "wait-idle", "text position.txt")
    lines = (player.folder / "position.txt").read_text().splitlines()
    row = next(line for line in lines if line.startswith(f"#pitch-note-{index} "))
    return [float(x) for x in row.split()[-4:]]


print("Move and shorten with Flex markers")
anna.do("click #audio-snap")
x, y, width, height = note_bounds(anna)
anna.do("drag #pitch-note-2 #pitch-note-2+7,0")
agree()
for player in (anna, ben):
    moved = note_bounds(player)
    assert abs(moved[0] - x - 7) < 1 and abs(moved[2] - width) < 1, moved
anna.do("key cmd-z", "wait-idle")
edge = f"{round(x + width - 2)},{round(y + height / 2)}"
left = f"{round(x + width - 12)},{round(y + height / 2)}"
anna.do(f"drag {edge} {left}")
short = note_bounds(anna)
assert abs(short[0] - x) < 1 and abs(short[2] - width + 10) < 1, short
anna.do("shot shortened.png", "key cmd-z", "click #audio-snap")
agree()

print("Split, join, quantize and convert")
anna.do("click #pitch-scissors", "click #pitch-note-2", "click #pitch-scissors")
anna.until("here pitch notes 9")
anna.do("click #pitch-note-2", "click #pitch-note-3 shift", "key cmd-j")
anna.until("here pitch notes 8")
anna.do("key cmd-a", "click #pitch-scale", 'click "Major"', "click #pitch-apply",
        "shot corrected.png", "right #pitch-note-2",
        'wait-for "Set Vibrato to 0"', "text menu.txt", "shot menu.png",
        'click "Create MIDI Track from Flex Pitch Data"')
expect(" velocity ")
anna.do("shot extracted.png", "key cmd-z")
assert " velocity " not in agree()

print("Transpose and Fine Tune in the region inspector")
anna.do("double #Transpose", "wait-idle", "key cmd-a", "type 2", "key enter")
expect("transpose 2 fine 0")
anna.do("double 148,192", "wait-idle", "key cmd-a", "type -15", "key enter")
expect("transpose 2 fine -15")


def pitches():
    return [line.split() for line in agree().splitlines() if line.startswith("    pitch ")]


print("Fine Pitch moves each correction by the same amount")
before = pitches()
anna.do("click #pitch-note-0", "key cmd-a", "wait-idle",
        "drag #pitch-0-Fine #pitch-0-Fine+0,-5")
after = pitches()
assert len(after) == len(before) == 8
assert all(int(b[5]) == int(a[5]) + 5 for a, b in zip(before, after)), after
anna.do("key cmd-z")
assert pitches() == before

print("Cut and paste the corrected region")
anna.do("click 560,260", "key cmd-x")
assert 'region "Solo"' not in agree()
anna.do("key cmd-v", "wait-idle")
expect("transpose 2 fine -15")
assert pitches() == before

print("Hold the trim point and move the first note")
anna.do("click #snap", "drag 479,284 493,284", "click #snap", "wait-idle")
trimmed = agree()
region = next(line for line in trimmed.splitlines() if 'region "Solo"' in line)
source_tick = int(region.split(" source ")[1].split("..")[0])
first, last = map(int, before[0][1].split(".."))
assert first < source_tick * 24000 / 15360 < last, region
anna.do("click #audio-snap", "click #pitch-note-0")
x, y, width, height = note_bounds(anna, 0)
anna.do("drag #pitch-note-0 #pitch-note-0+7,0")
moved = note_bounds(anna, 0)
assert abs(moved[0] - x) < 1 and abs(moved[2] - width - 7) < 1, moved
agree()
deadline = time.monotonic() + 20
while time.monotonic() < deadline:
    remote = note_bounds(ben, 0)
    if abs(remote[2] - moved[2]) < 1:
        break
    ben.do("wait 0.05")
else:
    raise AssertionError((remote, moved))
anna.do("key cmd-z", "key cmd-z", "click #audio-snap", "wait-idle")
expect('region "Solo" start 0 ')
assert pitches() == before

anna.do("shot inspector.png", "drag #zoom-vertical #zoom-vertical+30,0",
        "wait-idle", "shot tracks.png")

print("Edit the third note in a tall track")
before = pitches()
assert len(before) == 8
assert all((int(n[3]) + int(n[5])) % 100 == 0 for n in before)
anna.do("drag 550,416 550,404")
after = pitches()
assert int(after[2][5]) == int(before[2][5]) + 100, after
anna.do("key cmd-z")
assert pitches() == before

print("Compare the two mixes")
together("key cmd-b", "key cmd-b")
together("choose pitch.wav", "choose pitch.wav")
together("click #bounce-ok", "click #bounce-ok")
for player in (anna, ben):
    player.until("Bounced to “pitch.wav”")
_, _, peak, difference = compare("pitch.wav")
assert difference == -math.inf and peak > .05
