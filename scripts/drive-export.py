"""Two people export tracks and bounce them in place:

scripts/drive-pair.sh target/export scripts/drive-export.py
"""

import math
import re
import wave


def both(command):
    together(command, command)


def names(project):
    return re.findall(r'^track \d+ "(.*?)"', project, re.M)


def strip(project, name):
    """Everything about a track but its number."""
    return next(section.partition(" ")[2] for section in project.split("\ntrack ")
                if section.split('"')[1] == name)


def mix(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    _, _, peak, db = compare(name)
    assert peak > 0.05 and db <= -90, "The two hear different things"


def samples(path):
    with wave.open(str(path)) as file:
        data = file.readframes(file.getnframes())
    return [int.from_bytes(data[i:i + 3], "little", signed=True) / 2**23
            for i in range(0, len(data), 3)]


def same_sound(player, one, other):
    """A song that ends in an effect stops a little later or earlier."""
    a, b = (samples(player.folder / name) for name in (one, other))
    length = min(len(a), len(b))
    error = max(abs(x - y) for x, y in zip(a, b))
    rest = max(map(abs, a[length:] + b[length:]), default=0)
    print(f"{player.name}: {one} and {other} differ by {20 * math.log10(error or 1e-9):.1f} dBFS")
    assert error < 0.0005 and rest < 0.005, (error, rest)


print("1  Anna records a tone and puts a reverb on it")
both("size 1600,960")
both("click 303,243")
anna.do("microphone 330", "key r")
anna.until("recording true")
anna.do("wait 3.4", "key space", "microphone off", "key enter")
for player in (anna, ben):
    player.until(" here Ready")
# The slider is in the header of the track. In the mixer Drums is the second strip of 112 px.
both("key x")
anna.do("click " + anna.slot(1, "effect-slot"), 'wait-for "Reverb"', 'click "Reverb"', "click #effect-close",
        "drag 425,267 415,267")
project = expect('slot "Reverb"')
assert "0.0 dB" not in strip(project, "Drums").splitlines()[0], "The fader did not move"
mix("before.wav")

print("2  Both export the track, the same file")
for player in (anna, ben):
    (player.folder / "stems").mkdir()
both("key cmd-e")
both("choose stems")
both("click #audio-ok")
for player in (anna, ben):
    for _ in range(200):
        player.do("wait 0.05")
        if (player.folder / "stems/Drums.wav").exists():
            break
_, _, peak, db = compare("stems/Drums.wav")
assert peak > 0.05 and db <= -90, "The files differ"
assert agree() == project

print("3  Anna bounces it in place while Ben turns the bass down")
anna.do("key ctrl-cmd-b", 'wait-for "Restore Defaults"', "shot dialog.png")
together("click #audio-ok", "drag 425,351 405,351 300")
anna.until('"Drums_bip" Audio')
after = expect('"Drums_bip" Audio')
assert "0.0 dB" not in strip(after, "Bass").splitlines()[0], "Where is the change of Ben?"
fader = re.compile(r" Audio (\S+ dB) ")
assert fader.search(strip(after, "Drums"))[1] == fader.search(strip(after, "Drums_bip"))[1]
assert "muted" in strip(after, "Drums") and 'slot "Reverb"' not in strip(after, "Drums_bip")
for _ in range(200):
    if "here Ready" in strip(ben.state(), "Drums_bip"):
        break
    ben.do("wait 0.05")
mix("after.wav")
for player in (anna, ben):
    same_sound(player, "before.wav", "after.wav")
ben.do("shot bounced.png")

print("4  Anna takes it back, and what Ben did stays")
anna.do("key cmd-z")
project = agree()
assert "Drums_bip" not in project and "muted" not in strip(project, "Drums")
assert strip(project, "Bass") == strip(after, "Bass")

print("5  Ben replaces the track by its sound")
ben.do("key ctrl-cmd-b", 'wait-for "Restore Defaults"', 'click "Replace"',
       "click #audio-ok")
ben.until('"Drums_bip" Audio')
project = expect('"Drums_bip" Audio')
assert "Drums" not in names(project), names(project)
anna.until("here Ready")
mix("replaced.wav")
for player in (anna, ben):
    same_sound(player, "before.wav", "replaced.wav")
