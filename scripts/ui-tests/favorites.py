"""scripts/ui-tests/run-two-windows.sh target/favorites scripts/ui-tests/favorites.py"""

import re


def rows(player):
    """The menu of a slot from top to bottom, with its headings."""
    player.do("wait-idle", "text menu.txt")
    text = (player.folder / "menu.txt").read_text(encoding="utf8")
    found = re.findall(r'^#(?:plugin-choice|menu-Favorites|menu-Moss)\s+"([^"]*)" \S+ (\S+) ', text, re.M)
    return [name for name, top in sorted(found, key=lambda row: float(row[1]))]


def open_slot(player):
    player.do("click " + player.slot(1, "effect-slot"), 'wait-for #plugin-choice "Reverb"')


both = lambda *commands: [together(command, command) for command in commands]
both("size 1440,928", "wait-idle", "key x", "wait-idle")
before = agree()

print("1  Ben stars Reverb and puts EQ into a new group")
open_slot(ben)
plain = rows(ben)
assert plain[0] == "Moss", plain
ben.do("move 700,48", 'click "Star Reverb"')
assert rows(ben) == plain, "A star moved the rows"
ben.do("shot star.png", 'right "EQ"', 'wait-for "New Group…"', "shot plug-in.png",
       'click "New Group…"', "wait-for #text-field", "type Vocals", "shot name.png",
       "key enter", 'wait-for #plugin-choice "Vocals"')
assert rows(ben) == ["Favorites", "Reverb", "Vocals", *plain], rows(ben)
ben.do("shot menu.png", 'right "Vocals"', 'wait-for "Delete Group"', "shot group-menu.png",
       "key escape", 'wait-gone "Delete Group"', 'click "Vocals"')
assert rows(ben) == ["EQ"], rows(ben)
ben.do("shot group.png", "key left", "type e", "wait-idle", "shot search.png")
assert rows(ben)[:2] == ["Reverb", "Moss"], rows(ben)
ben.do("key escape", "wait-gone #plugin-choice")

print("2  They are no part of the song, and Anna sees nothing of them")
assert agree() == before
open_slot(anna)
assert rows(anna) == plain
anna.do("key escape", "wait-gone #plugin-choice")

print("3  Ben starts Moss again and finds both")
project, = (ben.folder / "settings" / "Projects").glob("*.moss")
ben.restart(project)
ben.until("sharing Connected host false unsent 0")
# The mixer is still open.
ben.do("size 1440,928", "wait-idle")
open_slot(ben)
assert rows(ben) == ["Favorites", "Reverb", "Vocals", *plain], rows(ben)
# The favorite is the first to choose.
ben.do("key enter", "wait-idle")
expect('"Reverb"')
ben.do("key cmd-,", "wait-idle", "window settings", 'click "Plug-ins"', "wait-idle",
       "shot installed.png", "click #shown-plugins", 'wait-for "Vocals"', "shot choices.png",
       'click "Vocals"', 'wait-for #plugin-count "1 plug-in"', "shot settings.png",
       "click #edit-plugin-groups", 'wait-for "Move Up"', "shot groups.png",
       "key escape", 'wait-gone "Move Up"', "click #shown-plugins", 'click "Favorites"',
       'wait-for "Star Reverb"', "shot favorites.png",
       # The small menu has the keys, and Escape does not close the window.
       'right "Star Reverb"', 'wait-for "New Group…"', "shot menu-in-settings.png",
       "key escape", 'wait-gone "New Group…"', "click #shown-plugins", 'click "Moss"',
       'wait-gone #plugin-count "1 plug-in"', "wait-for #plugin-star", "shot moss.png",
       "key cmd-w", "window main")
