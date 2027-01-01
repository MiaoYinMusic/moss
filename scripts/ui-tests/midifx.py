"""Two players edit MIDI effects, compare bounces, write the notes and undo."""
import math
import re
import struct


def chord():
    body = b"\0\xff\x03\x04Line"
    # The pedal spans three steps. After Apply they must still be detached.
    body += bytes([0, 176, 64, 127])
    for key in (60, 64, 67):
        body += bytes([0, 144, key, 105])
    body += bytes([72, 176, 64, 0])
    body += b"\x82\x38\x80\x3c\x00"
    for key in (64, 67):
        body += bytes([0, 128, key, 0])
    body += b"\0\xff\x2f\0"
    return struct.pack(">4sIHHH4sI", b"MThd", 6, 0, 1, 48, b"MTrk", len(body)) + body


def tick(file):
    return float((anna.folder / file).read_text().split()[3])


def bounce(name):
    for command in ("key cmd-b", "choose " + name, "click #bounce-ok"):
        together(command, command)
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    left, right, peak, db = compare(name)
    assert 0.01 < peak < 1 and db == -math.inf
    return left, right


def choose_preset(name):
    """In the browser of the window, which takes the keys."""
    return ("click #preset-name", "wait-for #shelf-favorites", "type " + name, "key enter",
            "wait-idle", "key enter", "wait-for #preset-next", "wait-idle")


def midi_number(state, effect, name, default=None):
    _, slot, body = state.partition(f'\n  slot "{effect}" ')
    assert slot, state
    knob = f'    knob "" "{name}" '
    for line in body.splitlines()[1:]:
        if not line.startswith("    "):
            break
        if line.startswith(knob):
            return int(line[len(knob):].removesuffix(" ticks"))
    assert default is not None, state
    return default


together("size 1440,928", "size 1440,928")
(anna.folder / "riff.mid").write_bytes(chord())
anna.do("key enter", "choose riff.mid", "key cmd-i")
expect('"Line" Instrument')
anna.do("wait-idle", "shot start.png")
anna.do("click 300,872", "key enter", 'click "Instrument"', "type Synth", "key enter",
        "wait-idle", "click #effect-close", "click #midi-fx-add", "shot menu.png",
        "type Arpeggiator", "key enter", "wait-idle", *choose_preset("Pendulum"),
        "move 410,158", "shot Arpeggiator.png")
before = expect('slot "Arpeggiator" of "everybody"')
ben.do("click 300,872", "click #midi-fx-slot", "wait-for #pattern")
# Anna draws one line over the first five steps, and Ben has it, too.
anna.do("drag #pattern+-345,-50 #pattern+-161,-10", "wait-idle", "shot drawn.png")
drawn = expect("    fields {4064: ")
ben.do("wait-idle", "shot drawn.png")
steps = re.search(r"    fields \{(.*)\}", drawn)[1].split(", ")
values = [float(step.split(": ")[1]) for step in steps]
assert len(values) == 5 and values == sorted(values, reverse=True) and values[0] > values[4], drawn
anna.do("key cmd-z", "click #effect-close")
assert expect('slot "Arpeggiator" of "everybody"') == before
ben.do("click #knob-3001", "shot rate.png",
       'click "1/8"', "click #effect-close", "double 504,873", "wait-idle",
       "click #roll-pencil", "click 620,763", "click #roll-Q-Strength", "key cmd-a",
       "type 75", "key enter", "move 410,158", "shot notes.png")
after = expect('knob "" "Rate" 1/8')
assert after.count("    note ") > before.count("    note "), after
# Start inside the held chord on both computers.
for command in ("click 614,149", "key space", "wait 0.2", "clock middle.txt",
                "shot middle.png", "key space"):
    together(command, command)
for player in (anna, ben):
    clock = (player.folder / "middle.txt").read_text().split()
    assert clock[-1] == "true" and 4 * 15360 < float(clock[3]) < 8 * 15360, clock
assert after.count("Controller(64)") == 2, after
# Anna rides the volume while both play the held chord. Moving the
# keyboard to another track must leave the arrangement playing.
together("key enter", "key enter")
together("key space", "key space")
anna.do("drag 425,883 415,883 350", "click 300,198")
assert 'selected track Some("Synth")' in anna.state()
for player in (anna, ben):
    assert "transport playing true" in player.state()
together("key space", "key space")
anna.do("click 300,872")
line = next(row for row in agree().splitlines() if '"Line" Instrument' in row)
assert "0.0 dB" not in line, line
original = bounce("shared.wav")

anna.do("key x", "wait-idle", "shot mixer.png", "key x", "click 504,873", "click #region-more",
        "double #Q-Swing", "key cmd-a", "type 60", "key enter", "move 410,158",
        "wait-idle", "shot inspector.png", "click #apply-midi-fx", "wait-idle", "shot applied.png")
written = expect('slot "Arpeggiator" of "everybody" settings none bypassed')
assert written.count("    note ") == 16, written
assert "Controller(64)" not in written, written
# Pendulum climbs two octaves and starts again at the second bar.
for step, key in enumerate((60, 64, 67, 72, 76, 79, 76, 72) * 2):
    assert f"note {step * 7680}+6912 key {key} velocity 105" in written, written
assert original == bounce("written.wav")
anna.do("key cmd-z")
restored = agree()
assert restored.count("    note ") == after.count("    note ")
assert restored.count("Controller(64)") == 2, restored
anna.do("click #region-more")
for effect in ("Chord", "Transposer", "Velocity", "Note Repeater", "Randomizer"):
    anna.do("click #midi-fx-add", "type " + effect, "key enter", "wait-idle")
    if effect == "Chord":
        anna.do(*choose_preset("Slow Harp"), "move 410,158", "shot harp.png",
                'click "Per Key"', "wait-for #store-chord", "click #store-chord")
        expect('knob "" "Mode" Per Key')
        stored = expect("    fields {3460: 60.0, 3461: 64.0, 3462: 67.0, 3463: 71.0, 3464: 74.0, ")
        # C3 is in the middle of the keys, and E3 two keys behind it.
        anna.do("click #keys-below+38,24")
        expect("    fields {3460: 60.0, 3461: 67.0, 3462: 71.0, 3463: 74.0, 3464: 79.0}")
        anna.do("key cmd-z", "wait-idle")
        assert agree() == stored
    elif effect == "Transposer":
        anna.do(*choose_preset("Minor Scale"))
        minor = expect('knob "" "Scale" Minor\n')
        # The first F sharp is 108 points left of center, in the upper part of the lower keyboard.
        anna.do("click #transposer-keys+-108,-14", "wait-idle")
        agree('knob "" "More Scales" Own Notes\n', 'knob "" "Own F♯" On\n')
        anna.do("key cmd-z", "wait-idle")
        assert expect('knob "" "Scale" Minor\n') == minor
    elif effect == "Velocity":
        anna.do(*choose_preset("Softer Touch"))
        gentle = '    knob "" "Curve" −35 %'
        expect(gentle + "\n")
        anna.do("drag #curve #curve+0,-18", "wait-idle")
        changed = agree()
        curve = re.search(r'^    knob "" "Curve" (-?\d+) %$', changed.replace("−", "-"), re.MULTILINE)
        assert curve and int(curve[1]) > -35, changed
    elif effect == "Note Repeater":
        anna.do(*choose_preset("Dotted Echo"))
        dotted = expect('knob "" "Repeats" 4\n')
        anna.do("drag #repeats #repeats+90,0", "wait-idle")
        repeated = agree()
        assert midi_number(repeated, effect, "Repeats") == 5, repeated
        anna.do("key cmd-z", "wait-idle")
        assert agree() == dotted
    elif effect == "Randomizer":
        anna.do(*choose_preset("Piano Hands"))
        piano = expect('knob "" "Human Timing" 12 ticks\n')
        anna.do("drag #human-timing #human-timing+25,0", "wait-idle")
        timed = agree()
        assert midi_number(timed, effect, "Human Timing") > 12, timed
        # The state omits knobs that still have their default value.
        seed = midi_number(timed, effect, "Seed", default=1)
        anna.do("click #die-3053", "wait-idle")
        rolled = agree()
        assert midi_number(rolled, effect, "Seed", default=1) != seed, rolled
        anna.do("key cmd-z", "wait-idle")
        assert agree() == timed
        anna.do("key cmd-z", "wait-idle")
        assert agree() == piano
    anna.do("move 410,158", "shot " + effect.replace(" ", "") + ".png", "click #effect-close")
    expect(f'slot "{effect}" of "everybody"')
anna.do('drag "Chord" "Arpeggiator" 420', "wait-idle", "shot moved.png")
moved = agree()
assert moved.index('slot "Chord"') < moved.index('slot "Arpeggiator"'), moved
for effect in ("Transposer", "Velocity"):
    anna.do("click #midi-fx-add", "type " + effect, "key enter", "wait-idle", "click #effect-close")
anna.do("key x", "wait-idle", "move 410,158", "shot chain.png", "key x",
        'right "Chord"', 'click "No Plug-in"')
assert 'slot "Chord"' not in agree()


# Record MIDI into the second bar after the default one-bar count-in.
anna.do("click 300,872", "click 614,149", "clock start.txt", "key cmd-k")
counting = [f"counting{number}.txt" for number in range(8)]
anna.at_once("key r", *(step for name in counting for step in ("wait 0.2", "clock " + name)))
anna.until("recording true")
anna.do("wait 2.6", "clock recording.txt",
        "keydown a", "wait 0.2", "keyup a", "key space", "key cmd-k")
anna.do("wait-recorded")
anna.until("recording false")
start = tick("start.txt")
places = [min(map(tick, counting)), start, tick("recording.txt")]
assert start > 4 * 15360 and places[0] < start < places[2], places
assert agree().count("    note ") > restored.count("    note ")
