"""Anna and Ben change the same thing while they are not connected. Whoever loses a value is told,
and gets it back with Use Mine:

scripts/ui-tests/run-two-windows.sh target/use-mine scripts/ui-tests/use-mine.py
"""

import re

BAR = 61_440
# At 1600 x 988 with the global tracks, zoomed out three times. Each track is 84 high.
VOCALS = 332 + 6 * 84
# The fader in the header of the track, at 0 dB.
FADER = 427, VOCALS + 54


def at(bar):
    """In the region that begins in this bar, counted from 1 as in the ruler."""
    return f"{475.5 + 61.44 * (bar - 1) + 40:.1f},{VOCALS + 30}"


def both(*commands):
    for command in commands:
        together(command, command)


def track(project):
    return project.split('"Vocals" Audio')[1].split("\ntrack ")[0]


def bar(project):
    """Where the region of the singer begins."""
    line, = [line for line in track(project).splitlines() if line.strip().startswith("region ")]
    return int(re.search(r"start (\d+)", line)[1]) / BAR + 1


def volume(project):
    return track(project).split(" dB")[0].strip()


def disconnect():
    anna.until("sharing Connected host true unsent 0")
    ben.until("sharing Connected host false unsent 0")
    anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
    anna.until("sharing not shared")
    anna.do("click #share-close")
    ben.until("sharing Offline")


def connect():
    anna.do("click #show-share", "click #share")
    anna.until("sharing Connected host true unsent 0")
    anna.do("click #share-close")
    ben.until("sharing Connected host false unsent 0")
    return agree()


def moves(player, start, end):
    player.do(f"drag {at(start)} {at(end)}", "wait-idle")
    assert bar(player.state()) == end, player.state()


def turns(player, by):
    """The fader of the singer, by so many pixels. Returns its new value."""
    before = volume(player.state())
    player.do(f"drag {FADER[0]},{FADER[1]} {FADER[0] + by},{FADER[1]}", "wait-idle")
    after = volume(player.state())
    assert after != before, before
    return after


print("1  Anna sings two bars")
both("size 1600,988")
anna.do("click 359,716", "microphone 330", "key enter", "key cmd-k", "key r")
anna.until("recording true")
# After a bar of count-in.
anna.do("wait 6.8", "key space", "wait-recorded", "microphone off", "key cmd-k", "key enter")
both("key g")
for _ in range(3):
    both("key cmd-left")
assert bar(agree()) == 1

# The line over the tracks goes away by itself after some seconds. In the list, the button stays.
both("click #side-messages", "wait-idle")

print("2  Both drag the region, Ben first. The server gets Anna's first, and Ben is told")
disconnect()
moves(ben, 1, 4)
moves(anna, 1, 7)
assert bar(connect()) == 7
ben.do("wait-for #message-use-mine 30", "move 700,560", "wait-idle", "shot told.png")
anna.do("wait-gone #message-use-mine", "move 700,560", "wait-idle", "shot nothing.png")

print("3  He takes his own, and both have it")
ben.do("click #message-use-mine", "wait-gone #message-use-mine", "wait-idle")
ben.until("unsent 0")
assert bar(agree("start %d " % (3 * BAR))) == 4
both("move 700,560", "wait-idle", "shot back.png")

print("4  This time Anna is first, so she is told")
disconnect()
moves(anna, 4, 2)
moves(ben, 4, 9)
assert bar(connect()) == 9
# The smallest window, with the list of all messages and without it.
anna.do("wait-for #message-use-mine 30", "size 1120,648", "wait-idle", "shot list.png",
        "click #side-messages", "wait-gone #message-use-mine", "wait-idle",
        "shot small.png", "click #side-messages", "wait-for #message-use-mine")

print("5  Both turn the volume, Ben first")
both("size 1600,988", "wait-idle")
disconnect()
his = turns(ben, -20)
hers = turns(anna, -8)
assert volume(connect()) == hers
ben.do("wait-for #message-use-mine 30", "move 700,560", "wait-idle", "shot volume.png",
       "click #message-use-mine", "wait-gone #message-use-mine")
ben.until("unsent 0")
assert volume(agree(his)) == his

print("6  Ben drags the region on, so there is nothing left to bring back")
moves(ben, 9, 12)
anna.do("wait-gone #message-use-mine 30", "wait-idle", "shot gone.png")
assert bar(agree()) == 12
