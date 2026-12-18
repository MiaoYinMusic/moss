<p align="center">
  <img src="docs/images/logo.png" width="112" alt="Moss logo">
</p>
<h1 align="center">Moss</h1>
<p align="center">A digital audio workstation for Mac where two people can work on the same song at once, even if only one owns the plug-ins.</p>
<p align="center">
  <img src="https://img.shields.io/badge/macOS%2014%2B-Apple%20silicon-40566b" alt="macOS 14 or later on Apple silicon only">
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
  <a href="README.zh-CN.md">简体中文</a>
</p>

![A song in the Moss Tracks area with MIDI and audio regions arranged along the ruler](docs/images/moss.png)

## Why Moss?

You write the chords on a synth your collaborator doesn't own. You send a bounce so they can cut the verse. Then you change a chord, and they have to line up a new file.

In a shared Moss project, **your Mac renders the synth and both of you can edit the audio**. Your collaborator can split a region and move half of it into the chorus. When you change that chord, Moss updates the sound and keeps the cuts.

## Quick start

Moss is in early development. You'll need **macOS 14 or later on Apple silicon**.

### Install

Download the latest `Moss-…-arm64.zip` from the repository’s [Releases page](https://github.com/MiaoYinMusic/moss/releases), unzip it and move `Moss.app` to Applications.

From version 0.2.5 on, Moss is signed with a Developer ID and notarized by Apple. The first time you open a copy from your browser, macOS only asks whether you want to open an app from the internet.

Version 0.2.4 and earlier are not notarized, so macOS blocks them the first time. If you trust the download, go to **System Settings → Privacy & Security → Open Anyway** and confirm that you want to open Moss.

**Automatic updates require the [GitHub CLI](https://cli.github.com) (`gh`) and a GitHub login.** In Terminal, run `brew install gh`, then `gh auth login`. Moss checks for updates every hour, downloads and verifies the new version, and installs it when you quit. Choose **Moss → Check for Updates** to check now, or turn off automatic updates in **Settings → General**.

### Build it yourself

You'll need the Xcode Command Line Tools and Rust via rustup. The repository pins the [Rust toolchain](rust-toolchain.toml). The bundle script builds offline. On a new checkout, run `cargo fetch --locked --target aarch64-apple-darwin` from the repository root to cache the dependencies first. Then build and open `target/Moss.app` with the command below. Local builds don't update themselves.

```sh
scripts/bundle.sh --open
```

### First launch

- Moss lists Audio Units from the macOS registry without loading them. It scans installed VST3 and CLAP plug-ins. **Some plug-ins may open licence windows.** Moss caches the results and checks for new or changed plug-ins on later launches. To retry a failed scan, select the plug-in in **Settings → Plug-ins** and click **Scan Again**.
- **Open the app, not the bare program, for microphone access.** That lets macOS ask for permission on behalf of Moss. It asks once more after the update from 0.2.4 or earlier, and may ask again after each build of your own. If you denied access, enable Moss in **System Settings → Privacy & Security → Microphone**.

### Record a part

Choose **New Project**, give it a name and click **Create**.

- **For keys**, press `⌥⌘S` for a software instrument track. Press `I` if the Inspector is hidden. Click **Instrument** on the channel strip and choose **Synth**, **Drums**, **Sampler** or an Audio Unit, VST3 or CLAP instrument. When several formats have the same name, the menu shows the format after it. Play a MIDI keyboard or press `⌘K` to play from the computer keyboard.
- **For vocals**, press `⌥⌘A` for an audio track. Choose your interface in **Settings → Audio**, then the input of the track in the first slot of its channel strip. Press `⌃R` to arm the selected track. Arm several tracks with different inputs to record them together. Press `⌃I` or click **I** on the track or channel strip to hear yourself through the track’s effects, even during playback. Use headphones to avoid feedback. By default, armed tracks also monitor while stopped or recording.

Press `R` to record and Space to stop and keep the performance. Moss saves edits as you go. `⌘S` marks a point in History.

**To sing a line until it is right**, drag a range in the upper half of the ruler and record round it. Moss keeps every pass as a take. When you stop, the region opens and shows them all, the newest on top. Drag over the best part of each one, and Moss puts them together. The small arrow in the title of the region has the list of takes.

### Try two copies on one Mac

To share across Macs, [set up a sharing server](docs/sharing-server.md). It can run on your own Mac. To try sharing with only one Mac:

1. In the project window, click **Share** at the top right. Without a sharing server, Moss opens its settings. Close them, then click **Share on This Mac** in the dialog. When the invitation appears, click **Copy**.
2. Leave the project open. From the repository root, start a second copy with its own settings.

   ```sh
   scripts/second-moss.sh
   ```

3. In the second start window, choose **Join**, paste the invite and click **Continue**. Name the local copy and click **Join**.
4. Move a region in the second window and watch it move in the first. To listen together, click **Play together** at the top right. Whoever presses Space then plays for both.

The second profile starts out as **Second**. Change its name in **Settings → General**.

## Connect Claude Code or Codex

Open a project. In **Settings → Agents**, turn on **Let agents on this Mac work in Moss**. Copy the command for your client, run it in Terminal and restart the client. The command uses this copy of Moss and its profile. Claude Code connects from any folder.

Choose **Allow** in the project window only for a client you started. It can read the project, edit the song and import files that will be shared with collaborators. Try selecting notes and asking it to soften them. Or ask it to give all drums a 56% swing, line up the attacks of a guitar with the beat, arpeggiate the chorus or bring the tracks to a similar loudness. It uses Moss's own features, so you can go on editing the notes, markers and curves that it leaves behind. Click **AI** beside Share to disconnect. Use **History** to undo an agent edit. ⌘Z still undoes your own work. The agent cannot undo over your edits or replace your Redo. [Available actions](docs/agent-actions.md)

## Report a problem

Choose **Moss → Report a Problem**. Your browser opens a new [issue](https://github.com/MiaoYinMusic/moss/issues) with the versions of Moss and macOS filled in. Anything that feels wrong counts, not only crashes.

An agent can do the same from Terminal. It should say what happened, what you expected and how to make it happen again, and add the output of the first command.

```sh
/Applications/Moss.app/Contents/MacOS/moss --version
gh issue create -R MiaoYinMusic/moss --label bug --title "…" --body "…"
```

Issues are public. Leave out invitations and server links (`moss://…`, `moss+tls://…` or `moss+server://…`) because anyone with one can join.

## Features

### Share an arrangement

Work on the verse while your collaborator records a chorus. Listen independently or use **Play together** to follow the same playhead and cycle range. `⌘Z` undoes your own edits. Moss skips the undo if it would overwrite the other person's work.

![Two copies of Moss showing the same arrangement in a shared project](docs/images/together.png)

### Write and arrange

Moss follows Logic Pro's layout and key commands. Double-click a MIDI region to open the Piano Roll. Drag notes to change pitch or timing, edit velocity and press `Q` to quantize a selection. In the Tracks area, `⌘T` splits regions at the playhead.

Press `G` to show song sections, markers, tempo, time and key signatures, and chords above the tracks. Use `Tab` to enter successive chords and **Transpose Chords** to move them when you change key.

Choose **MIDI FX** above the instrument to add an Arpeggiator, Chord, Transposer, Velocity, Note Repeater or Randomizer. Up to eight run from top to bottom. The keyboard and regions play through them together. Moss records the original performance. To edit the generated notes, select the regions and click **Apply MIDI Effects to Region** in the Inspector. This bypasses the chain for the whole track. Undo restores both the notes and the chain.

Use **More** in the region Inspector or the Piano Roll toolbar to set **Q-Swing**, **Q-Strength** and **Q-Range** before quantizing. A positive range moves notes within that many ticks of the grid. A negative range moves only notes farther away. Zero includes every note.

![MIDI notes and their velocity bars in the Piano Roll](docs/images/piano-roll.png)

### Mix and bounce

Import audio with `⇧⌘I`. Drag the upper corners for fades or choose **Drag → X-Fade** to cross overlapping regions. Press `⌃⌥G` to normalize region gain. Use **More → Reverse** in the inspector to play a region backwards. Option-drag the lower right corner to stretch it without changing pitch.

Turn on **Follow Tempo** to keep audio on the beat through tempo changes. An empty project imports all tempo events from a MIDI file. Export writes ramps as steps every sixteenth note.

To fix the timing of a recording, select it and press `E`. Moss marks the hits it hears in the waveform. Press `⌃F` to turn on Flex, then drag a hit to where it belongs, or press `Q` to move all of them to the grid. **Slice at Transient Markers** in the **Functions** menu cuts a loop into its hits. The recording itself never changes, and the person you share the project with hears the same result.

For a solo voice or instrument, press `E` and choose **Flex Pitch**. Drag a note vertically to transpose it or horizontally to move it. Use the six handles for drift at either end, fine pitch, gain, vibrato and formant. Choose a root and scale and apply **Pitch Correction**, or right-click to create an instrument track from the notes. **Transpose** and **Fine Tune** in the region inspector also work on chords and with Flex off.

Press `X` for the Mixer, adjust level and pan, and add effects in **Audio FX**. Moss has its own EQ, compressor, gate, reverb, delay, limiter and gain, alongside Audio Units, VST3 and CLAP plug-ins. Send several tracks to one bus, and put effects on **Stereo Out**. The built-in effects need no installation, so the person you share with hears what you hear.

Shift-click strip names to select a range or Command-click to add or remove a strip. The selection moves together. To keep it, click **Group** below the output, choose **New Group**, type a name and press Return. In **Group Settings…** you can change the color, members and linked controls. Volume, mute and region selection start linked. Press `⇧G` to suspend or resume groups just for yourself.

Shift-click or Command-click track headers to select several tracks. Mute, volume, color, output and more then change together. Arm several instrument tracks with **R** to play them all from one keyboard. Each records its own region.

Press `⇧⌘D` to put the selected tracks in a Track Stack. A **Summing Stack** sends them through one bus, so they can share effects. A **Folder Stack** has a single fader, mute and solo for them and leaves their sound alone. Click the triangle to close it. The other person decides for themselves what is open on their screen.

Press `A` to show automation. Draw changes of volume, pan, send level or a plug-in parameter over the track, or set the track to **Touch** and move the fader while the song plays. You can change every point later. `⌘B` bounces the cycle range or the whole song to WAV.

Use `⌘E` for the selected track or `⇧⌘E` for every track with regions. The WAVs start together and omit sends, buses and Stereo Out. **File → Export → Regions as Audio Files** writes each selected region separately. To turn regions into editable audio inside the project, press `⌃B`. Use `⌃⌘B` for the track. One undo restores the sources.

For a multi-output instrument, click **+** beside its slot to put the next stereo pair on a new bus. Click **−** to remove the last bus. The first pair stays on the instrument strip. When sharing a song, your partner receives all connected pairs in one render version.

To duck a bass line, open **Compressor** on Bass and choose the kick under **Side Chain**. Solo Bass to check the result. Choose **No Output** on the kick to use it only as a trigger. **Gate** opens when the trigger crosses the threshold. **Listen** plays the filtered trigger.

![Mixer channel strips with plug-in slots, pan controls and volume faders](docs/images/mixer.png)

## Working together

Both people can edit notes, presets, automation and sample zones on the three built-in instruments. Each Mac plays them locally. Drag a file or an audio region onto Sampler. To play slices from C1 upwards, right-click an audio region and choose **Convert to New Sampler Track**. The slices keep the region’s start and repeats. The original stays muted until you unmute it or undo the conversion. If a sample is missing, bounces and measurements identify affected regions. Bounce in Place leaves those sources intact.

This is how the sound of a plug-in instrument reaches the other Mac.

```mermaid
flowchart LR
    A["MIDI notes on the owner's Mac"] --> B["Plug-in instrument"]
    B -->|Render| C["Audio file"]
    C -->|Sync| D["Editable audio on the other Mac"]
```

Moss shares the arrangement and the sound separately. Splitting a region leaves the notes intact. After the owner edits the notes or the sound, Moss renders an updated file in the background. The render includes the owner's effects directly after the instrument. Moss's own effects run on both Macs, so both people hear them. The owner’s Mac also renders other plug-in effects on the track, so nobody else has to install them. Taking over a plug-in requires the same format. A plug-in effect on a bus or on the main output is heard only on a Mac that has it.

On tracks with a plug-in instrument, MIDI regions follow the latest sound by default. To keep an earlier version for just one region, select it and choose **Version** in the Inspector. To render again, choose **Track → Render Track for Others**.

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
| Bypassing or removing an effect | Either person |
| Solo and record enable | Each person independently |

If you have the same plug-in, you can **take over** the instrument. Right-click the track and choose **Take Over**, or use the button in the Piano Roll. From then on your Mac makes the sound and you can edit the notes. The owner's effects right behind the instrument come with it, so you need those too. While the owner is recording on the track, you have to wait. Moss tells the previous owner, History records it, and `⌘Z` gives it back.

### Talk while you work

In a project shared through a server, click the microphone beside **Play together** to talk with everybody who has it open. Your microphone is off until you click it, and it goes off again when the project closes, your Mac sleeps or the connection is gone for more than 10 seconds. Agents can switch it off but not on.

- **Wear headphones.** Otherwise the others hear themselves and your song through your microphone.
- A green ring in **People** shows who is talking. Set how loud each person is there, silence somebody, or turn off **Hear the call**.
- Over a poor line, for example to another continent, voices can come too late or too broken up for a conversation.
- Calls are in no recording, meter or bounce. The server passes them on and keeps nothing, but its owner could listen in, as with everything else in the project.
- Your voice comes from the **Default Input** in **Settings → Audio**. **Call Input** below it chooses another input of the same device.

Calls need a version of Moss newer than 0.2.6, for everybody and on the server. If Moss says that the server is too old, [update it](docs/sharing-server.md#good-to-know).

## Status and roadmap

| Stage | Scope |
| --- | --- |
| Working today | MIDI file import and export, MIDI and microphone recording, hearing your input through the effects of its track, Audio Units, VST3, CLAP, arranging, tempo changes, markers, song sections, time and key signatures, chords, Flex Time and Flex Pitch, automation, buses, sends and side chains, groups and track stacks, built-in instruments, effects and MIDI effects, agents that edit the project over MCP and write plug-ins for it, hearing the other person's plug-in effects, WAV bounce, track and region export, bounce in place, and sharing between two copies on one Mac or between Macs through [a server of your own](docs/sharing-server.md), with voice calls |
| Next | More tests of sharing between Macs in different networks |
| Design only | Plug-ins that travel with the song, see [docs/extensions-and-mcp.md](docs/extensions-and-mcp.md) |
| Not planned | Live jamming over the internet, Dolby Atmos, a sound library or stem separation |

## Under the hood

Moss is written in Rust with GPUI. Each plug-in instance runs in its own process so a crashed plug-in can be restarted without closing the song. Audio passes through shared memory. The audio thread stops waiting when a plug-in misses its deadline.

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
| `moss-actions` | What agents can do, with the same features as the window |
| `moss-sharing` | The sharing server and the connection to it: project edits, files, presence, shared playback and calls |
| `moss-sharing-network` | Direct connections between Moss and a sharing server |
| `moss-voice-chat` | The sound of calls: encoding, finding out whether somebody speaks, and a buffer for unsteady lines |

Read the [Logic Pro key commands and differences](docs/logic-pro-conventions.md), [collaboration design](docs/collaboration.md), [mixing design](docs/mixing.md), [track stacks](docs/track-stacks.md), [agent actions](docs/agent-actions.md) and [architecture](docs/architecture.md) in Chinese.

## Development

The [crate guide](crates/README.md) shows where to start reading each part of Moss.

If you installed rustup with Homebrew, run `export PATH="$(brew --prefix rustup)/bin:$PATH"` first. One command runs everything that tests itself: format, clippy, the tests of all crates, and stories in which one or two hidden, muted copies of Moss are worked by a script.

```sh
scripts/test-all.sh
```

Every check gets one line, and the logs and pictures go to `target/test-all`. Names choose some of it, such as `scripts/test-all.sh tests` or `scripts/test-all.sh prints song`. To run only the tests of the crates by hand:

```sh
cargo test --workspace --exclude moss-plugin-host --features moss/drive
MOSS_TEST_HIDDEN_EDITOR=1 cargo test -p moss-plugin-host
```

Quit Moss before you run the tests by hand. One of them plays a virtual MIDI keyboard, which a running Moss would hear. `scripts/test-all.sh` leaves it out when it finds Moss open.

The [plug-in process test](crates/plugin-host/tests/plugin_process.rs) opens an editor for a test plug-in. It also sets `MOSS_TEST_HIDDEN_EDITOR=1` itself to keep the window off screen.

The [driver guide](docs/scripted-ui-tests.md) explains the stories and how to write one.

After changing dependencies, run `python3 scripts/notices.py` to refresh [the third-party notices](THIRD_PARTY_NOTICES.md).

To publish a version, raise `version` in `Cargo.toml`, commit and push, and write what is new into a file. `scripts/release.sh NOTES.md` builds and signs Moss, has Apple notarize it, checks the result and publishes it. It needs the Developer ID certificate and a stored password for the notary service; the top of the script says how to store it. **From 0.2.5 on, Moss installs only updates that were signed with this certificate’s team**, and refuses any other release. Version 0.2.4 and earlier install whatever is published here, so anyone who can publish a release can still change those copies.

## Credits

Moss uses GPUI for the interface, CPAL for audio I/O, rtrb for ring buffers, the vst3 crate for plug-in bindings and Signalsmith Stretch for time stretching.

[Third-party notices](THIRD_PARTY_NOTICES.md)

VST is a registered trademark of Steinberg Media Technologies GmbH.

Logic Pro is a trademark of Apple Inc. Moss is not affiliated with Apple.
