"""Anna's Moss speaks what her settings say, from the next start on. The song never changes:

scripts/ui-tests/run-two-windows.sh target/language-setting scripts/ui-tests/language-setting.py
"""

import re

song = anna.folder / "Song.moss"


def texts(player, name):
    """What the window says, by the ids of its parts."""
    player.do("wait-idle", f"text {name}.txt", f"shot {name}.png")
    text = (player.folder / f"{name}.txt").read_text(encoding="utf8")
    return dict(re.findall(r'^#(\S+)\s+"([^"]*)"', text, re.M))


def settings(player, name, choice, later=None):
    """The row for the language, and what stands beside it if the choice still has to wait."""
    found = texts(player, name)
    assert (found["language"], found.get("language-later")) == (choice, later), found
    # Nobody can open a driven Moss again, so it does not offer that.
    assert "restart" not in found, found
    return found


def open_settings(player):
    player.do("window main", "key cmd-,", "wait-idle", "window settings", "wait-for #General")


def choose(player, number):
    player.do("click #language", "wait-idle", f"shot menu-{number}.png",
              f"click #language-{number}")


def saved():
    text = (anna.folder / "settings/settings.txt").read_text(encoding="utf8")
    return re.findall(r"^language = (.*)$", text, re.M)


def project(name):
    anna.do("window main", "wait-idle", f"project {name}.json")
    return (anna.folder / f"{name}.json").read_bytes()


print("1  Nobody has chosen a language, and the computer counts as an English one.")
agree()
# Nobody is left alone when Anna quits.
anna.do("click #show-share", "click #stop-sharing", "click #confirm-stop")
anna.until("sharing not shared")
anna.do("click #share-close")
before = project("before")
open_settings(anna)
settings(anna, "system", "System (English)")
assert saved() == []

print("2  Anna chooses Chinese. It counts from the next start.")
choose(anna, 2)
settings(anna, "chosen", "简体中文", "Counts from the next start of Moss.")
assert saved() == ["zh-Hans"]
anna.do("key cmd-w")
anna.restart(song)

print("3  The same song in Chinese.")
assert project("chinese") == before, "Compare before.json and chinese.json"
assert texts(anna, "song-chinese")["mixer-toggle"] == "混音器"
open_settings(anna)
assert settings(anna, "chinese", "简体中文")["General"] == "通用"
choose(anna, 1)
settings(anna, "chosen-back", "English", "下次启动 Moss 时生效。")
assert saved() == ["en"]
anna.do("key cmd-w")
anna.restart(song)

print("4  And in English again.")
assert project("english") == before, "Compare before.json and english.json"
assert texts(anna, "song-english")["mixer-toggle"] == "Mixer"
open_settings(anna)
settings(anna, "english", "English")
choose(anna, 0)
settings(anna, "system-again", "System (English)")
assert saved() == []
anna.do("key cmd-w", "window main")

# With MOSS_DRIVE_LANGUAGE=test, only Ben's Moss notices what was not looked up.
print("5  Ben sees the row in the language of this run.")
open_settings(ben)
choose(ben, 1)
texts(ben, "row")
ben.do("key cmd-w", "window main")
