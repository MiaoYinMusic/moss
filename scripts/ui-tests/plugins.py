#!/usr/bin/env python3
"""Run directly or as a story for run-two-windows.sh. Builds the plug-in of the guide with
the command of the guide, hands it to Moss like an agent, and checks that Ben, who does not
have it, hears the same. MOSS_CLAP_INCLUDE=.../clap/include takes the official headers."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

if "anna" not in globals():
    pair = Path(__file__).with_name("run-two-windows.sh")
    os.environ["MOSS_DRIVE_PLUGINS_ANNA"] = os.environ["MOSS_DRIVE_PLUGINS_BEN"] = ""
    os.environ.setdefault("MOSS_DRIVE_TIMEOUT", "300")
    os.execv(pair, [str(pair), sys.argv[1] if len(sys.argv) > 1 else "target/plugins", __file__])

profile = anna.folder / "settings"
work = anna.folder / "work"
number = 0
# What Moss gives the agent with its first add. Once Anna allows that, later builds bring it.
key = None


def send(method, params, notify=False):
    global number
    number += 1
    msg = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        msg["id"] = number
    client.stdin.write((json.dumps(msg) + "\n").encode())
    client.stdin.flush()
    return number


def receive(key, fails=False):
    msg = json.loads(reply_line(client.stdout, time.monotonic() + 60, f"MCP request {key}"))
    assert msg.get("id") == key and "result" in msg, msg
    text = msg["result"]["content"][0]["text"]
    failed = bool(msg["result"].get("isError"))
    # A job that is still running has not failed yet.
    if fails and not failed and json.loads(text).get("finished") is False:
        return None
    assert failed == fails, text
    return text if fails else json.loads(text)


def tool(name, fails=False, **args):
    return receive(send("tools/call", {"name": name, "arguments": args}), fails)


def complete(answer, fails=False):
    while True:
        state = tool("job", fails=fails, job=answer["job"])
        if fails and state:
            return state
        if not fails and state["finished"]:
            assert "key" not in state, "Others with the same name can read a job"
            return state["result"]


def add(bundle):
    global key
    answer = tool("plugin", action="add", path=str(bundle), **({"key": key} if key else {}))
    key = answer.get("key", key)
    return answer


def build(code, command):
    (work / "plugin.c").write_text(code, encoding="utf8")
    subprocess.run(["bash", "-euc", command], cwd=work, check=True)


def edit(label, *actions):
    return tool("do", label=label, actions=list(actions))


def builds():
    return re.findall(r"^    build (\w+)$", agree(), re.M)


def bounce(name):
    # Ben has only the rendered file. It must have the sound of the build that plays here.
    deadline = time.monotonic() + 60
    while True:
        agree()
        states = [person.state() for person in (anna, ben)]
        if all("sound here Some(UpToDate)" in s and "job Rendering" not in s for s in states):
            break
        assert time.monotonic() < deadline, "The rendered file did not arrive"
        time.sleep(.2)
    for command in ("key cmd-b", f"choose {name}", "click #bounce-ok"):
        together(command, command)
    for person in (anna, ben):
        assert "Without these effects" not in person.until(f"Bounced to “{name}”").partition(
            f"Bounced to “{name}”")[2].partition("\n")[0]
    _, _, peak, db = compare(name, may_ring=True)
    assert peak > .01 and db < -90, f"They hear something different: {db:.1f} dB"
    return peak


def story():
    global slot, client
    send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": {"name": "Codex", "version": "test"}})
    reply_line(client.stdout, time.monotonic() + 60, "initialize")
    send("notifications/initialized", {}, True)
    # The guide needs neither consent nor a project.
    guide = tool("plugin", action="guide", topic="clap")["guide"]
    command = re.search(r"```sh\n(.*?)```", guide, re.S)[1]
    plist = re.search(r"```xml\n(.*?)```", guide, re.S)[1]
    code = re.search(r"```c\n(.*?)```", guide, re.S)[1]
    (work / "Name.clap/Contents").mkdir(parents=True)
    (work / "Name.clap/Contents/Info.plist").write_text(plist, encoding="utf8")
    (work / "clap").mkdir()
    headers = os.getenv("MOSS_CLAP_INCLUDE") or Path(__file__).with_name("clap")
    (work / "clap/include").symlink_to(Path(headers).resolve())
    build(code, command)
    bundle = work / "Name.clap"

    anna.do("size 1560,928", "key cmd-,", "wait-idle", "window settings", 'click "Agents"',
            "size 640,480", "wait-idle", "click #allow-agents", "key cmd-w",
            "window main")
    anna.agents()
    first = send("tools/call", {"name": "look"})
    anna.do('wait-for "wants to work"', "click #agent-allow")
    receive(first)

    # Nothing is copied or loaded before the person has agreed.
    job = add(bundle)
    anna.do('wait-for "wants to add"', "shot question.png")
    assert not any((profile / "Plug-ins").iterdir()), "Copied before Allow"
    anna.do("click #plugin-no")
    print(complete(job, fails=True))
    print(complete(add(bundle), fails=True))
    anna.do("key cmd-,", "wait-idle", "window settings", 'click "Agents"', "wait-idle",
            "shot agents.png", "click #retry-plugins", "key cmd-w", "window main")
    job = add(bundle)
    anna.do('wait-for "wants to add"', "click #plugin-yes")
    started = time.monotonic()
    result = complete(job)
    print(f"First build after {time.monotonic() - started:.1f} s", json.dumps(result))
    assert result["installed"] and result["build"] == 1 and not result["plugins"][0]["problems"]
    assert key, "The first add gives the agent a key"

    made = edit(
        "Play through the new plug-in",
        dict(do="add_track", kind="instrument", name="Guide", instrument="Synth",
             preset="Warm Pulse Pad", **{"as": "keys"}),
        dict(do="add_region", track="keys", at="1", length="2 bars",
             notes=[["1", "2 bars", ["C3", "E3", "G3"], 90]]),
        dict(do="add_effect", track="keys", effect="Example Gain"))
    print(json.dumps(made))
    strip = tool("read", kind="strip", track="Guide")
    slot = strip["plug_ins"][-1]["id"]
    before = bounce("plain.wav")
    turned = edit("Softer", dict(do="set_parameter", slot=slot, parameter="Gain", value=48 / 72))
    # The song has the new value only when the plug-in has handed over its settings.
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        steps = tool("read", kind="history").get("parameter_steps", [])
        if steps and steps[0]["finished"]:
            break
        time.sleep(.1)
    else:
        raise AssertionError(f"Parameter change did not finish: {steps[:1]}")
    print(turned, steps[:1])
    softer = bounce("softer.wav")
    print(f"The knob: {before:.3f} to {softer:.3f}")
    assert abs(softer / before - 10 ** (-12 / 20)) < .02, "Expected -12 dB"

    # Another client that calls itself Codex has no key, so Anna is asked for it.
    agent = client
    with mcp() as client:
        send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                            "clientInfo": {"name": "Codex", "version": "other"}})
        reply_line(client.stdout, time.monotonic() + 60, "initialize")
        send("notifications/initialized", {}, True)
        job = tool("plugin", action="add", path=str(bundle))
        anna.do('wait-for "Codex wants to add"', "click #plugin-no")
        print("Same name without the key:", complete(job, fails=True))
    client = agent

    # The next build halves the sound. The knob stays where it is. Nobody is asked.
    assert code.count("* (float)s->gain") == 1
    first = builds()
    half = code.replace("* (float)s->gain", "* (float)s->gain * 0.5f")
    build(half, command)
    job = add(bundle)
    assert "key" not in job, "A key that Anna allowed stays"
    result = complete(job)
    assert result["installed"] and result["build"] == 2 and result["replaced"] == 1, result
    deadline = time.monotonic() + 60
    while builds() == first:
        if time.monotonic() >= deadline:
            raise AssertionError("The new plug-in build did not reach both projects")
        time.sleep(.1)
    halved = bounce("halved.wav")
    print(f"The new build: {softer:.3f} to {halved:.3f}")
    assert abs(halved / softer - .5) < .02, "The new build does not play everywhere"

    # Somebody changes the copy in the profile while the next build is checked. Moss
    # does not load it to compare settings, says so, and replaces it.
    installed = next((profile / "Plug-ins").glob("*/Name.clap"))
    job = add(bundle)
    deadline = time.monotonic() + 30
    while not any((profile / "Plug-ins").glob(".stage-*")):
        assert time.monotonic() < deadline, "The check does not begin"
        time.sleep(.02)
    (installed / "Contents/changed.txt").write_text("changed", encoding="utf8")
    result = complete(job)
    print("Changed during the check:", json.dumps(result))
    assert result["installed"] and result["build"] == 3, result
    assert any("changed since the person allowed it" in remark
               for remark in result["plugins"][0]["remarks"]), result
    assert not tool("plugin", action="look")["plugins"][0]["changed"]

    # A build that fails leaves the installed one alone.
    for name, bad, word in [
        ("infinite", code.replace("* (float)s->gain", "/ 0.0f"), "finite"),
        ("crash", code.replace("const uint32_t count =", "abort(); const uint32_t count ="),
         "sound"),
    ]:
        build(bad, command)
        answer = complete(add(bundle), fails=True)
        print(name, answer)
        assert word in answer, answer
    assert tool("plugin", action="look")["plugins"][0]["build"] == 3
    assert abs(bounce("kept.wav") - halved) < .001

    # Somebody changes the copy in the profile. The next copy on the track does not start
    # before Anna allows the changed files, the way she allowed the first build.
    def running(state):
        return len(re.findall(r"^    here (Ready|Late)", state, re.M))

    ready = running(anna.state())
    installed = next((profile / "Plug-ins").glob("*/Name.clap"))
    (installed / "Contents/changed.txt").write_text("changed", encoding="utf8")
    edit("Second gain", dict(do="add_effect", track="Guide", effect="Example Gain"))
    anna.until("changed since you allowed it")
    anna.do('wait-for "has changed since you allowed it"', "shot changed.png")
    assert tool("plugin", action="look")["plugins"][0]["changed"]
    anna.do("click #plugin-yes")
    # The notice of the slot that did not start stays in the list.
    for state in anna.states(60):
        if running(state) > ready:
            break
    else:
        raise AssertionError("The allowed files did not start. Check state.txt")
    assert not tool("plugin", action="look")["plugins"][0]["changed"]

    # The picture has to say "Added by Codex". Rows of the list are no controls.
    anna.do("key cmd-,", "wait-idle", "window settings", 'click "Plug-ins"', "wait-idle",
            "wait 0.5", "shot plugins.png", "key cmd-w", "window main")
    print(json.dumps(tool("plugin", action="look")))


work.mkdir()
with mcp() as client:
    story()
