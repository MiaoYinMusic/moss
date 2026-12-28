"""scripts/ui-tests/run-two-windows.sh target/play-together scripts/ui-tests/play-together.py"""

import time

# The names that they have in this story.
ANNA, BEN = "Demo", "Ben"


def both(*commands):
    for command in commands:
        together(command, command)


def listens(player, on):
    player.until(f"listening together {str(on).lower()} ")


def plays(on, *players):
    for player in players:
        player.until(f"\ntransport playing {str(on).lower()} ")


def brought(player, by):
    """Somebody else has brought this player in."""
    listens(player, True)
    player.do(f'wait-for #bubble-title "{by} turned on Play Together." 15')


both("size 1440,928", "wait-idle")

print("1  Alone. The question mark says what the two halves are")
ben.do("move 700,528", "shot alone.png", "click #play-together-help",
       'wait-for #together-status "Nobody plays together right now."', "shot help-alone.png")
# Space still plays while it is open, only here.
ben.do("key space")
plays(True, ben)
plays(False, anna)
ben.do("key space")
plays(False, ben)
ben.do("wait-for #together-status", "key escape", "wait-gone #together-status")

print("2  One chooses Together, and the other one is told who it was")
ben.do("click #play-together", "move 700,528")
brought(anna, BEN)
listens(ben, True)
anna.do('wait-for #bubble-keys "Press Space to play for both of you."', "shot brought-in.png")
ben.do("wait-gone #bubble-title 0", "shot together.png")
# The bubble leaves the keys alone. When it has done its work, it goes.
anna.do("key space", "wait-gone #bubble-title")
plays(True, anna, ben)

print("3  The help changes while it is open")
anna.do("click #play-together-help",
        'wait-for #together-status "You and Ben play together."', "shot help-together.png")
ben.do("click #play-together-help",
       'wait-for #together-status "You and Demo play together."', "shot help-together.png",
       "key escape", "key space")
plays(False, anna, ben)
ben.do("click #play-alone", "move 700,528")
anna.do('wait-for #together-status "Nobody else plays together right now." 15',
        "shot help-waits.png", "click #play-together-help", "wait-gone #together-status")
listens(anna, True)
ben.do("click #play-together-help",
       'wait-for #together-status "Demo has Together on. You listen alone." 15',
       "shot help-invited.png", "key escape", "move 700,528", "shot invited.png")

print("4  Both click at the same time, and both are in")
anna.do("click #play-alone")
listens(anna, False)
ben.do("wait-gone #bubble-title 0")
both("click #play-together")
for player in (anna, ben):
    listens(player, True)
# Also one after the other: a click on what is lit changes nothing.
anna.do("click #play-together")
ben.do("click #play-together")
time.sleep(1)
for player in (anna, ben):
    listens(player, True)

print("5  The bubble takes me out again")
for player in (anna, ben):
    player.do("click #play-alone")
    listens(player, False)
anna.do("click #play-together")
brought(ben, ANNA)
ben.do("click #bubble-alone", "wait-gone #bubble-title")
listens(ben, False)
listens(anna, True)

print("6  The smallest window, and the same choice in the People panel")
both("size 1120,648", "wait-idle")
anna.do("click #play-alone")
listens(anna, False)
ben.do("click #play-together", "move 500,428")
brought(anna, BEN)
anna.do("shot narrow-brought-in.png", "click #close-bubble", "wait-gone #bubble-title",
        "click #play-together-help", "wait-for #together-status", "shot narrow-help.png",
        "key escape", "wait-gone #together-status")
both("size 1440,928", "wait-idle", "click #side-people", "wait-for #people-together",
     "move 700,528", "wait-idle", "shot people.png")
anna.do("click #people-alone")
listens(anna, False)
ben.do("wait-idle", "shot people-alone.png")
agree()
