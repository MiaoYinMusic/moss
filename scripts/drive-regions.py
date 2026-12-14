"""scripts/drive-pair.sh target/regions scripts/drive-regions.py"""

import math
import struct
import wave


def make_tone(path):
    with wave.open(str(path), "wb") as sound:
        sound.setparams((2, 2, 48000, 0, 'NONE', ''))
        data = bytearray()
        for i in range(4 * 48000):
            x = i / 48000
            a = 2000 + 2000 * x
            data.extend(struct.pack("<hh", int(a * math.sin(math.tau * 330 * x)),
                                    int(a * math.sin(math.tau * 440 * x))))
        sound.writeframes(data)


def bounce(name):
    together("key cmd-b", "key cmd-b")
    together("choose " + name, "choose " + name)
    together("click #bounce-ok", "click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    left, _, peak, db = compare(name)
    assert db <= -90 and peak > 0.05
    return left


together("size 1600,960", "size 1600,960")
make_tone(anna.folder / "Tone.wav")
anna.do("click 303,243", "choose Tone.wav", "key cmd-shift-i")
for player in (anna, ben):
    player.until(" here Ready")

print("1  Anna copies into the tail and crosses the overlap")
anna.do("click #menu-drag", 'click "X-Fade"', "drag 590,261 750,261 alt", "shot cross.png")
expect("EqP 1500.0/0")
before = bounce("cross.wav")

print("2  Ben normalizes the first region")
ben.do("click 560,260", "key ctrl-alt-g", "shot normalize.png", "click #audio-ok")
ben.until("gain 10.")
expect("gain 10.")
normalized = bounce("gain.wav")
assert max(normalized) > 2 * max(before)

print("3  Anna reverses the first region")
anna.do("click 560,260", "click #region-more", "click #region-reverse", "shot reverse.png")
expect(" reverse")
backwards = bounce("reverse.wav")
assert max(backwards[:4800]) > 2 * max(normalized[:4800])

print("4  Ben stretches the copy with Option at its right edge")
ben.do("click 765,260", "drag 861,284 963,284 alt", "shot stretch.png")
expect("stretch 1.")
longer = bounce("stretch.wav")
assert len(longer) > len(backwards)

# Check the independent controls too. The right half of the cross belongs to
# the first region. Setting Stretch to 100 restores the copy's source window.
anna.do("drag 689,264 689,252", "shot curve.png")
expect("EqP 1500.0/24")
anna.do("click 689,264 ctrl", 'wait-for "Remove Fade"', 'click "Remove Fade"')
assert "EqP 1500." not in agree()
ben.do("double #Stretch", "wait-idle", "key cmd-a", "type 100", "key enter")
assert "stretch 1." not in agree()
