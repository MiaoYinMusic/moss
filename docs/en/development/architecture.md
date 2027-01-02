# Moss architecture

[中文](../../zh/development/architecture.md)

If this is your first change to Moss, start with the [crate guide](../../../crates/README.md). Follow an edit through the code to see how it becomes sound and reaches other computers.

Moss uses GPUI 0.3 for the UI. We left out `gpui-component` because its dependency `gpui-pre` has types incompatible with official `gpui`. Moss hosts VST3, Audio Units and CLAP plug-ins. It compiles Metal shaders at startup (`runtime_shaders`), so building Moss does not require the full Xcode installation.

- [Project model](project-model.md) covers objects, merging changes and undo.
- [Rendering](rendering.md) follows notes and recordings through mixing, bouncing and measurement.
- [Recording](recording.md) covers input, monitoring, takes and recovery.
- [Sharing](sharing.md) covers server connections, file transfer, shared playback and calls.
- [Plug-in hosting](plug-in-hosting.md) covers plug-in processes, processors and settings.
- [Updates](updates.md) covers builds, signing, notarization and installation.

## Crate dependencies

The diagram shows the main dependencies. The restrictions in the table apply to workspace crates.

```text
app ──► actions ──► project-session ──► project-model
 │                       ├──► audio-engine ──► project-model
 ├──► ui-kit → sound-kit │
 └──► project-session    ├──► plugin-host ──► audio-engine
                         ├──► effects ──► sound-kit, audio-engine
                         ├──► instruments ──► sound-kit, audio-engine, project-model, effects
                         ├──► media-files, midi-input, time-stretch
                         ├──► voice-chat
                         └──► sharing ──► sharing-network
```

| Crate | Responsibility | Must not depend on |
| --- | --- | --- |
| `app` | Provides windows for arranging, recording and mixing. Lets agents work on the project. | |
| `actions` | Lets agents query the project, apply edits as a group and undo the group. | GPUI, specific plug-in formats |
| `midi-input` | Receives notes, pedal events and knob movements from keyboards and controllers. | Other crates |
| `project-session` | Connects an open project to playback, recording, plug-ins, export and collaboration. | GPUI |
| `project-model` | Stores the song and its history so collaborators can merge and undo edits after working offline. | UI, audio |
| `media-files` | Stores recordings in the project, supplies waveform data and exchanges audio and MIDI files with other software. | Other crates |
| `time-stretch` | Matches recordings to the project tempo and adjusts the pitch of individual notes. | Other crates |
| `audio-engine` | Mixes tracks for playback, receives recording input and renders offline. | UI, specific plug-in formats |
| `sound-kit` | Defines parameters and tracks manual edits. Holds the voice envelopes and filter of the Synth. The UI kit uses the envelope curve to draw each stage. | GPUI, other Moss crates |
| `ui-kit` | Shares buttons, menus, text fields, parameter controls and envelope views. Uses the tables and curves from sound-kit. | Moss crates except sound-kit |
| `instruments` | Plays MIDI notes with the built-in synth, drum machine and sampler. | UI |
| `effects` | Shapes tone, dynamics, space and loudness with built-in effects. | UI, project |
| `plugin-host` | Finds, loads and controls external plug-ins. Reloads individual plug-ins after a crash. | GPUI |
| `voice-chat` | Keeps voices playing through variations in network delay. | Other crates |
| `sharing` | Synchronizes edits, transfers files and supports shared playback and calls across computers. | Any crate except `sharing-network` |
| `sharing-network` | Connects Moss to a sharing server across networks, directly or through a relay when needed. | Other crates |

The only plug-in interface `audio-engine` knows is the `AudioProcessor` trait. Adding CLAP meant adding an implementation in `plugin-host`. It required no changes to `audio-engine`.

## From edit to sound

```text
Editor ── one gesture ──► Change ──► Document ──► Project ──► UI, engine
                            │        (merged      (view everyone
                            │         tables)      reads)
                            └──► disk, other computers
```

- All project edits go through `Editor`. Each gesture has one function and produces one `Change`. Moss saves that same record to disk and sends it to collaborators.
- `Document` merges changes. Computers that receive the same changes get the same document in any delivery order. Everyone reads the `Project` view that Moss derives from the document.
- Undo targets your own edits and creates a new change. History lets you go back to any point.

```text
Changes ──► Project document (CRDT) ──► Arrangement ──► Playback plan ──► Audio thread
            Stores what goes where      Pure function   Pure function + local files
                    ▲
                    │ One entry only: "Recipe rendered, file = <hash>"
            Background rendering and recording ──► Audio files (immutable, named by content hash)
```

## Threads

| Thread | Responsibilities | Restrictions |
| --- | --- | --- |
| App main thread | Runs GPUI and `Session`, sends requests to plug-in processes and reclaims old objects | Never runs plug-in code. Requests are usually asynchronous. When closing a project or changing alternatives, the main thread can wait for final plug-in settings. Each wait lasts up to two seconds without progress and ten seconds overall. Waits for the audio thread only when starting or stopping audio (about 10–70 ms with the default buffer) |
| App audio thread (CoreAudio callback) | Renders audio tracks, passes blocks to plug-in processes, waits for results and publishes playback position | Never allocates or frees memory, takes locks, logs or waits past a plug-in deadline |
| Plug-in process main thread | Handles creation, activation, parameters, state and editor windows for all three formats | |
| Plug-in process audio thread | Calls the plug-in’s `process`. On a Mac it tells macOS the deadlines of active plug-ins, so that they get [fast cores](plug-in-hosting.md) | Same restrictions as the app audio thread, for our own code only |
| App call thread (`moss call`) | Encodes local speech, decodes and mixes incoming speech. Waits up to 5 ms with local input or incoming activity and up to 0.5 seconds when idle | Never waits for the network or accesses the project |
| Threads that render a file, such as a bounce | One runs the whole song as the audio thread does. Up to seven [helpers](rendering.md#bounce-export-and-measurement) (`moss-helper-1` and so on) play our own devices of several tracks at once | Helpers never allocate or free memory, take locks or log |
| Scan subprocess | Reads plug-in class information | |

Each loaded plug-in has its own process. The host cannot control what the plug-in does inside it. A crash or hang takes out only that plug-in.

### Data flow

```text
          Gesture                       Plan, transport messages
  UI ─────────────────► Project ───────────────────────────────────► Audio thread
   ▲                                    rtrb (lock-free ring)           │    ▲
   │                                                                    │    │ Shared memory
   ├──────── Position, meters, load (atomics) ◄─────────────────────────┤    ▼
   └──────── Spent snapshots and processors (rtrb, freed on main) ◄─────┘   Plug-in
                                                                            audio thread
  Inside the plug-in process:
  Plug-in editor ── performEdit ──► Parameter queue (rtrb) ──► Parameter input to process()
```

- The audio thread never reads `Project`. After each edit, `Planner` in `project-session` compiles it into an immutable `Plan` and sends it through a ring buffer. Unchanged tracks reuse data from the previous plan.
- To audition a take, `Editor::preview` gives `Session` the project as it would be with that take chosen. `Planner::instead` holds temporary plans for the affected tracks and keeps the original plans ready. From rest, the engine makes a private run while `transport.playing` stays false, so Moss writes no automation and starts no shared playback. Plug-in parameters always come from the original plan, because a plug-in keeps the last value it gets and saves it with its settings. Only a rendered file of the take, played where the plug-in does not run, has its knob movements in it. The take’s MIDI controllers do play. Those without a known rest, such as volume and expression, stay in the plug-in as after playing on a keyboard.
- When the audio thread replaces an object, it returns the old one through a second queue. The main thread frees it. The audio thread never calls `free`.
- A thread of its own makes what an instrument needs before it plays, such as the tables of a Wave Synth that a curve passes. The slot waits for it, and so does a bounce. The audio thread only finds them.
- The audio thread times cycle jumps, Autopunch transitions and metronome clicks to the sample. `Engine::offline` runs the same code without an audio device. Tests use it to check the position of every click.
- The audio clock drives the onscreen playhead. The callback publishes a position and timestamp. The UI interpolates from the timestamp and subtracts output latency.

A tried preset also uses `Editor::preview`. `Session::slot_heard` gives local playback and the panel the resulting settings. Hands and automation still take precedence in playback. Saving the song, sharing and agent actions use the song’s slot. The window keeps the trial before a person opens the dialog for a bounce, an audio export or a template, freezes a track, or makes a new track with duplicate settings. Closing the song keeps it too, and says so if the disk refuses. Keeping loads the preset as one ordinary edit.

## Windows

```text
application             App-wide profile, keyboard, plug-in list, start window, current project
   └ project_window     Project window layout, menu commands, 10 ms tick
        ├ workspace     Session, selection, indexes by track and time, messages
        ├ timeline      Tracks area
        ├ presenters/*  Convert Session data to view data and view events to Session calls
        └ Mixer, inspector, Piano Roll, Audio Editor, Project Audio, People, History, Share, etc.
          Each view knows only its own data.
```

- **`application`** runs one project session at a time. When **File → Open…** switches projects, Moss loads and locks the chosen folder before closing the current session. The new session starts after the old one releases the keyboard and audio device. A project given at launch, the `File` menu and double-clicks in Finder all go through `application::perform`. A launch without one uses `projects::startup`, which opens the last project or the start window.

  Check for failures before closing the current project. Open the keyboard before any plug-in (see `midi-input`). Moss exits without running Rust destructors (`Drop`), so call cleanup code from `on_app_quit`.
- **`ProjectWindow::tick`** calls `Session::tick` every 10 ms. The returned `Changed` tells presenters which views to update.

  The window redraws every display frame during playback. Otherwise it redraws only on changes, and for about 0.4 seconds while a light slides. The mixer, inspector, Piano Roll and right panel each cache their layout and skip layout work when unchanged.
- **Commands** share one table in `commands/mod.rs` across menus, shortcuts, pop-up menus and keys forwarded by plug-in windows. GPUI key bindings repeat when held and can fire while typing, so Moss handles single-character shortcuts separately, as well as ⇧⌘H and ⇧⌘G, which make one track stack however long they are held. X11 does not say that a held key repeats, so shortcuts and Musical Typing call `is_held` in `moss-ui-kit`. Plug-in windows can trigger only a small subset of commands because plug-ins sometimes forward keys they already used.
- **Musical Typing** on macOS matches presses and releases by their physical key codes when AppKit provides both. The note ends even if ⌘ changes the letter reported on release.
- **Messages** from `workspace.complain` and `Session` appear in a banner for a few seconds and remain in Messages on the right.
- **Local settings** for each project include window layout, zoom, cycle range, Autopunch range and switch, and master volume. The profile stores audio devices, count-in, name, color, favorite plug-ins with their groups, templates, and the presets that people save for our own devices, with their stars. On a Mac it defaults to `~/Library/Application Support/Moss`, on Windows to `%LOCALAPPDATA%\Moss` and on Linux to `~/.local/share/Moss`, or `Moss` in `$XDG_DATA_HOME`. Use `--profile` to run two independent copies on one Mac.
- **File dialogs** all go through `file_dialogs.rs` so scripts can choose files for the user. See [UI tests](ui-tests.md).
- **Icons** are custom drawings in `ui-kit/src/icons.rs`.
- **Colors** live in `ui-kit/src/theme.rs`.
- **Motion** comes from one spring, `glide` in `widgets/motion.rs`. It keeps its place and speed when the target changes, and asks for frames only until it comes to rest. The Alone/Together indicator and the Bounce range handles both use it. The indicator’s two edges follow from how far it has come and how wide the halves are now, so a changed layout counts at once. Moss asks macOS and Windows twice a second whether to reduce motion. With Reduce Motion, the indicator fades in place and the handles appear at their final positions immediately. Linux does not say yet.
- **Interface Size** in Settings enlarges everything at one place. `interface_size/platform.rs` stands between GPUI and the window system. It divides the lengths and mouse positions that a window reports and multiplies its scale, so GPUI draws the same number of pixels from fewer points. Code that draws needs to know nothing about it. Where Moss talks to the system without the window in between, it converts with `interface_size::of(cx)`: the sizes of displays, remembered window places, and what `TextField` tells an input method. After an update of GPUI, run `cargo clippy -p moss --bin moss -- -W clippy::missing_trait_methods`, because a new method that the wrapper does not pass on is lost without an error. On Windows, GPUI cannot be wrapped without the `windows` crate, so the setting is not there.
- **Texts** of the window are marked with `t!` and translated in `ui-kit/languages`. `main` picks the language from the settings or the computer before the first window opens, and it stays until Moss quits. Whatever goes into the song, a file, a log or an answer to an agent stays English. A third language is one more `.po` file in that folder, and the build finds it by itself. Its first entry holds the name of the language for Settings, which computers get it, and its plural rule. The [guide](../../../crates/ui-kit/languages/README.md) shows how to add a text or a language.
- **Parameter panels** start with the [Bell example](../../../crates/ui-kit/examples/bell.rs). Give one `Parameters` entity the table, values and automation marks. Lay out rows, cards and envelopes, then listen for `Edit`. The kit handles drags and typing. The app adds the slot, routes undo and keeps EQ band rules, waveforms and slices.

### A window for one of our own devices

Start with a factory window. [Reverb](../../../crates/app/src/effect_panel/family/reverb.rs) has a grip that turns two numbers, [Compressor](../../../crates/app/src/effect_panel/dynamics/compressor.rs) has a side chain and a history, [Velocity](../../../crates/app/src/effect_panel/family/velocity.rs) has a key range card, and [Randomizer](../../../crates/app/src/effect_panel/family/randomizer.rs) has a die and shows the notes as they are played. [Drums](../../../crates/app/src/effect_panel/drums/mod.rs) has tiles and pages in two sizes. [Gain](../../../crates/app/src/effect_panel/dynamics/gain.rs) is a narrow window.
Give the device one `Family` with its supported sizes in largest-first order for each page.
Use `EFFECT` or `PLAIN` at 820 × 480, and `NARROW` or `NARROW_PLAIN` at 560 × 480. The plain sizes have two rows.
Use `LARGE` (900 × 672) and `LOW` (900 × 480) for a stage with a browser on its right.
Return the title controls with their frames so a press there goes to the control. Use `title_side_chain` for a side chain or `title_level` for a level. The frame adds a divider before Close when there are title controls. `aside` puts dim words behind the name of the strip. A press on them moves the window.
Use `Layout` to place the controls in `stage` and the knob row and cards in `cards`.
Leave `Layout::preset_row` for the browser and put stage choices in `stage_end`. Both use the preset width of the layout. Set it with `with_preset_width` when the device needs a different width.
Build the knob row with `knob_row` and the cards from the fields in `parts/look.rs`, all with the panel's `Parameters`. An arc begins at zero if the range goes through zero. For an amount such as the level of a drum, `Slot::level` fills it from the left. For a grip use `grip_at` with a `Pull`, and `line_grip` for a line that one can take along its whole width. `names` puts the name and the value of a grip where there is room, or on the `Side` that you ask for. `Name::within` keeps them inside a frame. A name far from its grip gets a line to it. `name_to_pull` is a name without a grip that the hand pulls itself, up and down.
`named_knob_row` keeps the first 80 points of the row for a name. `shares` puts two numbers into one field and keeps the line between them where it is, and `list_and_number` a list with a number that hides at the first entry. A choice shows a triangle. Use `own_choice` for a list that is no number of the device. A switch that makes everybody hear something else, such as Listen, is a `monitor`. While one is on, show a `notice` at the right end of the preset row, with a cross that ends it.
Lay a second row of knobs on a card with `knobs`. `pages` in `parts/pages.rs` is a row of buttons for the pages of a window. It is one stop for Tab, and the light behind the open page slides. `die` gives a Seed another number. `range_card` in `parts/notes.rs` has Low Key and High Key on the strip of all keys, and `range_grips` puts the same two on a keyboard of your own.
`Parameters` has the keys for all of them. Tab goes to the next knob or field, the arrows, Page Up and Page Down turn it, Return does what a click does, ⌥⌫ brings back the usual value, and Space always plays the song. The ring around the control appears only after a key. Use `stop_button` for a button of your own. While Musical Typing is open, Tab is its pedal.
Say in `notes` why a control has no effect now, which words stand for its value and what its tip adds. `name` is a short name to draw, and the tip and a screen reader say the whole one. `also` stands dim behind the value. `lines` gives the list of a choice a sign for each row, or makes it a grid, which note lengths need. `ticks_note` says a time in ticks as milliseconds and reads both.
For numbers that are no knobs of the device, such as the voices of one key of a Chord, give the family an `own`. They get the hand, the keys and the typed values of all others, and its `turn` says what a change means for the song. It also gets all that the window knows of the device, so that a part which the window does not show can stay as it is. `fitted` in `Shown::data` is what the place of the device asks of a preset, such as no Dry on a bus that only gets sends.
In `Alive::pictures`, give each picture a stable position in the list, a frame and the numbers it depends on.
Put the levels in their own picture so a meter can move without rebuilding the plot. Return numbers that run with the sound from `Alive::words` with their frames. The open browser hides only what it covers.
The pictures lie below the controls. For a picture in a card, name the card in `Alive::grounds` and put its controls in an `open_card`.
The controls show the settings. `Alive::hear` receives `News` with the heard values, the meters, the place in the song and the time of the picture. It also gets which page and tile are open and what is chosen. A ring has a white dot where a curve is heard and not the setting.
All else the window asks through `News::ask`: samples, what an effect has done over time and where in the song, the loudness, the bars, the pads of the Drums, the notes of the Sampler or the `MidiChain` of a MIDI effect. `Ask` lists the questions. Nothing is worked out that no window asks.
What only this window needs, such as a zoom or the lane that is open, is a field of its `Alive`. Read it with `Panel::own` and change it with `Panel::tell`. It stays after Escape and while the window is closed.
For a gesture that turns no number, such as a stroke or a move of a zone, call `Panel::take_hold` at the press. Say what the hand holds, and give one function that hears of each movement and once of the end. The gesture is kept when the person closes the window, shows another page or goes to another app. It is given up at Escape, when the slot or the song goes, or when somebody else changes what the hand holds.
While a hand draws steps of an Arpeggiator, send `PanelEvent::Draw` with each movement. Only this computer plays them until `finished`. Send `Undraw` when the gesture is given up.
`Strikes` in `parts/strikes.rs` follows the notes of a MIDI effect as they are heard: which are held, which sound, and what the player makes of each of the last 16. It also says whether the picture shows an example.
`family/midi.rs` has what the windows of the MIDI effects share: the paper of their pictures, their greens and the words for the keys that are played. Its `bench` plays an effect without a song for tests and captures, and `desk` opens a window on that or in a song. Let `Alive::learns` say what is open after somebody has pressed a key on a MIDI keyboard.
The [Transposer](../../../crates/app/src/effect_panel/family/transposer.rs) uses the shared keyboard and draws the paths from the keys that are struck to the keys that sound. [Velocity](../../../crates/app/src/effect_panel/family/velocity.rs) uses the shared key range card and draws the input and output velocities beside its curve.
Name the scales of the pictures in `Alive::scales`. They keep still while a hand is on a grip and glide afterwards. One that may already move meanwhile, such as the lanes of the Delay, says so in `Alive::waits`.
For a sound with more knobs than fit, name four parts in `Alive::tiles`, draw the picture of each in `Alive::part`, and put `tiles::controls` in the cards, with `tiles::knobs` in each row. A tile opens the row with the knobs of its part, and `Open::part` says which one. The tiles go before the row comes, in 0.35 seconds together. Escape and the cross bring them back. With `Alive::part_says` a number stands over the picture of a tile, and a violet dot tells by itself that somebody else holds a number in it. The [window of the Drums](../../../crates/app/src/effect_panel/drums/mod.rs) is a real one with all of this.

The [window of the Sampler](../../../crates/app/src/effect_panel/sampler/mod.rs) uses the same frame for Sample, Mapping and Modulation. The last two use one row of cards below the stage, so changing pages keeps the window at the same size.
A picture that takes longer than a frame is a `Job` from `Alive::ahead`, and its result comes to `Alive::arrive`. One job runs at a time and only the newest numbers wait for it. A result for another preset or another thing is dropped, so draw what came last until then.
`Panel::toggle_card` opens a `Card` with things to choose from over the right half of the stage. It has the keys until it closes. It can have a `foot` with buttons, and with `Alive::lists` a choice of the device opens a card and not a list. Its `end` hears once whether the last choice is kept, so that trying many is one step in the history. Escape gives it up, and so does a device or a song that goes. `Panel::with_menu` gives a thing in a picture a menu, with a right click or Control-Return (on Windows and Linux the menu key or Shift-F10), which closes when the thing goes.
A pad (`parts::notes::pad`) and a drawn key (`Touch`) sound as loud as the place where they are struck. `Light` is the light of something that was struck. It goes out in 0.28 seconds and has no timer, because it follows from the time of the news.
`History` keeps eight beats of levels and draws only the beat of now again. `parts/reduction.rs` draws what a compressor takes away, `parts/notes.rs` a small keyboard, a wide one with light keys and a strip of all keys, `parts/arcs.rs` what moves a knob around its ring, and `parts/shapes.rs` the shape of an LFO. On the small keyboard, a key can be pressed, sound, belong to the scale or be silent.
Use the shared signal colors for bypass.
For presets, provide a `sketch` that reads plain parameter values with defaults filled in, and choose the browser position in each `Layout`. It gets the size of the picture and returns lines and surfaces in up to three colors. `Sketch::wave` draws a single wave. Moss makes each picture once, behind the window.
The browser below starts 216 points above the bottom. It leaves the stage above it usable and clips what it covers. On the right it takes the height of the stage.
The shelves scroll vertically. The list has two columns at 820 points and one at the other family sizes. Each row shows the preset name, its purpose when available, and a sketch of 82 × 21 points below the stage or 40 × 21 on the right.
The factory category shelves appear when presets use them. Save As… offers categories for the Wave Synth.
Choosing a preset in the shared browser starts a local trial. Escape and Undo can give it up without a history step. An edit to the sound keeps it first. Opening Save As… does not keep it, but saving does, once the file is written. If the file cannot be written, the trial goes on and the history has no step. Renaming the preset is about its file: the trial goes on under the new name, and the song gets neither the sound nor the name until somebody keeps it. The arrows beside the name load one preset per step when the browser is closed. Revert needs a changed preset that Moss can read, and Save also requires a preset of your own. The window gives the result of saving to the browser. If saving fails, the browser shows why and keeps the form and its name available for another try.
Test each window with `every_number_has_one_home` from `family/homes.rs`. Give it the pages and tiles, and the settings that swap two numbers in one place. It checks all sizes in English and Chinese: each number has a control, none has two at the same time, and Tab reaches each one that is shown. A number of `own` counts as the control of the knobs that it turns.
Register the device in `Family::of` when its window is ready.
The two synthesizers have no `Family`. The Wave Synth, which only a Moss started with `MOSS_WAVE_SYNTH=1` shows, brings its own pages and arcs, and `wave/face.rs` draws its knobs and fields with the parts of `parts/look.rs` at its own places. The old Synth uses the plain controls of `moss-ui-kit`, as the Bell example does.
Capture the Reverb with `--mute --show effect-reverb --capture PATH 0` on a Mac or on Linux without a screen. With `MOSS_CAPTURE_SCALE=1` the picture is that of a display with one pixel for a point, where thin lines can get lost. Chinese pictures need a font with Chinese signs. Each window lists its picture names in `captures::ROWS`, and `capture.rs` collects the lists.
Use `effect-reverb-presets` for the browser below the stage, `effect-drums-presets` for the browser on the right and `effect-gain-presets` for the narrow window. `effect-compressor-listen` shows the notice while everybody hears the detector. `effect-velocity` and `effect-randomizer` show the two MIDI effects.
Use `effect-drums` and `effect-drums-small` for the two sizes. `effect-drums-shape`, `effect-drums-sounds`, `effect-drums-menu` and `effect-drums-mix` show an open tile, the sounds card, the menu of a pad and the mixer page.
Use `effect-reverb-pulled`, `effect-reverb-others`, `effect-reverb-bus` and `effect-reverb-off` for a grip in the hand, another person's hand, a bus and bypass. `effect-reverb-list` and `effect-reverb-notes` show the list with signs and the note length grid.

### Selection and linked controls

- Track headers and the mixer share the local selection in `Session`. `selected_track()` returns the focus. `selected_tracks()` lists selected tracks in Tracks area order, with hidden strips last.
- The window uses the row order of the view where the gesture starts to compute ranges. It calls `select_tracks` once, then uses `Workspace::with_partners` to select regions. `Pointing` lists the focus first for agents.
- During a drag, the window follows tracks by ID and drops any that disappear or become hidden. On release, the window passes the current order to `Session::move_tracks_to` in one call. That calls `Editor::move_tracks_to`.

The project stores [channel strip groups](project-model.md#channel-strip-groups). Temporary selections and the following gestures stay local.

- `Session::move_faders(of, value, take_along, finished)` starts with direct group members, the temporary selection and the audible values at mouse-down. Overlapping groups count each track once.
- If the control being dragged is removed, Session releases the remaining linked controls at their last held values. Each follows its own automation mode. When deletion and a jump arrive before the same tick, the release writes no new point at the jump destination. Moss shows a message if a linked control returns to its existing curve without writing the move.
- Sends match by slot. Changes to destination, tap point and bypass, as well as removal, apply together. Adding a send fills only the next free slot at the matching position. Adding a send or changing its destination skips linked strips that would cause feedback. If the clicked strip would cause feedback, the edit fails. A drag updates the held value at each address. Release sends all values to Editor together. Each track applies its own automation read or write mode. History classifies changes to static volume, pan or mute alone under Mixer.
- Session keeps solo, record enable, automation mode and the global group switch. When tracks compete for an input, the clicked track takes priority.

## Timeline rendering

- The timeline is a custom GPUI `Element`. It draws only visible regions.
- Moss precomputes several levels of waveform minima and maxima (a mipmap). It picks a level with at least one peak per pixel. At maximum zoom it uses the finest level, where a peak can span several pixels. Screen width determines the drawing cost regardless of zoom or region length.
- `Project` keeps the regions of each track in the order of time (`placed_on`), so each frame visits only visible regions, also in closed track stacks. `Workspace` keeps the blocks of a closed stack from frame to frame. An edit, a selection and most commands, such as Play, make it find them again. During a drag, each frame also goes through the dragged regions. Drawing a visible MIDI region still visits all its notes.
- Zoom keeps the time under the pointer at the same pixel unless that would scroll past either end of the project.

## Measurements

| Method | Includes | Excludes |
| --- | --- | --- |
| `--bench` | Frame intervals and drawing time in a real window | GPUI produces no frames when the screen locks or another window completely covers Moss, so measurement stops |
| `--bench-offscreen` (requires `--features offscreen`) | Layout, painting, text and GPU time for the same UI at a simulated 120 Hz | Handing frames to the window server and waiting for display refresh |

Measure with a release build. Both options print the result and quit. `--clips` sets the number of regions in the demo project. The default is 200.

```sh
cargo run --release -p moss -- --bench --clips 1000
cargo run --release -p moss --features offscreen -- --bench-offscreen --clips 1000
```

`scripts/bench-tracks.sh` finds how many tracks a Mac plays without a drop-out. It plays a muted song on the sound card, with plug-ins in their own processes as usual, and adds tracks until something is late. The start of the script explains the numbers. It takes about an hour and a half, and the Mac should do nothing else meanwhile. `--quick` only shows whether it works.

Debug builds count allocations on the audio thread and print the count on exit. See [Prototype measurements](prototype.md).

## Action layer

Each connection to an open project has a `moss_actions::ActionRunner`. It tracks the sequence numbers it has seen and where `others` left off. All connections share short IDs, jobs and recent replies through `SharedRunnerState` (`ActionRunner::with_shared`). Call `ActionRunner::others` once per reply.

`all` and `find` get descriptions, JSON schemas and runnable examples from the same Rust types.

`ActionRunner::look` returns an overview and short IDs. In `ActionRunner::read(session, pointing, what)`, `what` is JSON such as `{"kind":"strip","track":"Bass","skip":0}`. Plug-in information comes only from the cached inventory and running instances. The window supplies the selection through `Pointing`.

`Session::edit_with_analysis` and `Editor::group_within` turn synchronous edits into one change with the agent’s name, subject to the sync size limit. If onset or pitch analysis is incomplete, the whole group exits for a later retry.

Asynchronous file imports, sample slicing and plug-in state saves retain the initiating agent and job ID. Bounces, exports and measurements use the Session render queue.

[Measurement and analysis](rendering.md#bounce-export-and-measurement) run outside the audio thread. See [Actions](../agents/actions.md) for the interface and known limits.

If `ActionRunner::perform` returns `NotYet`, retry the original request after Session advances. Use `perform_waiting` for that: it keeps the numbers of lists that the request began with, so a retry cannot reach another note. On `Done`, `done` contains individual results. Only actual edits get an undo ID (`step`).

Send each bounce, import, sample file import, slice to Sampler, search in samples, normalization, export or measurement on its own. The same goes for `flatten_takes` with `merge:true` and for `join_regions` when it needs a new recording. Joins have their own queue. `Session::join_progress` reports progress and `take_finished_job` returns the same result type as a bounce.

Once you have a `job`, poll `ActionRunner::job` after `Session::tick` and before the window calls `take_finished`. `SharedRunnerState::collect` continues collecting results when no connection polls. Use `ActionRunner::cancel` to cancel.

### Requirements for new actions

Every feature in Moss must work in a project shared by two people and have an action that agents can call directly. See [Permission limits](../agents/mcp.md#permission-limits) for the few things agents cannot do.

Users must still be able to adjust flex markers, quantization and automation points after an agent edit. Keep musical rules and calculations outside the window so gestures and `actions` can share them. The window calls `Session` and `Editor` methods directly. For example, both paths quantize with `QuantizeOptions` from `project-model`.

| Requirement | What to check |
| --- | --- |
| Explicit targets | The action receives region IDs and time ranges. The window or agent interface resolves “selected” before the action runs |
| Musical units | Use bars and beats, dB, Hz and percentages. Keep pixels and internal units out of the interface |
| Read before editing | Agents can read what users see, including notes, recording onsets, curves, loudness and spectra |
| Concrete results | Report how many items changed, which did not and why |
| One step per task | Ten actions can make one undoable History entry. All succeed or none apply |
| No window required | The action runs without a UI. Each action has at least one test that sends JSON instead of Rust types. Every example from `find_actions` must work. `crates/actions/tests/requests.rs` runs every example except `take_over`, which needs a second person |
| Shareable edits | Collaborators see an ordinary change attributed to the person who asked the agent |

### Local agents

`main` branches to `moss mcp` before creating GPUI or starting audio. The helper handles MCP over standard input and output and tracks concurrent request IDs. `app/src/agents/wire.rs` defines local protocol v2.

On macOS and Linux, `Agents/` has mode 0700 and `moss.sock` has mode 0600. The server checks ownership and permissions at startup and the helper checks them before connecting. Both check the peer’s effective user. On Windows, Moss restricts access through the `Agents` directory’s access control list. It checks the path types, rejects symbolic links and sets a write timeout on the connection.

For long paths, macOS uses a thread-local working directory and Linux `/proc/self/fd`. Moss opens no network port for agents.

The profile stores the enable switch. Closing the project drops connections and revokes access. Clients supply their own names. Treat them only as labels. I/O threads pass requests to `Workspace` through bounded queues. After user approval, connections take turns. Each tick runs one request or retry for one connection.

The window reads selections from the Piano Roll and timeline. Jobs retain an `AgentEdit` and set the author only at commit time so user gestures during the wait keep their own attribution. The window collects completed results from each `ActionRunner` before handling other work.
