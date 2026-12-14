"""Run with scripts/drive-pair.sh target/mix scripts/drive-mixing.py."""

import math
import re
import wave


def strip(project, name):
    return next(section for section in project.split("\ntrack ")
                if section.split('"')[1] == name)


def points(project):
    line = strip(project, "Drums").split('curve "Volume" ')[1].splitlines()[0]
    return line.split(", ")


def output(project, name):
    route = re.search(r'  output "(.+)"', strip(project, name))
    return route[1] if route else "Stereo Out"


def both(command):
    together(command, command)


def menu(player, target, label, marker=None):
    # Read and Stereo Out are also visible on other strips before the menu opens.
    player.do("click " + target, f'wait-for "{marker or label}"', f'click "{label}"')


def samples(data):
    return [int.from_bytes(data[i:i + 3], "little", signed=True)
            for i in range(0, len(data), 3)]


def compare_bounces():
    paths = [player.folder / "mix.wav" for player in (anna, ben)]
    identical = paths[0].read_bytes() == paths[1].read_bytes()
    with wave.open(str(paths[0])) as a, wave.open(str(paths[1])) as b:
        assert a.getparams() == b.getparams(), (a.getparams(), b.getparams())
        assert a.getsampwidth() == 3 and a.getnchannels() == 2, a.getparams()
        assert a.getnframes() >= a.getframerate()
        peak = error = stereo = 0
        for start in range(0, a.getnframes(), 8192):
            frames = min(8192, a.getnframes() - start)
            left, right = a.readframes(frames), b.readframes(frames)
            assert len(left) == len(right) == frames * 6, "Truncated bounce"
            x, y = samples(left), samples(right)
            if start == 0:
                # The first 20 ms precede the reverb. Check the dry route on both sides.
                for channel in (0, 1):
                    direct = x[channel:2 * (a.getframerate() // 50):2]
                    assert max(map(abs, direct)) > 0.05 * 2**23, "Missing dry signal"
            peak = max(peak, max(map(abs, x)))
            stereo = max(stereo, max(abs(l - r) for l, r in zip(x[::2], x[1::2])))
            error = max(error, max(abs(l - r) for l, r in zip(x, y)))
        db = 20 * math.log10(error / 2**23) if error else -math.inf
        print(f"{a.getnframes()} frames, identical files {identical}, "
              f"peak {peak / 2**23:.4f}, maximum difference {db:.2f} dBFS")
        # The mono tone and the EQ alone would leave the channels identical.
        assert stereo > 0.001 * 2**23, "Missing stereo reverb"
        assert db <= -90, "Bounces differ"


print("Record a 330 Hz tone on Drums")
both("size 1600,960")
both("click 303,243")
anna.do("microphone 330", "key r")
anna.until("recording true")
anna.do("wait 7.6", "key space", "microphone off", "key enter")
for player in (anna, ben):
    player.until(" here Ready")
recording = strip(expect("    file "), "Drums")
assert re.search(r'region .* start 0 length [1-9]', recording), recording

# At 1600 x 960 the mixer starts after the 224 px inspector. Each strip
# is 112 px wide. Drums is second, the buses follow the eight demo tracks.
print("1  Send to a new reverb bus")
both("key x")
menu(anna, "392,597", "New Bus")
send = 'send "Bus 1"'
project = expect('"Bus 1" Bus')
assert send + " −∞ dB PostPan" in strip(project, "Drums")
anna.do("double #send-level", "key cmd-a", "type -12", "key enter")
expect(send + " −12.0 dB PostPan")
menu(anna, "1176,578", "Reverb")
bus = strip(expect('slot "Reverb"'), "Bus 1")
assert '"Dry" 0 %' in bus and '"Wet" 100 %' in bus
ben.do('click "Reverb"')
anna.do("drag #knob-4 #knob-4+0,-16")
damping = 'knob "" "Damping" 50 %'
expect(damping)
ben.do("drag #knob-11 #knob-11+0,32")
wet = 'knob "" "Wet" 80 %'
assert damping in strip(expect(wet), "Bus 1")
ben.do("move 350,400", "shot reverb.png")
both("click #effect-close")

print("2  Turn two EQ bands together")
menu(anna, "392,578", "EQ")
assert 'slot "EQ"' in strip(agree(), "Drums")
ben.do('click "EQ"')
together("drag #knob-302 #knob-302+0,-10 500", "drag #knob-402 #knob-402+0,15 500")
bands = ['knob "Band 3" "Gain" 3 dB', 'knob "Band 4" "Gain" −4.5 dB']
eq = strip(agree(), "Drums")
assert all(band in eq for band in bands), eq
anna.do("move 350,400", "shot eq.png")
both("click #effect-close")

print("3  Ben rides the fader in Touch")
both("key a")
menu(ben, "435,277", "Touch")
ben.do("key enter", "key space")
ben.until("transport playing true")
assert 'mode "Drums" Touch' in ben.state()
assert 'transport playing false' in anna.state()
ben.do("wait 0.2", "drag 425,252 396,252 750", "wait 0.45", "key space")
ride = points(expect('curve "Volume"'))
assert len(ride) >= 3 and len({p.split(" ", 1)[1] for p in ride}) >= 3, ride
assert 'mode "Drums"' not in anna.state()
assert 'mode "Drums" Touch' in ben.state()

print("4  Add three pairs of points to the same curve")
# Bar two starts at x=595. A beat is 30 px or 15360 ticks.
added = []
for i, (ay, by) in enumerate([(260, 275), (262, 268), (257, 268)]):
    x = 625 + i * 60
    together(f"double {x},{ay}", f"double {x + 30},{by}")
    curve = points(agree())
    assert curve[:-2] == ride + added, curve
    assert [int(p.split()[0]) for p in curve[-2:]] == [
        (5 + 2 * i) * 15360, (6 + 2 * i) * 15360
    ], curve
    added.extend(curve[-2:])
anna.do("shot curve.png")

print("5  Delete the bus while the send is held, then undo")
anna.do("right 1176,942", 'wait-for "Delete Track"')
ben.do("down #send-level", "move 430,599")
anna.do('click "Delete Track"')
deleted = agree()
assert '"Bus 1"' not in deleted and 'slot "Reverb"' not in deleted
ben.do("move 430,580", "up 430,580")
assert agree() == deleted
anna.do("key cmd-z")
restored = expect(send)
assert wet in strip(restored, "Bus 1") and damping in restored
assert send + " −12.0 dB" not in restored, "The send never moved before deletion"
assert points(restored) == ride + added

print("6  Ben undoes the level of the send, then his three points, one at a time")
ben.do("key cmd-z")
restored = expect(send + " −12.0 dB PostPan")
assert points(restored) == ride + added
for index in (5, 3, 1):
    ben.do("key cmd-z")
    added.pop(index)
    project = agree()
    assert points(project) == ride + added
    assert project == restored.replace(", ".join(curve), ", ".join(ride + added))

print("7  Race two outputs on Drums")
# Use two dry buses so either route carries the tone as well as the reverb send.
menu(anna, "392,658", "New Bus")
assert output(expect('"Bus 2" Bus'), "Drums") == "Bus 2"
menu(ben, "504,658", "New Bus")
assert output(expect('"Bus 3" Bus'), "Bass") == "Bus 3"
menu(anna, "392,658", "Stereo Out", "New Bus")
assert output(agree(), "Drums") == "Stereo Out"
both("click 392,658")
both('wait-for "New Bus"')
together('click "Bus 2"', 'click "Bus 3"')
winner = output(agree(), "Drums")
assert winner in ("Bus 2", "Bus 3"), winner

print("8  Disconnect, make both halves of a circle and edit the EQ offline")
# While disconnected each menu must allow its half, even on a fast loopback.
anna.until("sharing Connected host true unsent 0")
ben.until("sharing Connected host false unsent 0")
anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
anna.until("sharing not shared")
anna.do("click #share-close")
ben.until("sharing Offline")
together("click 1288,658", "click 1400,658")
both('wait-for "New Bus"')
together('click "Bus 3"', 'click "Bus 2"')
both('click "EQ"')
together("drag #knob-502 #knob-502+0,-10 400", "drag #knob-602 #knob-602+0,10 400")
both("click #effect-close")
anna_gain = 'knob "Band 5" "Gain" 3 dB'
ben_gain = 'knob "Band 6" "Gain" −3 dB'


def routes(state):
    return output(state, "Bus 2"), output(state, "Bus 3")


first, second = anna.state(), ben.state()
assert routes(first) == ("Bus 3", "Stereo Out"), routes(first)
assert routes(second) == ("Stereo Out", "Bus 2"), routes(second)
assert anna_gain in first and ben_gain not in first
assert ben_gain in second and anna_gain not in second
anna.do("click #show-share", "click #share")
anna.until("sharing Connected host true unsent 0")
anna.do("click #share-close")
ben.until("sharing Connected host false unsent 0")
project = agree()
assert routes(project) in (routes(first), routes(second)), routes(project)
assert output(project, "Drums") == winner
assert all(gain in strip(project, "Drums") for gain in bands + [anna_gain, ben_gain])
print(f"Drums to {winner}, outputs of buses 2 and 3 {routes(project)}")

print("9  Automation Off is shared, Solo is personal")
menu(anna, "435,277", "Off for Everybody")
off = expect("  automation off")
assert "  automation off" in strip(off, "Drums") and points(off) == ride + added
both("text off.txt")
for player in (anna, ben):
    controls = (player.folder / "off.txt").read_text(encoding="utf8")
    assert re.search(r'^#automation-slot +"Off" +344 ', controls, re.M), player.name
ben.do("click 303,229", "key s")
assert agree() == off
assert 'solo "Drums"' in ben.state() and 'solo "' not in anna.state()
ben.do("shot solo.png", "key s")
assert 'solo "' not in ben.state() and agree() == off
menu(anna, "435,277", "Read", "Off for Everybody")
assert agree() == project

print("10  Bounce the whole song on both sides")
both("key cmd-b")
both("choose mix.wav")
both("click #bounce-ok")
for player in (anna, ben):
    player.until('Bounced to “mix.wav”')
assert agree() == project
compare_bounces()
