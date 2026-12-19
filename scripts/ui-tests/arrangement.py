"""Two people change the tempo, set markers and arrange the sections of a song:

scripts/ui-tests/run-two-windows.sh target/arrangement scripts/ui-tests/arrangement.py
"""

import re
import wave

BAR = 61_440
# At 1600 x 960, zoomed out three times, below the ruler: the sections, the markers, the
# tempo, signatures and chords, and after that the tracks, each 84 high.
SECTIONS, MARKERS, TEMPO, TRACKS = 141, 163, (174, 240), 304
MARGIN = 9


def x(bar):
    """Where a bar begins. The first one is 1, as in the ruler."""
    return 475.5 + 61.44 * (bar - 1)


def at(bar, y):
    return f"{x(bar):.1f},{y:.1f}"


def both(command):
    together(command, command)


def on_tempo(project, bpm):
    """Where a tempo is in its track, which makes room for all that there are."""
    all = [float(line.split()[1]) for line in starting(project, "tempo point")] + [120]
    room = max(15, (max(all) - min(all)) * 0.2)
    low, high = (min(all) - room) // 5 * 5, -(-(max(all) + room) // 5 * 5)
    top, bottom = TEMPO[0] + MARGIN, TEMPO[1] - MARGIN
    return bottom - (bpm - low) / (high - low) * (bottom - top)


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
# After a bar of count-in.
anna.do("wait 6.8", "key space", "wait-recorded", "microphone off", "key cmd-k", "key enter")
anna.until("recording false")
both("key g")
for _ in range(3):
    both("key cmd-left")
anna.do("click 460,141", "click 460,141", "wait-idle",
        f"drag {at(9, SECTIONS)} {at(4, SECTIONS)}", "wait-idle")
project = agree()
assert starting(project, "section") == [f'0+{3 * BAR} "Section 1"', f'{3 * BAR}+{13 * BAR} "Section 2"']
anna.do(f"double {at(2, SECTIONS)}", "wait-idle", "key cmd-a", "type Verse", "key enter",
        f"double {at(6, SECTIONS)}", "wait-idle", "key cmd-a", "type Chorus", "key enter")
project = agree()
assert [line.split('"')[1] for line in starting(project, "section")] == ["Verse", "Chorus"], project
(start, length), = regions(project)
assert start == 0 and 2 * BAR < length < 3 * BAR, (start, length)
ben.sounds()
bounce("sung.wav")

print("2  Ben lets the song slow down, and Anna's voice follows")
middle = sum(TEMPO) / 2
anna.do(f"click {at(1.5, TRACKS + 6 * 84 + 50)}", "wait-idle", "click #follow", "wait-idle")
# At 120 bpm the line is halfway up. A slower tempo lies below it, also outside of the track.
ben.do(f"double {at(2, middle)}", "wait-idle", f"double {at(3, middle)}", "wait-idle",
       f"drag {at(3, middle)} {at(3, middle + 60)}", "wait-idle")
project = agree()
first, second = starting(project, "tempo point")
assert first == f"{BAR} 120", first
slow = float(second.split()[1])
assert second.startswith(f"{2 * BAR} ") and 60 <= slow < 115, second
ben.do(f"right {at(2, on_tempo(project, 120))}", "wait-idle", 'click "Ramp to Next Tempo"', "wait-idle", "shot ramp.png")
assert starting(agree(), "tempo point")[0] == f"{BAR} 120 ramp 0.00"
for player in (anna, ben):
    player.sounds()
bounce("slower.wav")
_, end = heard_at(anna, "slower.wav")
_, before = heard_at(anna, "sung.wav")
print(f"The voice ends after {end:.2f} s instead of {before:.2f} s")
assert end > before + 0.2

print("3  Ben moves the chorus to the front while Anna marks a place")
anna.do(f"click {at(3, 115)}", "wait-idle")
# Further left the notice of the bounce lies over the track.
together("key alt-'", f"drag {at(11, SECTIONS)} {at(1.2, SECTIONS)} 400")
project = agree()
sections = starting(project, "section")
assert [line.split('"')[1] for line in sections] == ["Chorus", "Verse"], sections
(start, length), = regions(project)
assert start == 13 * BAR, start
points = starting(project, "tempo point")
print("Sections", sections, "tempo", points, "markers", starting(project, "marker"))
assert f"{14 * BAR} 120 ramp 0.00" in points and f"{15 * BAR} {second.split()[1]}" in points, points
marker, = starting(project, "marker")
for player in (anna, ben):
    player.sounds()
bounce("moved.wav")
start, end = heard_at(ben, "moved.wav")
print(f"The voice is heard from {start:.2f} to {end:.2f} s")
# The chorus takes its slower tempo along to the front.
assert abs(start - 13 * 4 * 60 / slow) < 0.1
anna.do("shot moved.png")
ben.do("shot moved.png")

print("4  Ben takes the move back. The marker of Anna stays")
ben.do("key cmd-z")
project = agree()
assert [line.split('"')[1] for line in starting(project, "section")] == ["Verse", "Chorus"]
assert starting(project, "marker") and regions(project)[0][0] == 0
bounce("back.wav")

print("5  She moves the verse behind the chorus while he moves her voice in it")
voice = TRACKS + 6 * 84 + 10
together(f"drag {at(2, SECTIONS)} {at(15, SECTIONS)} 400",
         f"drag {at(1.5, voice)} {at(2.5, voice)} 400")
project = agree()
print("Sections", starting(project, "section"), "the voice", regions(project))
assert [line.split('"')[1] for line in starting(project, "section")] == ["Chorus", "Verse"]
# If neither has seen the drag of the other, the later one decides about the region, and Moss
# tells him when that is his. Otherwise both count, and the end of the verse can cut it.
places = {start for start, _ in regions(project)}
assert places & {BAR, 13 * BAR, 14 * BAR}, places
if places == {BAR}:
    ben.until("at the same moment as your “Move Regions”")
bounce("both.wav")
