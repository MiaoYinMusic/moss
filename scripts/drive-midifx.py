"""Two players edit one arpeggio, compare bounces, write its notes and undo."""
import math
import struct


def chord():
    body = b"\0\xff\x03\x04Line"
    for key in (60, 64, 67):
        body += bytes([0, 144, key, 105])
    body += b"\x83\x00\x80\x3c\x00"
    for key in (64, 67):
        body += bytes([0, 128, key, 0])
    body += b"\0\xff\x2f\0"
    return struct.pack(">4sIHHH4sI", b"MThd", 6, 0, 1, 48, b"MTrk", len(body)) + body


def bounce(name):
    for command in ("key cmd-b", "choose " + name, "click #bounce-ok"):
        together(command, command)
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    left, right, peak, db = compare(name)
    assert 0.01 < peak < 1 and db == -math.inf
    return left, right


together("size 1440,900", "size 1440,900")
(anna.folder / "riff.mid").write_bytes(chord())
anna.do("key enter", "choose riff.mid", "key cmd-i", "wait-idle", "shot start.png")
expect('"Line" Instrument')
anna.do("click 300,844", "key enter", 'click "Instrument"', "type Synth", "key enter",
        "wait-idle", "click #effect-close", "click #midi-fx-add", "shot menu.png",
        "type Arpeggiator", "key enter", "wait-idle", "click #instrument-presets",
        "click #preset-2", "move 410,130", "shot Arpeggiator.png", "click #effect-close")
before = expect('slot "Arpeggiator" of "everybody"')
ben.do("click 300,844", "click #midi-fx-slot", "click #knob-3001", "shot rate.png",
       'click "1/8"', "click #effect-close", "double 504,845", "wait-idle",
       "click #roll-pencil", "click 620,735", "click #roll-Q-Strength", "key cmd-a",
       "type 75", "key enter", "move 410,130", "shot notes.png")
after = expect('knob "" "Rate" 1/8')
assert after.count("    note ") > before.count("    note "), after
# Start inside the held chord on both computers.
for command in ("click 614,121", "key space", "wait 0.2", "clock middle.txt",
                "shot middle.png", "key space"):
    together(command, command)
for player in (anna, ben):
    clock = (player.folder / "middle.txt").read_text().split()
    assert clock[-1] == "true" and 4 * 15360 < float(clock[3]) < 8 * 15360, clock
original = bounce("shared.wav")

anna.do("key x", "wait-idle", "shot mixer.png", "key x", "click 504,845", "click #region-more",
        "double #Q-Swing", "key cmd-a", "type 60", "key enter", "move 410,130",
        "wait-idle", "shot inspector.png", "click #apply-midi-fx", "wait-idle", "shot applied.png")
written = expect('slot "Arpeggiator" of "everybody" settings none bypassed')
assert written.count("    note ") == 16, written
# Pendulum climbs two octaves and starts again at the second bar.
for step, key in enumerate((60, 64, 67, 72, 76, 79, 76, 72) * 2):
    assert f"note {step * 7680}+6912 key {key} velocity 105" in written, written
assert original == bounce("written.wav")
anna.do("key cmd-z")
assert agree().count("    note ") == after.count("    note ")
anna.do("click #region-more")
for effect in ("Chord", "Transposer", "Velocity", "Note Repeater", "Randomizer"):
    anna.do("click #midi-fx-add", "type " + effect, "key enter", "wait-idle")
    if effect == "Chord":
        anna.do("click #instrument-presets", "click #preset-2", "click #store-chord")
        expect('knob "" "Mode" Per Key')
    anna.do("move 410,130", "shot " + effect.replace(" ", "") + ".png", "click #effect-close")
    expect(f'slot "{effect}" of "everybody"')
anna.do('drag "Chord" "Arpeggiator" 420', "wait-idle", "shot moved.png")
moved = agree()
assert moved.index('slot "Chord"') < moved.index('slot "Arpeggiator"'), moved
for effect in ("Transposer", "Velocity"):
    anna.do("click #midi-fx-add", "type " + effect, "key enter", "wait-idle", "click #effect-close")
anna.do("key x", "wait-idle", "move 410,130", "shot chain.png", "key x",
        'right "Chord"', 'click "No Plug-in"')
assert 'slot "Chord"' not in agree()
