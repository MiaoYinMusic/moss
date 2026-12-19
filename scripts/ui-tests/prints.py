"""What Ben hears of a plug-in that only Anna has:

scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py

It is one of Apple's. For another one, which has to sound the same every time:

MOSS_EFFECT="Some Effect" MOSS_DRIVE_PLUGINS_ANNA=... scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
"""

import os

EFFECT = os.getenv("MOSS_EFFECT", "AUDelay")


def both(command):
    together(command, command)


def strip(state, name):
    project = state.partition("\ntransport ")[0]
    return next(section for section in project.split("\ntrack ")
                if section.split('"')[1] == name)


def heard(player, *sounds):
    """The regions of Drums in order, as this computer plays them."""
    wanted = [f"Some({sound})" for sound in sounds]
    # Effects wait for three seconds of rest, and a plug-in has to start.
    for snapshot in player.states(60):
        state = strip(snapshot, "Drums")
        found = [line.split(" here ")[1] for line in state.splitlines()
                 if line.startswith("    sound here ")]
        if found == wanted:
            return
    raise AssertionError(f"{player.name} hears {found}, not {wanted}")


def bounce(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    return compare(name, may_ring=True)


print("Record a 330 Hz tone on Drums")
both("size 1600,960")
both("click 303,243")
anna.do("microphone 330", "key r")
anna.until("recording true")
anna.do("wait 7.6", "key space", "wait-recorded", "microphone off", "key enter")
heard(ben, "UpToDate")
both("key x")
dry, _, _, db = bounce("dry.wav")
assert db <= -90, "Bounces differ"

print("1  Ben hears the effect that only Anna has")
# The list can still be filling.
anna.do("click " + anna.slot(1, "effect-slot"), "type " + EFFECT,
        f'wait-for #plugin-choice "{EFFECT}" 30', "key enter")
# The demo song calls her so. Moss stores the settings that a plug-in has started with.
slot = f'slot "{EFFECT}" of "Demo" settings kept'
anna.until(slot)
expect(slot)
anna.until("here Ready, window open")
assert '    here SomebodyElses("Demo")' in strip(ben.state(), "Drums"), "Ben has it, too"
heard(ben, "UpToDate")
ben.do("shot printed.png")
wet, _, peak, db = bounce("wet.wav")
assert max(abs(a - b) for a, b in zip(dry, wet)) > 0.01 * 2**23, "The effect does nothing"
assert db <= -50, "Ben hears something else"

print("2  He cuts the region, which changes nothing, and throws the first bar away")
ben.do("key enter", "key .", "click 540,243", "key cmd-t", "key enter")
agree()
heard(ben, "UpToDate", "UpToDate")
ben.do("click 350,400", "click 540,243", "key backspace")
heard(ben, "Older")
ben.do("shot older.png")
heard(ben, "UpToDate")
agree()
cut, _, _, db = bounce("cut.wav")
assert db <= -50, "Ben hears something else"

print("3  He switches the effect off and on again")
x, y = ben.slot(1, "effect-slot").split(",")
ben.do(f"click {int(x) - 46},{y}")
expect(slot + " bypassed")
heard(ben, "UpToDate")
off, _, _, db = bounce("off.wav")
# From the second bar on it is the recording.
rest = slice(96_000 + 500, None)
assert db <= -90 and max(abs(a - b) for a, b in zip(dry[rest], off[rest])) < 10, "Still there"
x, y = ben.slot(1, "effect-slot").split(",")
ben.do(f"click {int(x) - 46},{y}")
project = agree()
assert "bypassed" not in project
heard(ben, "UpToDate")

print("4  Anna goes away. What she has made stays")
anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
anna.until("sharing not shared")
anna.do("click #share-close")
ben.until("sharing Offline")
heard(ben, "UpToDate")
alone, _, _, db = bounce("alone.wav")
assert db <= -50, "It changed without her"
assert len(alone) == len(cut) and max(abs(a - b) for a, b in zip(alone, cut)) < 0.003 * 2**23, (
    "The effect is not back")
