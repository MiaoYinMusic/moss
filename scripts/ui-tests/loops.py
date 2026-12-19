"""Anna loops a region at its edge and Ben pastes copies of it in a row:

scripts/ui-tests/run-two-windows.sh target/loops scripts/ui-tests/loops.py
"""

import re

BAR = 61_440
# At 1600 x 960 with the global tracks, zoomed out three times. Each track is 84 high.
VOCALS = 304 + 6 * 84


def at(bar, part, pixels=0):
    """A time, counted from 1 as in the ruler, and a part of the height of the track."""
    return f"{475.5 + 61.44 * (bar - 1) + pixels:.1f},{VOCALS + 84 * part:.1f}"


def both(command):
    together(command, command)


def regions(project):
    track = project.split('"Vocals" Audio')[1].split("\ntrack ")[0]
    return [line.strip() for line in track.splitlines() if line.strip().startswith("region ")]


def starts(project):
    return sorted(int(re.search(r"start (\d+)", line)[1]) / BAR + 1 for line in regions(project))


def bounce(name):
    for player in (anna, ben):
        player.sounds()
    both("key cmd-b")
    both("choose " + name)
    both("click #bounce-ok")
    for player in (anna, ben):
        player.until(f"Bounced to “{name}”")
    left, _, peak, db = compare(name)
    assert peak > 0.05, "Silence"
    assert db <= -60, "The two hear different things"
    return left


print("1  Anna sings two bars and trims them with the lower half of the edge")
both("size 1600,960")
anna.do("click 359,688", "microphone 330", "key enter", "key cmd-k", "key r")
anna.until("recording true")
anna.do("wait 6.8", "key space", "wait-recorded", "microphone off", "key cmd-k", "key enter")
anna.until("recording false")
both("key g")
for _ in range(3):
    both("key cmd-left")
line, = regions(agree())
print(line)
length = int(re.search(r"length (\d+)", line)[1])
end = 1 + length / BAR
anna.do(f"drag {at(end, 0.6, -3)} {at(3, 0.6, -3)}", "wait-idle")
line, = regions(agree())
assert f"length {2 * BAR}" in line, line

print("2  She drags the upper half to the right, and Ben hears it four times")
anna.do(f"move {at(3, 0.4, -3)}", "wait-idle", "shot handle.png",
        f"down {at(3, 0.4, -3)}", f"move {at(6, 0.4)}", f"move {at(9, 0.4)}", "shot drag.png",
        f"up {at(9, 0.4)}", "wait-idle")
line, = regions(agree())
print(line)
assert line.endswith(f"loops until {8 * BAR}"), line
anna.do("shot looped.png")
left = bounce("looped.wav")
pass_length = 2 * 2 * 48_000  # two bars at 120 bpm
first, third = (left[i * pass_length + 24_000:(i + 1) * pass_length - 24_000] for i in (0, 2))
assert max(abs(a - b) for a, b in zip(first, third)) / 2**23 < 0.001, "The third pass differs"

print("3  Ben copies it and pastes three times in a row")
anna.do("key cmd-z", "wait-idle")
line, = regions(agree())
assert "loops" not in line, line
ben.do(f"click {at(2, 0.5)}", "wait-idle", "key cmd-c", "key cmd-v", "key cmd-v", "key cmd-v",
       "wait-idle", "shot pasted.png")
project = agree()
assert starts(project) == [1, 3, 5, 7], starts(project)
pasted = bounce("pasted.wav")
size = min(len(left), len(pasted), 8 * 2 * 48_000)
inner = [i for i in range(0, size, 7) if pass_length - 24_000 > i % pass_length > 24_000]
assert max(abs(left[i] - pasted[i]) for i in inner) / 2**23 < 0.001, "Copies differ from a loop"

print("4  Anna takes nothing back of his. He undoes two of them, and pastes one again")
ben.do("key cmd-z", "key cmd-z", "wait-idle")
assert starts(agree()) == [1, 3]
ben.do("key cmd-v", "wait-idle")
assert starts(agree()) == [1, 3, 5]
