# Driving Moss with scripts

[中文](../../zh/development/ui-tests.md)

Use this guide when changing Moss or adding tests. Pick checks by name, then reproduce window interactions with a script.

## Run everything

```sh
scripts/test-all.sh
```

The script runs formatting checks, documentation checks, Clippy, the test suites and every `*.py` and `*.txt` in `scripts/ui-tests/` in order. Each gets one `PASS` or `FAIL` line. If anything fails, the script shows where and exits with status 1. It skips the virtual MIDI keyboard test if Moss may be open.

The runner picks up new `*.py` and `*.txt` files automatically. Each must run on its own without third-party plug-ins.

On Linux, the runner leaves out the tests and stories named in `scripts/linux-skips.txt`. Each group there has its reason. When Moss learns to do something on Linux, delete the group and see whether its checks pass. A story that is left out can still be tried by name. `menus` runs only on Linux.

Run all stories with `scripts/test-all.sh stories`, or name a few with `scripts/test-all.sh prints song`. An unknown name gives status 2.

We call these scripts stories. A story’s name is its filename without the extension. Names must be unique across `*.py` and `*.txt` files. The runner reserves `format`, `docs`, `clippy`, `tests`, `host`, `build` and `stories`. A conflict gives status 2.

Find logs in `target/test-all/name.log` and screenshots and bounces in `target/test-all/name/`. Rerunning a check clears its previous output. If you set `CARGO_TARGET_DIR`, the runner uses that directory in place of `target`.

For repeatable runs, the runner ignores `MOSS_*` variables left over from manual tests except `MOSS_DRIVE_TIMEOUT` (seconds per story, default 300), `MOSS_DRIVE_LANGUAGE` ([below](#texts-in-other-languages)) and `MOSS_DRIVE_INTERFACE_SIZE` ([below](#a-larger-interface)). It builds a release binary before running stories. If the build fails, it skips the stories.

Interrupting the runner stops the current check too. Each check and build has a one-hour limit. Inspect screenshots and any state the story does not check.

## Run one story

Run from the repository root. Ordinary builds omit these commands. Give each process its own script and output directory.

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
scripts/ui-tests/run-one-window.sh target/a a.txt --demo
```

Arguments from the third onward go to Moss. With no options you get the start window. `--demo` opens the demo project. `Song.moss` opens a project.

The script file must exist but can be empty. The launcher builds in release mode offline. By default it mutes audio, hides the window and stops on errors. Relative paths in the script start at the output directory, which contains `stdout.log`, `stderr.log` and a separate `settings/`.

Both launchers time out after 300 seconds by default. They allow up to 30 more seconds for cleanup, kill any remaining child processes and return 124. The time begins after the build. Set `MOSS_DRIVE_TIMEOUT=600` to change the limit. Set `MOSS_DRIVE_BUILD=0` to skip rebuilding, for example when starting two copies together. `run-one-window.sh` also takes `MOSS_DRIVE_VISIBLE=1` and `MOSS_DRIVE_STRICT=0`.

You can also run `target/release/moss --mute --drive a.txt --drive-hidden --drive-strict` directly. Omit `--drive-hidden` for a real window. A driven Moss speaks English, whatever the computer and its profile say. `--language zh-Hans` starts it in Chinese, and `--language settings` in the language that its profile names. `--language test` puts invisible marks around each text that was looked up, and `--language long` makes these texts 40% longer. `--interface-size 150` writes that size into the settings of the profile first. Released versions of Moss do not have these options.

Direct runs use a temporary profile unless you set `--profile` or `MOSS_DRIVE_SETTINGS`. New projects default to `Projects/` inside that profile, leaving `~/Music` alone.

By default no plug-ins appear. List plug-in folders in `MOSS_DRIVE_PLUGINS`, separated by colons. Apple’s Audio Units appear only with `MOSS_DRIVE_APPLE_AU=1`, which the `au` story needs. For two people, add `_ANNA` or `_BEN` to either variable name.

Both the launcher and direct runs use GPUI to dispatch input and draw screenshots. Neither needs Accessibility or Screen Recording permission.

Scripted Moss never opens the microphone. Its 8 inputs record silence until `microphone 440` supplies a 440 Hz sine wave. Each successive input is a little quieter. `microphone 0` restores silence. `microphone off` stops the signal entirely, as if the device were closed.

With `MOSS_DRIVE_VIRTUAL_INTERFACE=1`, Moss can open the [virtual audio interface](virtual-interface.md) like a real one. Every other input stays closed. It needs a visible window, and `microphone` fails in this mode.

Hidden mode uses no audio device. Moss renders offline. The song, the microphone, the waits of the script and the picture share one clock. If the computer is slow, Moss first drops up to three pictures in a row, and beyond that the whole window slows down: `wait 3.6` still lasts 3.6 seconds of the song, and a recording is not split. The limits of the commands that wait for something count real time. With `MOSS_DRIVE_VISIBLE=1` Moss plays through the real device and a stall can interrupt the recording.

Hidden mode creates no plug-in windows. `state` still reports `window open`. With `MOSS_TEST_HIDDEN_EDITOR=1`, Audio Units do create their editor, but it stays offscreen.

## Texts in other languages

```sh
MOSS_DRIVE_LANGUAGE=test scripts/test-all.sh stories
```

Both launchers start Moss with this `--language`, except the first player of `languages` and `language-setting` and the second one of `instruments` and `wave-synth`. With `test`, stories run as in English, because the driver takes the marks off before a script sees a text, an ID, a menu or a window title. When a hidden Moss quits, it does two things:

- It fails if marks have reached a place that must stay English. These are IDs, text fields, the project, names proposed for new files, answers to agents and all files in the output directory. `stderr.log` names each place and text.
- It lists every text that the window showed without marks in `unmarked.txt`, also English values inside a marked sentence. Names of files, plug-ins and people belong there. Anything else has not been marked in the code or has no translation yet. The list alone does not fail a story. But if one of its texts has a translation, the look-up was forgotten. Then the story fails, and `stderr.log` names the text. A name of Moss’s own effects and instruments, such as Gain, is named there, too, but the story passes. Names in the song do not count, even if their track was deleted later, nor does what the story types. Labels of a single letter, such as M and S, are not listed.

With `long`, look at the screenshots for texts that are cut off. This run checks nothing else.

To add a text or a language, see [Languages of the window](../../../crates/ui-kit/languages/README.md).

## A larger interface

```sh
MOSS_DRIVE_INTERFACE_SIZE=150 scripts/test-all.sh zoom gain templates
```

Both launchers start Moss with this `--interface-size`, one of 100, 110, 125, 150, 175 and 200. Scripts keep their coordinates, because these count in points of Moss. A hidden Moss then has a screen of 3840 × 2160 points, so each size fits. Its pictures have more pixels. Leave out the story `interface-size`, which begins at 100% and chooses by itself.

A hidden Moss uses GPUI’s window system for tests, which cannot be wrapped. The driver sets the same scale and size there. What the wrapper itself converts is checked by the unit tests in `interface_size/tests.rs`. With `MOSS_DRIVE_VISIBLE=1` the wrapper takes part, but the clicks of a script go past it.

## Example

For a Piano Roll example, see [notes.drive](../../../crates/app/src/piano_roll/notes.drive). Start with `--demo --clips 8`.

```text
# Start with --demo and drag the first Drums region to Guitar
windows
window main
text controls.txt
click #play
wait 0.5
clock playing.txt
key space
state before.txt
drag 521,250 581,418 120
state moved.txt
shot moved.png
key cmd-z
state after.txt
key cmd-,
wait-idle
window settings
wait-for "General"
click #text-field
key cmd-a
type Moss Studio
shot name.png
quit
```

Use UTF-8 and end each command with a newline. Moss skips blank lines and comments starting with `#`. You can write one line, wait for a reply and **append to the same file**. Moss waits at end of file. It flushes standard output after each reply, either `ok number original-command` or `failed number original-command: reason`. For `type`, the reply shows `type [private]` instead of the text. Numbers start at 1. Strict mode exits with status 1 on the first failure. Otherwise the script continues.

- `windows` lists windows on one line. `window 2` selects by list number. You can also use part of a title, `main`, `settings`, `start` or `notes`. `window` waits up to 15 seconds for a match. When the current window closes, for example when opening a project from the start window, Moss switches to the new one automatically. It waits up to 15 seconds if none is available.
- `choose path-or-button` answers the next macOS file dialog or prompt. Put it before or after the command that triggers the dialog. Scripts cannot see these dialogs. `stderr.log` has the text of each question.
- `menu File > New from Template > Rock` chooses a row of the menu bar by its names. On a Mac, scripts cannot see that bar. Write each name as it stands there. It fails if the row is gray.
- `offer 0.2.7 notes.md` opens the window that offers a new version, with the notes from this file beside the script.
- A script sees no motion, so that no picture shows something halfway: a light that would slide is at its goal at once. `motion on` lets things move, `motion reduced` as with Reduce Motion in the system settings, and `motion off` stops that again. In a hidden window a picture takes no time of the motion, so `shot` and `wait 0.016` in turn show it frame by frame.
- `size 1120,620` resizes the content area. `full-screen` goes to full screen and back, only in a visible window.
- `key cmd-t`, `keydown a` and `keyup a` use GPUI key names. Scripts always name the keys and modifiers of a Mac, also for the mouse. On Windows and Linux, Moss presses what stands in their place. Click a text field first, then use `type some text` to insert the whole string through the input method interface. Use `paste-file file` to paste a file’s contents without showing them in the script or reply. This works only in hidden mode.
- `drag-file 700,200 loop.wav` holds a file over a place, as a drag from Finder does. `drop-file` lets go of it there, and `exit-file` takes it out of the window again.
- `pinch target 0.25` zooms in like a trackpad gesture. A negative number zooms out.
- `midi 60 90` presses key 60 of a pretended MIDI keyboard with velocity 90, and `midi 60 0` lets go of it. Settings → MIDI does not list this keyboard.
- `project file` writes the complete project model, including what `state` rounds or leaves out.
- Give `click`, `double`, `right`, `move`, `down` and `up` a target. Use `drag start end [modifiers] [milliseconds]` for a drag (default 160 ms). `scroll target dx dy` uses logical pixels. Modifiers include `cmd-shift`, `alt` and `ctrl`.
- Targets include coordinates from the window’s top left (`162,250`), IDs (`#play`) and text (`"General"` in Settings). IDs and text target the center. Add an offset as in `#play+3,-2`. `text file` lists registered controls, text, left, top, width and height. Use coordinates for unregistered areas such as the custom timeline. Divide Retina screenshot coordinates by the scale factor. On Windows and Linux, the menus take the top 24 points of the project window and the start window. Coordinates begin below them, also in the list of `text`, so that stories have the same places as on a Mac. Screenshots show the menus, so subtract 24 from a height measured there. Moss looks for a target after its next frame, when the window shows what the command before has changed, and so does `text`. If an ID or text isn’t there yet, Moss looks again on every frame for up to 3 seconds before the command fails.
- `wait 0.5` waits half a second. `wait-for` and `wait-gone` wait until a control appears or disappears. Give them `"text"`, `#id` or `#id "text"`, then the limit in seconds (default 5). The text only has to be part of the control’s text. With `0` they check once. `wait-state "text" [seconds]` waits until the output of `state` contains the text (default 15 seconds). `wait-state 3 "text"` waits until it occurs at least three times, and `wait-state 0 "text"` until it is gone. `wait-recorded` waits up to 15 seconds for recording, finishing and recovery to end. Check the expected takes or regions separately. `wait-idle` waits for keys to finish processing and for windows and controls to match across two successive frames. When 5 seconds have passed since its first frame, it still compares one more, however long that takes, and only then fails. Check background jobs separately.
- `shot file.png` includes the pointer. `state file` writes the current project one line at a time in a fixed format. First come the project name, tempo and time signatures, keys, chords, tempo points, markers, arrangement sections, tracks (buses and main output last), routing, sends, automation curves, plug-ins, built-in effect controls, the names of the sound and the macros of a Wave Synth, regions, notes and controllers such as pitch bend and pedal. The `transport` line starts local state. This includes automation modes other than Read (`mode`), selections, audio devices, sharing status, calls (`call` and `caller`), people online, work in progress (`looking for plug-ins` until the list of plug-ins is complete or the search pauses), recent messages, and the size and place of the window (`window`, with the size that `size` takes). Only `MOSS_DRIVE_INCLUDE_INVITE=1` includes the invitation. The two-window runner removes it after reading.

  For two copies of the same project, only fields marked `here` can differ in the first part.
- `clock file` writes local monotonic time in nanoseconds, the playhead position in ticks and playback status. `quit` exits directly. Use `key cmd-q` to see any prompts before quitting.
- To check a narrow panel on its own, build Moss in release mode with `--features capture` or `--features drive`. Then run `target/release/moss --mute --show controls --capture controls.png 0`. `--show audio` draws Project Audio with an invented file in every state, such as on its way or missing. `audio-open`, `audio-unused` and `audio-small` draw it expanded, filtered and in the smallest window with long names.
- Use `--show effect-repeater` or `--show effect-randomizer` for the MIDI windows. Add `-playing`, `-pulled` or `-presets` to see those states.
- `cargo run --release -p moss --features offscreen,capture -- --mute --show wave-synth` tells how long a picture of the Wave Synth takes while a note sounds, with one window open and with ten. On Sound, Osc A, Filter and Effects, it also counts the pictures requested at rest and measures CPU and GPU time while a knob is pulled, with one window and 40 modulations. `--show drums`, `compressor`, `limiter`, `gate`, `gain`, `arpeggiator`, `chord`, `transposer`, `velocity`, `note-repeater`, `randomizer`, `delay` and `eq` do the same for these windows at rest, while a song plays and while a hand pulls one of their numbers. `delay-dense` measures the Delay with the preset that has the most echoes. `family/cost.rs` measures, and each of them says in its own `cost.rs` what plays and what is pulled. `behind` is the time of the outlines, which are made behind the window.
- `--show sampler`, `sampler-slices`, `sampler-many`, `sampler-long`, `sampler-close` and `sampler-closest` measure one Sampler window at rest, while eight notes sound and while a hand pulls Loop End (the border of a slice in Slice). They show 4 seconds, 16 slices, 128 zones, 10 minutes, and 15 seconds or 20 milliseconds of that 10-minute file. `sampler-moves` pans the wave in all six cases, zooming in when the whole file fits. `sampler-mapping` shows 128 zones on their keys and lights sixteen of them in each picture, and `sampler-modulation` shows the routes while both LFOs run; each measures one window and ten, at rest and while notes sound.

## Two people

Run from the repository root with Python 3. The runner uses only the standard library.

```sh
scripts/ui-tests/run-two-windows.sh target/mix scripts/ui-tests/mixing.py
```

The runner builds Moss in release mode and starts two hidden, muted copies, the second once the first has a window. For `regions.py` it also builds the `track_renders` test binary unless you set `MOSS_REGION_OWNER` to its path. Except for `server.py`, which sets up its own connections, the first player (`anna`) saves a copy of the empty demo project and shares it. The second (`ben`) joins locally. Each run creates a new folder inside the output directory and prints its path on the first line. The `anna/` and `ben/` subdirectories each hold settings, commands, logs, screenshots and bounces. Both processes exit on completion or error.

In a story, use `anna.do("key x")` to operate one window, `ben.state()` to read the other player’s local state and `together(first_command, second_command)` to act at the same time. After each step, call `agree()` to wait for matching projects. It ignores `here` and local state from `transport` onward, including `solo`. After 45 seconds it reports any remaining differences. `player.plugins()` waits for the whole list of plug-ins, as macOS can take most of a minute to name its Audio Units. If a window does not answer a command for 45 seconds, the runner on a Mac tries to print what each of its threads was doing. If `player.until(text)` or `player.whole(name)` waits in vain, it prints the local state instead.

`expect(text)` also checks that both projects contain the text. After import or recording, `player.files(2)` waits for at least two `file` entries and for every listed file to arrive on that computer. `player.sounds()` waits for all regions to sound up to date.

A wait for text such as `here Ready` ends at the first match. `anna.slot(1, "output-slot")` finds that control on the second mixer strip, even when a strip gains or loses a row.

`compare("mix.wav")` compares bounces with the same name. It returns left and right samples, peak and maximum difference in dBFS. It fails if Moss reports an omission. Two bounces can sound identical when both lack the same track. Specify expected notices with `remark=`.

### Finding controls and state

Try `scripts/ui-tests/run-two-windows.sh target/chain scripts/ui-tests/chain.py` for side chains or `scripts/ui-tests/run-two-windows.sh target/flexpitch scripts/ui-tests/flexpitch.py` for pitch correction.

Use `click #side-chain` for the panel menu. In the state dump the source track name follows `side chain`.

Multi-output instruments have `#add-output-bus` and `#remove-output-bus` buttons. In bus state, `input "Kit" pair 2` means the second output pair of Kit.

For a two-person test without installed plug-ins, run `cargo test --offline --locked -p moss-project-session --test track_renders output_pairs`.

Wait for `here pitch notes 8`, then use `#pitch-note-2` and `#pitch-2-Gain` to edit the third note.

Run `scripts/ui-tests/run-two-windows.sh target/groups scripts/ui-tests/groups.py` from the repository root. Both hidden, muted copies use 1440×900 project windows.

Use `text strips.txt` to find the text and position of each `#group-slot`. The menu contains `#new-group`, `#group-settings` and `#groups-active`. In the settings panel `#group-member-0` is the first strip, `#group-send-0` is send 1 and `#close-groups` closes the panel.

### Instruments and plug-ins

Leave both plug-in directories empty when checking built-in instruments.

```sh
scripts/ui-tests/run-two-windows.sh target/instruments/pair scripts/ui-tests/instruments.py
```

In the state dump, `everybody` owns the `slot`. After `zone` come the file hash, root note, frame range and reverse switch. `here sample Ready` means the file has arrived locally.

- `#instrument-slot` opens the window. `#preset-name` opens the browser of the Wave Synth and of each window with a stage, such as those of Drums, Sampler and all effects, MIDI effects too. In the window of Synth, `#instrument-presets` opens the preset list. `#preset-0` is the first row.
- In the window of the Drums `#pad-38` selects and strikes the snare, `#strike-decay` is the grip at the end of the hit, `#layer-2223` the name of its noise, `#part-1` the tile Shape, `#View-1` the page Mix with bars such as `#mix-level-1`, and `#knob-2220` opens the sounds, of which `#card-item-7` is one. Drag `#knob-2001` of the Synth to change cutoff.
- In Sampler, `#Page-0` through `#Page-2` open Sample, Mapping and Modulation. On Sample, `#tab-2040-0` through `#tab-2040-2` choose the mode. `#tab-60101-1` turns on a forward loop. `#grip-60105` through `#grip-60108` are Start, End, Loop Start and Loop End. `#grip-60102` is Crossfade, as soon as the fade has a length. Before that, type it into `#knob-60102`. On Mapping, `#mapping-zone-ID` selects a zone by its ID. `#mapping-map` opens the menu Map and `#add-turns` adds a recording to the round robin. `#mapping-turn-ID` opens one of its recordings and `#mapping-remove-ID` removes it.

```sh
scripts/ui-tests/run-two-windows.sh target/midifx scripts/ui-tests/midifx.py
```

Use `#midi-fx-add` to insert an effect, `#midi-fx-slot` to open its panel, `#knob-3001` to change rate, `#region-more` to see quantization settings and `#apply-midi-fx` to write the results to the region.

Both players start without plug-ins by default. Set `MOSS_DRIVE_PLUGINS_ANNA` or `MOSS_DRIVE_PLUGINS_BEN` to a directory to give plug-ins to just one player. `prints.py` and `song.py` also enable Apple Audio Units for the first player by default. `server.py` and `everything.py` disable external plug-ins and Apple Audio Units for both.

`scripts/ui-tests/prints.py` checks that the second player hears the same result without the first player’s effect. It uses Apple’s `AUDelay` by default. To substitute another effect, supply its name. It must sound identical on every run. A reverb with random modulation will fail.

```sh
scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
MOSS_EFFECT="Effect name" MOSS_DRIVE_PLUGINS_ANNA=plugin-folder \
    scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
```

`scripts/ui-tests/song.py` checks MIDI files, pitch bend, pedal and simultaneous instrument and vocal recording. Only the first player has the instrument, Apple’s `DLSMusicDevice` by default.

```sh
scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
MOSS_INSTRUMENT="Instrument name" MOSS_DRIVE_PLUGINS_ANNA=plugin-folder \
    scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
```

## Tests that survive a slow computer

A computer can stall for half a second at any moment, above all the virtual Macs on GitHub. A test must not depend on speed.

- In a story, wait for what you need with `wait-for`, `wait-state`, `wait-recorded`, `agree()` or `player.until(text)`. Use `wait` only for the length of a performance.
- If two people must act without knowing of each other, do not look for the moment. In `pending-take-back`, B’s connection goes through the runner, and nothing passes in either direction during `with way.held():`. Another story gets a `way` once the runner names it, too.
- In Rust tests, move the clock yourself. `Session::advance` does this for the offline engine and `Clock` in `crates/sharing/src/test_relay.rs` for several clients in one room. In a test that waits with `until` from `crates/project-session/tests/support.rs`, the sound cards stand still while a session works. Set `GOES_ON` there to `pass` from `test_relay.rs`, as `agree` in `crates/project-session/tests/sharing.rs` does, and the clock of the server waits for them.
- Allow at least 30 seconds for a whole test or story and for anything a Rust test waits for. Measure timing targets separately. A time limit that is itself being tested keeps its real value. The driver waits briefly for the window to respond to a click. Append a longer limit in seconds to `wait-for`, `wait-gone` or `wait-state` as in `wait-for #play 30`.
- Use `timing::check` in `crates/test-support/timing.rs` for real-time measurements. A missed timing target gets another attempt only if the monitor thread saw a gap of at least 5 ms somewhere during that attempt. There are at most five attempts in all.

## On GitHub

Three workflows in `.github/workflows` run `scripts/test-all.sh`. Changes that touch only documents skip them, and `docs.yml` checks the documents and the texts of the window each time.

- `tests.yml` tests every pull request and every change on `main` on Linux, where the stories run with `MOSS_DRIVE_LANGUAGE=test`. It also builds the Linux program. It does not skip changes to `README.md`, because it takes its package list from there.
- `windows.yml` tests the same changes on Windows, in three parts on three machines. There, the tests of the crates have the names `app`, `songs`, `sharing` and `sound`, and there are no stories yet. It leaves out what `scripts/linux-skips.txt` and `scripts/windows-skips.txt` name, and the summary of each part lists these tests.
- `mac.yml` tests the pull requests of contributors on macOS, in four parts on four Macs, and packages `Moss.app` with `scripts/bundle.sh`. If GitHub has no Mac, a part is cancelled after up to an hour, which says nothing about the change.

The maintainer’s own pull requests do not wait for GitHub’s Macs. A Mac mini runs the same checks for them, and the stories in a virtual Mac. The pull request shows the result as **Mac mini**. The maintainer starts each of these runs. The Mac mini takes no work from GitHub, because in a public repository anybody could then run code on it.

If a part on GitHub fails, open it in the pull request to see the same `PASS` and `FAIL` lines. Its logs and screenshots are under **Artifacts** on the page of the run for 7 days. For **Mac mini**, the pull request names only the failed checks and stories, and the maintainer has the logs. The workflows have no keys and may only read, because anybody can open a pull request.

The first run after a change to `Cargo.lock` takes about 40 minutes. Later runs use what `main` has built. On macOS, `main` builds only after a change to `Cargo.lock`, `rust-toolchain.toml` or `mac.yml`, or when a maintainer starts `mac.yml` by hand on the **Actions** page.

## Arranging through MCP

```sh
scripts/ui-tests/agent.py target/agent
python3 scripts/ui-tests/plugins.py target/plugins
```

Python simulates a client through the first player’s `moss mcp --profile …`. No external agent runs. `agent.py` generates temporary pulse and melody files. You can also use `scripts/ui-tests/run-two-windows.sh target/agent scripts/ui-tests/agent.py`.

The headers in `scripts/ui-tests/clap` cover only what the example uses. Extend them when the example uses new names. Set `MOSS_CLAP_INCLUDE=…/clap/include` to use official headers instead.

## Virtual MIDI keyboard

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cargo run --offline --locked -p moss-midi-input --example virtual_keyboard -- "Keys A" --pattern 120 4
```

This works only on a Mac, and an open Moss hears it, too. When you see `ready Keys A`, check that the receiver has connected, then press Return. This plays four bars with velocity changes and sustain pedal. Replace `--pattern 120 4` with a filename to play an event list. Omit the filename or use `-` to read standard input and start playback at EOF.

Write one event per line in time order. Give milliseconds from the start, the status byte and two data bytes in decimal or `0x` hexadecimal. These events are 500 ms apart.

```text
0 0x90 60 96
500 0x80 60 0
```

## Maintaining both languages

Update both editions together. `scripts/test-all.sh docs` runs `python3 scripts/check-docs.py --self-test` followed by `python3 scripts/check-docs.py`. Then it does the same with `scripts/check-words.py`, which looks for texts of the window that are not marked or not translated.

`check-docs.py` compares files, heading levels, code block languages, table row counts, list item counts and image counts. It checks relative links, anchors, cross-language links, English body text, the action list and document paths in source code. It also checks for broken characters (U+FFFD), paired bold markers within paragraphs and blank lines before headings and code blocks, and that every story has a row in the table below.

## Stories and screenshots

Run one story with `scripts/test-all.sh story-name`. This runner keeps its stories hidden. For two-player stories, look in each player’s directory.

| Story | What it checks | Screenshots to inspect |
| --- | --- | --- |
| `agent` | MCP message length and errors, default off, denial, approval, cancellation, undo across connections with the same name, arranging, measurement, two bounces and disconnection | anna/agents.png, question.png, connected.png, working.png, clients.png |
| `alternatives` | Make two alternatives, change over while the song plays, undo in each, rename, delete and restore in the list. Rest on a tab to see its card. Do the same with the tabs, also in a narrow window. Open the song as it was left | new.png, slow.png, main.png, second.png, list.png, rename.png, deleted.png, card.png, tab-menu.png, tab-rename.png, tabs-narrow.png, tabs-more.png, start.png, again.png |
| `arrangement` | A records and picks takes. B draws a tempo ramp, sets markers and moves sections. Compare exports | ramp.png, moved.png |
| `audition-takes` | Hold the speaker of a take, from rest and while the song plays. Compare before.txt with after.txt. Try a muted track and a take of notes | from-rest.png, released.png, while-playing.png, comp-again.png, muted.png, notes.png |
| `au` | Search, the hidden editor and playback of DLSMusicDevice, and reopening its project | search.png, playing.png, reopened.png |
| `automation-bend` | Bend a fade in and a fade out, with the dot and with ⌃⇧. Add a point on a bent line, move it, copy a bent line and make one straight. The story checks the points and bends itself. Compare low and high tracks | dots.png, bending.png, bent.png, cut.png, copied.png, low.png, high.png |
| `automation-regions` | Drag, paste and repeat a region with a volume curve under it. Answer the question, have the answer remembered, and move to a track without the send. The story checks the points that go along and the places of the regions itself | question.png, moved.png, pasted.png, remember.png, repeated.png, menu.png, left-behind.png, settings.png |
| `autopunch` | Punch into a tone with the pretended microphone, stop before the range, start behind it, record held keys, capture what was played before the range and reopen the song. In punched.wav, only seconds 2 to 6 have the new tone | strip.png, inside.png, punched.png, nothing.png, refused.png, notes.png, captured.png, reopened.png |
| `bounce-kinds` | Bounce a WAV file for a CD, and read the loudness in the notice. The next bounce begins with the usual kind again | wav-24.png, wav-16.png, done.png, again.png |
| `bounce-m4a` | Bounce an M4A file on a Mac, and read the loudness in the notice | m4a.png, done.png |
| `bounce-range` | Choose what a bounce contains: by name, by dragging both edges and the middle, with the keys and by typing. A wrong position bounces nothing. The edges glide, except with Reduce Motion | whole.png, selected.png, cycle.png, dragging.png, dragged.png, wrong.png, typed.png, keys.png, motion-0.png to motion-4.png, reduced.png, lowest.png |
| `capture-midi` | Play without recording, then keep it with ⇧R, also round a cycle as takes. A notice says so if nobody has played | nothing.png, playing.png, menu.png, takes.png |
| `chain` | Import synthetic kick and bass. Connect the kick in the Compressor and Gate windows. Confirm that the Gate has its Threshold grip. Compare bounces with No Output, side-chain compression, solo and Gate | menu.png, compressor.png, solo.png, gate.png |
| `chords` | Write chords together and check positions after moving sections | chords.png |
| `delay` | Pull Time from note to note and Feedback, give up a pull, and see the lanes of Ping-Pong come and go. While the song plays, the walls light up, and Freeze holds the loop. Then a low window. It also runs with `MOSS_DRIVE_LANGUAGE=zh-Hans` | time.png, pull.png, ping-1.png to ping-4.png, playing-1.png, held.png, low.png |
| `dynamics` | Put a Limiter, a Gate, a Compressor and a Gain on a track. Pull the grips of the others than the Compressor while the song plays, give up a pull, end Delta with the notice, and pull the fan of the Gain shut and open again in one go. While the song stands, play a chord through each of the four. Then a low window. It also runs with `MOSS_DRIVE_LANGUAGE=zh-Hans` | limiter-playing.png, limiter-pull.png, limiter-delta.png, limiter-live.png, gate-playing.png, gate-live.png, compressor-live.png, gain-playing.png, gain-pull.png, gain-live.png, low.png |
| `drag-preview` | A file that is dragged in changes only the preview until it lands, also with ⌃⇧ | anna/preview.png, exited.png, dropped.png |
| `drums` | Strike pads with the mouse, pull the decay and a layer, give up a pull, choose a sound from the menu of a pad and undo it, copy a pad, then Mix, live playing and a low window. It also runs with `MOSS_DRIVE_LANGUAGE=zh-Hans` | loud.png, soft.png, pull.png, shape.png, menu.png, sounds.png, mix.png, playing.png, low.png |
| `eq` | Drag the point of band 5 and give up a second pull, then drag Q and Range. While the song plays, the band follows it, Solo plays it alone, and Set from Sound finds its Threshold. Then Delete turns the band off. It also runs with `MOSS_DRIVE_LANGUAGE=zh-Hans` | before.png, after.png, pulling.png, q.png, playing.png, solo.png, listening.png, threshold.png, off.png |
| `everything` | Arrange, correct pitch, choose takes, mix and export with built-in instruments only. Compare wide and narrow windows | arp-1440.png, pitch-1120.png, comp-1120.png, mixer-1440.png, export-1120.png |
| `export` | Compare track files, edit during a bounce and check that the sound stays the same afterward | dialog.png, bounced.png |
| `export-names` | Put names together from the track number, the name and own text, also in a low window. Export twice into one folder: the second time the new names are shown before anything is written | names.png, template.png, low.png, taken.png |
| `favorites` | B stars a plug-in and puts another one into a new group. A sees neither, and the song stays the same. B has both after a restart, also in Settings | ben/star.png, menu.png, group.png, search.png, settings.png, groups.png, favorites.png |
| `flexpitch` | Synthesize a monophonic melody. Edit pitch and gain together. Test undo, six handles, moves, trims, split and join, correction, MIDI conversion and whole-region transposition. Compare sample by sample | Both editor.png files for selection and handles, anna/menu.png for the context menu, anna/tracks.png for taller tracks and the region inspector |
| `freeze` | Freeze a track from the menu, refuse a drag, unfreeze from the message, move the region, and freeze again after an undo | frozen.png, menu.png, refused.png, plug-in.png, moved.png, changed.png, again.png |
| `gain` | Drag the gain line of a region: two regions together, fine steps, Escape, above full scale, in a loop, in low and high tracks | hover.png, holding.png, together.png, fine.png, pointer.png, loud.png, loop.png, low.png, tall.png |
| `groups` | A selects a range, creates and renames a group and adds a member while B drags a fader. Check linked region selection and ⇧G, then compare synthetic tones sample by sample | settings.png, membership.png, drag.png, suspended.png |
| `instruments` | A imports MIDI, opens all three instruments, pulls the decay of a snare, chooses its sound and drags a region to a track header. A pulls a loop in Sampler. Both open its three pages. B edits a filter and adds notes in Chinese. Both shared.wav files contain sound and match sample by sample | anna/Synth.png, anna/Drums.png, anna/Drums-sounds.png, ben/Drums.png, Sampler-Sample.png, Sampler-Mapping.png and Sampler-Modulation.png in both folders, ben/notes.png |
| `interface-size` | Choose 150% in the settings while a song is open. Type and click in the larger windows, then go back to 100% | choices.png, settings.png, larger.png |
| `join` | Record takes, make a comp, flatten and join it, then use Flatten and Merge. Each result is one region “Vocals” with a new file, and Undo returns the parts. Project Audio lists the new file as used and the takes under Unused, and Undo swaps them. At the end, loop the region and join its repetitions from its menu | menu.png, flat.png, joined.png, merged.png, files.png, unused.png, files-small.png, undone.png, looped.png, loops-joined.png |
| `language-setting` | A chooses Chinese in the settings, starts again, then goes back to English in the same way. The row says that the choice waits for the next start, and the shared project, written out by Moss, stays the same | anna/chosen.png, chinese.png, song-chinese.png, chosen-back.png, ben/row.png |
| `languages` | A’s window is in Chinese, B’s in English. Both edit in turn, undo and redo, and edit without a connection. Both projects are the same, and each window has the history in its own language. A’s refused undo is explained in Chinese | Both history.png |
| `loops` | Drag a region edge to loop it while the collaborator pastes repeatedly | handle.png, looped.png, pasted.png |
| `menus` | On Linux, open the File menu in the window with F10, walk to Edit and close the menus. Then Space plays and stops the song | closed.png, file.png, edit.png |
| `midi-light` | The dot in the LCD is faint, lights up when a key of a MIDI keyboard goes down and when it comes up, and goes out by itself, while the song stands still. Rest on it to read what it means | rest.png, lit.png, after.png, tip.png, narrow.png |
| `midi-takes` | Record notes round a cycle, open the takes, choose another one, open its notes and undo | menu.png, second-pass.png, open.png, take-menu.png, editor.png |
| `midifx` | A inserts an arpeggiator and selects a preset. A draws a line over five steps and B has it, too. B changes rate and adds notes. Start inside a chord, check middle.txt and compare bounces sample by sample. After applying effects, check timing, length, key and velocity of 16 notes, compare shared.wav and written.wav, then undo. Store a chord for one key and take a note of it away. Choose Minor Scale and edit a tone, then undo. Choose Softer Touch and drag Curve. Choose Dotted Echo and drag Repeats. Choose Piano Hands, drag Human Timing and click the die. Both copies agree after each edit | anna/Arpeggiator.png, drawn.png, harp.png, Chord.png, Transposer.png, Velocity.png, NoteRepeater.png, Randomizer.png, mixer.png, chain.png, inspector.png, ben/notes.png |
| `mixer-slots` | Record slot positions at the minimum window size before and after adding an instrument track. Open Sends and Output in both cases, Audio FX on the instrument and Stereo Out, and Group on Stereo Out | audio.png, instrument.png |
| `mixing` | Buses, sends, effects, solo and automation curves | eq.png, reverb.png, solo.png, curve.png |
| `monitor` | Simulate input and check monitoring in the track header, strip and settings | header.png, strip.png, settings.png |
| `new-track` | Several tracks with a searched instrument, undo, microphones on one computer only, an output that somebody else deletes, both at the cards of an empty song, a dropped file and an agent that prepares a recording | anna/search.png, details.png, microphones.png, no-output.png, empty.png, file.png |
| `pending-take-back` | Both move a section at the same moment while B records, so that B’s move cannot be taken back yet. A is told once and sees a line in People, also after B has quit and after opening the song again. It goes when B comes back | before.png, pending.png, offline.png, reopened.png, settled.png |
| `play-together` | Each chooses Together and brings in the other one, and both choose it at the same moment. Space plays for both while the bubble or the help is open. The help changes when somebody leaves. The story checks itself who listens together | ben/alone.png, together.png, invited.png, help-alone.png, anna/brought-in.png, help-together.png, narrow-brought-in.png, narrow-help.png, people.png |
| `plugins` | Build the guide’s CLAP example, approve, check, insert, replace, reject a bad build and compare exports | agents.png, question.png, plugins.png |
| `prints` | Only A has the effect. Compare playback and bounces before and after B receives the new sound | older.png, printed.png |
| `project-audio` | Record cycle passes, count uses, preview an unused file, add and undo, search, expand and drag it into the song | empty.png, files.png, takes.png, copies.png, unused.png, playing.png, added.png, undone.png, search.png, open.png, dragged.png, small.png |
| `project-menu` | Right-click a project in the start window and its picture, ask before the Trash, move one there and remove a shared one from the list | menu.png, picture.png, forgotten.png |
| `regions` | Crossfades, curves, reverse, stretch and normalization | cross.png, curve.png, reverse.png, stretch.png, normalize.png |
| `release-notes` | The notes of a new version. In a small window, the thumb at the right shows that they go on, and dragging it brings the last ones into view | offer.png, small.png, end.png |
| `sampler` | The window of the Sampler. A drops a sample on it, types a loop and pulls its end while she holds a note. The story reads at the output that one hears the loop that is in her hand, and that B gets nothing until she lets go. Then she goes through the ways of a loop, lets Moss find one, cuts a sample at its hits, pulls a border and gives a slice the key that she plays, on a MIDI keyboard and on the computer. On Mapping she pulls a zone, types its gain and root, removes it, takes that back and maps all from C1. She adds a recording that takes turns with another one, and Ben removes the zone while she pulls it. On Modulation she lets LFO 1 move Cutoff. In B’s folder: 1-received.png, 4-ben.png, 7-ben.png and 10-ben.png | 1-drop.png, 3-in-the-hand.png, 4-let-go.png, 5-way-0.png, 5-way-1.png, 5-way-2.png, 5-found.png, 6-slices.png, 7-learns.png, 8-low.png, 8-off.png, 9-again.png, 10-before.png, 10-in-the-hand.png, 10-pulled.png, 10-from-c1.png, 11-round-robin.png, 11-gone.png, 12-modulation.png, 12-arc.png |
| `server` | Local server key validation, joining, calls, muting, reconnection and migration | settings-sharing.png, join.png, call.png, silenced.png, rejoin.png, moved.png |
| `song` | Only A has the instrument. Import MIDI and check pitch bend, pedal and simultaneous instrument and vocal recording | imported.png, bend.png, playing.png, watching.png |
| `stack-dialog` | Both cards of Create Track Stack, letters in the name, a name and a color undone in one step, eleven tracks while Musical Typing is open, and Stereo Out among the selected tracks | summing.png, folder.png, named.png, created.png, many.png, refused.png |
| `stacks` | Creation, nesting, collapse, expansion, mixer and agent actions | dialog.png, nested.png, closed.png, expanded.png, mixer.png, agent.png |
| `takes` | Recording, take menu, folder overlap, final pass waveform and punch-in | during.png, menu.png, overlap.png, loop.png, punched.png |
| `templates` | Save a song as a template, replace it, begin projects from the start window, rename it there and ask before the Trash | dialog.png, begun.png, start.png, menu.png, rename.png |
| `tracks` | Multiple selection, moves, linked faders, routing, record enable and export | selected.png, moved.png, faders.png, routed.png, armed.png, export.png |
| `wave-synth` | The window of the unfinished Wave Synth, which the runner turns on with `MOSS_WAVE_SYNTH=1`. A chooses a table, turns its position, sets the filter and an envelope, draws an LFO, goes back with Escape and reopens the song. B looks at every page in Chinese. Then A drags LFO 1 onto Position while B turns it, loads ten presets while the song plays, moves Reverb before Drive and does the rest with keys: a modulation in the Matrix, a search and a preset of her own. No text may be cut off, and both see the ring around Position | anna/1-sound.png to 11-save.png, ben/sound.png, one for each page, tables.png, macro.png, ring.png, small.png |
| `who-is-where` | A goes to another alternative. B sees in People where she is, and the tab card updates while A changes the tempo twice. Go There opens the alternative while the song plays on. Together is gray there, and works again in Main. A deletes B’s open alternative. After the notice goes away, B sees the deleted tab and its card, then restores the alternative in Edit Alternatives at minimum width | one-song.png, main.png, away.png, ben/card.png, gray.png, help.png, deleted.png, deleted-card.png, deleted-list.png, narrow-deleted-list.png, restored.png, narrow.png |
| `window-size` | Close and open a song ten times. The story checks itself that the window has the same size each time. After a change of the project window, also check the visible title bar on a Mac. Prefix the `run-one-window.sh` command at the top of `scripts/ui-tests/window-size.txt` with `MOSS_DRIVE_VISIBLE=1` | first.png, last.png |
| `zoom` | Zoom with ⌘+ and ⌘−, by dragging in the ruler, and with the Zoom tool in the Tracks area and the Piano Roll, and go back. The story checks the views itself by what a click hits. Grow the Piano Roll, drag both sliders and narrow the window until the sliders go away | hint.png, ruler.png, drag.png, zoomed.png, notes-drag.png, notes.png, roll-low.png, roll-high.png, roll-sliders.png, roll-narrow.png |
