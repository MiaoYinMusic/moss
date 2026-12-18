# Moss extension design

[中文](../../zh/agents/extensions.md)

**This is a proposal.** It describes WebAssembly extensions that could travel with a project. To build and install a plug-in today, see [Native plug-ins](native-plug-ins.md). Extensions come after native plug-ins. Moss has no production implementation yet.

## What remains to build

MCP and project editing already work. See [Connect an MCP client](mcp.md). The extension behavior below describes design goals. “Measured” refers to experiments on one M1 Max. “Reported” refers to sources the team consulted when comparing options.

### Example workflow

1. In Claude Code, Claude Desktop, Codex or Cursor, A asks, “Make a filter for my chords that opens and closes with the beat. Add a little tape wobble.”
2. The agent connects to the running copy of Moss over MCP, reads the instructions, writes the code and asks Moss to compile and test it. The agent puts it in a plug-in slot on the track playing the chords. A hears it immediately and sees the knobs in the window.
3. A says, “Too much wobble.” The agent revises the effect. Playback continues and the knobs keep their settings.
4. B opens the same project. **B can hear the effect, turn its knobs and edit its code without installing anything.** A’s VST3 still plays the chords, so only A can edit them. Either person can edit the filter extension.
5. If they dislike the result, they can undo it. The agent’s entire task takes one step in history.

### How MCP and extensions work together

```text
 Claude Code, Codex… ──MCP──► moss mcp ──local socket──► Moss
                              (helper process)           │
                                                         ├─ Project edits use the same entry point and history as manual edits
                                                         └─ Extensions (planned) → compile → test → add to project
                                                                                   │
                                                                                   Extension process (sandbox, no files or network)
```

- **MCP connects the agent to Moss.** It lets the agent inspect and edit the project and write extensions.
- **An extension is the code the agent writes.** People can write extensions by hand too. Extensions work without an agent.

### Three interfaces

One package format supports three interfaces.

| Interface | Types | Examples | How it runs |
| --- | --- | --- | --- |
| Audio | Instruments, audio effects, MIDI effects, analyzers | Synth, filter, arpeggiator, spectrum analyzer | Runs in real time in the extension process |
| Project | Generators, offline audio tools, commands, importers and exporters | Generate a drum pattern, strip silence, align selected regions to bars | Runs once, receives data and returns proposed edits for Moss to apply |
| User interface | Custom plug-in views and panels | Envelope editor, chord panel | Returns shapes for Moss to draw |

Themes and key bindings need only data.

**Start with audio.** Moss draws knobs from the parameter list, so the first version can do without the user interface API. Agents can already handle project tasks directly over MCP. Repeated tasks can become extensions later.

### How extensions run

**Code compiles to WebAssembly and runs in a separate process.** Two engines are under consideration. The interface stays independent of the engine so the team can switch later.

| | Advantages | Disadvantages |
| --- | --- | --- |
| **JavaScriptCore in macOS** (first choice) | No download. Apple supplies security updates. Distribution needs just one common entitlement. Commands and generators could later use JavaScript directly | An infinite loop requires terminating the process. An out-of-bounds access also ends the process before it can return an error [measured] |
| Wasmtime | Can interrupt infinite loops. The team chooses the version | Requires downloads, updates and an extra distribution entitlement. Untested here |

If the extension process exits, Moss can restart it using the same crash isolation as native plug-ins.

| Question | Approach |
| --- | --- |
| Is it fast enough? | Four common audio routines took 0.9–1.6 times as long as native code [measured]. In a 150-second run on the real-time thread, the slowest block took 0.46 ms in JavaScriptCore and 0.49 ms in native code [measured]. The deadline for 256 frames is 5.3 ms |
| Can it bring down Moss? | Like VST3, it runs in its own process. Moss can restart it after a crash. Moss outputs silence for a late block. If the process stays unresponsive, Moss terminates it |
| Can it steal data? | Extensions have no file or network interfaces. WebAssembly alone leaves risks in the engine itself. Wasmtime disclosed seven serious vulnerabilities in 2026, three relevant to this design [reported]. The process also runs in a macOS sandbox |
| What travels with the project? | Source code and the .wasm file, identified by content hashes. Each computer compiles its own machine code. Transmitting machine code would let a collaborator supply arbitrary code |
| What if the interface changes? | Each package declares its interface version. Moss keeps supporting old interfaces so old projects always open |

#### Sound on two computers

The same .wasm file produced bit-for-bit identical output in two engines [measured]. Both runs used the same sample rate, block size, starting point and handling of very small numbers.

The first version **still renders and uploads files**, just as Moss does for VST3. Regions often start partway through a sound. Starting from the beginning every time would take too long. Versions also record file hashes. The one difference is that **extension slots have no owner**.

- Anyone can edit an extension. The last editor’s computer renders the result. If that person is offline or no render appears within 10 seconds, any connected computer can render it.
- Adjacent plug-ins with the same owner on a channel strip form one stage. Moss renders each stage separately. See [How collaborators hear third-party effects](../features/mixing.md#how-collaborators-hear-third-party-effects). If an extension follows A’s VST3, everyone can edit the extension stage.
- An extension instrument leaves notes unlocked. B can edit A’s melody directly.
- MIDI effects are the exception. They output notes and must render with the instrument, so they follow instrument ownership.

#### Programming language

The team still needs to try both options. Agents should know the language well. Builds must be fast and reproducible without requiring the user to install tools.

| | Advantages | Disadvantages |
| --- | --- | --- |
| Rust | Most familiar to agents. Moss uses it too. Many numerical libraries | The compiler is about 74 MB. Moss must download and update it |
| C with the compiler bundled with Zig | One 54 MB package without Xcode. The first build takes 2–11 seconds and later builds take 0.2 seconds. Rebuilding in a different folder gives identical bytes [measured] | Lacks Rust’s checks, making out-of-bounds access more likely |

The team found no public benchmark comparing agents on audio code. It plans to have agents write several examples in both languages and compare the results before choosing. Compilation also needs a sandbox because build scripts and macros run native code.

### Package contents

```text
tape-wobble/
  moss.toml      Name, type, interface version, parameters, required permissions
  src/lib.rs     Source code
  tests/         Optional tests for the extension
```

- **Parameters** go in the manifest. Each has an ID, name, range, default, unit and a flag for logarithmic scaling. Once published, an ID must keep its meaning so old projects sound the same. The project stores each parameter separately. If A and B turn different knobs at once, both changes survive.
- **Extension state**, such as audio recorded into a sampler, stays separate from parameters and records the version that saved it. If a new version can’t read old state, Moss explains why and keeps the old version. It must never silently discard state.
- **Latency and tail length** come from the extension. Rendering and latency compensation need both.
- **Run a few idle blocks before switching versions.** The engine needs time to warm up or the first block may miss its deadline.
- **Published versions are immutable.** Changes require a new version. The project stores the hash so editing an extension can’t silently change an old song. Switching versions is an ordinary edit that you can undo.
- **B sees no prompt when opening the project** because audio extensions have no file or network access. If later extensions need either, each person grants permission on their own computer.

**Four file format rules** avoid a future format change. Each slot records the device type. The project stores extension parameters as individual values. A slot can have no owner. Moss preserves unknown objects unchanged.

First compare the slowest audio blocks in both engines and test crashes, infinite loops and out-of-bounds writes. Write three effects each in Rust and C. After the first build, aim for at most 3 seconds from editing to hearing the change. Also test restoration of old state, bit-for-bit output from the same version on two computers and whether an extension can implement an envelope editor.

### How other software works

- **openDAW** already takes a similar approach. Agents connect over MCP and the project stores device code [reported]. This shows the approach can work. The project uses the AGPL, so the team will draw on the idea without using its code.
- **Scripter in Logic Pro** is a JavaScript MIDI effect. The script travels with the project and Logic Pro draws the knobs [reported]. Moss would extend that model beyond MIDI and isolate faulty extensions from the rest of the app.
- **Ableton** has an Extensions SDK in public beta. It supports project editing only and can’t process real-time audio [reported].

### Risks and assumptions to test

- **The engine choice is open.** The team has tested JavaScriptCore only in isolation, outside Moss. Wasmtime requires a download and remains untested.
- **Engine updates must preserve the sound of old extensions.** Keep a fixed set of sounds for comparison. JavaScriptCore updates with macOS, outside the team’s control.
- **The macOS sandbox API** (`sandbox_init`) is marked deprecated. The system command `sandbox-exec` still worked in a test [measured]. The team hasn’t called the API directly from the app.
- **Identical output on two different Macs** remains untested. The comparison used two engines on one Mac.
- **The quality of audio code that agents write** needs a listening test.
