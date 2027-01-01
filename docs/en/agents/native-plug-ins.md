# Native plug-ins written by agents

[中文](../../zh/agents/native-plug-ins.md)

This guide is for people who commission or write native plug-ins. A plug-in runs with your permissions. Allow only builds you trust. So far this works only in Moss for macOS. See [MCP](mcp.md) for connection and tool calls.

## From idea to installation

1. A asks an agent, “Write me a filter that opens and closes with the beat.”
2. The agent reads the Moss instructions (`guide` in the `plugin` tool), agrees on the sound, knobs and folder with A, then writes and builds the code with its own tools.
3. The agent submits the build to Moss. **The first time this agent submits this path, Moss asks A for permission in the window.** The prompt shows the agent and path. Only a mouse click on Allow counts. The agent can’t approve its own build through MCP. With its first submission the agent gets a key of its own, which counts once A allows it. The agent presents it with every later build. Moss goes by this key, not by the name that the agent gives itself. Another program with the same name has no key and must ask A itself. Builds that the agent sends with its key while A has not answered yet belong to the same question.
4. Moss copies the plug-in and checks it in a separate process. It installs the copy only if it passes and returns the result to the agent.
5. A says, “It opens too fast.” The agent revises the plug-in and submits it again. Active instances switch to the new build and keep their knob settings. A failed check leaves the existing build alone.
6. If B lacks the plug-in, B can hear its sound on a track through a rendered file. Plug-ins on buses and Stereo Out need a local installation. See [How collaborators hear third-party effects](../features/mixing.md#how-collaborators-hear-third-party-effects).

## Why native plug-ins

On 2026-12-18 the team decided to support native plug-ins first, with Moss [extensions](extensions.md) to follow. VST3, Audio Unit and CLAP have public interfaces that agents already know how to use. Other DAWs that support the same format can use the plug-ins too. Native code runs with the user’s permissions, so the person must approve installation. The project never automatically sends code to run on a collaborator’s computer.

## Checks before installation

Submit a bundle outside the Moss profile folder. The limits are 500 MB, 20,000 directory entries and 16 plug-ins per bundle. Links inside the bundle must stay inside it.

Moss loads plug-ins only in child processes. Each plug-in gets up to 60 seconds in total. Opening a plug-in and loading settings each get up to 15 seconds. Other individual steps get up to 5 seconds. Cancelling the job stops the checks.

- Moss checks loading, parameters, outputs, side chain support, note input and output, latency and tail length.
- It sends audio and notes in blocks ranging from 1 to 512 frames. After stopping, it checks whether the output goes quiet.
- It tests up to 200 writable parameters at both extremes, then tries several combinations, with a 20-second budget. It skips hidden and read-only parameters and internal VST3 helpers. Results give the tested and eligible counts.
- It reopens the plug-in and compares the sound.
- It saves settings and loads them in a fresh process to compare values. If the initial sound is repeatable and restoring a changed sound gives the default sound, the check fails. Other sound differences trigger a warning to check smoothing and randomness.
- A replacement must keep every previous plug-in ID and load settings saved by the previous build. Moss warns about missing parameters or changed ranges. If the previous build can’t save settings for comparison, Moss reports that as a warning.
- Moss checks for invalid output values and measures processing time. After a crash, it reports how the process ended and displays up to 20 lines from the last 4 KiB it captured from stderr. The first line shown may start partway through a line.

## Installation and project records

Moss stores bundles in `Plug-ins` inside the profile folder. It leaves the plug-in folders in `/Library` and `~/Library` alone. Each bundle has a folder with its original path, agent, build number and SHA-256 hash. It also keeps the SHA-256 of each allowed agent’s key, but not the key itself.

Before every load, Moss compares the files with that hash. It also checks every bundle when Moss starts, so a project that opens gets only checked builds. If the files differ, Moss doesn’t load the plug-in and asks A in the window, just as the first time, that it has changed since A allowed it. Allow records the files as they are now, as a new build number. Like a new build, they wait for a recording or bounce to end and for running copies to save their settings, and then every copy starts again. Decline keeps the plug-in from loading, also in other projects. Moss asks again after A lets declined requests ask again in Settings → Agents, and once after its next start. A new build from the allowed agent replaces the changed copy without a question. Its check loads the old copy to compare settings only if the old files are still the allowed ones, and looks at them right before.

If Moss cannot read the files, there is no question, because it could not record what A allows. Settings → Plug-ins names the bundle, and the next load tries again. Settings → Plug-ins also marks changed bundles, even while no project is open.

Moss compares the files once more after the plug-in process has opened them, and ends the process if they changed meanwhile.

**What this check cannot do.** It finds files that changed by accident, and changes by programs that do not know about it. It is no barrier against a program that wants to get around it. Moss runs with A’s rights, and so does every other program that A starts, including plug-ins and agents that may use a shell. Such a program can change the record beside the bundle together with the files, add a key of its own to it, or swap the files for the moment in which they open. Moss then loads them without a question. So allow only agents that you trust with your files.

Permissions from Moss 0.2.8 and earlier name only the agent. Moss still reads them, and installed builds keep loading. The agent’s next build asks A once more. After that, the agent uses its key.

Moss swaps the whole folder at once. Even after a power interruption, you get either the old build or the new one. Settings → Plug-ins shows “Added by …” and lets you move the bundle to the Trash. Moss skips only damaged folders and identifies them in Settings. Submit the build again to repair one.

The first build you submit from a path must use IDs that no installed plug-in uses. If the same plug-in later exists in both the profile and a system folder, the profile copy takes precedence.

Before switching builds, Moss saves settings for active instances that the local user owns and finishes writing automation. It waits for recording, bouncing or export to finish. After 10 seconds, an unresponsive instance or a failed save can fall back to the last saved settings. If settings are still pending for another reason, Moss stops the replacement and asks the person to restart the instance and try again.

Each project slot records the first 16 bytes of the build’s SHA-256 hash. This prevents a cached render from passing for the sound of a new build. The record is automatic. Undo and restoring an earlier version leave it alone. Switching to an ordinary installation clears it. If one person has different builds on two Macs, each Mac records its build once without repeatedly overwriting the other. Projects that don’t use these plug-ins keep the same byte representation.

## What’s still planned

- **Downloading plug-ins that others share online.** The plan is for a plug-in to carry a GitHub link. When B lacks it, Moss would ask once, download it and run it in a sandbox. Today the guide only explains how to prepare the link. B must download and install the plug-in.
- A plug-in store.
- Compiling CLAP to WebAssembly so the plug-in travels with the project (WCLAP).
