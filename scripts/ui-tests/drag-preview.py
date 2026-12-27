"""A file drag changes only the preview until the file lands."""
import re
import wave


def project():
    anna.do("project snapshot.txt")
    return (anna.folder / "snapshot.txt").read_bytes()


def preview():
    state = anna.until('preview "loop.wav" start ')
    return int(re.search(r'preview "loop.wav" start (\d+)', state)[1])


with wave.open(str(anna.folder / "loop.wav"), "wb") as wav:
    wav.setparams((1, 2, 48000, 0, "NONE", ""))
    wav.writeframes((b"\x00\x20" * 48 + b"\x00\xe0" * 48) * 500)

anna.do("size 1440,928", "wait-idle")
before = project()
anna.do("drag-file 653,193 loop.wav")
snapped = preview()
anna.do("shot preview.png")
assert project() == before
anna.do("exit-file", "shot exited.png")
assert "preview " not in anna.state()
assert project() == before

anna.do("drag-file 653,193 loop.wav", "move 653,193 ctrl-shift")
start = preview()
assert start > 0 and start != snapped, (start, snapped)
anna.do("drop-file", "wait-idle", "shot dropped.png")
state = anna.until('region "loop"')
assert "preview " not in state
assert state.count("  region ") == 1, state
assert f'region "loop" start {start} ' in state, state
