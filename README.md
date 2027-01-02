<p align="center">
  <img src="docs/images/logo.png" width="112" alt="Moss logo">
</p>
<h1 align="center">Moss</h1>
<p align="center">Moss is a digital audio workstation (DAW) for the Mac, with early source builds for Linux and Windows. Two people can edit the same song at once, even if only one has the plug-ins.</p>
<p align="center">
  <img src="https://img.shields.io/badge/macOS%2014.4%2B-Apple%20silicon-40566b" alt="macOS 14.4 or later on Apple silicon only">
  <img src="https://img.shields.io/badge/Rust-1.100.1-995331" alt="Rust 1.100.1">
  <img src="https://img.shields.io/badge/Audio%20Units%20%2B%20VST3%20%2B%20CLAP-Instruments%20%26%20effects-584d86" alt="Audio Units, VST3 and CLAP instruments and effects">
  <img src="https://img.shields.io/badge/Sharing-Experimental-356658" alt="Experimental sharing">
</p>
<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#working-together">Working together</a> ·
  <a href="#status-and-roadmap">Status</a> ·
  <a href="#under-the-hood">Under the hood</a> ·
  <a href="#development">Development</a> ·
  <a href="docs/en/README.md">Documentation</a> ·
  <a href="README.zh-CN.md">简体中文</a>
</p>

![A song in the Moss Tracks area with MIDI and audio regions arranged along the ruler](docs/images/moss.png)

## Why Moss?

You write the chords on a synth your collaborator doesn't own. You send a bounce so they can cut the verse. Then you change a chord, and they have to line up a new file.

In a shared Moss project, **your Mac renders the synth and both of you can edit the audio**. Your collaborator can split a region and move half of it into the chorus. When you change that chord, Moss updates the sound and keeps the cuts.

## Quick start

Moss is in early development. The Mac app requires **macOS 14.4 or later on Apple silicon**. Early source builds are available for Linux and Windows. This guide covers the source tree. Releases may lag behind.

### Install

Download the latest `Moss-…-arm64.zip` from [Releases](https://github.com/MiaoYinMusic/moss/releases), unzip it and move `Moss.app` to Applications.

Since 0.2.5, releases carry a Developer ID signature and Apple notarization. On first launch, expect macOS to ask whether to open an app downloaded from the internet.

macOS can block unnotarized versions (0.2.4 and earlier) on first launch. If you trust the download, confirm **Open Anyway** in **System Settings → Privacy & Security**.

With automatic updates on, Moss checks GitHub hourly, downloads and verifies updates, then installs them on quit. You need no GitHub account. Versions 0.2.8 and earlier update themselves only with the [GitHub CLI](https://cli.github.com) (`gh`) and a login. Without it, download the latest version once. Choose **Moss → Check for Updates…** to check now. You can turn off automatic updates in **Settings → General**.

### Build it yourself

Install the Xcode Command Line Tools and rustup. The repository pins the [Rust version](rust-toolchain.toml). The build runs offline, so first cache dependencies with `cargo fetch --locked --target aarch64-apple-darwin` at the repository root. Then build and open `target/Moss.app`. Local builds skip automatic updates.

```sh
scripts/bundle.sh --open
```

### Build on Linux

Linux support is early. Moss builds and opens, but audio-file import, MIDI keyboards, voice calls and plug-ins are not available on Linux yet. The [Linux guide](docs/en/guide/linux.md) tells more, such as what else is not available on Linux yet and how Moss gets real-time audio priority.

Moss plays sound through PipeWire and draws with Vulkan, so you need a running PipeWire and a Vulkan GPU driver. On Debian or Ubuntu, install the build packages.

```sh
sudo apt install libasound2-dev libpipewire-0.3-dev libclang-dev libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libx11-xcb-dev
```

Install rustup. The repository pins the [Rust version](rust-toolchain.toml), and rustup installs it on first use. Do not override it. Then build and run Moss at the repository root. `MOSS_COMMIT` adds the commit to `moss --version`. For a quicker debug build, leave out `--release` and run `target/debug/moss`.

```sh
MOSS_COMMIT=$(git rev-parse --short HEAD) cargo build --release -p moss
target/release/moss
```

`scripts/test-all.sh` also runs on Linux. It leaves out the checks listed in [linux-skips.txt](scripts/linux-skips.txt), which need something that Moss cannot do on Linux yet. Run `cargo fetch --locked` once before it. It opens windows, so without a screen install `xvfb`, `xauth` and `mesa-vulkan-drivers` and run `xvfb-run -a scripts/test-all.sh`.

### Build on Windows

Windows support is early, too. Moss builds, opens and plays, but the same features are missing as on Linux, and there is no installer yet. The [Windows guide](docs/en/guide/windows.md) says how to build Moss and what works.

### First launch

- On a Mac, Moss lists registered Audio Units without loading them and scans installed VST3 and CLAP plug-ins. **Some plug-ins may open license windows.** Moss caches results and checks for new or changed plug-ins on later launches. To retry a failed scan, select the plug-in in **Settings → Plug-ins** and click **Scan Again**.
- **Open Moss.app for microphone access.** Launching the executable directly can prevent the macOS permission prompt. Expect another prompt after upgrading from 0.2.4 or earlier, and possibly after each local build. If you denied access, enable Moss in **System Settings → Privacy & Security → Microphone**.

### Size of the interface

If everything looks too small, for example on a 4K screen, open **Settings → General** and choose up to 200% under **Interface Size**. Letters, buttons, tracks and lines grow together and stay sharp, in every window at once. Moss offers only the sizes with which a song still fits on your screen. The choice belongs to this computer, so nobody you work with sees it. Windows that plug-ins open and dialogs of the system keep their size. Moss on Windows does not have this setting yet.

### Language

Moss speaks English and Simplified Chinese. It follows your computer: if the first of its preferred languages is Chinese, simplified or traditional, Moss starts in Simplified Chinese, otherwise in English. To choose for yourself, open **Settings → General**, pick a language under **Language** and click **Restart**. If there is no such button, your choice counts from the next start. **If your window is in Chinese,** press `⌘,` on a Mac or `Ctrl+,` on Windows and Linux to open Settings. Choose **English** under **Language** in the first tab and click the button beside it. If there is no button, start Moss again.

Some texts are English in both languages:

- **Names in a song**, such as Audio 1 and Stereo Out. They belong to the project, so everyone who works on it reads the same.
- **Names of effects and instruments**, such as Compressor and Sampler. Two people whose windows speak different languages still mean the same thing. A few terms of Logic Pro stay, too, such as Track Stack and Flex Time.
- **Answers to agents and output on the command line.** An agent finds the same words whichever language your window has.

### Record a part

In the start window, type a name under **New Project** and click **Create**.

- **For keys**, press `⌥⌘S` to add a software instrument track. If the inspector is hidden, press `I`. Click **Instrument** on the channel strip. Choose **Synth**, **Drums**, **Sampler** or an Audio Unit, VST3 or CLAP instrument. The menu adds the format to duplicate names. Play a MIDI keyboard or press `⌘K` to use the computer keyboard. If you played along without pressing `R`, press `⇧R` to keep the part.
- **For vocals**, press `⌥⌘A` to add an audio track. Pick your interface in **Settings → Audio** and an input in the top slot of the channel strip. **Test Input** in the same settings shows a meter for each input, and says what to check if none of them moves. Press `⌃R` to enable recording on the selected track. Arm several tracks with different inputs to record together. Press `⌃I` or click **I** on the track header or strip to hear yourself through the effects during playback. Wear headphones to avoid feedback. By default, armed tracks also monitor while stopped or recording.

Press `R` to record and Space to stop and keep the performance. Moss saves edits as you go. If a recording is interrupted, Moss offers to recover it when you open the project again. `⌘S` marks a point in History.

**To record several takes**, drag a cycle range in the upper half of the ruler and record. Each pass becomes a take. After the first pass, Moss omits an unfinished last pass shorter than one bar. When you stop, the region expands with the newest take on top. Drag across the best parts to combine them. The arrow in the region title lists all takes. Recording over existing audio adds a take too. To put recordings in separate regions, right-click the Record button and choose **New Region**. The same menu can keep each cycle pass of a MIDI recording as a take. By default MIDI passes merge.

### Try two copies on one Mac

To share across Macs, [set up a sharing server](docs/en/guide/sharing-server.md). Your own Mac can host it. To try sharing on one Mac, follow these steps.

<details>
<summary>Run the second copy and join the project</summary>

1. In the project window, click **Share** at the top right. Without a sharing server, Moss opens its settings. Close them, then click **Share on This Mac** in the dialog. When the invitation appears, click **Copy**.
2. Make sure you’ve built `target/Moss.app` with `scripts/bundle.sh`. Leave the project open. From the repository root, start a second copy with its own settings.

   ```sh
   scripts/second-moss.sh
   ```

3. In the second start window, choose **Join**, paste the invitation and click **Continue**. Name the local copy and click **Join**.
4. Move a region in the second window and watch it move in the first. To listen together, click **Together** at the top right. Either person can now press Space to start playback for both.

The second copy uses **Second** as your default name. Change its name in **Settings → General**.

</details>

## Connect Claude Code or Codex

Open a project. In **Settings → Agents**, turn on **Let agents on this Mac work in Moss**. Copy the command for your client, run it in Terminal and restart the client. The command uses this copy of Moss and its profile. Claude Code connects from any folder.

Click **Allow** only for a client you started. It can read and edit the project and import files that collaborators receive. Ask it to soften selected notes, give the drums 56% swing, align guitar attacks to the beat, arpeggiate the chorus or match track loudness. You can still edit the notes, markers and curves in Moss. To disconnect, open **Settings → Agents** and click **Disconnect**. The **AI** badge at the top right can open Agents settings. When the badge fills the Share button in a narrow shared window, it opens Share. Open **Settings → Agents** directly in that case. Undo agent edits in **History**. `⌘Z` still undoes your edits. An agent’s undo protects your later edits and leaves your redo history intact. See [available actions](docs/en/agents/action-list.md).

## Report a problem

Choose **Moss → Report a Problem…**, or **Help → Report a Problem…** on Windows and Linux, to open a new [issue](https://github.com/MiaoYinMusic/moss/issues) in your browser. Moss fills in its own version and that of your system. Report anything that feels wrong, including crashes.

An agent can also file a report from Terminal. Include what happened, what you expected, how to reproduce it and the first command’s output.

```sh
/Applications/Moss.app/Contents/MacOS/moss --version
gh issue create -R MiaoYinMusic/moss --label bug --title "…" --body "…"
```

Issues are public. Omit invitations (`moss://…` or `moss+tls://…`) and server links (`moss+server://…`). Anyone with an invitation can join that project. Anyone with a server link can create projects, see the list and join listed projects.

## Features

### Share an arrangement

Work on the verse while your collaborator records a chorus. Listen on your own or click **Together** to follow the same playhead and cycle range. `⌘Z` undoes your own edits. If that would overwrite the other person's work, Moss says so. Press `⌘Z` again to leave that step as it is and undo the one before.

![Two copies of Moss showing the same arrangement in a shared project](docs/images/together.png)

### Write and arrange

Moss follows Logic Pro’s layout and key commands. Double-click a MIDI region to open the Piano Roll. Drag notes to change pitch or timing and the bars below to change velocity. Press `Q` to quantize selected notes. In the Tracks area, `⌘T` splits regions at the playhead.

Press `G` to show global tracks for arrangement sections, markers, tempo, time and key signatures, and chords. Use `Tab` to enter successive chords and **Transpose Chords** to move them when you change key.

<details>
<summary>MIDI effects and quantization</summary>

Choose **MIDI FX** above the instrument to add an Arpeggiator, Chord, Transposer, Velocity, Note Repeater or Randomizer. Up to eight run from top to bottom. The keyboard and regions play through them together. Moss records the original performance. To edit the generated notes, select the regions and click **Apply MIDI Effects to Region** in the inspector. This bypasses the chain for the whole track. Undo restores both the notes and the chain.

Set **Q-Swing**, **Q-Strength** and **Q-Range** before quantizing. You find them in the Piano Roll toolbar and under **More** in the region inspector. A positive range moves notes within that many ticks of the grid. A negative range moves only notes farther away. Zero includes every note.

</details>

![MIDI notes and their velocity bars in the Piano Roll](docs/images/piano-roll.png)

### Mix and bounce

Import audio with `⇧⌘I`. Drag upper region corners for fades or choose **Drag → X-Fade** for crossfades. Press `⌃⌥G` to normalize region gain. Choose **More → Reverse** in the inspector to play backwards. Option-drag the lower right corner to stretch without changing pitch.

<details>
<summary>Tempo, Flex Time and Flex Pitch</summary>

Turn on **Follow Tempo** to keep audio on the beat through tempo changes. An empty project imports all tempo events from a MIDI file. Export writes ramps as steps every sixteenth note.

Select a recording and press `E` to see transient markers on the waveform. Press `⌃F` for Flex. Drag a hit to the beat or press `Q` to align all hits to the grid. **Functions → Slice at Transient Markers** splits a loop into hits. The file stays intact and your collaborator hears the same edits.

For a solo voice or instrument, press `E` and choose **Flex Pitch**. Drag notes vertically for pitch or horizontally for timing. Six handles control drift at each end, fine pitch, gain, vibrato and formant. Choose a root and scale for **Pitch Correction**, or right-click to create an instrument track from the notes. **Transpose** and **Fine Tune** in the region inspector also work on chords with Flex off.

</details>

Press `X` for the Mixer. Adjust volume and pan. In **Audio FX**, add the built-in EQ, compressor, gate, reverb, delay, limiter or gain, or use Audio Units, VST3 or CLAP. Route tracks to a common bus or add effects to **Stereo Out**. Both Macs play built-in effects without extra installations.

<details>
<summary>Groups, track selection and track stacks</summary>

Shift-click strip names to select a range or Command-click to add or remove a strip. The selection moves together. To keep it, click **Group** below the output, choose **New Group**, type a name and press Return. In **Group Settings…** you can change the color, members and linked controls. Volume, mute and region selection start linked. Press `⇧G` to suspend or resume groups just for yourself.

Shift-click or Command-click track headers to select several tracks. Mute, volume, color, output and more then change together. Arm several instrument tracks with **R** to play them all from one keyboard. Each records its own region.

Press `⇧⌘D` to create a Track Stack from selected tracks. A **Summing Stack** routes them through one bus for shared effects. A **Folder Stack** controls all its tracks with one fader and one pair of mute and solo buttons. Routing stays the same. Click the triangle to collapse the stack on your screen only.

</details>

Press `A` to show automation. Draw changes of volume, pan, send level or a plug-in parameter over the track, or set the track to **Touch** and move the fader while the song plays. You can change every point later. `⌘B` bounces the whole song, the cycle range, the selected regions or any other range to WAV, or on a Mac also to M4A, and says how loud the file is.

Press `⌘E` to export selected tracks or `⇧⌘E` to export every track with regions. Each WAV starts at the same time and excludes sends, buses and Stereo Out. **File → Export → Regions as Audio Files…** writes selected regions separately. To bounce in place to editable audio, press `⌃B` for regions or `⌃⌘B` for tracks. One undo restores the sources.

<details>
<summary>Multiple outputs and side chains</summary>

For multi-output instruments, click **+** beside the slot to route the next stereo pair to a new bus. Click **−** to remove the last bus. The first pair stays on the instrument strip. Your collaborator receives all connected pairs in one render version.

To duck a bass line, open **Compressor** on Bass and choose the kick under **Side Chain**. Solo Bass to check the result. Choose **No Output** on the kick to use it only as a trigger. **Gate** opens when the trigger crosses the threshold. **Listen** plays the filtered trigger.

</details>

![Mixer channel strips with plug-in slots, pan controls and volume faders below tracks with volume automation](docs/images/mixer.png)

## Working together

Both Macs play the three built-in instruments locally. Either person can edit notes, presets, automation and sample zones. Drag files or audio regions onto Sampler. To play slices from C1 up, right-click a region and choose **Convert to New Sampler Track · Hits** or **Convert to New Sampler Track · Flex Markers**. Slices keep the original start and loops. Moss mutes the original region. Undo restores it. Exports and measurements flag regions with missing samples. Bounce in Place keeps those sources intact.

This is how the sound of a plug-in instrument reaches the other Mac.

```mermaid
flowchart LR
    A["MIDI notes on the owner's Mac"] --> B["Plug-in instrument"]
    B -->|Render| C["Audio file"]
    C -->|Sync| D["Editable audio on the other Mac"]
```

Moss shares the arrangement and sound separately. Splitting a region leaves its notes intact. When the owner edits notes or settings, Moss [renders](docs/en/development/rendering.md) fresh audio in the background. It usually includes the owner’s plug-in effects immediately after the instrument. Built-in effects usually run locally, though Moss can render them between plug-ins. Owners render other track effects too. Collaborators can listen without installing them. To take over, they need the same plug-in format. Bus and output plug-ins play only on Macs that have them.

On tracks with a plug-in instrument, MIDI regions follow the latest sound by default. To keep an earlier version for just one region, select it and choose **Version** in the inspector. To render again, choose **Track → Render Track for Others**.

The person who adds a plug-in owns that slot. Both people can see the notes.

| What changes | Who can change it |
| --- | --- |
| Moving, splitting or trimming regions | Either person |
| Region gain, fades, reverse and stretch | Either person |
| Track volume, pan and mute, and their automation | Either person |
| Groups, buses, sends and built-in effects | Either person |
| Built-in instruments, their notes and sample zones | Either person |
| Notes of a plug-in instrument, quantization and transposition | The instrument owner, or whoever takes over |
| Plug-in settings or replacement | The owner of that slot |
| Bypassing or removing a supported audio effect | Either person. MIDI effects before an instrument follow its editing permissions |
| Solo and record enable | Each person independently |

If you have the same instrument plug-in, right-click the track and choose the command starting with **Take Over**, or click **Take Over** in the Piano Roll. Your Mac now renders the sound and you can edit the notes. The owner’s plug-in effects directly after the instrument come with it. Install those too. Missing bypassed effects can stay with the owner. Wait until the owner finishes recording on that track. Moss notifies them and records the change in History. `⌘Z` gives ownership back.

### Talk while you work

In a project shared through a server, click the microphone beside **Alone** and **Together**. Anyone listening in the open project can hear you. The call microphone starts off. It switches off when you close the project, when Moss detects sleep, after more than 10 seconds offline or after more than 2 seconds without microphone input from the device. Agents can switch it off but cannot turn it on.

- **Wear headphones.** Otherwise your microphone can pick up the song and send other people’s voices back to them.
- A green ring in **People** shows who’s speaking. Adjust each person’s volume there, mute someone or turn off **Hear the call**.
- Poor connections, especially over long distances, can delay or break up speech enough to make conversation difficult.
- Recordings, meters and bounces exclude calls. The server forwards calls without storing them. Its operator could still listen in, just as they could access other project data.
- Calls use **Default Input** in **Settings → Audio**. Choose **Call Input** below it to use another input on that device.

Both clients and the server must support calls. For release builds, use 0.2.7 or later. If Moss reports an old server, [update it](docs/en/guide/sharing-server.md#good-to-know).

## Status and roadmap

| Stage | Scope |
| --- | --- |
| Working today | MIDI file import and export, MIDI and microphone recording, input monitoring through effects, Audio Units, VST3, CLAP, arranging, tempo changes, markers, sections, time and key signatures, chords, Flex Time and Flex Pitch, automation, buses, sends, side chains, groups, track stacks, built-in instruments, audio and MIDI effects, MCP agents that edit projects and write plug-ins, shared plug-in renders, WAV and M4A bounce, track and region export, bounce in place, sharing on one Mac or across Macs with [your own server](docs/en/guide/sharing-server.md), voice calls through the server |
| Next | More sharing tests across networks |
| Design only | Plug-ins that travel with the song, see [extension design](docs/en/agents/extensions.md) |
| Not planned | Live jamming over the internet, Dolby Atmos, a sound library or stem separation |

## Under the hood

Moss is written in Rust with GPUI. Each plug-in instance runs in its own process so a crashed plug-in can be restarted without closing the song. Audio passes through shared memory. The audio thread stops waiting when a plug-in misses its deadline.

<details>
<summary>What each crate does</summary>

| Crate | Role |
| --- | --- |
| `moss` (in `crates/app`) | GPUI windows, editors and key commands |
| `moss-project-session` | Connects an open project to playback, recording and sharing |
| `moss-project-model` | Project data, merging edits, undo and disk format |
| `moss-audio-engine` | Audio processing, transport, mixing and recording |
| `moss-plugin-host` | Audio Unit discovery, VST3 and CLAP scanning, processes, editors and saved settings |
| `moss-media-files` | Audio files, waveform data and storage by content hash |
| `moss-midi-input` | CoreMIDI keyboard and controller input |
| `moss-time-stretch` | Time stretching without changing pitch, flex markers, transient detection, pitch analysis and tuning |
| `moss-effects` | The built-in EQ, compressor, gate, reverb, delay, limiter and gain |
| `moss-instruments` | The built-in Synth, Drums and Sampler |
| `moss-sound-kit` | Parameters that built-in instruments and effects share, and the envelopes and filter of the Synth |
| `moss-ui-kit` | Controls, icons and drawing tools of the window, and its languages |
| `moss-actions` | Agent actions that use the same editing operations as the UI |
| `moss-sharing` | Server and client for project edits, files, presence, shared playback and calls |
| `moss-sharing-network` | Direct connections between Moss and a sharing server |
| `moss-voice-chat` | Voice encoding, speech detection and jitter buffering |

</details>

Browse the [documentation by task](docs/en/README.md).

## Development

Before you change anything, read [AGENTS.md](AGENTS.md), the rules for agents and for everybody else, and [From an idea to main](docs/en/development/how-we-work.md). The [crate guide](crates/README.md) shows where to start reading each part of Moss.

If you installed rustup with Homebrew, run `export PATH="$(brew --prefix rustup)/bin:$PATH"` first. This script checks formatting and docs, runs Clippy and crate tests, and drives one or two hidden, muted copies of Moss through scripted scenarios.

```sh
scripts/test-all.sh
```

<details>
<summary>Run individual checks or crate tests</summary>

Each check prints one line. See `target/test-all` for logs and screenshots. Select checks by name with `scripts/test-all.sh tests` or `scripts/test-all.sh prints song`. To run only crate tests by hand, use these commands.

```sh
cargo test --workspace --exclude moss-plugin-host --features moss/drive
MOSS_TEST_HIDDEN_EDITOR=1 cargo test -p moss-plugin-host
```

A virtual MIDI keyboard test sends notes to any open copy of Moss. Quit Moss before running tests manually, or add `-- --skip virtual_keyboard`. `scripts/test-all.sh` skips it if Moss appears to be running.

The [plug-in process test](crates/plugin-host/tests/plugin_process.rs) opens an editor for a test plug-in. It also sets `MOSS_TEST_HIDDEN_EDITOR=1` itself to keep the window off screen.

The [UI test guide](docs/en/development/ui-tests.md) explains how to write a scenario.

</details>

Update both languages together. Run `scripts/test-all.sh docs` to check paired files and structure, links and anchors, English text, action names and document paths in code. It also checks the texts of the window and their Chinese translations.

<details>
<summary>Update notices and publish a release</summary>

After changing dependencies, run `python3 scripts/notices.py` to refresh [the third-party notices](THIRD_PARTY_NOTICES.md).

To release, bump `version` in `Cargo.toml`, commit and push. Write release notes outside the repository. GitHub displays them as Markdown. Moss shows the full notes in a scrollable window. It formats headings (`#` through `###` or a line in bold), paragraphs, bulleted lists (`-`, `*`, `+`), numbered lists (`1.`), one level of nested items, fenced code blocks, bold, italics, inline code and HTTP or HTTPS links. Moss hides HTML tags and comments.

Run `scripts/release.sh NOTES.md` with the path to that file. The script builds, signs, submits to Apple for notarization, verifies and publishes Moss. It requires a Developer ID certificate and a saved notary service password. See the script header for setup. **Since 0.2.5, Moss accepts only updates signed by the same team.** Versions through 0.2.4 skip the team check, so anyone with release access can replace those installations.

Before publishing, the release script saves both dSYMs and their UUIDs in `~/Library/Application Support/Moss Releases/<version>-<short commit>/`. They may contain local paths and stay private on the build Mac. Run `scripts/symbolicate.sh REPORT` there to see source lines for Moss and moss-server in a macOS `.ips` or text crash report. Set `MOSS_SYMBOLS_DIR` for both scripts to use another directory outside the repository.

</details>

## Credits

Moss uses GPUI for the interface, CPAL for audio I/O, rtrb for ring buffers, the vst3 crate for plug-in bindings and Signalsmith Stretch for time stretching.

[Third-party notices](THIRD_PARTY_NOTICES.md)

VST is a registered trademark of Steinberg Media Technologies GmbH.

Logic Pro is a trademark of Apple Inc. Moss is not affiliated with Apple.
