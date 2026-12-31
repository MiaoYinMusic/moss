"""Two people work in different alternatives, see where the other one is and go there:

scripts/ui-tests/run-two-windows.sh target/who-is-where scripts/ui-tests/who-is-where.py
"""

import os

# Also with MOSS_DRIVE_LANGUAGE=zh-Hans, for the pictures.
NEW, DELETE = "File > Project Alternatives > New Alternative…", "Delete"
EDIT = "File > Project Alternatives > Edit Alternatives…"
CHINESE = os.getenv("MOSS_DRIVE_LANGUAGE") == "zh-Hans"
if CHINESE:
    NEW, DELETE = "文件 > 项目备选 > 新建备选…", "删除"
    EDIT = "文件 > 项目备选 > 编辑备选…"
# The names that they have in this story.
ANNA, BEN = "Demo", "Ben"
BAR = 61_440


def both(*commands):
    for command in commands:
        together(command, command)


def opens(player, place, name):
    player.do(f"click {place}")
    player.until(f"\nalternative {name}\n")


def sees(player, name, place):
    """In Main, nothing stands behind the person."""
    player.until(f'\nperson "{name}" online{place}\n')


def listens(player, on):
    player.until(f"listening together {str(on).lower()} ")


def is_slower(player, bpm):
    text = f"慢 {bpm} BPM" if CHINESE else f"{bpm} BPM slower"
    player.do(f'wait-for #alternative-difference "{text}" 30')


def playhead(player):
    player.do("clock clock.txt")
    return float((player.folder / "clock.txt").read_text(encoding="utf8").split()[3])


print("1  Everybody is in Main, and nobody says so")
both("size 1440,928", "click #side-people", "wait-for #people-together", "move 700,560",
     "wait-idle", "shot one-song.png")
anna.do(f"menu {NEW}", "wait-for #alternative-create", "wait-idle", "key cmd-a", "type Slow",
        "key enter", "wait-gone #alternative-create")
anna.until("\nalternative Slow\n")
# Only Slow gets this tempo.
anna.do("double 621,53", "key cmd-a", "type 84", "key enter", 'wait-state "tempo 84 "')
opens(anna, "#alternative-tab-0", "Main")
sees(ben, ANNA, "")
both("wait-for #alternative-tab-1", "wait-gone #go-there-1", "move 700,560", "wait-idle",
     "shot main.png")

print("2  Anna goes to another one. Ben sees where she is, and follows her")
opens(anna, "#alternative-tab-1", "Slow")
sees(ben, ANNA, ' in "Slow"')
anna.do("wait-for #go-there-1", "wait-idle", "shot away.png")
ben.do("wait-for #go-there-1", "wait-idle", "shot away.png",
       "move #alternative-tab-1", "wait-for #alternative-card 30")
is_slower(ben, 36)
for tempo in (90, 84):
    anna.do("double 621,53", "key cmd-a", f"type {tempo}", "key enter",
            f'wait-state "tempo {tempo} " 30')
    is_slower(ben, 120 - tempo)
ben.do("wait-idle", "shot card.png", "move 700,560", "wait-gone #alternative-card", "key space")
ben.until("\ntransport playing true ")
before = playhead(ben)
opens(ben, "#go-there-1", "Slow")
state = ben.until("\ntransport playing true ")
assert "\ntempo 84 " in f"\n{state}", state
after = playhead(ben)
assert before <= after < before + 4 * BAR, (before, after)
ben.do("key space", "wait-gone #go-there-1")

print("3  Together works only in Main, and says so")
# A tip comes after half a second.
ben.do("move #play-together", "wait 1", "shot gray.png", "click #play-together",
       "click #people-together", "click #play-together-help", "wait-for #together-status",
       "wait-idle", "shot help.png", "key escape", "wait-gone #together-status",
       "move 700,560")
listens(ben, False)
opens(ben, "#alternative-tab-0", "Main")
ben.do("click #play-together")
listens(ben, True)
listens(anna, False)
opens(ben, "#go-there-1", "Slow")
listens(ben, False)

print("4  Anna deletes the one that Ben is in. He restores it in Edit Alternatives")
opens(anna, "#alternative-tab-0", "Main")
anna.do("right #alternative-tab-1", f'wait-for "{DELETE}"', "wait-idle", "shot menu.png",
        f'click "{DELETE}"', "wait-gone #alternative-tab-1", "wait-gone #go-there-1",
        "move 700,560", "wait-idle", "shot deleted.png")
ben.do("wait-for #restore-alternative 30", "wait-idle", "shot deleted.png")
assert "\nalternative Slow\n" in ben.state()
ben.do("wait-gone #restore-alternative 30", "move #alternative-tab-1",
       "wait-for #alternative-card-deleted 30", "wait-idle", "shot deleted-card.png",
       f"menu {EDIT}", "wait-for #alternative-deleted-status 30", "wait-idle", "shot deleted-list.png",
       "size 1120,648", "wait-idle", "shot narrow-deleted-list.png",
       "click #alternative-restore-1", "wait-gone #alternative-deleted-status 30",
       "click #alternatives-done", "wait-gone #alternatives-done 30", "wait-idle",
       "shot restored.png")
anna.do("wait-for #alternative-tab-1 30", "wait-for #go-there-1 30")

print("5  The smallest window")
both("size 1120,648", "wait-idle", "shot narrow.png")
opens(anna, "#go-there-1", "Slow")
agree("tempo 84 ")
