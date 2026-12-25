"""scripts/ui-tests/run-two-windows.sh target/new-track scripts/ui-tests/new-track.py"""

import json
import re
import time
import wave

both = lambda *commands: [together(command, command) for command in commands]


def names(project):
    return re.findall(r'^track \d+ "([^"]*)"', project, re.M)


def listening(player):
    """The tracks that are monitored or record-enabled on this computer."""
    return re.findall(r'^monitor "([^"]*)" I (\w+) R (\w+) (\w+)$', player.state(), re.M)


number = 0


def send(method, **params):
    global number
    number += 1
    message = dict(jsonrpc="2.0", id=number, method=method, params=params)
    client.stdin.write((json.dumps(message) + "\n").encode())
    return number


def receive(key):
    reply = json.loads(reply_line(client.stdout, time.monotonic() + 30, f"MCP request {key}"))
    assert reply["id"] == key and not reply["result"].get("isError"), reply
    return reply["result"]


def tool(name, **arguments):
    result = receive(send("tools/call", name=name, arguments=arguments))
    return json.loads(result["content"][0]["text"])


def delete_all(player):
    while len(rows := names(agree())) > 1:
        # The main output has no row.
        last = 159 + 84 * (min(len(rows) - 1, 8) - 1)
        player.do("click 267,159", f"click 267,{last} shift", "key cmd-backspace", "wait-idle")
        if last > 159:
            player.do("click #confirm-delete", "wait-gone #confirm-delete")


def open_cards(player):
    player.do("key alt-cmd-n", "wait-for #cancel-track", "wait-idle")


both("size 1440,900", "wait-idle")
before = agree()
rest = names(before)[1:]

print("1  Anna makes three tracks with an instrument that she has searched for")
anna.do("click 267,159")
open_cards(anna)
# These letters are for the search, and the next Return only takes the instrument.
anna.do("click #new-slot", 'wait-for #plugin-choice "Drums"', "type syn", 'wait-gone #plugin-choice "Drums"',
        "shot search.png", "key enter", "wait-gone #clear-search", 'wait-for #new-slot "Synth"',
        "click #new-track-details", "click #new-track-name", "type Pads", "click #more-tracks",
        "click #more-tracks", "click #new-color-6", "wait-idle", "shot details.png")
assert agree() == before
anna.do("key enter", "wait-gone #create-track")
made = expect('"Pads 3"')
assert names(made) == ["Synth", "Pads 1", "Pads 2", "Pads 3", *rest], made
assert made.count('  slot "Synth" of "everybody"') == 3, made
anna.do("key cmd-z", "wait-idle")
assert agree() == before
anna.do("key cmd-shift-z", "wait-idle")
assert agree() == made
anna.do("key cmd-z", "wait-idle")
assert agree() == before

print("2  Two microphones listen on her Mac only, and not again after Undo and Redo")
open_cards(anna)
anna.do("key right", "key down", "wait-for #new-input-7", "click #new-input-7", "wait-gone #new-input-7",
        "click #new-track-name", "type Mic", "click #more-tracks", "click #new-monitoring",
        'wait-for #new-track-hint "Only 8 inputs. The other track keeps Input 1 and is not monitored."',
        "click #new-record-enable",
        'wait-for #new-track-hint "and is not monitored or record-enabled."', "shot too-few.png",
        "click #new-input", "wait-for #new-input-2", "click #new-input-2", "wait-gone #new-input-2",
        'wait-for #new-input "Input 3 and following"', "wait-gone #new-track-hint", "shot microphones.png",
        "key enter", "wait-gone #create-track")
anna.until('monitor "Mic 2" I true R true Input')
assert listening(anna) == [(name, "true", "true", "Input") for name in ("Mic 1", "Mic 2")]
expect('"Mic 2" Audio')
assert not listening(ben)
anna.do("key cmd-z", "wait-idle")
assert agree() == before
anna.do("key cmd-shift-z", "wait-idle")
expect('"Mic 2" Audio')
assert not listening(anna)

print("3  Ben deletes the bus and the selected track while Anna has the window open")
anna.do("click 267,243", "wait-idle")
anna.until('selected track Some("Mic 1")')
open_cards(ben)
ben.do("click #new-track-details", "click #new-track-name", "type Echo", "key tab", "key tab", "key b",
       "wait-gone #create-track")
expect('"Echo" Bus')
open_cards(anna)
anna.do("click #details-output", 'wait-for #details-output-1 "Echo"', "click #details-output-1",
        "wait-gone #details-output-1")
ben.do("key cmd-backspace")
assert '"Echo"' not in agree()
anna.do("key enter", 'wait-for #new-track-problem "no longer exists"', "shot no-output.png")
assert '"Echo"' not in agree()
anna.do("click #details-output", "wait-for #details-output-0", "click #details-output-0",
        "wait-gone #details-output-0", "wait-gone #new-track-problem")
ben.do("click 267,243", "wait-idle")
ben.until('selected track Some("Mic 1")')
ben.do("key cmd-backspace", "wait-idle")
assert '"Mic 1"' not in agree()
anna.do("key enter", "wait-gone #create-track")
assert names(expect('"Inst 1" Instrument')) == ["Synth", "Inst 1", "Mic 2", *rest]

print("4  Without tracks both see the cards. Anna is about to type a name when Ben is faster")
delete_all(ben)
both("wait-for #create-track", "wait-idle")
anna.do("click #new-track-name", "wait-idle", "shot empty.png")
ben.do("key s")
expect('"Inst 1" Instrument')
anna.do("wait-for #cancel-track", "type Lead", "key enter", "wait-gone #create-track")
assert names(expect('"Lead"')) == ["Inst 1", "Lead", "Stereo Out"]

print("5  A file dropped on the cards is imported")
delete_all(anna)
with wave.open(str(anna.folder / "Loop.wav"), "wb") as wav:
    wav.setparams((1, 2, 48000, 0, "NONE", ""))
    wav.writeframes(bytes(96000))
anna.do("wait-for #create-track", "wait-idle", "drag-file #new-audio Loop.wav", "wait-gone #create-track",
        "shot file.png", "exit-file", "wait-for #create-track", "drag-file #new-audio Loop.wav", "drop-file")
for player in (anna, ben):
    player.files(1)
    player.do("wait-gone #create-track")
assert names(agree()) == ["Loop", "Stereo Out"]

print("6  An agent makes two tracks and prepares them for a recording on Anna's Mac")
anna.do("key cmd-,", "wait-idle", "window settings", 'click "Agents"', "size 640,480",
        "wait-idle", "click #allow-agents", "key cmd-w", "window main")
anna.agents()
with mcp() as client:
    receive(send("initialize", protocolVersion="2025-06-18", capabilities={},
                 clientInfo={"name": "Track test", "version": "1"}))
    first = send("tools/call", name="look", arguments={})
    anna.do('wait-for "wants to work" 20', "click #agent-allow")
    receive(first)

    def prepare(first_input):
        return tool("do", label="Two microphones", actions=[
            dict(do="add_track", kind="audio", name="Left", **{"as": "left"}),
            dict(do="add_track", kind="audio", name="Right", **{"as": "right"}),
            dict(do="set_track_inputs", tracks=["left", "right"], first=first_input),
            dict(do="monitor_tracks", tracks=["left", "right"], on=True),
            dict(do="arm_tracks", tracks=["left", "right"], on=True)])

    result = prepare(5)
    expect('"Right" Audio')
    assert listening(anna) == [(name, "true", "true", "Input") for name in ("Left", "Right")]
    assert not listening(ben)
    tool("undo", step=result["step"])
    assert names(agree()) == ["Loop", "Stereo Out"]
    # There are eight inputs. The tracks stay, but nothing listens.
    result = prepare(99)
    assert "error" in result["done"][2] and "error" not in result["done"][1], result
    assert names(expect('"Right" Audio')) == ["Loop", "Left", "Right", "Stereo Out"]
    assert not listening(anna)
