"""scripts/ui-tests/run-two-windows.sh target/chain scripts/ui-tests/chain.py"""

import math
import re
import struct
import wave


def both(command):
    together(command, command)


def make_tone(name, kick):
    with wave.open(str(anna.folder / name), "wb") as sound:
        sound.setparams((2, 2, 48000, 0, "NONE", ""))
        data = bytearray()
        for i in range(96000):
            t = i / 48000
            if kick:
                pulse = t % 0.5
                sample = 27000 * math.sin(math.tau * 65 * pulse) if pulse < 0.14 else 0
            else:
                sample = 4000 * math.sin(math.tau * 110 * t)
            data.extend(struct.pack("<hh", int(sample), int(sample)))
        sound.writeframes(data)


def bounce(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    left, _, peak, db = compare(name)
    assert peak > 0.05 and db == -math.inf
    return left


def peak(samples, start, end):
    return max(map(abs, samples[round(start * 48000):round(end * 48000)]))


def connect(player):
    player.do("click #side-chain", 'wait-for "None"', 'click "Drums"', "wait-idle")
    expect('side chain "Drums"')


both("size 1600,988")
make_tone("Kick.wav", True)
make_tone("Bass.wav", False)
anna.do("click 303,271", "choose Kick.wav", "key cmd-shift-i", "wait-idle",
        "click 303,355", "choose Bass.wav", "key cmd-shift-i", "wait-idle")
for player in (anna, ben):
    player.files(2)
agree()
both("key x")
anna.do("wait-idle", "shot before.png", "click " + anna.slot(1, "output-slot"),
        'wait-for "No Output"', "shot menu.png", 'click "No Output"')
expect("  No Output")
dry = bounce("dry.wav")
assert abs(peak(dry, 0, 2) / 256 - 4000) < 2

anna.do("click " + anna.slot(2, "effect-slot"), 'wait-for "Compressor"', 'click "Compressor"', "wait-idle")
connect(anna)
anna.do("move 350,428", "shot compressor.png", "click #effect-close")
ducked = bounce("ducked.wav")
assert peak(ducked, .08, .13) < .6 * peak(dry, .08, .13)
assert peak(ducked, .4, .49) > peak(ducked, .08, .13)
for player in (anna, ben):
    player.do("click 303,355", "key s", "wait-idle")
    player.until('solo "Bass"')
    player.do("shot solo.png")
assert ducked == bounce("solo.wav")
both("key s")

ben.do("click " + ben.slot(2, "effect-slot", 1), 'wait-for "Gate"', 'click "Gate"', "wait-idle")
ben.do("wait-for #gate-0")
connect(ben)
ben.do("move 350,428", "shot gate.png", "click #effect-close")
gated = bounce("gate.wav")
assert peak(gated, .04, .1) > 0.9 * peak(ducked, .04, .1)
assert peak(gated, .44, .49) < 0.15 * peak(ducked, .44, .49)

# What Ben turns is in Anna's window at once.
for player in (anna, ben):
    player.do("click " + player.slot(2, "effect-slot", 1), "wait-for #gate-0")
ben.do("drag #gate-0 #gate-0+0,20", "wait-idle", "text gate.txt")
threshold = re.search(r'^#knob-0\s+"([^"]*)"', (ben.folder / "gate.txt").read_text(), re.M)[1]
assert threshold not in ("", "Threshold −40 dB"), threshold
anna.do(f'wait-for #knob-0 "{threshold}"')
both("click #effect-close")
