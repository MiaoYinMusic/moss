"""Trim, loop and slice a sample in the Sampler.
Anna drops a sample on it and pulls the loop while she holds a note: one hears the loop that is in
her hand, and Ben gets it when she lets go. Then she cuts the sample into slices, and lays the
slices on keys and velocities on the page Mapping.

scripts/ui-tests/run-two-windows.sh target/sampler scripts/ui-tests/sampler.py
"""

import math
import re
import struct
import time
import wave

RATE = 48000
LOOP_START, LOOP_END, BORDER = 60107, 60108, 60117


def steps():
    """Four seconds that are loud only from 1 s to 2 s, so that one hears where the loop is."""
    with wave.open(str(anna.folder / "Steps.wav"), "wb") as f:
        f.setparams((1, 2, RATE, 0, "NONE", ""))
        loud = lambda n: 12000 if RATE <= n < 2 * RATE else 400
        f.writeframes(b"".join(struct.pack("<h", round(loud(n) * math.sin(n * math.tau / 200)))
                               for n in range(4 * RATE)))


def hits():
    """Half a second of silence, and a hit each half a second after it."""
    with wave.open(str(anna.folder / "Hits.wav"), "wb") as f:
        f.setparams((1, 2, RATE, 0, "NONE", ""))
        half = RATE // 2
        hit = [struct.pack("<h", round(15000 * math.exp(-n / 2500) * math.sin(n * math.tau / 150)))
               for n in range(half)]
        f.writeframes(bytes(2 * half) + 3 * b"".join(hit))


def levels(player, seconds=2.5):
    """What leaves this Moss, in tenths of a second."""
    player.do("wait 0.4")
    found = []
    for _ in range(round(seconds * 10)):
        player.do("wait 0.1")
        found.append(float(re.search(r"^meter (\S+)", player.state(), re.M)[1]))
    return found


def hears(player, what):
    """More than one lap of the loop, which has the loud second in it, or has not."""
    found = levels(player)
    if what == "loud":
        assert max(found) > 0.05, found
    else:
        assert max(found) < 0.05 and min(found) > 0.0005, found


def loop(state):
    found = re.search(r"^    loop (\d+)\.\.(\d+) fade (\d+)$", state, re.M)
    return found and tuple(map(int, found.groups()))


def place(player, control):
    """The middle of a control."""
    player.do("wait-idle", "text texts.txt")
    texts = (player.folder / "texts.txt").read_text(encoding="utf8")
    found = re.search(rf'^#{control}\s+".*" ([-\d.]+) ([-\d.]+) ([\d.]+) ([\d.]+)', texts, re.M)
    assert found, f"no #{control} in\n{texts}"
    left, top, width, height = map(float, found.groups())
    return left + width / 2, top + height / 2


def type_place(player, grip, seconds):
    player.do(f"double #grip-{grip}", "wait-idle", "key cmd-a", f"type {seconds}", "key enter",
              "wait-idle")


print("1  Anna drops a sample on the empty window.")
steps()
hits()
together("size 1440,928", "size 1440,928")
anna.do("key enter", "click 300,872", 'click "Instrument"', "type Sampler", "key enter")
expect('slot "Sampler" of "everybody"')
anna.do("wait-for #add-first-sample", "drag-file 720,300 Steps.wav", "wait-idle", "shot 1-drop.png",
        "drop-file")
for player in (anna, ben):
    player.until("here sample Ready")
ben.do("click 300,872", "click #instrument-slot", "wait-for #grip-60106", "wait-idle",
       "shot 1-received.png")

print("2  A loop, whose ends she types.")
anna.do("click #tab-60101-1", f"wait-for #grip-{LOOP_END}")
type_place(anna, LOOP_END, "1.8")
type_place(anna, LOOP_START, "200 ms")
OLD = (9600, 86400)
assert loop(agree())[:2] == OLD, loop(agree())
before = agree()
anna.do("midi 60 100")
hears(anna, "loud")

print("3  She pulls its end while the key is down, and gives it up.")
second = 838 / 4
x, y = place(anna, f"grip-{LOOP_END}")
anna.do(f"down #grip-{LOOP_END}")
for seconds, what in ((1.5, "loud"), (0.8, "soft"), (1.4, "loud"), (0.7, "soft")):
    far = x + (seconds - 1.8) * second
    anna.do(f"move {(x + far) / 2},{y}", f"move {far},{y}", "wait-idle")
    hears(anna, what)
    assert agree() == before
anna.do("shot 3-in-the-hand.png", "key escape", "wait-idle")
hears(anna, "loud")
anna.do("up #grip-60108", "wait-idle")
assert agree() == before

print("4  Again, and this time she lets go. One undo takes it back.")
anna.do(f"drag #grip-{LOOP_END} {x - second},{y}", "wait-idle")
hears(anna, "soft")
now = loop(agree())
assert now[0] == OLD[0] and abs(now[1] - 38400) < 300, now
ben.do("wait-idle", "shot 4-ben.png")
anna.do("shot 4-let-go.png", "key cmd-z")
expect(f"loop {OLD[0]}..{OLD[1]} ")
hears(anna, "loud")
anna.do("midi 60 0", "wait 1", "wait-state \"meter 0.00000 0.00000\"")

print("5  The other ways of a loop, and one that Moss finds.")
ROW = ["tab-60101-0", "tab-60101-2", "find-loop"]
row = [place(anna, control) for control in ROW]
found = loop(agree())
for way in (2, 0, 1):
    anna.do(f"click #tab-60101-{way}", "wait-idle", f"shot 5-way-{way}.png")
    now = loop(agree())
    assert (now is None) == (way == 0), now
    assert [place(anna, control) for control in ROW] == row
before = loop(agree())
anna.do("click #find-loop")
for _ in range(200):
    found = loop(agree())
    if found != before:
        break
assert found and found != before, found
anna.do("wait-idle", "shot 5-found.png", "key cmd-z")
expect("loop {}..{} ".format(*before))
anna.do("click #tab-60101-0", "wait-idle")
assert loop(agree()) is None

print("6  Another sample, cut at its hits.")
anna.do("click #tab-2040-2", "drag-file 720,300 Hits.wav", "drop-file")
for player in (anna, ben):
    for state in player.states():
        if state.count("here sample Ready") == 2:
            break
anna.do("wait-idle", "click #knob-60109", 'click "Transients"')


def slices(state):
    """The key and the first and last frame of each slice of the second sample."""
    found = re.findall(r"^    zone (\S+) key (\d+) frames (\d+)\.\.(\d+) ", state, re.M)
    last = found[-1][0]
    return [tuple(map(int, zone[1:])) for zone in found if zone[0] == last]


for _ in range(100):
    cut = slices(agree())
    if len(cut) == 4:
        break
assert [round(start / RATE, 1) for _, start, _ in cut] == [0, 0.5, 1, 1.5], cut
keys = [key for key, _, _ in cut]
assert keys == list(range(keys[0], keys[0] + 4)), cut
anna.do("wait-idle", "shot 6-slices.png")

print("7  She pulls a border and gives a slice another key.")
anna.do("drag #border-2 #border-2+42,0", "wait-idle")
pulled = slices(agree())
assert 3000 < pulled[2][1] - cut[2][1] < 7000, pulled
assert pulled[1][2] == pulled[2][1] and pulled[3] == cut[3], pulled
anna.do("key cmd-z", "wait-idle")
assert slices(agree()) == cut
anna.do("key cmd-shift-z", "wait-idle", "click #learn-key", "wait-idle", "shot 7-learns.png",
        "midi 70 90", "midi 70 0")
for _ in range(100):
    learned = slices(agree())
    if learned != pulled:
        break
assert sorted(learned, key=lambda slice: slice[1]) == [*pulled[:2], (70, *pulled[2][1:]), pulled[3]], learned
ben.do("wait-idle", "shot 7-ben.png")
# A key of the computer plays too. C is the first one.
anna.do("click #learn-key", "key cmd-k", "keydown a", "wait 0.2", "keyup a",
        "key cmd-k", "wait-idle")
played = slices(agree())
changed = [new for new, old in zip(played, learned) if new != old]
assert len(changed) == 1 and changed[0][0] % 12 == 0, played

print("8  A low window, and the Sampler switched off.")
anna.do("size 1120,508", "wait-idle", "shot 8-low.png", "size 1440,928", "click #effect-power")
expect('slot "Sampler" of "everybody" settings none bypassed')
anna.do("wait-idle", "shot 8-off.png", "click #effect-power", "wait-idle")

print("9  Closed and opened again the window shows the same, and nothing in the song has changed.")
before = agree()
anna.do("click #effect-close", "click #instrument-slot", "wait-for #learn-key", "wait-idle",
        "shot 9-again.png")
assert agree() == before

print("10 On the page Mapping she pulls a zone, types its numbers and removes it.")


def zones(state):
    """The root, and then keys, velocities and gain of each zone."""
    return [(int(root), *map(int, rest[:4]), float(rest[4])) for root, *rest in re.findall(
        r"^    zone \S+ key (\d+) .*\n(?:    loop .*\n)?"
        r"    on keys (\d+)\.\.(\d+) velocities (\d+)\.\.(\d+) gain (\S+) ", state, re.M)]


anna.do("click #tab-2040-0", "wait-idle", "click #Page-1", "wait-for #mapping-map", "wait-idle")
before = zones(agree())
assert len(before) == 5, before
x, y = place(anna, "mapping-grip-60122")
anna.do("shot 10-before.png", "down #mapping-grip-60122", f"move {x},{y + 30}",
        f"move {x},{y + 60}", "wait-idle", "shot 10-in-the-hand.png")
assert zones(agree()) == before
anna.do(f"up {x},{y + 60}", "wait-idle", "shot 10-pulled.png")
pulled = zones(agree())
changed = [n for n, (new, old) in enumerate(zip(pulled, before)) if new != old]
assert len(changed) == 1, pulled
mine = changed[0]
assert 80 < pulled[mine][4] < 127 and pulled[mine][:4] == before[mine][:4], pulled
anna.do("double #knob-60124", "key cmd-a", "type -6", "key enter", "wait-idle",
        "double #knob-60118", "key cmd-a", "type C3", "key enter", "wait-idle")
typed = zones(agree())
assert typed[mine] == (60, *pulled[mine][1:5], -6), typed
ben.do("click #Page-1", "wait-idle", "shot 10-ben.png")
anna.do("click #mapping-remove-zone", "wait-idle")
assert zones(agree()) == typed[:mine] + typed[mine + 1:]
anna.do("key cmd-z", "wait-idle")
assert zones(agree()) == typed
anna.do("click #mapping-map", 'click "Map from C1"', "wait-idle", "shot 10-from-c1.png")
mapped = zones(agree())
assert sorted(zone[:3] for zone in mapped) == [(key, key, key) for key in range(36, 41)], mapped

print("11 Another recording takes turns with the first one. Then Ben removes the zone she pulls.")
anna.do("click #mapping-map", f"choose {(anna.folder / 'Steps.wav').resolve()}", 'click "Add Round Robin"')
for _ in range(100):
    both = zones(agree())
    if len(both) == 6:
        break
assert len(both) == 6, both
keys = [zone[1:5] for zone in both]
twice = [key for key in keys if keys.count(key) == 2]
assert len(twice) == 2, both
anna.do("wait-idle", "shot 11-round-robin.png")
x, y = place(anna, "mapping-grip-60122")
anna.do("down #mapping-grip-60122", f"move {x},{y + 20}", f"move {x},{y + 40}", "wait-idle")
ben.do(f"click {x},{y + 30}", "wait-idle", "click #mapping-remove-zone", "wait-idle")
left = [zone for zone in both if zone[1:5] != twice[0]]
for _ in range(100):
    if zones(agree()) == left:
        break
anna.do("wait-idle", f"move {x},{y + 60}", f"up {x},{y + 60}", "wait-idle", "shot 11-gone.png")
assert zones(agree()) == left
ben.do("key cmd-z", "wait-idle")
assert sorted(zones(agree())) == sorted(both)

print("12 She lets LFO 1 move Cutoff, and the page Sample shows how far.")
before = agree()
anna.do("click #Page-2", "wait-idle")
x, y = place(anna, "route-7001")
anna.do("down #route-7001", f"move {x + 10},{y}", f"move {x + 25},{y}", "wait-idle")
assert agree() == before
anna.do(f"up {x + 25},{y}", "wait-idle", "shot 12-modulation.png")
routed = [line.strip() for line in agree().splitlines() if line not in before.splitlines()]
assert len(routed) == 1 and routed[0].startswith("knob"), routed
anna.do("click #Page-0", "wait-idle", "shot 12-arc.png")
