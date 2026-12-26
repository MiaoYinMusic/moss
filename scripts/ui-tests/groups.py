"""scripts/ui-tests/run-two-windows.sh target/groups scripts/ui-tests/groups.py"""

import math
import re
import struct
import time
import wave


def both(command):
    together(command, command)


def levels(project):
    rows = re.findall(r'^track \d+ "[^"]*" \w+ ([-.\d]+) dB', project, re.M)
    return list(map(float, rows))


def slot(player, index):
    player.do("wait-for #group-slot", "text strips.txt")
    controls = (player.folder / "strips.txt").read_text()
    # Ignore the two copies in the inspector.
    for name, left, top in re.findall(r'^#group-slot\s+"([^"]*)" (\d+) (\d+) ', controls, re.M):
        if abs(int(left) - (232 + 112 * index)) < 3:
            return name, f"{int(left)+45},{int(top)+9}"
    raise AssertionError(controls)


def group_menu(player, index):
    player.do("click " + slot(player, index)[1], 'wait-for "New Group"')


both("size 1440,928")
with wave.open(str(anna.folder / "Pulse.wav"), "wb") as wav:
    wav.setparams((1, 2, 48000, 0, "NONE", ""))
    wav.writeframes(b"".join(struct.pack("<h", int(12000 * math.sin(i * math.tau / 240)))
                             for i in range(96000)))
anna.do("click 303,271", "choose Pulse.wav", "key cmd-shift-i", "wait-idle",
        "click 303,355", "choose Pulse.wav", "key cmd-shift-i", "wait-idle")
for player in (anna, ben):
    player.files(2)
both("key x")
both("wait-idle")

print("1  A temporary selection, then a named group")
anna.do("click 392,909", "click 504,909 shift", "click 616,909 cmd",
        "click 616,909 cmd", "shot selection.png")
before = levels(agree())
anna.do("drag 363,768 363,780 300")
after = levels(agree())
assert after[1] < before[1] and after[1] - after[2] == before[1] - before[2], after
assert before[3:] == after[3:], after
group_menu(anna, 1)
anna.do("shot menu.png", "click #new-group", "wait-idle", "key cmd-a", "type Rhythm",
        "key enter", "wait-idle", "move 340,258", "shot settings.png",
        "click #close-groups")
ben.do('wait-for "Rhythm"', "wait-idle")
assert [slot(ben, i)[0] for i in (1, 2, 3)] == ["Rhythm", "Rhythm", "Group"]

group_menu(ben, 2)
ben.do("move 346,278", "shot membership.png", "click #group-settings",
       "wait-idle", "click #group-send-0", "click #group-send-0", "click #close-groups")

print("2  Ben keeps dragging while Anna adds Guitar")
anna.do("click 616,909")
group_menu(anna, 3)
ben.do("down 363,768", "move 363,779", "wait 0.1", "shot drag.png")
anna.do('click "Rhythm"')
anna.until("unsent 0")
deadline = time.monotonic() + 15
while slot(ben, 3)[0] != "Rhythm":
    if time.monotonic() >= deadline:
        raise AssertionError("Guitar did not join Rhythm during the drag")
ben.do("move 363,788", "up 363,788", "wait-idle")
moved = levels(agree())
assert moved[1] < after[1] and moved[3] == after[3], moved
assert abs(moved[1] - moved[2] - after[1] + after[2]) < 0.11
assert slot(ben, 3)[0] == "Rhythm"
ben.do("drag 363,768 363,757 300", "move 355,333", "shot linked.png")
linked = levels(agree())
assert linked[1] > moved[1] + 0.5, linked
for i in (2, 3):
    assert abs(linked[i] - moved[i] - linked[1] + moved[1]) < 0.11, linked

ben.do("click 545,275", "wait-idle", "shot regions.png")
ben.until('regions ["Pulse", "Pulse"]')
# However he picks one of them, the other one comes along.
ben.do("click 545,275", "wait-idle")
ben.until('regions ["Pulse", "Pulse"]')
ben.do("double 545,275", "wait-idle")
ben.until('regions ["Pulse", "Pulse"]')
# The editor has taken the place of the mixer.
ben.do("click #audio-close", "wait-idle", "key x", 'wait-for "Rhythm"', "wait-idle")

print("3  Only Anna suspends groups")
anna.do("key shift-g", 'wait-for "Groups Off"', "shot suspended.png")
assert slot(ben, 1)[0] == "Rhythm"
anna.do("click 545,275", "wait-idle")
anna.until('regions ["Pulse"]')
anna.do("drag 363,768 363,776 300")
alone = levels(agree())
assert alone[1] < linked[1] and alone[2:] == linked[2:], alone
anna.do("key shift-g", 'wait-for "Rhythm"')

print("4  Both people bounce the same mix")
both("key cmd-b")
both("choose groups.wav")
both("click #bounce-ok")
for player in (anna, ben):
    player.until('Bounced to “groups.wav”')
_, _, peak, difference = compare("groups.wav")
assert peak > 0 and difference == -math.inf
