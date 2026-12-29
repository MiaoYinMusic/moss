"""scripts/ui-tests/run-two-windows.sh target/server scripts/ui-tests/server.py

Two fresh profiles, one keyed loopback server. The pair runner supplies anna,
ben, together, agree and expect. Keep the project directories private.
"""

from contextlib import contextmanager
import math
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import time
import wave


SONG = "Daybreak"
SECOND = "Moonrise"
THIRD = "Nightfall"
CONNECTED = "sharing Connected host false unsent 0"
LISTED = "Everyone who has joined the server"
PRIVATE = "Only people with the invitation"
# What the window calls the computer it runs on.
COMPUTER = "computer" if sys.platform == "linux" else "Mac"


@contextmanager
def server(folder, address="127.0.0.1:0"):
    # Let the listener take the free port. Reuse its address and disk after the crash.
    binary = Path(anna.child.args[0]).with_name("moss-server")
    process = subprocess.Popen([binary, "songs", address, "--key-file", "key"],
                               cwd=folder, stdout=subprocess.PIPE)
    try:
        line = reply_line(process.stdout, time.monotonic() + 30, "moss-server port")
        ready = re.fullmatch(rb"Moss listening on (127\.0\.0\.1:[1-9]\d*)", line)
        assert ready, "moss-server failed to start on loopback"
        bound = ready[1].decode()
        assert address.endswith(":0") or address == bound
        yield bound
        assert process.poll() is None, "moss-server exited early"
    finally:
        process.kill()
        process.wait(3)
        process.stdout.close()


def controls(player, kind):
    player.do("text controls.txt")
    text = (player.folder / "controls.txt").read_text(encoding="utf8")
    return re.findall(rf'^#{kind}\s+"([^"]*)"', text, re.M)


def picture(player, name):
    player.do("move 8,8", "wait-idle", f"shot {name}.png")
    with (player.folder / f"{name}.png").open("rb") as image:
        assert image.read(8) == b"\x89PNG\r\n\x1a\n", name


def settings(player):
    player.do("key cmd-,", "wait-idle", "window settings", 'wait-for "General"')


def introduce(player):
    player.do("window start")
    assert player.state().startswith("no project is open")
    settings(player)
    name = player.name.title()
    player.do("click #text-field", "key cmd-a", "type " + name, f'wait-for "{name}"')


def create(player, name):
    player.do("window start", "click #text-field", "key cmd-a",
              "type " + name, "click #choose-project")
    player.until(f'project "{name}"')
    player.do("window main")
    player.until(f'person "{player.name.title()}" me')


def share(player):
    player.do("click #show-share", f'wait-for "{LISTED}"', "click #share")
    player.until(CONNECTED)
    player.do(f'wait-for "{LISTED}"', "click #share-close")


def join_page(player, songs):
    # Open a fresh window. A positive match for the other song rules out
    # mistaking a loading, failed or empty list for a successful removal.
    player.do("key cmd-n", "wait-idle", "window start", "click #join-invite")
    for song in songs:
        player.do(f'wait-for "{song}"')
    rows = controls(player, "session")
    assert sorted(rows) == sorted(songs), (player.name, rows)


def close_page(player):
    player.do("key cmd-w", "window main")


def check_song():
    for player, other in ((anna, "Ben"), (ben, "Anna")):
        player.until(CONNECTED)
        player.until(f'person "{other}" online')
    project = expect(f'project "{SONG}"')
    assert '  region "Pulse"' in project
    digest, = re.findall(r"^    file ([a-f0-9]+)$", project, re.M)
    audio = []
    for player in (anna, ben):
        player.until(f"file {digest} here Ready")
        files = player.folder / "settings" / "Projects" / f"{SONG}.moss" / "files"
        recording, = files.glob(digest + "*.*")
        audio.append(recording.read_bytes())
    assert audio[0] and audio[0] == audio[1], "The two copies have different audio"
    together("project project.txt", "project project.txt")
    a, b = [(p.folder / "project.txt").read_bytes() for p in (anna, ben)]
    assert a.startswith(b"Project {") and a == b, "Different project models"


def add_track(player, name):
    player.do("key alt-cmd-a", "key shift-enter", "key cmd-a", "type " + name, "key enter")
    player.until(f'"{name}" Audio')


def edit(player, name):
    add_track(player, name)
    expect(f'"{name}" Audio')


def toggle_listing(hint):
    anna.do("click #show-share", "click #show-session", f'wait-for "{hint}"', "click #share-close")
    # Ben sees the change only after the server has accepted it.
    ben.do("click #show-share", f'wait-for "{hint}"', "click #share-close")
    assert CONNECTED in ben.state()


def add_server(folder, address):
    anna.do("click #add-server", "type " + address,
            "click #server-key", f"paste-file {folder}/key", "click #check-server",
            'wait-for "Copy Link"')
    assert controls(anna, "saved-server") == [address]


def first_visit(folder, address):
    print("1  Anna adds the default server, imports audio and shares a listed song")
    introduce(anna)
    anna.do("click #Sharing")
    add_server(folder, address)
    assert controls(anna, "share-through") == [address]
    picture(anna, "settings-sharing")
    anna.do("key cmd-w")
    create(anna, SONG)
    with wave.open(str(anna.folder / "Pulse.wav"), "wb") as sound:
        sound.setparams((1, 2, 48000, 0, "NONE", ""))
        sound.writeframes(b"".join(struct.pack("<h", int(8000 * math.sin(i * math.tau / 240)))
                                   for i in range(48000)))
    anna.do("key alt-cmd-a", "choose Pulse.wav", "key cmd-shift-i")
    assert '  region "Pulse"' in anna.until(" here Ready")
    share(anna)

    print("2  Ben joins the server with no project and opens Anna's song")
    introduce(ben)
    ben.do("key cmd-w", "window start", "click #join-invite", "click #text-field",
           f"paste-file {folder}/link", "click #continue-link", f'wait-for "{SONG}"')
    assert controls(ben, "session") == [SONG]
    assert controls(ben, "session-people") == ["Anna"]
    assert not controls(ben, "session-local")
    picture(ben, "join")
    ben.do(f'double "{SONG}"', "wait-for #back-to-invite", "click #choose-project")
    ben.until(CONNECTED)
    ben.do("window main")
    check_song()
    for player in (anna, ben):
        player.do("click #show-share", f'wait-for "{LISTED}"', 'wait-for "Copy"')
        picture(player, player.name + "-share")
        player.do("click #share-close")

    print("3  Both edit, then Ben shares another project on the same server")
    edit(anna, "Guitar")
    edit(ben, "Piano")
    ben.do("key cmd-n", "wait-idle")
    create(ben, SECOND)
    add_track(ben, "Bass")
    share(ben)
    join_page(anna, [SONG, SECOND])
    assert sorted(controls(anna, "session-people")) == ["Anna", "Ben"]
    close_page(anna)
    join_page(ben, [SONG, SECOND])
    ben.do(f'double "{SONG}"')
    ben.until(f'project "{SONG}"')
    ben.do("window main")
    check_song()

    print("4  Anna unlists her song, Ben keeps editing")
    toggle_listing(PRIVATE)
    join_page(anna, [SECOND])
    close_page(anna)
    edit(ben, "Keys")
    check_song()


def calls():
    """Both stay in the song. The microphones are tones, and nobody hears this."""
    print("5  Anna and Ben talk, and Ben turns Anna down")
    for player, other in ((anna, "Ben"), (ben, "Anna")):
        # macOS alone decides how long it takes to name its codecs, on a busy Mac most of a minute.
        player.until("call Ready microphone off", 120)
        player.until(f'caller "{other}" microphone off volume 0\n')
        player.do("microphone 440")
    anna.do("click #call-microphone")
    anna.until("call Ready microphone on")
    ben.until('caller "Anna" microphone on volume 0 talking')
    assert "talking" not in anna.state()
    ben.do("click #call-microphone")
    anna.until('caller "Ben" microphone on volume 0 talking')
    ben.do("click #side-people", "wait-idle")
    picture(ben, "call")
    ben.do('click "Do not hear Anna"')
    ben.until('caller "Anna" microphone on volume -inf')
    picture(ben, "silenced")
    ben.do('click "Hear Anna"', "click #hear-call")
    ben.until("call Left microphone off")
    # Wait for the server to tell Anna. With no callers the people follow immediately.
    anna.until("call Ready microphone on\nperson ")
    ben.do("click #hear-call", "click #side-people")
    ben.until('caller "Anna" microphone on volume 0 talking')
    anna.do("click #call-microphone")
    ben.until('caller "Anna" microphone off volume 0\n')
    check_song()


def return_visit(folder, address):
    print("7  Anna lists again, Ben leaves and rejoins the same local copy")
    toggle_listing(LISTED)
    ben.do("click #show-share", "click #leave-project", "click #confirm-stop")
    ben.until("sharing not shared")
    ben.do("click #share-close")
    add_track(ben, "Solo")
    assert '"Solo" Audio' not in anna.state()
    join_page(ben, [SONG, SECOND])
    assert f"On this {COMPUTER} · You left" in controls(ben, "session-local")
    ben.do(f'click "{SONG}"', 'wait-for "Rejoining will send"')
    assert controls(ben, "choose-project") == ["Rejoin"]
    picture(ben, "rejoin")
    ben.do("click #choose-project")
    ben.until(CONNECTED)
    ben.do("window main")
    expect('"Solo" Audio')
    check_song()

    print("8  Anna forgets the server, the open project still syncs")
    settings(anna)
    anna.do("click #Sharing", "click #remove-server-0",
            "wait-gone #saved-server", "wait-gone #share-through")
    assert not controls(anna, "saved-server")
    assert not controls(anna, "share-through")
    anna.do("key cmd-w", "window main")
    assert CONNECTED in anna.state()
    edit(anna, "Coda")
    check_song()

    print("9  Anna shares a song without a server, adds one, and the song moves there")
    anna.do("key cmd-n", "wait-idle")
    create(anna, THIRD)
    add_track(anna, "Cello")
    anna.do("click #show-share", "wait-idle", "window settings", 'wait-for "How to set up"')
    picture(anna, "settings-empty")
    anna.do("key cmd-w", "window main")
    picture(anna, "no-server")
    anna.do("click #share")
    anna.until("sharing Connected host true unsent 0")
    anna.do(f'wait-for "works on this {COMPUTER} only"')
    picture(anna, "this-mac")
    anna.do("click #choose-server", "wait-idle", "window settings")
    add_server(folder, address)
    anna.do("key cmd-w", "window main", "wait-for " + f'"through {address}"')
    anna.do("click #move-to-server", f'wait-for "{LISTED}"')
    picture(anna, "move")
    anna.do("click #confirm-move")
    anna.until(CONNECTED)
    assert not controls(anna, "only-here") and not controls(anna, "not-moved")
    picture(anna, "moved")
    anna.do("click #share-close")
    join_page(ben, [SONG, SECOND, THIRD])
    ben.do(f'double "{THIRD}"', "wait-for #back-to-invite", "click #choose-project")
    ben.until(CONNECTED)
    ben.do("window main")
    edit(ben, "Harp")
    expect('"Cello" Audio')


with tempfile.TemporaryDirectory(dir=anna.folder.parent) as directory:
    folder = Path(directory)
    # The protocol needs 32 bytes. Use a short repeated test value only here.
    key = "ab" * 32
    (folder / "key").write_text(key)
    with server(folder) as address:
        (folder / "link").write_text(f"moss+server://{address}/{key}")
        first_visit(folder, address)
        calls()

    print("6  Server killed, Anna edits offline, both reconnect without a retry")
    for player in (anna, ben):
        player.until("sharing Offline")
    add_track(anna, "Strings")
    assert re.search(r'^sharing Offline.* host false unsent [1-9]\d*$', anna.state(), re.M)
    assert '"Strings" Audio' not in ben.state()
    with server(folder, address):
        check_song()
        expect('"Strings" Audio')
        join_page(anna, [SECOND])
        close_page(anna)
        return_visit(folder, address)
