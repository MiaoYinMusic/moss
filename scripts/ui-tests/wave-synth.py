"""The window of the Wave Synth. Anna shapes a sound in it, and Ben looks at every page in Chinese.
Then both work on one sound at the same time:

scripts/ui-tests/run-two-windows.sh target/wave-synth scripts/ui-tests/wave-synth.py
"""

import re
import struct

PAGES = ["Osc-A", "Osc-B", "Sub-Noise", "Filter", "Voices", "Env-1", "Env-2", "Env-3",
         "LFO-1", "LFO-2", "LFO-3", "LFO-4", "Effects", "Matrix"]
SONG = anna.folder / "Song.moss"


def points(player):
    """The middle of each point of the LFO that is open, from left to right."""
    player.do("wait-idle", "text texts.txt")
    texts = (player.folder / "texts.txt").read_text(encoding="utf8")
    found = re.findall(r'^#point-\d+\s+".*" ([-\d.]+) ([-\d.]+) ([\d.]+) ([\d.]+)', texts, re.M)
    boxes = [list(map(float, box)) for box in found]
    return sorted((left + width / 2, top + height / 2) for left, top, width, height in boxes)


def switches():
    return re.findall(r'^    knob "LFO 1" "Point \d+ On" On$', agree(), re.M)


def chord():
    """A MIDI file with a chord of three keys for four bars."""
    keys = (52, 55, 59)
    body = b"\0\xff\x03\x04Lead" + b"".join(bytes([0, 144, key, 100]) for key in keys)
    # 16 beats of 48 parts. Each byte has 7 bits of the number.
    body += b"".join(bytes([0x86, 0, 128, key, 0]) if key == 52 else bytes([0, 128, key, 0])
                     for key in keys)
    body += b"\0\xff\x2f\0"
    return struct.pack(">4sIHHH4sI", b"MThd", 6, 0, 1, 48, b"MTrk", len(body)) + body


print("1  Anna opens the window from the strip.")
together("size 1440,928", "size 1440,928")
(anna.folder / "Lead.mid").write_bytes(chord())
anna.do("key enter", "choose Lead.mid", "key cmd-i", "wait-idle")
expect('"Lead" Instrument')
anna.do("click 300,872", 'click "Instrument"', "type Wave Synth", "key enter")
expect('slot "Wave Synth" of "everybody"')
anna.do("wait-for #wave-Osc-A", "wait-idle", "shot 1-sound.png")

print("2  She takes another table and turns its position in the picture.")
anna.do("click #wave-Osc-A", "wait-for #knob-4101", "click #knob-4101", "wait-for #wavetable-0",
        "wait-idle", "shot 2-tables.png", "key right", "key down", "key enter",
        "wait-gone #wavetable-0")
expect('knob "Osc A" "Table"')
anna.do("drag #table-0 #table-0+0,-60", "wait-idle", "shot 3-osc.png")
expect('knob "Osc A" "Position"')

print("3  The filter, with an envelope beside it.")
anna.do("click #wave-Filter", "wait-for #knob-4200", "click #knob-4200",
        "drag #filter-curve #filter-curve+-150,-20")
expect('knob "Filter" "On" On')
expect('knob "Filter" "Cutoff"')
anna.do("click #wave-Env-2", "wait-for #envelope-4320-hold",
        "drag #envelope-4320-release #envelope-4320-release+40,0", "wait-idle",
        "drag #envelope-4320-attack #envelope-4320-attack+30,0", "wait-idle",
        "shot 4-filter.png")
expect('knob "Env 2" "Attack"')
expect('knob "Env 2" "Release"')

print("4  She draws an LFO.")
anna.do("key escape", "wait-gone #knob-4200", "click #wave-LFO-1", "click #lfo-drawings",
        "wait-for #drawing-0", "wait-idle", "shot 5-drawings.png", "click #drawing-0",
        "wait-gone #drawing-0")
expect('knob "LFO 1" "Shape" Drawn')
assert len(switches()) == 4
drawn = points(anna)
assert len(drawn) == 4, drawn
x, y = drawn[1]
anna.do(f"drag {x:.0f},{y:.0f} {x + 30:.0f},{y - 40:.0f}", "wait-idle",
        f"double {x + 90:.0f},{y + 30:.0f}")
assert len(switches()) == 5
moved = points(anna)
assert moved[1][0] > x + 20 and moved[1][1] < y - 30, moved
anna.do(f"right {moved[2][0]:.0f},{moved[2][1]:.0f}")
assert len(switches()) == 4
last = agree()
anna.do("wait-idle", "shot 6-lfo.png", "key cmd-z", "wait-idle")
assert len(switches()) == 5
anna.do("key cmd-shift-z", "wait-idle")
assert agree() == last

print("5  Escape closes the part, and then the window. The song keeps all of it.")
anna.do("key escape", "wait-gone #lfo-drawings", "wait-for #wave-LFO-1", "key escape",
        "wait-gone #wave-LFO-1", "key cmd-s", "wait-idle")
anna.restart(SONG)
anna.until("sharing Connected host true unsent 0")
assert agree() == last

print("6  Ben looks at every page and changes something, too.")
ben.do("click 300,872", "click #instrument-slot", "wait-for #wave-Osc-A", "wait-idle",
       "shot sound.png")
for page in PAGES:
    ben.do(f"click #wave-{page}", "wait-idle", f"shot {page.lower()}.png")
    if page not in ("Effects", "Matrix"):
        ben.do("click #wave-back", "wait-idle")
ben.do("click #wave-Sound", "drag #knob-4010 #knob-4010+0,-40", "click #macro-name-0",
       "key cmd-a", "type 亮度", "key enter", "wait-idle", "shot macro.png")
expect('knob "" "Macro 1"')
ben.do("click #wave-Osc-A", "click #knob-4101", "wait-for #wavetable-0", "wait-idle",
       "shot tables.png", "key escape")

print("7  Anna drags LFO 1 onto Position while Ben turns it.")
anna.do("click 300,872", "click #instrument-slot", "wait-for #wave-Osc-A", "click #wave-Osc-A",
        "wait-for #knob-4102")
together("drag #grip-3 #knob-4102", "drag #knob-4102 #knob-4102+0,-40")
state = expect('    knob "" "LFO 1 to Osc A Position" ')
assert re.search(r'^    knob "Osc A" "Position" (?!0 )', state, re.M), state
anna.do("click #play", "wait 0.3", "shot 7-ring.png")
ben.do("shot ring.png")

print("8  She goes through ten sounds while the song plays.")
anna.do("click #wave-back", "wait-for #preset-next")
sounds = []
for _ in range(10):
    anna.do("click #preset-next", "wait 0.15")
    sounds += re.findall(r'^    preset "(.*)"$', expect('    preset "'), re.M)
assert len(set(sounds)) == 10, sounds
anna.do("key space")

print("9  Reverb goes before Drive, with a hand and with the keys.")
anna.do("click #wave-Effects", "wait-for #wave-effect-6400")
before = agree()
anna.do("drag #wave-effect-6400 #wave-effect-6000+-40,0", "wait-idle", "shot 8-effects.png")
moved = agree()
assert moved != before
anna.do("key cmd-z", "wait-idle")
assert agree() == before
anna.do("click #wave-effect-6400", *["key alt-left"] * 6, "wait-idle")
assert agree() == moved

print("10 The rest with the keys: a modulation, a search and a sound that is saved.")
anna.do("key ctrl-tab", "wait-idle", "key up")
choose = ["key enter", "wait-idle", "key down", "key enter", "wait-idle", "key right"]
anna.do(*choose, *choose, "key enter", "wait-idle", "shot 9-matrix.png")
assert agree() != moved
anna.do("key ctrl-tab", "wait-for #preset-name", "click #preset-name", "wait-for #shelf-favorites",
        "type kite", "key enter", "wait-idle", "shot 10-presets.png")
before = agree()
assert '    preset "Paper Kite"' not in before
# She only tries it. The form alone changes nothing, and the song gets the sound with its new name.
anna.do("key ctrl-enter", "key down", "key enter", "wait-for #preset-ok", "wait-idle")
assert agree() == before
anna.do("key cmd-a",
        "type Our Kite", "key down", "wait-idle", "shot 11-save.png", "key enter",
        "wait-gone #preset-ok", "key enter", "wait-for #preset-next")
ours = expect('    preset "Our Kite"')
saved = list((anna.folder / "settings").rglob("Our Kite.mosspreset"))
assert len(saved) == 1, saved
# Ben hears it, but the file is Anna's.
assert not list((ben.folder / "settings").rglob("Our Kite.mosspreset"))
# It is the sound that she has tried: with Paper Kite itself, only the name is another one.
anna.do("click #preset-name", "wait-for #shelf-favorites", "type paper kite", "key enter",
        "wait-idle", "key enter", "wait-for #preset-next")
assert expect('    preset "Paper Kite"') == ours.replace('"Our Kite"', '"Paper Kite"')
anna.do("key cmd-z", "wait-idle")
assert expect('    preset "Our Kite"') == ours

print("11 A small window.")
ben.do("click #effect-close", "size 1120,508", "wait-idle", "click #instrument-slot", "wait-idle",
       "shot small.png")
agree()
