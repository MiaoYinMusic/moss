# Plug-in processes

[中文](../../zh/development/plug-in-hosting.md)

```text
  App                                         Plug-in process
  Main thread   PluginProcess ─── socket ────► Main thread   Plug-in, editor window
  Audio thread  RemoteProcessor ─ shared RAM ► Audio thread  Processor
```

Moss starts the same executable again with the environment variable `MOSS_PLUGIN_PROCESS`. That is why `moss_plugin_host::run_child_if_requested()` must be the first call in `main()`. On a Mac, plug-in and scan children also get `-AppleLanguages (en)`. Otherwise Apple’s Audio Units would name their parameters in the language of the Mac, and these names go into the shared song.

So far Moss hosts plug-ins only on macOS. On Linux it refuses to load one and starts no process.

Before opening a project, Moss tries to raise its own soft open-file limit to 2,048. Each instance keeps three descriptors in the app for one socket and its read and write copies. Even 300 live instances and 300 more for a bounce leave 248 descriptors for recordings, saves and other work. CPU, memory and process limits can reduce the number of plug-ins that run well.

Moss keeps a higher limit, respects the hard limit and on macOS checks `kern.maxfilesperproc`. If the change fails, startup continues. Scan and plug-in children restore the original limit before loading code because older plug-ins may walk the whole range or use `select` with a fixed-size set. Each instance gets its socket and shared memory through standard input and output. The other instances’ descriptors close on exec. On macOS, Moss keeps scans and loads from starting a child while the standard library sets this flag on a new socket pair. The standalone `moss-server` hosts no plug-ins and keeps its own launch limits.

If the executable changes while the app runs, for example after a rebuild, Moss refuses to load more plug-ins and asks you to reopen the app. The two versions might misread each other’s data.

- **Requests** to load a plug-in, open an editor or save and restore state travel over a socket. Replies normally arrive asynchronously. The main thread can wait for final settings when closing a project or changing alternatives. For a project shared through a server, Moss can also wait before asking whether to disconnect. Each wait is limited to two seconds without progress and ten seconds overall. If settings are still missing after closing, Moss can name the plug-in. Before reading the body, the app checks for a matching request and verifies the reply type and length. Component and controller state can each occupy up to 1 GiB.
- **Audio** travels through shared memory. The app’s audio thread writes a block, wakes the plug-in audio thread and waits for the result in the same callback. This adds no latency. The app keeps its own record of the block number it sent. When the callback frame count changes by more than one eighth, the plug-in process adjusts its real-time audio scheduling period to the new count. Above 512 frames the engine splits the callback into blocks and uses a period of 512 frames.
- **The deadline** falls at 75% of the callback duration. If no result arrives by then, the block plays silence. Later blocks skip the wait while the plug-in stays busy. Moss tracks key presses and releases during the gap and catches up when the plug-in is free. Notes cannot stick. Long notes start late.

  Only short notes that start and end inside the gap disappear. Instruments and effects share one deadline. If the instrument uses all the time, the effect gets no block and produces no sound. Only the instrument counts as late. The effect runs normally on the next block. Before passing instrument output to effects, Moss replaces NaNs, infinities and samples with an absolute value over one million with zero. Otherwise an effect with feedback could stay corrupted indefinitely.
- **Fast cores.** macOS leaves an urgent thread on the efficiency cores until it has very much to do, unless it knows that the thread has to be done soon. So a plug-in process that plays makes an audio workgroup of its own. Its audio thread joins once. When a block needs a workgroup interval, the thread tells macOS when it begins, when it is due and when it is done. It names 2 ms at most, which is the deadline with 128 frames. With the real one of 512 or 1024 frames, macOS saw much time and used the efficiency cores until blocks were late. See `process/workgroup.rs`. The workgroup belongs to no output, so nothing has to follow when the output changes. A plug-in for a bounce or another render has none, because it has no deadline. If macOS refuses, the plug-in plays without it, on the slower cores, and the log says so once.

  The first workgroup of a process starts CoreAudio there. That takes 20 to 200 ms, and about a second if several plug-ins load at once. So another thread makes it, and only after the plug-in has loaded, because its work would look like more loading and settings would wait. Until then the plug-in plays without it.

  Fast cores use more energy. While the song is stopped, Moss stops opening intervals for a quiet plug-in after its reported tail and latency, and at least one second of quiet. Playback, changes to the tempo, playhead position or plug-in settings, and input audio or MIDI can open an interval on the first block. Plug-ins with held notes, active pedals or open editors keep their intervals. Plug-ins still process the blocks they receive, so a generator or a late echo can sound through a rest. Audio on any connected output, MIDI output or a missed deadline brings the interval back on the following block.

  macOS tells an Audio Unit about the workgroup, so that threads of its own can join. VST3 and CLAP have no way to pass it on. A thread is in one workgroup at a time. A plug-in that takes our audio thread into another one before ours is there keeps it, and the log says so. Later, macOS refuses that.
- **Hangs.** The main thread of the plug-in process updates a heartbeat every 10 ms. If the heartbeat or audio stalls for 3 seconds, the slot tooltip says “It does not respond. Wait, or start it again with its last settings.” The same goes for a call without audio that does not return, for example after you turn a knob in the window of a bypassed plug-in. Choose Restart to restart the instance. The warning clears automatically if the plug-in recovers.
- **Crashes.** The app detects a closed socket. It also checks the process itself while reading replies, every 100 ms when no data arrives. A forked process might still hold a copy of the socket, so the app reads for at most another 100 ms after detecting that the original process exited.

  The slot retains the plug-in, shows the reason and offers a restart with the last autosaved settings. If those settings caused the crash, reload the plug-in from the list. A failed restart leaves its reason in the slot where other messages cannot obscure it.
- **Saving.** Plug-ins can miss change notifications, so closing an editor counts as a change too. After changed settings stay stable for 1 second, Moss writes them to `files/` in the project and points the slot at the new file. This ordinary edit syncs to collaborators and supports undo. During continuous changes Moss saves every 10 seconds. After a failure it retries in 2 seconds and doubles the interval after each further failure up to 1 minute. Before a project closes, leaves its server or becomes a template, Moss waits for the last settings as long as plug-ins go on answering. It gives up 2 seconds after the last answer, and after 10 seconds in any case. The 2 seconds do not count while the disk still writes settings that a plug-in has given. The window goes on during this wait for a template from File > Save as Template, and stands still in the other cases. When a project closes, Moss names plug-ins whose last settings it could not save. During one run of Moss, it warns once per slot in each alternative. After a plug-in saves its settings to the project, Moss reports the next loss. The message about a saved template names them each time (`TemplateCopy::lost_settings`). The song itself is whole, so the next one still opens.

  When you close the project, switch alternatives or prepare to disconnect from a sharing server, Moss asks each of your plug-ins with an open window for fresh settings after earlier saves. If a read finds new settings without a change notification, Moss saves them only if the next read agrees. A bounce can use settings from a request already in progress, even if the plug-in has yet to report a change.

  When History restores a plug-in's settings, an earlier save cannot replace them, even if you undo the restore before the next refresh. If the running plug-in refuses them, the song keeps the chosen settings and Moss reports that the plug-in still plays its previous sound. If the first read fails and the plug-in reports no change, Moss uses the next settings it can read for comparison. A later knob change can save a new sound.

  A VST3 starts again when a side chain or an output is connected or disconnected. A CLAP instrument starts again when an output is connected or disconnected. The new instance gets the settings of the project. So `Live::is_saved_for_route` holds the restart back until they are saved and nobody holds a knob any more. If a plug-in reports changes all the time, Moss asks for them after 3 seconds and does not wait for a rest. It asks again every second as long as they are new, for 10 seconds at most. While the window is open, Moss asks once even if no change was reported, because many plug-ins do not report everything. If they cannot be saved and somebody has turned something, the old instance goes on. If the disk refuses the settings file or the project log entry while a side chain or output change waits for those settings, the message explains the delay.

  Before writing, the app checks the format, version, class ID and lengths that the plug-in sent. If nobody has opened the editor since the last save, the state must differ from the known state and match across two consecutive reads. Some plug-ins report changes on their own or return different bytes every time. Without these checks, opening the project could change it. Agent parameter edits skip the second read.
- **Background loading.** Many plug-ins load sounds on their own threads without telling the host when they start or finish. They stay silent during loading. Some, such as Vapor Keys, can crash if they receive new settings then. The plug-in process monitors its CPU use and disk reads, excluding the audio thread. It treats 150 ms of continuous inactivity as completion. See `settling.rs`.

  Moss waits for the previous load before passing settings to a plug-in. During real-time playback it waits up to 3 seconds. During offline rendering the process waits for loading to finish before replying to the app, up to 10 seconds because some plug-ins continually scan their libraries.
- **Exceptions.** If a plug-in throws an Objective-C exception during a host call, the process exits immediately. Moss handles this as a crash. Otherwise AppKit could catch the exception and leave a process that looks healthy but never answers another request.
- **Shutdown.** When the app closes the socket or disappears, the plug-in process shuts down the plug-in and exits. After 5 seconds Moss forces it to exit.

The plug-in process owns the editor window and has no Dock icon. Some plug-ins would give it one. The Qt in Kontakt 7 does so as soon as it is loaded, unless `QT_MAC_DISABLE_FOREGROUND_APPLICATION_TRANSFORM` is set. So Moss sets it for plug-in and scan children. For other plug-ins Moss looks once a second. It takes the icon away at the second look, but not while a window of the plug-in is in front. Cmd-Q in the window quits the whole app. The app honors the quit request only if a running plug-in process writes the expected value. Windows that plug-ins open themselves, such as license prompts during loading, would normally hide behind the app. While the app is in front, Moss brings those windows forward, even above the plug-in editor.

- **The project also stores initial plug-in settings.** Some plug-ins, such as Repro-5, sound different on each launch. Moss saves the first instance’s settings as soon as it starts. Other instances, duplicated tracks and every render load those settings. This adds no History entry or undo step.

  If the user already undid the insertion, Moss skips the save. Rendering waits for the save. For older projects with missing initial settings, Moss waits until the first render, export or parameter edit to save them. Opening the project alone leaves it unchanged.

- **Plug-in windows** run in another process. The code accepts Space, ⇧Space, Return, comma, period, C, K, R, ⇧R, V, ⌘S and `⌘.` from these windows. While you type in a text box, Space only types, also if the plug-in draws the box itself. Moss asks the view for its caret, and knows the way of older JUCE versions, too. If neither the view nor the plug-in uses the key, Moss gets it after all. A web page does not tell whether it has a caret, so Space in its boxes also starts or stops the song. Hidden mode simulates opening and closing windows by default. `scripts/ui-tests/au.txt` exercised the hidden DLSMusicDevice editor. Key forwarding from a real window remains untested.

## Plug-in processor lifecycle

At load time the child process chooses an implementation by the format in `PluginInfo::id`. It then uses `Hosted` and `HostedProcessor` for requests and audio. All three formats share the same memory transport, watchdog and offline rendering path.

A VST3 consists of a half with the window and a half that makes the sound, and Moss carries each knob from one to the other. That normally happens with a block. A plug-in that gets no blocks, for example a bypassed one, gets a `process` call with parameters only, within 100 ms. That also holds for knobs in its own window, because its saved settings come from the half that makes the sound.

With no new edits or audio blocks, Moss retries refused edits from the plug-in window up to three times, at least 100 ms apart. A new knob turn restarts retries, even if the last batch is full. Pending edits can also go with the next audio block. A save gives pending edits up to 300 ms to reach the component and reports a failure if they are still pending. Loading settings gives a call that is applying edits the same time to finish. When the load starts, Moss discards earlier pending edits. Audio blocks can run during the load without those edits.

A plug-in can refuse a block, which then stays silent. A file must not contain such a hole, so Moss discards the render and a notice names the plug-in. Renders for collaborators get a second try first. Refusals before the first note or sound do no harm if the plug-in has not completed a block yet. In playback too, the next block tells the plug-in once more which keys are up and where the pedal, the other controllers and the parameters are. It does not press a key again, because the plug-in may have heard it. An Audio Unit can also report that it cannot render right now because it is changing its own state. Offline rendering then retries the same block every millisecond, for up to 20 seconds. Notes that the unit sends in an attempt that it gives up do not count. Notes that it sends as soon as it is handed its input do, because it is handed that only once. So the effects after it hear each note once. The file is spoiled if that time runs out, so later blocks are not retried.

A plug-in can also return values that are no sound: infinity, NaN or numbers far too large. The engine plays silence in their place. Some plug-ins do that only during rests, where nothing is missing. So Moss keeps the render, and once such values add up to about 3 ms, a notice names the plug-in and the length of the gap. Automatic renders say it once per track. Live playback silences such values too.

### Audio Units

macOS registers Audio Units. At startup and on registration changes the main process reads only descriptions, names and versions. Each instance runs in a separate Moss child process. For AUv3 the system also loads the unit asynchronously out of process. The child’s main thread sets the floating-point format, maximum block size, input and transport callbacks and, for offline work, OfflineRender. It then initializes the unit.

The audio thread calls AudioUnitRender with a continuous sample clock. Callbacks supply the transport position separately. Moss splits blocks at automation points so a plug-in cannot apply a value early at the start of a block.

The main thread listens for gestures and changes to parameter lists, presets, tails and latency. It releases the instance only after the audio thread returns the processor.

Moss supports AUv2 and AUv3 instruments, effects and MIDI-controlled effects (`aumf`). The inventory excludes AU MIDI processors.

### Component startup and shutdown

The VST3 child process follows this sequence.

1. The main thread creates the component, configures buses and calls `setupProcessing` and `setActive(true)`.
2. It hands the processor to the audio thread. From here on only the audio thread calls `process`.
3. At shutdown the audio thread hands the processor back to the main thread.
4. The main thread calls `setProcessing(false)`, `setActive(false)` and then `terminate`.

The main thread must get the processor back before deactivation, so deactivation can never overlap `process`.

### CLAP

`clap/abi.rs` contains handwritten declarations from the official CLAP 1.2.11 headers. We checked sizes and offsets with a C compiler. The main and audio threads of the plug-in process serve as the corresponding CLAP threads.

A plug-in can request a restart after latency, port or parameter list changes. At a block boundary the audio thread stops processing and hands all port buffers to the main thread. The main thread deactivates the plug-in, reads the configuration again, activates it and returns the buffers. During playback the gap is silent. Neither thread waits for the other. Moss holds key releases and automation for delivery after restart.

Offline rendering waits for restart so the file has no gaps. An idle `flush` delivers pending parameters so newly set values can go straight into saved state. If the plug-in refuses that call, a knob of its own window comes again with the next one. Unused ports receive silence. Moss ignores or reports malformed replies about ports, parameters, events and state.

Moss caps infinite tails at 30 seconds so a bounce can finish.

### Notes between devices

An effect with an event or note input hears the notes and controllers of its channel strip. For Audio Units that means `aumf`. What a plug-in sends from its own output replaces them for the devices after it, as with MIDI effects in Logic Pro. An effect without a note output passes them on. A note effect without audio outputs lets the sound pass, and it still hears the sound if it has an audio input.

Many instruments and effects declare a note output that they never use. The devices after a plug-in with an audio output therefore keep hearing the notes before it until it sends its first note. This starts over on play, stop, seek and each cycle pass, unless somebody holds a live key, so playback matches an export. If the plug-in sends its first note later than the note that triggers it, as an arpeggiator can, the devices after it hear that first trigger too. A plug-in with a note output and no audio output exists only for its notes. The devices after it never hear the notes before it.

- **Interface.** `AudioProcessor` in `audio-engine` has `takes_notes`, `sends_notes`, `only_makes_notes` and `sent_notes`. `Hosted::note_ports` reports the ports of each format to the app through shared memory. Playback, export and renders for others share this path.
- **Timing.** `renderer/note_path.rs` holds notes back by the latency of the processors in between, so they arrive with their sound. A changing latency neither loses nor repeats a note.
- **What passes.** Note on, note off, controllers, pitch bend and channel pressure from the first output, on one channel. Moss ignores pressure and expression for single notes, program changes and system exclusive data. A block has room for about 600 events from a plug-in. If there are more, Moss ends all its notes.
- **No hanging notes.** `NoteOutput` in `sent_notes.rs` keeps track of the keys that devices after the plug-in believe are down. Events from a late block arrive with the next one. Moss releases the keys, pedal and pitch bend after a crash, after a second without a result and when a CLAP restarts. When you bypass, replace or remove a device, the effects that heard it release their keys. Stopping, seeking and cycling reset all of them.
- **Renders for others.** Effects in a later [segment](rendering.md#how-moss-produces-sound) work on a file. Moss adds the notes of the track if the instrument has the same owner and no effect of another person comes between them. Otherwise the effect hears no notes, and its owner does not hear them either. If a note effect in the first segment changes the notes, effects in later segments still get those of the track in the render. Recipes did not change, so a file from Moss 0.2.8 or older stays current even though its VST3 and CLAP effects heard no notes. Render Track for Others makes a new one. The owner’s bounce does not depend on it: with an effect that hears notes on the track, the instrument always plays live.

### Installation and replacement

Code for **plug-ins written by agents** lives in `app/src/agents/plugins`. See `plugin-host/src/plugin_check.rs` for validation. A background thread copies the plug-in to `Plug-ins/.stage-…`. Only a child process loads it.

Moss hashes the files before and after validation and refuses installation if they change. The main thread polls `prepare_plugin_build` until the active instances have saved their settings. While it waits, `BuildWait` identifies a recording, an export or the instance whose settings are pending.

Moss uses `renamex_np` to swap the whole directory, including the record and plug-in, with the old version. `Slots` (`project-session/src/sounds/plugins/slots.rs`) then stops the running instances and loads them again with the new version. Startup clears unfinished `.stage-…` directories.

The child process registers an Audio Unit with `AudioComponentRegister` without changing the system list. Copying, scanning and validation share one cancellation flag. The next job waits for the child process to exit.

A plug-in can run its own event loop during any call, for example to show a dialog. Its heartbeat continues, so the host does not report a hang. The host makes no further calls into that plug-in until the call returns. New requests and window closure wait too.

The app’s audio thread uses `RemoteProcessor`. Normally the connection closes once both it and `PluginProcess` drop. After an audio stream error, callbacks may never resume. The app then closes connections for removed or replaced plug-ins itself.

Scanning reads class information without creating instances. A plug-in that passes can still hang during loading. To stop loading it, choose **No Plug-in** or another plug-in in the slot.

To **check a plug-in on its own**, use `plugin-probe`. It loads VST3 or CLAP plug-ins in a child process as the app does and prints one line for each, with latency, peak level, overhead per block and whether its settings can be saved and restored. A crash or hang affects only that line. The tool makes no sound. You can pass several plug-ins. `--editor` also opens their editors.

```sh
cargo run --release -p moss-plugin-host --bin plugin-probe -- --editor "/path/to/Example.vst3"
```

## Plug-in identity and settings

The project stores plug-in state under `files/` by content hash. The slot records the hash. Moss saves AU ClassInfo as a binary property list wrapped with the format and class ID. The ID consists of four-character codes for type, subtype and manufacturer in that order, followed by four zero bytes. Devices, region parameters, takeover checks and render recipes distinguish formats. Existing project encodings and recipes stay unchanged.

**Plug-in identity.** VST3 and Audio Units use 16-byte IDs. A CLAP ID is text such as `com.u-he.diva`. The project stores the format name and text. Readers derive the 16 bytes from the start of `SHA-256("clap" + 0 + text)` and recompute them on read instead of trusting an external value.

All formats use `Device::Plugin` in memory. Adding another format requires no change to `project-model`. On disk VST3 and Audio Units retain exactly the same bytes. Other formats share a new tag.

Changes with this tag or a build identifier for an agent’s plug-in use format 3. Versions 0.2.2 through 0.2.6 stop at the first such change and ask for an update.

**A slot that needs a newer Moss** stays in place with an update message. Nobody can edit, copy or open it. Only its owner can remove it. Anyone can remove an unowned slot. This Mac cannot render or bounce audio through it. It can still play another person’s render.

For Audio Units, Moss caches only disabled and recently used IDs. It stores VST3 and CLAP lists in `plugins.cache` in the profile. Older versions can read the cache. Path, size and modification time determine whether a bundle needs another scan. Moss remembers and skips bundles that crash or hang during scanning. Settings shows the reason under Plug-ins. While a scan or the list of macOS is still to come, a slot whose plug-in is not found says that Moss is still looking, and a bounce that needs it refuses instead of leaving it out (`PluginLibrary::is_searching`).

On a normal quit, Moss saves completed results and returns unfinished loads to the queue. Scanning continues the next time Moss opens, including after an update restart. If scanning was paused, it stays paused. If Moss exits unexpectedly during a load, the bundle waits for **Scan Again** in Settings → Plug-ins.

## What remains unverified

- Check loading and editor behavior with a real AUv3 extension. System components and test components registered in process do not cover this case.
- Measure with macOS 14.4 and 26, with an AUv3 unit and on battery power what the workgroup of a plug-in does. It was tried with macOS 15.6 on an M4 and with macOS 27 on an M1 Max.
- See whether a visible window of Moss, in front of other apps and behind them, gets the fast cores that `scripts/bench-tracks.sh` gets. That tool only tells macOS that it is an app.
