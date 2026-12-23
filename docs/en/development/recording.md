# Recording

[中文](../../zh/development/recording.md)

[Source] marks information from documentation or source code.

`moss_project_session::recording` uses a set of `Takes` for one recording. Each armed audio track has its own `AudioTake` and file writer thread. The keyboard plays all armed instrument tracks. If none are armed, it follows the selection.

Pressing Record fixes the tracks for this pass. Each instrument track has a `NoteTake` for raw notes and controllers, a `RecordedAutomation` for plug-in knob movements and a backward-compatible recovery log for notes and controllers.

For multitrack overdubs, the log also records shared MIDI sources. Moss makes an alias an independent copy before writing to it. Both audio and MIDI align to the position the performer heard. Count-in, latency compensation and cycle playback share one timeline. In cycle mode Moss stores audio by pass, with one exception for a short final pass (see below). MIDI notes merge across passes unless each pass becomes a take.

The recovery file includes the tempo map at the start of recording. Recordings, take folders, instrument renders and effect prints each use their own beat zero. Moss writes `Field::TEMPO` only for tempo changes. When a region does not follow tempo, Moss matches elapsed seconds between the two maps and repeats the calculation for each loop.

- **Choose the input device in Settings. Moss opens a separate input stream** and leaves the output alone. It opens all device channels. Each audio track picks one or two channels. Only this Mac’s `local-extra` stores that choice. Each input block carries a hardware timestamp. Moss takes cpal’s `callback` time, capped at the current time minus one block duration. Using `capture` would subtract the buffer twice [Source]. The playhead can report which beat the performer heard at that instant. The difference gives the recording position.

  When several tracks record together, they write separate files from the same input frame. This keeps them aligned to the sample. Adding them to the project takes one edit. One ⌘Z undoes it.
- Devices can report inaccurate latency. Use Recording Delay in Settings to adjust placement manually.
- Input and output clocks can drift. A difference of 50 ppm adds up to about 180 ms per hour. Moss places each segment according to the relationship between recording and playback positions.
- The audio thread passes samples to a buffer. The writer checks for new samples about every 15 ms and writes CAF. This format supports an unknown length, which helps recover interrupted recordings.

- **MIDI recording.** Click **R** on each instrument track you want to arm. The keyboard plays all armed instruments. If no track is armed, the keyboard follows the selection. Select the main track of a Summing Stack to play all the instruments you control inside it, even when the stack is collapsed. You cannot arm another person’s instrument. Press R to record. Each instrument track captures its own notes and controllers. Moss commits, syncs and undoes them together with all armed audio tracks. If a collaborator deletes a track or takes over its instrument during recording, Moss places its notes on a new track when you stop.

`Session::live_tracks()` lists destinations for the next keystroke. On the main thread, `Engine::set_live_tracks` records destinations by input queue sequence number. Queued keystrokes keep their original destinations.

The audio callback computes each sample position once. Each track’s `Performance` remembers held keys and pedals. The track still receives their releases after a track switch. Each track processes MIDI FX independently. A block handles up to 64 live events. Each track can receive all 64. The rest wait for the next block.

Old routing tables return to the main thread for disposal with other retired objects.

## Input monitoring

`Session::set_monitoring(track, on)` controls the **I** button. `set_software_monitoring` and `set_auto_input_monitoring` control monitoring through **R**.

`TrackState.monitoring` reports the button state. `input_monitoring` says whether you hear input or regions, or why monitoring is unavailable. These choices stay local. Moss leaves them out of the project and never sends them to collaborators.

Both preferences default to on. Moss stores them in app settings. If only your collaborator has a plug-in, you hear it during playback of rendered regions. You never hear it while monitoring your input.

The input callback sends a dry copy to a single-producer, single-consumer ring buffer per input device. Recording still uses the original samples and timestamps. The output callback uses cubic interpolation at the nominal rates of the two devices. It slowly adjusts the rate based on the lowest number of samples left in each interval. After a dropout or backlog it discards the stale queue and fades back in. The round-trip time in Settings includes input device, buffer and output device latency. Before opening input, Moss estimates it from the selected buffer size.

`moss_audio_engine::devices::monitor::Switch` switches between input and regions before insert effects. It also fades out rendered regions at each stage. For **plug-in latency compensation**, tracks and buses carrying input move their wait from the end to the start (`Track::waits_first`). Regions read later and other tracks enter the bus later. The input itself never waits.

Playback sounds the same. Playhead and recording alignment stay the same too. Moving the wait back would repeat a short passage, so the move is permanent for that path. Each track needs enough history at the switch or the other tracks on the bus briefly fall silent. Moss stores this history only with input active. With the built-in microphone and speakers together, `moss_project_session::recording` waits for explicit permission. Permission expires on quit.

The engine tracks the monitored signal at the main output separately. It cuts monitoring if the peak reaches at least 0.999 in each of 50 consecutive 20 ms windows. Toggle **I** or **R** to retry, even while recording. If an interface disconnects or changes sample rate, `moss_project_session::recording` remembers its ID, checks once a second and reopens it when it returns. It never substitutes another microphone.

Effects on a shared bus can run only once. Moss estimates the monitoring level from the ratio of peaks before and after processing.

## How Moss stores takes

A `TakeFolder` has its own timeline at the tempo of the first take. A `Take` refers to a recording and a range within it. Several `Take` entries can refer to different passes in one file. A `Comp` stores individual strokes as `CompPart` entries. Later strokes cover earlier ones. This lets Moss merge simultaneous edits to the same comp without storing a fixed list of which take plays where.

A region’s `Field::TAKE` selects the take or comp to play. `Field::SOURCE` still points to the recording heard for the longest time. Older versions without take support play that recording.

When a region first gets takes, Moss derives the folder ID from the region ID. Two people recording over the same region at once get the same folder.

In a playback plan, a comp consists of consecutive `PlanClip` entries. `Fade::is_seam` marks joins. The two sides crossfade over 10 ms at constant total gain. After flattening, adjacent regions use linear crossfades of the same length. Each takes its name from its take.

`timeline/takes/paint.rs` draws expanded folders. `timeline/takes/mod.rs` handles swipes. Track height stays fixed. Expanded rows sit below the track, so use `Timeline::y_of_row` and `row_at` to map between tracks and vertical positions.

- Cycle recording writes one continuous file. Each pass becomes a take in the file. The track shows one **take folder**, as in Logic Pro. Recording over an existing recording adds a take to its folder. A colored dot before a take name identifies the collaborator who recorded it. Looped, reversed or stretched regions cannot accept a new take. Moss places the new recording separately and leaves the original file intact. It may mute such a region if the region starts after the new recording starts.
- `OverlappingAudio` holds the choice between Take Folder and New Region. It belongs to the preferences of this Mac. `Recording::start` copies it to the `Facts` of every armed audio track, and the note beside the unfinished file saves it as `overlapping`. A later change or a crash therefore leaves this recording alone. A note without the line, from an older version, means Take Folder. In New Region mode, `Editor::record_takes_over` ignores the other regions when it adds the recording. `Clip::height` puts the region that begins last on top, so `bring_to_front` cuts the new region wherever an older one begins. A stored height could not replace the cut, because released versions read no `Field::LAYER_OFFSET` below zero and would play something else. `bring_to_front` leaves no part shorter than a displayed tick.
- Moss creates a comp automatically. It starts with the region’s previous take or comp and replaces only the recorded range. If B punches in for bars 5–8, A’s choices before and after remain. In cycle mode the last pass covering each point wins. From the second pass on, Moss ignores an incomplete final pass shorter than one bar but keeps its audio in the file.
- Only regions you record over switch to the new comp. Copies elsewhere stay unchanged. When recording spans several regions, each eligible region gets a take pointing to the same file. The two halves of a split region share one folder, so they share one take. A half that was moved since, or has another tempo clock, gets its own take. Otherwise a bit of the file would repeat or be skipped at the seam, or the recording would be stretched. Moss skips muted regions, regions hidden under another one and overlaps shorter than a displayed tick, which come from rounding. It extends the first region back to the recording start and extends regions forward to the next region or the recording end as needed. Regions that begin together with the first one also get the take and grow, bottom first. Otherwise they would come to the front. It creates a region only if none fits.
- If the recording ends less than a bar into a region that goes on, `places` leaves that region alone. To hold the take, it would have to grow to the left over the whole recording. Its fade-in would move away from its beginning, and the recording would play with its gain and transposition. If no other region gets the take, the recording becomes a region of its own. The next region begins later, so it is heard from its beginning.
- If two people record over one region at once, both takes enter the same folder. The pass that finishes last plays, even if the two lie at opposite ends of the region. Neither person can undo the folder with ⌘Z, but each can delete their own take.
- Simultaneous first swipes create two comps. The later one plays and the menu lists the other. On an existing comp the strokes merge. The later edit wins where strokes overlap.
- If someone deletes a take a comp uses, the newest take covering that range plays instead. If none exists, that range is silent and the region shows no waveform there. The comp itself stays intact.
- A folder can hold several **comps**. The region selects one, so moving it takes one write. Swipe selection works only for audio.

### Takes of notes

- `OverlappingMidi` holds the choice between Merge and Take Folder. `Recording::start` copies it to each `NoteTake`, and the recovery log gets the line `takes = 0 0`. Moss 0.2.9 and older skip an unknown line only if it holds two numbers of which the first is a pass that there was. They then merge the passes.
- `NoteTake::passes` counts a pass when a key is struck or a controller is moved. Letting go of a pedal, pitch bend or pressure alone leaves the recording empty, also on recovery. Turning modulation down to zero counts. A pass of controllers alone is kept, but if another pass has notes it does not play and later passes skip it (`NewMidiTake::alternative`). At the start and after a jump, repeat every controller that was set, including zero. A held controller already rests at zero. Input Quantize moves a note into the next pass only if somebody played there. Without the grid, a key struck up to a 32nd before the jump and still held counts as the next downbeat on the same condition.
- `NoteTake::regions` decides which regions get takes and which take plays. `NoteTake::land` writes that plan. The recording divides where another region comes to the top. A region that comes to the top twice still gets one take per pass. A note stays in the region where it was struck until that region ends. The next region gets the rest. Held controllers are repeated at each edge. Every adjustment since the last release in a region ending there gets the same outgoing ID, so deleting one keeps the pedal down. A region that goes on underneath the next one lets go at that edge, with the same ID. See [Take folders of notes](project-model.md#take-folders-of-notes).
- A region gets a take for a key struck, a controller moved or a key or pedal held into it. A late release does not count: a rest of up to a sixteenth that is no longer than the key was down before the edge. It has velocity 0 and plays only if the region gets a take anyway. A key struck up to a 32nd before the edge moves to the next downbeat if most of it lies there and nothing else plays in the region where it was struck. A region never plays a pass later than the one chosen for the whole recording. If it has only later ones, it keeps playing what it had.
- A pass ends no earlier than its last note, so nothing that the grid moves lies behind an edge. A new region ends where the next one begins. The repeats of a loop go on under a new region as with Merge, unless the loop ends at the next region anyway.
- Each pass replaces only its recorded range. In a region that goes on underneath the next one, that includes the part underneath, if somebody has played in the next one. The first starts with the original region. Later passes start with the preceding pass, including the lead-in and the ending. `NewMidiTake::over` cuts notes and releases pedals at the start. It restores controller values at the end, including an explicit zero for expression or volume. An old note that begins up to a sixteenth before the end stays, because who stops a little late means the beat. If the new pass has a note of its own there, the old one goes.
- A region that was there before always becomes a folder with what it had as Take 1, also if it was empty. So each recording has sources of its own, and two people who record into the same empty region keep separate takes.
- Every pass holds a copy of the whole region, and the server takes at most 4 MiB in one change. If a step with new takes, such as a recording or a copy, or its undo is larger than 3.5 MiB, `Editor::finish_in_parts` first writes all new sources in smaller automatic steps. One last step then puts all the takes in place, and one undo removes them. The first ones have format 4 but name no take. By that Go Back knows them (`Change::prepares_takes`) and leaves them alone, because the last one can still be on its way. An agent’s request never gets that large, because `Editor::group_within` refuses it before. If the disk is full in between, unused sources can stay behind, but no pass plays twice.
- During the recording, `Overlay::silences` takes everything else of the track out of the playback plan, also files of regions. `Session::record` gives the engine this plan before it starts to record, and it covers all passes. When the recording ends or the cycle is switched, the engine gets the new plan at once, not with the next tick. So no old note is heard in the first block or before a jump, and none is missing after the stop.
- After the stop, the notes can wait for the audio files of the same recording, or for room on the disk. Until then the playback plan is made from the project as it will be: `Editor::preview` tries the landing and takes it back. What is heard before and after the landing is therefore the same. Merge adds the notes to the plan with an overlay, as before.
- Bringing back what nobody shows after simultaneous edits works as for audio, but with all passes. See [Take folders of notes](project-model.md#take-folders-of-notes) for the format.

## Linking multitrack recordings

- `Session::grouped_regions` finds regions with the same start and end. Quantization goes by Quantize Locked instead. Only `edit/multitrack_takes.rs` defines what counts as one performance. The window, agents and `read check` all ask it.
- Regions that sound at the same time on locked tracks count as one performance if their recordings are shifted against each other by less than 50 ms, regardless of file length or whether they were recorded or imported together. Moss compares each loop pass and comp section separately. It ignores overlaps shorter than 50 ms that also cover less than half the shorter section in ticks. Recordings created in one edit still belong together after a move. Markers use file frames, preserving offsets under 50 ms throughout.
- Moss computes flex markers once from the first track’s transients and shares them across the performance. It uses Slicing and keeps Flex Pitch on tracks already using it. Different trims or splits still share markers. For onsets visible only in the longer region, Moss uses that region. A shorter file gets a final marker at its end. A longer file keeps its own later markers.
- If tracks move too far apart, loops fall out of step or stretch or tempo differences prevent alignment with shared markers, Moss leaves the whole performance alone. Take selection, comp edits and Flex mode changes also apply across the performance. Other tracks must have a matching take from the same recording pass or nothing changes. Moss also refuses to switch linked tracks with reversed regions to a Flex mode other than Flex Pitch, for example when quantizing.
- Recordings of the same file use the earliest source as their identity, so copies still belong together. An onset within 20 ms on either side of a marker counts as the hit the marker holds. Quantization leaves it alone. Slicing preserves its recorded distance from the marker, keeping timing differences between microphones.
- Quantization, swing and alignment all follow this path, including agent edits. Quantizing a selection processes each recording once. Adding, moving, deleting or resetting markers manually updates the whole performance and preserves each track’s Flex mode. For clicks, marquee selections and track header clicks, the window uses `Workspace::with_partners` to include grouped regions. It does not expand the selection again after editing.

## Stopping and recovery

During shared recording, Moss leaves the active playback plan in place. If playback goes on when the recording ends, Moss resumes following at once. If playback stops too, it resumes on the next playback command.

On stop, the whole set moves from `running` to `finishing`. Moss finishes the note logs first and waits for audio writers. It then sends notes, knob movements and usable audio to `Editor` in one change. Each track’s `Overlay` keeps playing the recorded notes until the regions enter the plan.

An early undo hides every preview and silences the overlays. Once the change lands, Moss undoes it so redo still works. If the project write fails, Moss retries the whole set for recordings with notes. After a crash, it recovers note logs and individual audio files separately from `unfinished`.
