"""scripts/ui-tests/run-two-windows.sh target/regions scripts/ui-tests/regions.py"""

import math
import os
import re
import subprocess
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


def bounce(name, **options):
    together("key cmd-b", "key cmd-b")
    together("choose " + name, "choose " + name)
    together("click #bounce-ok", "click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    left, _, peak, db = compare(name, **options)
    assert db == -math.inf and peak > 0.05
    assert (anna.folder / name).read_bytes() == (ben.folder / name).read_bytes()
    return left


together("size 1600,960", "size 1600,960")
make_tone(anna.folder / "Tone.wav")
anna.do("click 303,243", "choose Tone.wav", "key cmd-shift-i")
for player in (anna, ben):
    player.files()

print("1  Anna copies into the tail and crosses the overlap")
anna.do("click #menu-drag", 'click "X-Fade"', "drag 590,261 750,261 alt", "shot cross.png")
expect("EqP 1500.0/0")
before = bounce("cross.wav")

print("14  One file per region keeps both sides of the crossing")
anna.do("click 560,260", "click 765,260 shift", "key ctrl-b",
        'wait-for "Per Region"', 'click "Per Region"', "click #audio-ok")
anna.until('_bip" Audio')
project = expect('_bip" Audio')
assert project.count('_bip" Audio') == 2, project
ben.until('_bip" Audio')
for player in (anna, ben):
    player.files(4)
separate = bounce("separate.wav")
assert len(before) == len(separate)
assert max(abs(a - b) for a, b in zip(before, separate)) < 10
anna.do("key cmd-z")
assert "_bip" not in agree()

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
expect("EqP 1500.0/-24")
anna.do("click 689,264 ctrl", 'wait-for "Remove Fade"', 'click "Remove Fade"')
assert "EqP 1500." not in agree()
ben.do("double #Stretch", "wait-idle", "key cmd-a", "type 100", "key enter")
assert "stretch 1." not in agree()

print("8  Move and trim a reversed recording while disconnected")
anna.until("sharing Connected host true unsent 0")
ben.until("sharing Connected host false unsent 0")
anna.do("key escape", "click #show-share", 'wait-for "Stop Sharing…"',
        "click #stop-sharing", "click #confirm-stop")
anna.until("sharing not shared")
anna.do("click #share-close")
ben.until("sharing Offline")


def reversed_window(state):
    line = next(line for line in state.splitlines() if "  region " in line and " reverse" in line)
    return tuple(map(int, re.search(r"start (\d+) length (\d+) source (\d+)\.\.(\d+)", line).groups()))


original = reversed_window(ben.state())
together("drag 560,260 1072,260", "drag 666,284 636,284")
moved = reversed_window(anna.state())
trimmed = reversed_window(ben.state())
assert moved[0] > original[0] and moved[1:] == original[1:]
assert trimmed[1] < original[1] and trimmed[2] > original[2]
anna.do("click #show-share", "click #share")
anna.until("sharing Connected host true unsent 0")
anna.do("click #share-close")
ben.until("sharing Connected host false unsent 0")
assert reversed_window(agree()) == (moved[0], *trimmed[1:])
bounce("move-trim.wav")
ben.do("key cmd-z")
assert reversed_window(agree()) == moved
anna.do("key cmd-z")
assert reversed_window(agree()) == original
anna.do("key cmd-z")
expect("EqP 1500.")
dry = bounce("restored.wav")

print("17  A changed effect keeps its last print over the reversed crossing")
# Feed the invitation privately to the offline test host. Neither window
# loads any plug-in. The owner leaves after changing its gain knob.
anna.until("sharing Connected host true unsent 0")
# The python3 of macOS names an SDK that the linker of Xcode need not know.
env = {k: v for k, v in os.environ.items() if k not in ("SDKROOT", "CPATH", "LIBRARY_PATH")}
# The same choice of crates as in test-all.sh, so that nothing is compiled twice.
subprocess.run(["cargo", "test", "--offline", "--workspace", "--exclude", "moss-plugin-host",
                "--features", "moss/drive", "--test", "track_renders",
                "drive_region_print_owner", "--", "--ignored", "--exact"],
               input=anna._invite + "\n", text=True, check=True, env=env)
for player in (anna, ben):
    player.sounds("Older", 2)
expect('slot "Fake Gain"')
wet = bounce("older.wav", remark=" Not with the last edits, .*: “Tone”.")
assert abs(max(wet) / max(dry) - 127 / 255) < 0.005
