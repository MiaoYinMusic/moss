"""Anna's Moss is in Chinese and Ben's in English, and both work on one song:

scripts/ui-tests/run-two-windows.sh target/languages scripts/ui-tests/languages.py
"""

import re


def both(*commands):
    for command in commands:
        together(command, command)


def take_turns(*commands):
    """The same edits by one after the other."""
    for player in (anna, ben):
        player.do(*commands, "wait-idle")
        agree()


def history(player):
    """What the lines say, the newest first."""
    player.do("wait-idle", "text texts.txt")
    texts = (player.folder / "texts.txt").read_text(encoding="utf8")
    return re.findall(r'^#history-label\s+"(.*)" [-\d.]+ [-\d.]+ [-\d.]+ [-\d.]+', texts, re.M)


def rename(name):
    return "key shift-enter", "key cmd-a", f"type {name}", "key enter"


both("size 1440,900", "click #side-history", "wait-idle")
print("1  The same edits in turn. A track gets the name of a command.")
take_turns("click 303,328", "key m")
take_turns("key cmd-d")
take_turns("key cmd-z")
take_turns("key cmd-shift-z")
take_turns("click 303,328", *rename("静音 Undo"))
take_turns("click 303,243", *rename("Mute Track"))
take_turns("key alt-'")
# The markers have opened the global tracks above the others.
both("key g")

print("2  Both edit while they are not connected.")
anna.until("sharing Connected host true unsent 0")
ben.until("sharing Connected host false unsent 0")
anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
anna.until("sharing not shared")
anna.do("click #share-close")
ben.until("sharing Offline")
anna.do("click 303,243", "key m", "key cmd-z", "key cmd-shift-z", "wait-idle")
ben.do("click 303,328", *rename("Snare"), "key m", "key cmd-z", "wait-idle")
anna.do("click #show-share", "click #share")
anna.until("sharing Connected host true unsent 0")
anna.do("click #share-close")
ben.until("sharing Connected host false unsent 0")
agree()

print("3  Ben builds on what Anna did, so she cannot undo it.")
anna.do("click 303,243", "key cmd-d", "wait-idle")
agree()
ben.do("click 303,328", *rename("High"), "wait-idle")
agree()
anna.do("key cmd-z", "wait-idle")
both("move 700,700", "wait-idle", "shot history.png")
refused = re.findall(r'^notice "(.*)"$', anna.state(), re.M)

print("4  It is one song, and each reads the history in one language.")
song = agree()
both("project project.json")
songs = [(player.folder / "project.json").read_bytes() for player in (anna, ben)]
assert songs[0] == songs[1], "Compare both project.json"
# The same as with two windows in English.
tracks = re.findall(r'^track \d+ "(.*)" \w+ 0.0 dB pan 0.00( muted)?$', song, re.M)
assert tracks[:5] == [("Synth", ""), ("Mute Track", " muted"), ("High", " muted"),
                      ("静音 Undo", " muted"), ("Bass", "")], tracks
assert re.findall('^marker .*', song, re.M) == ['marker 0 "Marker 1"', 'marker 0 "Marker 2"']
assert refused == ["无法执行“撤销‘复制轨道’”：Ben 后来更改了轨道“High”。"
                   "再撤销一次会跳过这一步，改为撤销你更早的一步。"], refused
labels = list(zip(history(anna), history(ben)))
by_ben = [
    ("撤销“给轨道重新命名”", "Undo Rename Track"),
    ("静音轨道", "Mute Track"),
    ("给轨道重新命名", "Rename Track"),
]
by_anna = [
    ("保存项目", "Saved Project"),
    ("重做“新建标记”", "Redo New Marker"),
    ("撤销“新建标记”", "Undo New Marker"),
    ("静音轨道", "Mute Track"),
]
# Ben connects again by himself, before Anna, behind her or at the same moment. Each edit is sent
# on its own, so theirs can mix. What one of them did stays in its order.
apart = labels[2:9]


def can_mix(both, one, other):
    if not both:
        return not one and not other
    return (one[:1] == both[:1] and can_mix(both[1:], one[1:], other)
            or other[:1] == both[:1] and can_mix(both[1:], one, other[1:]))


assert can_mix(apart, by_ben, by_anna), labels
assert labels[:2] + labels[9:11] == [
    ("给轨道重新命名", "Rename Track"),
    ("复制轨道", "Duplicate Track"),
    ("新建标记", "New Marker"),
    ("新建标记", "New Marker"),
], labels
