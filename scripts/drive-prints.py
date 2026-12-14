"""What Ben hears of a plug-in that only Anna has. The folder needs to have that effect:

MOSS_EFFECT="Comp FET-76" MOSS_DRIVE_PLUGINS_ANNA=... scripts/drive-pair.sh target/prints scripts/drive-prints.py
"""

import os

EFFECT = os.environ["MOSS_EFFECT"]


def both(command):
    together(command, command)


def menu(player, target, label, marker=None):
    player.do("click " + target, f'wait-for "{marker or label}"', f'click "{label}"')


def strip(state, name):
    project = state.partition("\ntransport ")[0]
    return next(section for section in project.split("\ntrack ")
                if section.split('"')[1] == name)


def heard(player, *sounds):
    """The regions of Drums in order, as this computer plays them."""
    wanted = [f"Some({sound})" for sound in sounds]
    # Effects wait for three seconds of rest, and a plug-in has to start.
    for _ in range(3):
        for _ in range(200):
            state = strip(player.state(), "Drums")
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
    return compare(name)


print("Record a 330 Hz tone on Drums")
both("size 1600,960")
both("click 303,243")
anna.do("microphone 330", "key r")
anna.until("recording true")
anna.do("wait 7.6", "key space", "microphone off", "key enter")
heard(ben, "UpToDate")
both("key x")
dry, _, _, db = bounce("dry.wav")
assert db <= -90, "Bounces differ"

print("1  Ben hears the effect that only Anna has")
menu(anna, "392,578", EFFECT)
expect(f'slot "{EFFECT}" of "Anna" settings kept')
assert "here Ready" in strip(anna.state(), "Drums")
assert "here Ready" not in strip(ben.state(), "Drums"), "Ben must not have the plug-in"
heard(ben, "UpToDate")
ben.do("shot printed.png")
wet, _, peak, db = bounce("wet.wav")
assert max(abs(a - b) for a, b in zip(dry, wet)) > 0.01 * 2**23, "The effect does nothing"
assert db <= -50, "Ben hears something else"

print("2  He cuts the region and turns down a half. The old file goes on")
ben.do("click 620,243", "key cmd-a", "key cmd-t")
agree()
print(strip(ben.state(), "Drums"))

print("3  He switches the effect off and on")
