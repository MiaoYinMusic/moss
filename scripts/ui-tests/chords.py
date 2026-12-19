"""Two people write and rearrange a chord track.

scripts/ui-tests/run-two-windows.sh target/chords scripts/ui-tests/chords.py
"""

BEAT = 15_360
BAR = 3 * BEAT
# At 1600 x 960 and the opening zoom, a quarter note is 30 pixels wide.
LEFT, WIDTH = 475.5, 90
BUTTON, TOGGLE, SECTIONS, TIME, CHORDS = 456, 110, 140, 249, 291
VERSE = '"Verse"'
CHORUS = '"Chorus" colour #5288d8'


def at(bar, row=CHORDS):
    return f"{LEFT + (bar - 1) * WIDTH:.1f},{row}"


def both(*commands):
    for command in commands:
        together(command, command)


def rows(state, kind):
    return [line for line in state.splitlines() if line.startswith(kind + " ")]


def check(symbols, key="G", sections=(), last=BAR):
    song = agree()
    assert "tempo 120 signatures 3/4@0" in song
    assert rows(song, "key") == [f"key {key}@0"]
    assert rows(song, "section") == [
        f"section {i * 4 * BAR}+{4 * BAR} {name}" for i, name in enumerate(sections)
    ], rows(song, "section")
    expected = [f'chord {i * BAR}+{last if i == len(symbols) - 1 else BAR} "{symbol}"'
                for i, symbol in enumerate(symbols) if symbol]
    assert rows(song, "chord") == expected, rows(song, "chord")
    return song


def pictures(step):
    for p in (anna, ben):
        (p.folder / step).mkdir()
        p.do("wait-idle", f"shot {step}/chords.png")


def visible(player):
    assert rows(player.until("global Chord"), "global") == [
        "global " + name for name in ("Arrangement", "Marker", "Tempo", "Signature", "Chord")
    ]


print("1  Anna writes eight bars in G. Ben sees each chord.")
both("size 1600,960", "wait-idle")
anna.do("key cmd-,", "wait-idle", "window settings", "click #text-field", "key cmd-a",
        "type Anna", "key enter", "key cmd-w", "window main", f"click {BUTTON},{TOGGLE}", "wait-idle")
visible(anna)
for p in (anna, ben):
    p.until('person "Anna"')
    p.until('person "Ben"')
anna.do(f"double {at(1.15, TIME)}", "wait-idle", "type 3/4", "key enter", "wait-idle",
        "click #lcd-key", "wait-idle", "type G", "key enter", "wait-idle")
check([])
visible(ben)
verse = ["Gmaj7", "Em7", "Am7", "D7/F#"]
chorus = ["Cmaj7", "Bm7", "Am", "D7"]
song = verse + chorus
anna.do(f"click {BUTTON},{CHORDS}", "wait-idle")
for i, symbol in enumerate(song, 1):
    anna.do("type " + symbol, "key tab" if i < len(song) else "key enter", "wait-idle")
    check(song[:i])
pictures("1")

print("2  Ben moves the blue chorus to the front as Anna changes its second chord.")
ben.do(f"click {BUTTON},{SECTIONS}", "wait-idle",
       f"drag {at(9, SECTIONS)} {at(5, SECTIONS)}", "wait-idle",
       f"click {BUTTON},{SECTIONS}", "wait-idle",
       f"drag {at(13, SECTIONS)} {at(9, SECTIONS)}", "wait-idle")
for bar, name in [(2, "Verse"), (6, "Chorus")]:
    ben.do(f"right {at(bar, SECTIONS)}", "wait-idle", f'click "{name}"', "wait-idle")
ben.do(f"right {at(6, SECTIONS)}", "wait-idle", 'click "Color"', "wait-idle", 'click "Blue"')
check(song, sections=[VERSE, CHORUS])
anna.do(f"double {at(6.5)}", "wait-idle", "type F#m7b5")
together("key enter", f"drag {at(7, SECTIONS)} {at(1.2, SECTIONS)} 400")
chorus[1] = "F#m7b5"
check(chorus + verse, sections=[CHORUS, VERSE])

print("3  Both write bar nine at once.")
both(f"double {at(8.5)}", "wait-idle", "key tab", "wait-idle")
together("type G", "type E7")
together("key enter", "key enter")
winner = rows(agree(), "chord")[-1].split('"')[1]
assert winner in ("G", "E7"), winner
check(chorus + verse + [winner], sections=[CHORUS, VERSE])

print("4  Anna transposes the chords to B flat.")
anna.do("click #lcd-key", "wait-idle", "move #transpose-chords", "type Bb", "key enter")
verse = ["Bbmaj7", "Gm7", "Cm7", "F7/A"]
chorus = ["Ebmaj7", "Am7b5", "Cm", "F7"]
ending = [{"G": "Bb", "E7": "G7"}[winner]]
check(chorus + verse + ending, "Bb", [CHORUS, VERSE])
pictures("4")

print("5  Ben undoes just the move in Undo History.")
ben.do("key ctrl-alt-cmd-z", 'wait-for "Move Section"', 'move "Move Section"', "wait-idle",
       'click "Undo"', "wait-idle", "key ctrl-alt-cmd-z", "wait-idle")
song = verse + chorus + ending
sections = [VERSE, CHORUS]
check(song, "Bb", sections)

print("6  Ben copies two chords with Option, shortens the second and deletes the first.")
ben.do(f"click {at(1.5)}", f"click {at(2.5)} shift",
       f"drag {at(1.5)} {at(10.5)} alt 400", "wait-idle")
check(song + verse[:2], "Bb", sections)
ben.do(f"drag {at(12)} {at(12 - 1/3)}", "wait-idle")
check(song + verse[:2], "Bb", sections, 2 * BEAT)
ben.do(f"click {at(10.5)}", "key backspace")
before = check(song + [None, verse[1]], "Bb", sections, 2 * BEAT)
pictures("6")

print("7  Ben reopens the project with the global tracks visible.")
ben.do("key cmd-s", "wait-idle")
project, = (ben.folder / "settings" / "Projects").glob("*.moss")
ben.restart(project)
ben.until("sharing Connected host false unsent 0")
assert agree() == before
visible(ben)
