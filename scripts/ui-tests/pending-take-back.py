"""Two people move a section at the same moment while one of them records. His Moss cannot take
his move back before he is done, and she sees that:

scripts/ui-tests/run-two-windows.sh target/pending scripts/ui-tests/pending-take-back.py
"""

import time

BAR = 61_440
# At 1600 x 988, zoomed out three times, as in arrangement.py.
SECTIONS, VOICE = 169, 332 + 6 * 84 + 50
WAITS = " not-taken-back"
# Also with MOSS_DRIVE_LANGUAGE=zh-Hans, for the pictures.
TOLD = "One of Ben’s steps hasn’t been taken back yet.", "Ben 有一个步骤尚未收回。"


def at(bar, y):
    return f"{475.5 + 61.44 * (bar - 1):.1f},{y}"


def both(*commands):
    for command in commands:
        together(command, command)


def sections(project):
    """The first bar of each and its name."""
    lines = [line.split(" ", 1)[1] for line in project.splitlines() if line.startswith("section ")]
    return [(int(line.split("+")[0]) // BAR + 1, line.split('"')[1]) for line in lines]


def is_told(state):
    return any(text in state for text in TOLD)


def names(project):
    return [name for _, name in sections(project)]


def cross(later):
    """Both move a section, each before knowing what the other one does, and he lets go so many
    milliseconds later, or she if there are fewer than none. Whoever comes second at the server has
    to take it back. If that is Anna, it happens at once. Returns whether his waits, and whether
    hers was taken back."""
    first, second, third = names(agree())
    ben.do(f"click {at(6, 143)}", "key r")
    ben.until("recording true")
    ben.do("wait 2.5")
    anna.until(" recording [")
    together(f"drag {at(10, SECTIONS)} {at(1.2, SECTIONS)} {400 - min(0, later)}",
             f"drag {at(2, SECTIONS)} {at(8.8, SECTIONS)} {400 + max(0, later)}")
    end = time.monotonic() + 1.5
    # The line comes after five seconds, on a slow computer later. Too late costs only one try.
    for state in anna.states(12):
        if WAITS in state:
            return True, False
        hers_went = names(state) == [second, first, third]
        if hers_went and time.monotonic() > end:
            break
    print(f"{later} ms later,", "hers was second" if hers_went else "one knew what the other did")
    ben.do("key space", "wait-recorded", "key cmd-z")
    return False, hers_went


print("1  Anna sings two bars, and the song gets three sections")
both("size 1600,988")
anna.do("click 359,716", "microphone 330", "key enter", "key cmd-k", "key r")
anna.until("recording true")
# After a bar of count-in.
anna.do("wait 6.8", "key space", "wait-recorded", "microphone off", "key cmd-k",
        "key enter")
both("key g")
for _ in range(3):
    both("key cmd-left")
for start, name in ((1, "Verse"), (5, "Chorus"), (9, "Outro")):
    anna.do("click 460,169", "wait-idle",
            f"drag {at(start + 8, SECTIONS)} {at(start + 4, SECTIONS)}", "wait-idle",
            f"double {at(start + 1, SECTIONS)}", "wait-idle", "key cmd-a", "type " + name,
            "key enter", "wait-idle")
project = agree()
assert sections(project) == [(1, "Verse"), (5, "Chorus"), (9, "Outro")], sections(project)
both("click #side-people", "wait-idle")
ben.do(f"click 359,{VOICE}", "microphone 330", "key cmd-k", "wait-idle")
anna.do("move 700,560", "wait-idle", "shot before.png")
assert WAITS not in anna.state()

print("2  Ben records while both move a section at the same moment")
later = middle = misses = 0
for tries in range(1, 21):
    waits, hers_went = cross(later)
    if waits:
        break
    if hers_went:
        later = middle = later + 12
        misses = 0
    else:
        # Nobody can see which of them knew. So look on both sides, further away each time.
        misses += 1
        later = middle + (misses + 1) // 2 * (-12 if misses % 2 else 12)
assert waits, "Ben never came second at the server without knowing her move"
print(f"His move waits after {tries} tries, {later} ms later")
state = anna.state()
assert is_told(state), state
assert f'person "Ben" online playing recording ["Vocals"]{WAITS}' in state, state
anna.do("wait-idle", "shot pending.png")

print("3  He leaves, she opens the song again, and it still waits")
project, = (ben.folder / "settings" / "Projects").glob("*.moss")
ben.do("quit")
assert ben.child.wait(15) == 0, "Ben failed on exit"
anna.until(f'person "Ben"{WAITS}')
anna.do("wait-idle", "shot offline.png")
anna.restart(anna.folder / "Song.moss")
state = anna.until(f'person "Ben"{WAITS}')
assert not is_told(state), "She has read it before"
anna.do("size 1600,988", "wait-idle", "shot reopened.png")

print("4  He comes back, and his Moss settles it")
ben.start("back.txt", str(project))
ben.do("window main")
anna.do(f'wait-state 0 "{WAITS}" 30')
state = agree()
print("Both have", sections(state))
anna.do("size 1600,988", "wait-idle", "shot settled.png")
assert not is_told(anna.state())
