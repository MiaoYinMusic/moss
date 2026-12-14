<p align="center">
  <img src="docs/images/logo.png" width="112" alt="Moss logo">
</p>
<h1 align="center">Moss</h1>
<p align="center">A digital audio workstation for Mac where two people can work on the same song at once, even if only one owns the plug-ins.</p>
<p align="center">
  <img src="https://img.shields.io/badge/macOS%2014%2B-Apple%20silicon-40566b" alt="macOS 14 or later on Apple silicon only">
  <img src="https://img.shields.io/badge/Rust-1.100.1-995331" alt="Rust 1.100.1">
  <img src="https://img.shields.io/badge/VST3-Instruments%20%26%20effects-584d86" alt="VST3 instruments and effects">
  <img src="https://img.shields.io/badge/Sharing-One%20Mac%20only-356658" alt="Sharing on one Mac only">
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

A song often passes between you, a collaborator and an AI now, and each uses different plug-ins and tools. So you pass bounces around, and nobody can change the notes or sounds inside them. Moss is being built so that **a song stays editable while it moves between you**.

Today you can record MIDI and a microphone, play VST3 plug-ins (not Audio Units), arrange, mix and bounce to WAV. Each section below starts by saying how much of it works.

### Work on one song together

*Works today as a trial, with two copies of Moss on the same Mac. Two Macs come next.*

You write the chords on a synth your collaborator doesn't own. You send a bounce, and they chop it up for the verse. Then you change a chord, and they have to line up a new file.

In a shared Moss project, **your Mac turns the synth into audio and both of you can edit that audio**. Your collaborator can split a region and move half of it into the chorus. When you change that chord, Moss updates the sound and keeps the cuts.

### Use AI inside your song

*Not built yet. There is only a draft design.*

You'll be able to ask an AI for a part that fits your song, without bouncing or uploading anything yourself. Select the regions it should listen to. Or create an empty track and set the cycle range, and it will listen to the other tracks. Then write "a simple bass that follows the kick". **Moss will send the AI that audio, along with the tempo, the key and the bars.** AI code editors work the same way: you select a few lines, and the AI knows what you mean.

The new part will come back as an audio region in those bars. You'll switch between a few versions while the song plays, and keep one.

We want to connect [Suno](https://suno.com) first. Suno can already add a part that fits your song, but only in its own Studio and in Ableton Live, so we still have to ask whether Moss may connect. The alternative is an AI model that runs on your own Mac, so nothing is sent at all. Before any audio leaves your Mac, Moss will show which tracks it's about to send, and it will ask your collaborator before it sends their parts. See the [design](AI.md) (in Chinese).

Today you can export the stems from Suno, if your plan includes them, and import them into Moss with `⇧⌘I`.

You'll also be able to let an AI app such as Claude or Codex work on the project itself: read the tracks, change the arrangement, add a part. It will connect over [MCP](https://modelcontextprotocol.io), a standard way for AI apps to use other programs. It will be able to change what you can change, and nothing else. Each job will be one step in History, and you can undo it there.

### Make your own plug-ins

*Not built yet. There is only a draft design.*

You'll describe what you need, such as "a filter that opens with the beat". Your AI will write it, and Moss will test it and put it on the track with controls you can turn. If you can program, you can write one yourself.

These plug-ins are called extensions. They will run only in Moss, not in other DAWs. In return they are saved inside the project, so your collaborator will hear them and can change them without installing anything. See the [design](EXTENSIONS.md) (in Chinese).

### Find sounds and share them

*Ideas. No design yet.*

- **A public plug-in store.** You could try what others have made for Moss in your own song, change it and publish your version.
- **AI sound matching.** You could describe a sound or pick a recording of one. Moss would look for similar sounds in the plug-ins you own and in the store, and play each one with your own notes.

## Quick start

Moss is in early development. You'll need **macOS 14 or later on Apple silicon**.

### Install

This repository is private, so you need an invitation to it, and the [GitHub CLI](https://cli.github.com) (`brew install gh`, then `gh auth login`). Accept the invitation on github.com, then run this in Terminal.

```sh
gh release download -R MiaoYinMusic/moss -p 'Moss-*.zip' -O /tmp/Moss.zip --clobber &&
  ditto -x -k /tmp/Moss.zip /Applications && open /Applications/Moss.app
```

Don't download the file with a browser instead. Moss isn't registered with Apple yet, so macOS refuses to open such a copy.

**Moss keeps itself up to date.** It looks for a new version every hour, downloads and checks it, and changes to it when you quit. To get it at once, choose **Moss → Check for Updates**. You can turn this off in **Settings → General**.

### Build it yourself

You'll need the Xcode Command Line Tools and Rust via rustup. The repository pins the [Rust toolchain](rust-toolchain.toml). From the repository root, build and open `target/Moss.app` with one command. Such a copy doesn't update itself.

```sh
scripts/bundle.sh --open
```

### First launch

- Moss scans installed VST3 plug-ins. **Some plug-ins may open licence windows.** Moss caches the results and checks for new or changed plug-ins on later launches. To retry a failed scan, select the plug-in in **Settings → Plug-ins** and click **Scan Again**.
- **Open the app, not the bare program, for microphone access.** That lets macOS ask for permission on behalf of Moss. It may ask again after an update or a rebuild. If you denied access, enable Moss in **System Settings → Privacy & Security → Microphone**.

### Record a part

Choose **New Project**, give it a name and click **Create**.

- **For keys**, press `⌥⌘S` for a software instrument track. Press `I` if the Inspector is hidden. Click **Instrument** on the channel strip and choose a VST3 instrument. Play a MIDI keyboard or press `⌘K` to play from the computer keyboard.
- **For vocals**, press `⌥⌘A` for an audio track. Choose your input in **Settings → Audio**, close Settings and press `⌃R` to arm the selected track. Use direct monitoring on your audio interface to hear yourself.

Press `R` to record and Space to stop and keep the performance. Moss saves edits as you go. `⌘S` marks a point in History.

### Try two copies on one Mac

Sharing has only been tried with two copies on one Mac. Invites currently work on that Mac only.

1. In the project window, click **Share** at the top right, then **Share** in the dialog. When the invite appears, click **Copy**.
2. Leave the project open. From the repository root, start a second copy with its own settings.

   ```sh
   scripts/second-moss.sh
   ```

3. In the second start window, choose **Join with Invite**, paste the invite and click **Continue**. Name the local copy and click **Join**.
4. Move a region in the second window and watch it move in the first. To listen together, click **Play together** at the top right. Whoever presses Space then plays for both.

The second profile starts out as **Second**. Change its name in **Settings → General**.

## Report a problem

Choose **Moss → Report a Problem**. Your browser opens a new [issue](https://github.com/MiaoYinMusic/moss/issues) with the versions of Moss and macOS filled in. Anything that feels wrong counts, not only crashes.

An agent can do the same from Terminal. It should say what happened, what you expected and how to make it happen again, and add the output of the first command.

```sh
/Applications/Moss.app/Contents/MacOS/moss --version
gh issue create -R MiaoYinMusic/moss --label bug --title "…" --body "…"
```

Leave out invitations (`moss://…`): whoever has one can join the project.

## Features

### Share an arrangement

Work on the verse while your collaborator records a chorus. Listen independently or use **Play together** to follow the same playhead and cycle range. `⌘Z` undoes your own edits. Moss skips the undo if it would overwrite the other person's work.

![Two copies of Moss showing the same arrangement in a shared project](docs/images/together.png)

### Write and arrange

Moss follows Logic Pro's layout and key commands. Double-click a MIDI region to open the Piano Roll. Drag notes to change pitch or timing, edit velocity and press `Q` to quantize a selection. In the Tracks area, `⌘T` splits regions at the playhead.

![MIDI notes and their velocity bars in the Piano Roll](docs/images/piano-roll.png)

### Mix and bounce

Import audio with `⇧⌘I`, trim regions and add fades. Turn on **Follow Tempo** to keep audio in time when you change the project tempo.

To fix the timing of a recording, select it and press `E`. Moss marks the hits it hears in the waveform. Press `⌃F` to turn on Flex, then drag a hit to where it belongs, or press `Q` to move all of them to the grid. **Slice at Transient Markers** in the **Functions** menu cuts a loop into its hits. The recording itself never changes, and the person you share the project with hears the same result.

Press `X` for the Mixer, add effects in **Audio FX** and adjust level and pan. `⌘B` bounces the cycle range or the whole song to WAV.

![Mixer channel strips with plug-in slots, pan controls and volume faders](docs/images/mixer.png)

## Working together

Here's the design for two Macs. Today you can try both roles on one Mac.

```mermaid
flowchart LR
    A["MIDI notes on the owner's Mac"] --> B["VST3 instrument"]
    B -->|Render| C["Audio file"]
    C -->|Sync| D["Editable audio on the other Mac"]
```

Moss shares the arrangement and the sound separately. Splitting a region leaves the notes intact. After the owner edits the notes or the sound, Moss renders an updated file in the background. The render includes the owner's effects directly after the instrument. For now, any other effect is heard only on the Mac of the person who added it. That includes effects on audio tracks.

MIDI regions follow the latest sound by default. To keep an earlier version for just one region, select it and choose **Version** in the Inspector. To render again, choose **Track → Render Track for Others**.

The person who adds a plug-in owns that slot. Both people can see the notes.

| What changes | Who can change it |
| --- | --- |
| Moving, splitting or trimming regions | Either person |
| Fades on audio regions | Either person |
| Track volume, pan and mute | Either person |
| MIDI notes, quantization and transposition | The instrument owner, or whoever takes over |
| Plug-in settings or replacement | The owner of that slot |
| Bypassing or removing an effect | Either person |
| Solo and record enable | Each person independently |

If you have the same plug-in, you can **take over** the instrument. Right-click the track and choose **Take Over**, or use the button in the Piano Roll. From then on your Mac makes the sound and you can edit the notes. The owner's effects right behind the instrument come with it, so you need those too. While the owner is recording on the track, you have to wait. Moss tells the previous owner, History records it, and `⌘Z` gives it back.

## Status and roadmap

| Stage | Scope |
| --- | --- |
| Working today | MIDI and microphone recording, VST3, arranging, mixing, WAV bounce and sharing between two local copies |
| Current limits | One tempo per song, one audio track recorded at a time, no software input monitoring |
| Next | Sharing across Macs and rendering effects added by a second person |
| Planned | Volume and pan automation, sends and built-in effects on the main output |
| Draft design, not built | [Select regions and have an AI make a part that fits](AI.md); [let AI apps such as Claude edit your project over MCP, and make plug-ins for Moss yourself or with AI](EXTENSIONS.md) (both in Chinese) |
| Ideas, no design yet | A public store for Moss plug-ins, and AI sound matching |
| Not planned | Live jamming over the internet, Dolby Atmos, a built-in sound library or stem separation |

## Under the hood

Moss is written in Rust with GPUI. Each VST3 instance runs in its own process so a crashed plug-in can be restarted without closing the song. Audio passes through shared memory. The audio thread stops waiting when a plug-in misses its deadline.

| Crate | Role |
| --- | --- |
| `moss` (in `crates/app`) | GPUI windows, editors and key commands |
| `moss-session` | Connects an open project to playback, recording and sharing |
| `moss-model` | Project data, merging edits, undo and disk format |
| `moss-engine` | Audio processing, transport, mixing and recording |
| `moss-host` | VST3 scanning, processes, editors and saved settings |
| `moss-media` | Audio files, waveform data and storage by content hash |
| `moss-midi` | CoreMIDI keyboard and controller input |
| `moss-stretch` | Time stretching without changing pitch, flex markers and finding hits |
| `moss-sync` | Project edits, file transfers, presence and shared playback over TCP |

Read the [Logic Pro key commands and differences](LOGIC.md), [collaboration design](COLLABORATION.md) and [architecture](ARCHITECTURE.md) in Chinese.

## Development

If you installed rustup with Homebrew, run `export PATH="$(brew --prefix rustup)/bin:$PATH"` first. Enable `moss/drive` to include the script driver tests. Run the host tests separately.

```sh
cargo test --workspace --exclude moss-host --features moss/drive
MOSS_TEST_HIDDEN_EDITOR=1 cargo test -p moss-host
```

Quit Moss before you run the tests. The MIDI tests create virtual keyboards, and a running Moss would hear them.

The [plug-in process test](crates/host/tests/plugin_process.rs) opens an editor for a test plug-in. It also sets `MOSS_TEST_HIDDEN_EDITOR=1` itself to keep the window off screen.

For scripted UI checks, see the [driver guide](docs/DRIVE.md). The script runs Moss hidden and muted by default.

To publish a version, raise `version` in `Cargo.toml`, commit and push, and write what is new into a file. `scripts/release.sh NOTES.md` builds Moss, checks the result and publishes it. Every installed Moss gets it within an hour, so **whoever can write to this repository can change the Moss on everybody's Mac**.

## Credits

Moss uses GPUI for the interface, CPAL for audio I/O, rtrb for ring buffers, the vst3 crate for plug-in bindings and Signalsmith Stretch for time stretching.

Logic Pro is a trademark of Apple Inc. Moss is not affiliated with Apple.
