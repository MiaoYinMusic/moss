"""Two people change the tempo, set markers and arrange the sections of a song:

scripts/drive-pair.sh target/arrangement scripts/drive-arrangement.py
"""

import re
import wave

BAR = 61_440
# At 1600 x 960, zoomed out three times, below the ruler: the sections, the markers, the
# signatures and the tempo, and after that the tracks, each 84 high.
SECTIONS, MARKERS, TEMPO, TRACKS = 141, 163, (196, 262), 262


def x(bar):
    """Where a bar begins. The first one is 1, as in the ruler."""
    return 475.5 + 61.44 * (bar - 1)


def at(bar, y):
    return f"{x(bar):.1f},{y:.1f}"


def both(command):
    together(command, command)


def starting(project, kind):
    return [line[len(kind) + 1:] for line in project.splitlines() if line.startswith(kind + " ")]


def regions(project):
    """The start and length of everything on the track of the singer."""
    track = project.split('"Vocals" Audio')[1].split("\ntrack ")[0]
    return [tuple(map(int, found)) for found in re.findall(r"start (\d+) length (\d+)", track)]


def bounce(name):
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    _, _, peak, db = compare(name)
    assert peak > 0.05, "Silence"
    assert db <= -60, "The two hear different things"


def heard_at(player, name):
    """When the sound begins and ends, in seconds."""
    with wave.open(str(player.folder / name)) as file:
        rate, data = file.getframerate(), file.readframes(file.getnframes())
    loud = [i for i in range(0, len(data) // 6, 48)
            if abs(int.from_bytes(data[6 * i:6 * i + 3], "little", signed=True)) > 2**23 * 0.02]
    return loud[0] / rate, loud[-1] / rate


print("1  Anna sings two bars and divides the song into sections")
both("size 1600,960")
anna.do("click 359,688", "microphone 330", "key enter", "key cmd-k", "key r")
anna.until("recording true")
anna.do("wait 4.4", "key space", "microphone off", "key cmd-k", "key enter")
anna.until("recording false")
both("key g")
for _ in range(3):
    both("key cmd-left")
anna.do("click 460,141", "click 460,141", "wait-idle",
        f"drag {at(9, SECTIONS)} {at(4, SECTIONS)}", "wait-idle")
project = agree()
assert starting(project, "section") == [f'0+{3 * BAR} "Section 1"', f'{3 * BAR}+{8 * BAR} "Section 2"']
anna.do(f"double {at(2, SECTIONS)}", "wait-idle", "key cmd-a", "type Verse", "key enter",
        f"double {at(6, SECTIONS)}", "wait-idle", "key cmd-a", "type Chorus", "key enter")
project = agree()
assert [line.split('"')[1] for line in starting(project, "section")] == ["Verse", "Chorus"], project
(start, length), = regions(project)
assert start == 0 and 2 * BAR < length < 3 * BAR, (start, length)
ben.until("sound here Some(UpToDate)")
bounce("sung.wav")

print("2  Ben lets the song slow down, and Anna's voice follows")
top, bottom = TEMPO
middle = (top + bottom) / 2
anna.do(f"click {at(1.5, TRACKS + 6 * 84 + 50)}", "wait-idle", "click #follow", "wait-idle")
# The pencil makes a point wherever one clicks.
ben.do("key t", "key p") if False else None
ben.do(f"double {at(1.5, middle)}", "wait-idle", f"double {at(3, middle)}", "wait-idle")
project = agree()
print("\n".join(project.splitlines()[:12]))
