# Rendering and mixing

[中文](../../zh/development/rendering.md)

[Measured] marks results from an M1 Max. [Source] marks information from documentation or source code. [Estimate] marks calculations or estimates without measurements.

Automatic rendering lets a collaborator hear a plug-in they do not have. The track stays editable throughout the render.

## How Moss produces sound

```text
 Track 1 strip      [Serum · A] [EQ · A] │ [Delay · B] │ [Volume, pan, mute]
                    └── Segment 1: A ──┘   └─ 2: B ──┘
                             │                  │
 Source “Chords” (notes)     ▼                  ▼
   ├─ Region 1: bars 1–2       → place at bar 1
   ├─ Region 2: bars 4–8       → place at bar 4
   └─ Region 3: bar 9 to end   → place at bar 11, pin an older version

 Segment 1 output: file 9c1… (120 BPM) ──► Segment 2 output: file d07…
```

- **The track’s channel strip determines the sound, as in Logic Pro.** Change the instrument or add an effect and all regions on that track change together. The change also applies to regions you add later. Recordings go through effects too.
- **Moving or copying MIDI to another instrument track.** As in Logic Pro, the destination instrument plays the notes regardless of who owns it or who dragged the region. If a collaborator owns the plug-in, their computer renders it. Until the new sound arrives, Moss plays the previous sound and marks the region as out of date.

  The person whose instrument plays the notes can edit them. If another region still uses the same notes with a different owner’s instrument, the moved region gets independent notes. If the destination has no instrument, a region played by someone else’s plug-in **keeps its instrument**. It remembers that its sound comes from track 1. It keeps track 1’s first segment, then runs the destination track’s effects.

  This lets an empty instrument track play sound. An alias shares notes with the original. It keeps the original plug-in instrument if switching would change who can edit the shared notes. Where permissions allow, it can use the destination instrument. Effects that other people added to the original track stay behind. Select the region to see its actual instrument in the inspector channel strip. You can open it there even after someone deletes the original track.

- **Rendering in segments.** Adjacent slots with the same owner form a segment. Each segment renders a file that feeds the next. B can put an effect after A’s plug-in without either person needing the other’s plug-ins.
- **The first segment** renders the instrument together with its preceding MIDI effects and the same owner’s effects immediately after it. Skip bypassed slots. A side chain, another owner’s plug-in or a built-in effect with active automation ends this segment. Moss includes built-in effects without active automation between the instrument and those plug-ins. Trailing built-in effects stay live. MIDI effects produce notes, so they cannot make an audio file on their own. They travel with the instrument and its owner edits them. Only Moss’s built-in [MIDI effects](../features/instruments-and-routing.md#midi-effects) can precede an instrument, up to eight. Third-party plug-ins cannot go there.

- **A recipe** identifies how a segment sounds. The first segment uses notes, controllers, time signature, BPM and the plug-ins and settings in that segment. Effects use the recipes of rendered notes or the file hashes of recordings, along with the plug-ins and settings the sound passes through. An audio track starts with a recording and treats every segment as a later segment.
- **Moss derives the current version** instead of storing the choice in the document. It finds the newest version with that recipe anywhere in the project. Even independent copies share a file if their recipes match. Undo an edit or restore a previous BPM to get the original file immediately without rendering. Render Track for Others forces a newer version with the same recipe.
- **When no recipe matches yet**, Moss works through these options.
  - A computer that can run the segment uses live plug-ins without waiting for the file.
  - Other computers look anywhere in the project for a version differing only in BPM and stretch it to the current tempo. The source ID does not matter because notes and settings match.
  - For the first segment, try the latest version of this source with the same slots, then its latest version with any slots. Follow the chain of original sources, checking recipe, slots and latest version at each. Check up to 20 sources including the current one. Only if all fail does the region fall silent and show a warning.
  - Compare the fallback version with the current strip. Skip plug-ins already in the file and flag missing ones on the region.
  - For later segments, an older render may differ in trim, gain and the settings of effects that cannot run on this computer. After a BPM change it no longer fits MIDI or audio with Follow Tempo on. Use it only if it was made from the same input file through the same slots, covers the passage and plays at the same speed. Moss adds the fades that the older file lacks. A fade longer than the last part of a comp starts in the part before, as it does for the owner. Otherwise skip that segment and mark the region **Without effects**. Never substitute old notes or silence. While an older render plays, Moss also loads the newest one that has all settings of now, or else the newest that can stand in, unless the exact one is on its way. An owner with another version may never make an exact one.
  - **Finished audio** (bounces, exports and slices) must never silently use stale sound. If the new sound is on its way, Moss refuses once and asks the user to retry in a few seconds. On retry or if the owner is offline or in another alternative, Moss uses what the user hears and reports it. A bounce that would delete source regions only mutes them in this case. Agent requests fail every time unless they specify `without_missing`. See [Files and measurements](../agents/editing.md#files-and-measurements).
- **Recorded and project tempos can differ.** Recordings and comps keep their own tempo maps. Effects process the passage as heard. Recipes must include tempo changes or a beat-synced delay will use the wrong interval. See [Tempo and renders](#what-collaborators-hear-rendered-audio).
- Instrument rendering uses source positions. Later sections explain how effects hear neighboring regions and side chains.

- **Values at the start of a region.** Plug-in parameters that the source never sets and persistent MIDI controllers such as volume and expression inherit earlier values from the instrument track. The recipe includes these values. For a borrowed instrument, look on its original track. With automation off, the recipe omits both parameter points and inherited parameter values.

- **Tails.** When the region reaches the end of the source, the reverb tail mixes with the sound that follows. It finishes even when a loop starts again. A cut in the middle gets a very short fade-out. For a MIDI cut the instrument releases the note at the cut and plays its tail.

  The whole-source file lacks that release, so Moss also renders the cut range separately, keyed by both edges. Pinned regions skip this render. It is unnecessary if the excluded range contains no notes or relevant controllers and nothing such as a pedal remains held. Contiguous split halves need no extra render at their join. Aliases and loop passes with matching edges share a file. Changes to notes outside the edges do not invalidate it.

  The whole-source file ends with the last bar that has notes, and lets go of the pedal there. A region can be longer. If the pedal or a wheel is still held at that bar line, a controller or plug-in parameter moves behind it, or MIDI effects play on there, Moss renders the range of the region separately, too. Its recipe has the tempo up to its own right edge. Until that file arrives, the whole-source file counts as outdated, so a bounce waits. Versions up to 0.2.14 do not know this and go on playing the whole-source file. If the owner of the instrument is here with one of them, nobody makes the other file, and the region stays **Older sound** for newer versions.

  Until the file of a cut arrives, Moss plays the whole-source file without a tail after the cut and marks the region **Older sound**. Moss still renders the whole source so extending an edge reveals audio immediately. Version 0.2.3 understands only that file. The separate cut render stays out of the version menu.

### Render order and cost

Moss renders automatically only while the project is shared. In an unshared project it renders only on request. After the last edit, automatic rendering waits 1 second for a third-party instrument and the same owner’s effects immediately after it. Other segments wait 3 seconds. A manual request can skip this delay but still waits for saved settings and required files. The region closest to the playhead goes first.

The owner of the plug-ins renders. While the owner is offline or [in another alternative](sharing.md#who-is-where), another computer with the same version of the plug-in does it for them. If an agent has built the plug-in, it has to be the same build.

1. If a plug-in reports changed settings or its editor just closed, read its state again as for a crash recovery snapshot. Reuse the last state for note-only edits. Some plug-ins return different bytes on every save even when nothing changed.
2. Hash the recipe and reuse a matching file when possible. If Render Track for Others replaces the file of the same notes, each effect owner renders their segment in order when its new input arrives. An effect owner using an older Moss still has to choose the command. Until the replacement is ready, collaborators can hear the previous print. When several prints match a pinned region, Moss prefers one made from the pinned version’s file.
3. Render with the same settings in a separate set of plug-in processes so playback continues. `AudioProcessor::lead_in` gives the plug-ins a 0.5-second warm-up in real time. Run them together without notes, advance the transport, jump back to the start and discard the output. After loading, BA-1 needs to process 85 ms of audio and wait a little longer before it sounds. Its timers do not speed up for offline rendering.

   Some plug-ins, such as Repro-1, make a thump if the first note comes within 0.25 seconds of the transport starting.
4. Remove plug-in latency. Behind the end, plug-ins are told that the song plays on from there, so an LFO in time with it does not jump in the tail, and a new tempo or time signature there comes in its frame. After 2 continuous seconds below about −90 dBFS with no pending echo, trim the tail to the last sample above the threshold. Cap the tail at 30 seconds. If sound never decays, as with modeled background noise, fade out over the last 0.5 seconds.
5. Write a 24-bit stereo WAV at the project sample rate, upload it and add a version to the document. For peaks above 0 dBFS, turn down the whole file first to avoid clipping. Store the factor as version gain and multiply it back in on playback. Of 11 plug-ins that produced sound, 2 exceeded the limit. The highest reached +7 dB [Measured].

When your plug-in can run live, downstream effects, version choice and unsaved settings determine whether you hear a file instead. See [Mixing](../features/mixing.md#how-collaborators-hear-third-party-effects).

These early measurements used 14 real plug-ins and 68 seconds of music at 48 kHz. FLAC served only for the compression comparison.

| | Result |
| --- | --- |
| Speed | From 4 times real time (two analog synths) to 137 times (one FM synth) |
| Size | Instrument FLAC files took 1.9–10 MB versus 19.6 MB uncompressed. Moss now stores uncompressed 24-bit WAV. A four-minute track takes about 69 MB without tails [Estimate] |
| Settings size | From 55 bytes to 284 KB across 12 plug-ins |
| Repeatability | Of 11 plug-ins that produced sound, 4 gave noticeably different results on each render |

The last row explains why **only a file identifies the sound of a version**. A recipe cannot guarantee it. Rendering just a few changed bars and splicing them in would leave audible joins. Moss renders the whole source each time, plus a separate range for regions that cut notes. The extra time and storage cover that range and its tail.

## What collaborators hear: rendered audio

- Instrument recipes replace a single BPM with the tempo map at this pass’s position, from source beat zero to the source end, or to the right edge of a region that [sounds on behind it](#how-moss-produces-sound). Constant tempo must keep the old hash. Otherwise every older project would have to render again. The same rule applies to anything you add to a recipe. If a project does not use the new setting, its recipe must not change by a single byte. The tests `recipe_bytes_stay_compatible`, `constant_tempo_keeps_existing_render_and_print_keys` and `a_bend_changes_what_a_file_is_made_from_and_straight_lines_keep_it` compare fixed hashes.
- Placing one source at two different tempos produces two recipes and two renders. Each loop pass follows the same rule. Identical recipes render once.
- `Version` records the render tempo map in `Field::TEMPO` on the version object. If recipes differ, Moss combines both maps into a `FlexMap` and stretches the old file to the current tempo while the new render runs.
- When bouncing a project with tempo changes, even the instrument owner uses the renders if every pass has a matching local render and the plug-in has no unsaved changes. If a loop starts between frames, different rounding orders could otherwise put the two computers one frame apart. Live playback still uses the instrument.
- When printing third-party effects to a file for a collaborator (see [Mixing](../features/mixing.md#how-collaborators-hear-third-party-effects)), Moss keeps the initial BPM in `PrintBirth`. It writes tempo changes separately to `Field::TEMPO` on the print so older versions can still read it.

**A print recipe** includes the notes render’s recipe or the recording’s file hash, the input range, region gain, fades, speed and Flex, the starting beat within the bar, BPM, time signature, settings of all effects through this segment and their control curves. A curve counts up to the end of the region. If it moves behind that, it usually counts for another 50 ms, measured from the end of the region or the end of the input file, whichever comes later. With a side chain, the effects hear the song’s tempo and time signature during the tail, for up to 30 seconds after those 50 ms. The last effect’s hash includes those changes and the tempo leading up to the region while an earlier side-chain file is still playing. `Project::print_until` gives the render plan and the hash the same cutoff.

- **Moss 0.2.13 still finds a print**, and so does 0.2.14, which works and sounds the same in all that follows. It looks for one by a recipe with the curves up to the end of the region, and takes the newest. So what Moss stores in `PrintBirth::recipe` stays this recipe. Passes of a loop and copies that differ only behind their end are the same for it, so it plays the newest of their files for all of them, also one in which Freeze holds a sound. Only the hash of the last effect in `PrintBirth::effects` also has what is heard behind the end if something moves or plays there, the numbers of new sounds (see below), and which file goes in if 0.2.13 would take another one. This changes only the second half of that hash. By the first half, somebody who has this effect but lacks another one can still tell whether it is in an older print as it is set now. If a file with such a hash goes into the next segment, the hashes in that file count there. So nobody makes the next print again before a new file goes in.
- **In three cases 0.2.13 does not find it.** Where the instrument goes with the song, that version would play the file of one place in all others. Where recordings of a Sampler take turns or have other settings that it does not know, it would take one file for several sounds. And if an EQ has a side chain that it does not listen to, that track is no part of the recipe, or each edit there would make a new print. Nor does it find what was printed with such a track in the side chain. In these cases Moss also looks for the recipe that 0.2.13 would have made (`Hashed::Old`), so the files of that version stand in all the same.
- A print is exact if the recipe and this last hash fit. If only the recipe does, the print stands in as older sound, also behind an instrument of Moss. The next segment and a side chain take it, too, because an owner with an older version does not make it again. What is printed from it counts as older until there is a new one. If a strip that steers has a new file, what was printed from the one that 0.2.13 has made still stands in. If the same computer is about to make a new file of the strip that steers, the print waits for that.
- Moves by whole bars, copies, loops and splits left in place reuse a print when these inputs match. Where the instrument goes with the song, each place gets a print of its own (`Project::goes_with_the_song`): always behind a Wave Synth, which is still hidden, because of its LFOs and the phases of its waves, and behind a Sampler whose LFOs or random values move something, or whose recordings take turns. What begins in a side chain only at the end or later is neither in the file nor in the recipe, unless an effect holds a sound there.
- The print includes plug-in parameter automation, so collaborators hear it.

Each instrument render includes connected output pairs in the recipe. A version contains equal-length files with a shared gain and tempo map. It replaces the previous version only after all files arrive. Older single-file versions still play the first pair. Exporting or bouncing the instrument alone in place takes only the first pair.

An effect with a side chain renders separately from the instrument. Its print recipe includes side-chain recordings, instrument versions, preceding prints, downstream effects, mute and relevant curves, which count as far as those of the track itself. For a bus source it also includes outputs and sends feeding the bus. Printing waits for missing files. When exporting just the receiving track or bouncing it in place, the source drives processing without mixing into the file. An EQ listens only with a bell or shelf that is on and has a Range, while Amount is not 0. What a curve can bring counts, too. Otherwise `Project::heard_side_chain` is `None`, and the other track is no part of its recipe, of a freeze or of a job.

A print enters partway through the channel strip. It skips effects already in the file and passes through the rest. The engine aligns it using the latency of the preceding stages.

**A device of Moss that sounds different from 0.2.13 with the same knobs** also has a number, from `playback/algorithms.rs`. It is in the recipe of an instrument’s file and in the key of a frozen track. Of a print, only the hash of the last effect has it, so 0.2.13 finds the new file and plays the new sound. Compressor, Limiter, Gate, Reverb, Delay, Drums and Sampler have 2. Gain has 2 only if one of its new knobs, 7 to 11, is set or has a curve, and EQ only if it does something that 0.2.13 does not do in the same way. The Slicing algorithm of Flex has 2, in prints and frozen tracks, for a recording that it plays at another speed or with moved markers. The number goes up with each such change after a release. A file that 0.2.13 has made is older sound until the owner of the plug-in has made a new one. A frozen track plays live until somebody freezes it again. See [when Moss can reuse the file](#frozen-tracks). The recipe does not hold the place in the song, except where the instrument goes with the song (`Project::goes_with_the_song`). There, and in a file with a side chain, the wobble of the Delay and the Modulation of the Reverb go with the clock of the song. In every other file they go as in a region that begins in bar 1. A jump of a curve now counts in the frame that contains it, up to one frame earlier than in 0.2.13. That alone gives no new number, so a file of 0.2.13 stays valid where nothing else differs, such as that of a Synth, a Gain or a plug-in.

**Behind the end of its passage** a print follows the song for 50 ms, as above, and then only dies away. It is different where a curve lets Freeze of a Reverb or a Delay hold a sound there, also on a strip that feeds a side chain. The print then plays on like the song for up to 30 seconds more (`playback/holds.rs`), so curves and what begins in a side chain also count up to there. A print held this way follows tempo and time signatures through the tail even without a side chain. A bounce with nothing behind its range plays on in the same way. Both keep sound that comes back after silence, and end behind the last sound.

**Each region is a print of its own.** Where its echoes ring on under the next region, Ducking of the Delay and a Compressor do not hear that one. A collaborator who hears the prints then hears these echoes louder than the owner of the plug-in.

## Built-in instruments

`moss-instruments` depends only on the engine, the effects parameter definitions and model zones. Each instrument is an `AudioProcessor` of its own with preallocated voices, and all share the parameter definitions and the atomic controls. Build interpolation tables, open files and replace processors only outside the audio thread. Playback, export and effect printing use the same implementation.

- Without third-party effects, each computer plays locally and creates no note renders. With an owned effect downstream, `PassageSound::Live` includes notes, placement, zones and instrument settings in the first print recipe. The effect owner prints it. Others can still play and hear the instrument before the file arrives.
- Dropping regions and slicing reuse the offline bounce queue. Once the file enters the store, one edit writes zones, track, MIDI region and the original region’s mute state. Slice points and notes share the project tempo map. Keys 36 through 127 allow up to 92 slices.

### The Sampler

- **Reading.** `read.rs` reads a file at any speed with 48 to 256 points and one table for each quarter of an octave, and one for the first eighth (`banks.rs`), so that higher keys do not fold and songs at 44.1 kHz keep their treble. At the speed of the file it gives the exact frames. Near a loop, an end or the start, `at` says which frame stands there. A short loop lies unrolled in the map (`Take::round`), because there most places are near its seam. The tables take about 2 MB, once for all Samplers.
- **Steps.** Knobs, LFOs, bend and wheel move every 32 frames of the song and glide between (`moves.rs`). Block sizes change no bit. What ends does so in a cosine of 5 ms, and a note that begins inside of a file comes in within 0.5 ms.
- **Slices.** A slice that begins where another one ends goes on in the file, also around the end of a loop. So a region that was cut into slices sounds as before. Behind the last one the sound fades for 5 ms.
- **Drive and filter** run at twice the rate, and only when they do something. In a song at 48 kHz they make the sound 4.5 frames later, and what is at 18 kHz 9.5. Moss does not make up for that. The clip of Drive works on the sound below 18 kHz only, and what it changes is added to the sound, which waits for it. So Drive takes no treble away. A loud sample loses more in the clip than a quiet one. `losses.rs` measures that once for each zone, when the main thread builds the map, and Drive gives it back. So up to 12 dB the samples of the tests stay as loud as a whole, within 1.5 LU, and two layers keep their balance. The level never follows the sound, or it would pump. So a quiet part of a loud sample gets louder.
- **Chance.** Round robins, random values and free LFOs come from the place in the song. So everybody hears the same, and each place gets a print of its own (`Project::goes_with_the_song`). Envelopes of pitch and filter go from step to step, too. A copy that lies between two steps of the original still uses the same print, because it differs by less than one step of 0.7 ms.
- **Zones change while it plays.** The main thread builds a `Map` and hands it over through a ring. A note whose sample is still there goes on.
- A window reads the voices, envelopes and LFOs with `Session::sampler_shown`. Nothing is written while nobody asks. `filter_response`, `stage_level`, `layer_gain` and `velocity_gain` draw what the engine computes. `worn` gives a sine before and after Drive, Sample Rate and Bits.

Built-in instruments treat All Notes Off (CC 123) as releasing every key. The pedal still applies, modulation wheel and pitch bend keep their values, and One Shot and Slice play to the end unless Gate is on. All Sound Off (CC 120) silences them immediately.

**Drums vary with the place in the bar.** Pitch, level and noise of a hit differ a little by Vary. The numbers come from the pad and the place of the note in its bar, counted in 1/64 of a beat, and not from the clock or chance. So all computers, playback and each bounce agree, and a region that moves by whole bars keeps its print.

A window draws a hit with `pad_wave` in `project-session/src/drums.rs`, which strikes the voice itself without Vary and Pan. Do not call it on the main thread, because a long cymbal takes some milliseconds. `velocity_gain`, `velocity_tone` and `pad_filter` give the curves of Vel Range, Vel Tone and Filter, and the voice uses the same functions.

## MIDI effects

- `Device::MidiFx(MidiEffect)` follows the existing device variants. `Project::midi_slots` sorts MIDI slots separately, keeping the instrument first in the audio rack. Parameter IDs start at 3000 and reuse `Automated::Knob`. MIDI effects have no owner. Editing rights follow the notes.
- `MidiChain::score` in `moss-project-model` merges region notes, sustain pedal events and region ends into one time-ordered sequence. `MidiPlayer` processes input, delayed events and arpeggiator steps in song ticks.

  `Bars` supplies bar positions. The chain also has the song’s keys if a Transposer can follow them, and its tempo for the 1/120 s in which an arpeggiator waits for the other keys of a hand. Any other chain has the defaults, so that a new key or tempo leaves its score as it is. The engine converts ticks to frames with the tempo map. Random draws use the seed, tick, key and effect’s position among slots of the same kind, including bypassed slots before it. Some draws also use a draw ID and a copy index. Offline `MidiScore::notes` runs the same player. The final stage merges repeated presses of one key at one tick. The last velocity wins.
- `moss_project_session::playback_plan` caches the score and occasional snapshots of keys, pedal, overlapping strikes and pending events. The engine preallocates players outside the audio thread. On playback start, after count-in or offline warm-up, on seeks and at cycle boundaries, the player advances from a snapshot to the destination, handles releases there and sends the notes still sounding.

  `Engine::set_plan` reuses equal scores before sending the plan to the audio thread. The renderer keeps the player for equal chains. In a rack with an Arpeggiator or Note Repeater, a settings edit also keeps the player when the same effects stay in the same active slots in order, the settings before the first Arpeggiator, or without one before the first Note Repeater, stay as they are (those of a Note Repeater may change), and the chain’s time signatures and tempo match. If both chains can follow the song key, their key maps must match too. Already scheduled strikes and releases keep their times. An edit to notes already played can still make the player catch up. Live input and regions merge before each step. The clock keeps running at the current tempo while stopped.

  Seeks retain live keys, overlapping strikes and pending events. Changing effects feeds held keys and keys sustained by the pedal or Latch back in their original order. A held key comes back as `MidiInput::Again`, with its age, so a strum or echoes go on instead of beginning again. While the song stands, `MidiPlayer::stand` tells the player where, because the keyboard’s clock runs on. Recording still captures raw input. The keyboard and the arrangement each have space for overlapping strikes. When that space fills, the player leaves out new overlaps. If the event heap fills, it releases every key to avoid missed releases.
- The instrument recipe records notes after MIDI effects, timed from the region’s own zero, plus whether the chain has an arpeggiator. It omits effect settings and absolute placement, so copies and passes with identical results share a file. Placement can affect the resulting notes, so Moss still checks versions per pass.

  Each thread that asks for these notes caches the merged performance (`thread_local`) by the region’s track and the track of the instrument that plays it. Moss checks the placements, source notes, controllers and effect chain once per pair when it lists render jobs. If several regions cover the start of a note, Moss assigns it to the one that ends last. `Editor::apply_midi_effects` separates alias notes, writes results to selected regions and bypasses the track’s effects in one undo step.
- Operations require explicit track, slot or region IDs. `Session` and `Editor` provide `insert_midi_effect`, `turn_knobs`, `set_midi_chord` and `apply_midi_effects`. The steps of an Arpeggiator pattern are fields of the slot, one per step and lane (`StepLane`), so two people can draw different steps at once. Write them with `Editor::set_midi_steps`, or `Session::draw_midi_steps` while somebody drags.

  Move, bypass and remove use existing slot operations. Presets use zero-based indexes. Call `Session::load_preset`, or `instrument_presets::load` with an `Editor` without a session. They stand in `midi_effects/presets.rs`, and are [written like those of every device](project-model.md#channel-strips-and-automation). A new preset needs a purpose, and the tests hold its level. A window draws notes with the `MidiChain` that `Session::midi_chain_of` gives: one effect alone, with the knobs as they stand under the hand. `plays` runs the player over it, after `letting_all` with every note that Chance can leave out. `lines_from` says where the steps of an Arpeggiator begin and which steps of the pattern they are, and `scale` which tones are in the scale of a Transposer, behind Transpose. `song_key` is the key of the song at a place, and `with_key_at` a chain that has another one from there on. With Restart at Chord the pattern begins with the chord, and only `midi_lights` knows which step sounds. Two equal chains make the same pictures. `touch` calculates a velocity without a player. `echo_row` gives the offsets and count of the Note Repeater's echoes for a given velocity. The Repeats grip uses these offsets even when Chance leaves echoes out. Both the Note Repeater and Randomizer draw a preset's small picture at the size the list gives them, from `MidiChain::alone` without a song. `Session::midi_lights` is a ring without locks that the engine fills with each strike and release. Every window reads it with a cursor of its own.

  `Editor::quantize_notes_with` takes swing and strength as ratios and range in internal ticks. One displayed tick equals 16 internal ticks.

## Time

Positions and BPM use quarter notes even in 7/8. The UI shows 960 ticks per quarter note. Internally Moss uses 15 360 ticks. At 120 BPM and 48 kHz, each tick spans about 1.56 samples for fine trimming.

Changing BPM has these effects.

| Material | Result | Implementation |
| --- | --- | --- |
| MIDI | Notes follow the beat | The recipe changes. The instrument owner’s computer renders a new version, then later segments render again. If the playing version has another BPM because the new render is pending or the region pins an old version, Moss stretches it |
| Audio with Follow Tempo on | Stretches to stay on the beat | Background work prepares stretched audio and caches it in memory. The original file stays intact |
| Audio with Follow Tempo off | Start follows the beat and duration in seconds stays fixed | The current BPM determines the number of timeline beats the region occupies |

## Engine

The engine uses `Stretch` to convert between position and time from the start position and tempo map.

- `Plan.tempo: TempoMap` contains an `Arc`. The audio thread only reads it. It never allocates or drops the last reference there.
- Notes, controllers, automation, cycle playback and the metronome all use `tick_at` and `frame_of` so they follow tempo automatically.
- Audio regions start at the exact frame and play through at their own speed.
- The plug-in `Transport` carries current BPM, beat position and `position_samples` rounded at the engine sample rate. With tempo changes the calculation is `frames_at(position) × sample_rate ÷ 48000`.
- Count-in uses the tempo where recording starts and ignores preceding changes.
- Each change of the tempo or the time signature ends the current audio block. The next block gives plug-ins the new values without interrupting sounding notes or audio. Each constant-tempo span uses one `Run` carrying just start and rate. This keeps `heard_at` and input `Segment` conversions linear. The playhead ring buffer between threads stores only numbers and needs no old maps. Recording joins continuous segments into one pass.
- Tempo edits during playback continue from the current tick.

## Audio regions

Moss keeps the whole recording in memory as 48 kHz stereo, even when a region only needs its waveform. On a Mac, Moss warns if the recordings used by the current alternative's audio regions and take folders need more than the computer's physical memory. It estimates the size from each file's length and counts each file once. Each alternative can show the warning once until the project is closed.

Two tempo maps determine a region’s timeline length, one for the project and one for the recording.

- **Recording tempo.** The project can change tempo while recording. Alongside `bpm`, a recording can have a map (`Field::TEMPO` on the source object, relative to beat zero). Without a map it uses constant `bpm`. Take folders work the same way.
- **Follow Tempo off.** Audio plays at its original speed. Timeline positions map to the same elapsed seconds in the recording. Across tempo changes, conversion between source and timeline ticks in `Clip` becomes piecewise linear and a single `ratio` no longer suffices.

  `to_source`, `to_timeline`, `edge_at`, `tick_of_frame` and `frame_of_tick` all use the same conversion. So does waveform drawing.
- **Follow Tempo on.** Beats match beats. When both tempos stay constant throughout the region, a single `speed` still works. Otherwise Moss combines the two maps and flex markers into one `FlexMap`, sets `speed` to 1 and uses the existing stretch code.
- **Loops.** Each pass occupies the same number of ticks. With Follow Tempo off, audio plays at its own speed in each pass. A short pass leaves a gap. A long one cuts off at the boundary.

The source window in `Clip` always runs from low to high. Reverse playback reads it from right to left. With Flex Time on, `reverse` retains the requested setting and `reversed` gives the actual direction. Playback, export and effect printing share `AudioSpan`. Compatible spans of the same recording merge directly.

Crossfades use recorded material beyond both edges. Missing material contributes silence. Exporting one side alone keeps only its contribution to the crossfade. For a reversed `PlanClip`, `first_frame` is the exclusive upper bound. The callback evaluates a rational curve per frame and takes its square root for equal-power fades.

**Join Regions and Flatten and Merge.** Nothing predicts what playback will do. Moss makes the edit on a trial copy (`Editor::preview`), lets playback work out the whole track before and after, and compares the two (`playback/heard.rs`). Each piece has its file, its place in that file and all that moves its level: fades, crossfades, comp seams and the short fades of the engine at a cut. A difference of less than 0.1% of full level counts as none.

- **At once.** Pieces of one recording that somebody split fit back together if the whole track sounds the same. So does a take folder that plays one whole take. Otherwise Moss makes a new recording.
- **With a new recording.** Everything outside the new region must sound the same, and playback must give the new region at least the level of the old ones wherever they are heard. Otherwise Moss refuses the join. This happens, for example, if a fade runs on into the half of a split region that isn’t selected. It also refuses if another region is heard between the first and the last one.

A worker cuts the selected pieces out of the sounds that playback uses, so nothing is stretched a second time. It renders them before track processing, with their gains and their part of each fade. It divides the result by the level that playback gives the new region in the trial copy, so a crossfade with a neighbor isn’t applied twice. The file keeps extra audio in front and behind for such edges, and `beat_zero` marks the region’s start. The worker counts whole frames from the start of the song, one tick per frame. Playback counts from where it starts, so a cut inside the file can lie one frame from where it was heard before. Before committing all tracks in one step, Moss checks the regions, playback spans and tempo against the original request and compares once more.

## How Moss stretches audio

Region `stretch` is a duration multiplier. A value of 1 preserves the original length. With Follow Tempo on, Moss multiplies the two ratios. At tempo changes it maps source and project time through Flex.

For regions that follow tempo or use flex markers, a background task prepares 48 kHz audio in memory before playback. `Files` in `Session` caches it by file, speed, markers and algorithm. After a marker edit, the previous audio keeps playing until the replacement is ready.

Moss discards unused results after a while and recomputes them on demand. They stay out of the project and sync traffic. Each computer uses the same file and markers to compute its own result.

Only Flex Pitch tracks and explicit requests trigger monophonic pitch analysis. `Files` caches the curve, notes and levels in the analysis task. `Session::pitches_for` merges edits per recording. Notes use original file frames with exclusive end frames.

Background processing first corrects individual notes, then applies the region’s Transpose and Fine Tune while preserving formants, then stretches the result. It divides the audio halfway through unvoiced gaps of at least 100 ms. It never divides a joined note. Each section can reuse its previous correction.

The pitch cache and shared recipe use `PITCH_VERSION = 3`. The algorithm joins adjacent gain adjustments into one curve, aligns both ends of corrected runs to the original pulses and preserves untouched parts sample for sample. The cache key includes nearby note adjustments, region transposition and algorithm version. Effect print recipes include the adjustments too. Switching modes disables only per-note correction.

With flex markers, Moss retains just the part the region plays, rounded outward to quarter seconds. Cutting a drum recording into a thousand regions with separate markers will not cache a thousand whole files. Processing looks one second before and after the range. When transients or markers fall within that context, the result matches processing the whole file.

Regions with matching markers share a range so splitting stretched audio leaves no audible join. Background jobs process short ranges in batches of up to 32. If a region extends beyond its cached range, the previous sound plays until the new one is ready.

- **Slicing** divides audio at markers and transients during processing. The region stays intact. Each slice moves without changing speed. Each computer finds the transients again while it renders. The song stores only the Flex markers. To fill a gap, the algorithm plays up to the last 40 ms of the slice back and forth at decreasing volume. When shortening audio, the next slice covers the tail. Joins use crossfades of a few milliseconds.
- **Polyphonic** uses Signalsmith Stretch for continuous stretching while keeping transients in place.
- **Transients** come from a single background analysis after import or recording (`Session::analysis`). It also estimates which algorithm suits the material. A transient stands where its attack begins to rise, or at the loudest moment if that is more than 15 ms later. If for 5 ms the sound grows by less than 1 dB in each, and then gets 14 dB stronger, the attack begins there, so a quiet note that still rings in front of a loud hit does not move its transient. Transients are at least 30 ms apart, so one that follows closely can stand a few milliseconds behind its beginning.

## How Flex Pitch finds notes

`moss_time_stretch::pitch` analyzes monophonic audio in the background, with a separate analysis for each file. This runs only when you select Flex Pitch or request pitch data.

1. Estimate the period every 5 ms with a difference function covering 55 to 1500 Hz. Keep several candidates at each point and choose the most continuous path across the recording to reduce octave errors.
2. Divide periodic passages by pitch. Represent each note with a mean pitch and charge a penalty for each additional note. This keeps vibrato and slides together.
3. When a singer repeats the same pitch, split at the dip in level.

## Per-note correction

`moss_time_stretch::tune` runs before stretching and preserves length. Later stretching, reversal, normalization and crossfades need no special handling.

Pitch-synchronous overlap-add (PSOLA) marks each period in voiced material, extracts a two-period grain centered on each mark and spaces the grains at the new period. The grain shape determines timbre. Keeping it intact preserves formants. Unvoiced sounds such as consonants and breath stay in place.

- During per-note correction, unedited notes stay **sample-for-sample identical to the original**. Adjacent corrections share one sequence of periods. Splitting a region in the middle yields the same results on both sides. Next to an untouched note, correction aligns to the recorded pulses during a 20 ms glide at that end. The middle keeps its requested pitch. A breath or silence needs neither alignment nor a glide.
- Pitch transitions take about 20 ms at boundaries. Adjacent gain settings blend over 5 ms on each side of the boundary. Against untouched audio the transition stays entirely inside the edited note.
- Both computers use the same code and file and produce the same result. Sharing needs no transfer of corrected audio.

## How mixing works

See [Mixing](../features/mixing.md) for design and behavior. This section covers the implementation.

- **Addresses.** `Automated` identifies what a curve controls, including track volume, pan and mute, send level, a built-in effect knob or a plug-in parameter. Drawing curves, moving faders, writing automation and building menus all use it. The UI needs no separate code per kind. It also defines units and vertical screen positions.
- **Two storage locations, one interface.** Most points are separate document objects. On instrument tracks, plug-in parameters live in the region’s source alongside notes so they enter the render. `Project::points` and the `Editor` methods present both the same way. `edit/automation/regions.rs` handles conversion.
- **Held values** stay outside the project at first. `Session::hold` makes a value audible immediately. On `release` the track mode determines whether to store a static value, a point or a curve, or return to the previous value. Moss removes redundant points before writing and creates one undo step per gesture.
- **Region gain.** `Session::hold_region_gains` previews gains in local playback. `Changed::region_gains` tells the inspector and Audio Editor to read `Session::region_gain` again. An empty map clears the preview without an edit. Recording clears it before the plan stops changing. Gains held during recording become audible when it ends.
- **Playing curves.** `Planner` compiles points into `PlanAutomation`. The audio thread reads curves on the same clock as playback. Paths with latency compensation read back by the corresponding time to align curves and sound. Plug-ins receive parameter events at sample positions within a block.
- **Routing.** Buses and Stereo Out are tracks in `Plan`. `renderer/graph.rs` orders outputs and sends and computes the wait on each path. Even disabled sends count so enabling one leaves latency unchanged.

  If the project contains a cycle because two people each connected half, Moss ignores the later connection. Every computer breaks the same link. Old routes fade over a few milliseconds on rerouting.
- **Side chains.** `PlanTrack::side_chains` uses slot indexes. After sorting the graph, the engine separates detector paths from ordinary mix paths. Detectors share the source track's pre-fader history, including monitored input. The destination waits for the source latency minus the latency before the slot. An early detector signal waits until the slot input arrives.

  On a track without inserts, the mix history leaves out the monitored input so its fade plays once. After inserts, the mix history uses an estimate because the effects can process the input and regions together.

  `AudioProcessor::side_chain` applies only to the next block. VST3 selects the first auxiliary input on activation. Blocks with no connection skip the side-chain sample copy.
- **Multiple instrument outputs.** `Track::input` and `PlanTrack::input` hold the source track and zero-based output pair index. Pair 0 goes through the track’s own effects. A bus aligns `AudioProcessor::output_pair` from slot 0 with its sends before doing its own processing.

  Changing connections reopens the instance with the new mask. Each set bit for an extra output takes one pair of buffers at the end of shared memory. Offline rendering captures all outputs in one pass, compensates for main track insert latency and uses the same tail length and gain for all outputs. The version’s main file stays in its original field. Pairs 1 through 15 use fields 101 through 115.

  Without extra outputs, the original recipe still applies.
- **Printed regions.** `PlanTrack::prints` groups inputs by `before` and mixes them in before the specified slot. `MAX_SLOTS` means after all effects. Each group plays and crossfades like ordinary regions, then waits for upstream buses, the instrument and preceding slots to catch up.
- **Built-in effects** implement the same `AudioProcessor` and run directly on the audio thread in the app process. IDs, knob units and algorithms form part of the project format. Add new ones without changing existing ones. Where one has a new sound under its old IDs, recipes [carry a number](#what-collaborators-hear-rendered-audio). What happens at fixed places of the song, such as the steps of a band of the EQ, subtracts what `AudioProcessor::sound_is_late` says from `position_samples`. The latency of a plug-in in front of it then changes nothing.

Every effect but EQ and Reverb writes a `Slice` for each 256 frames: the highest input, output, detector level and gain reduction, and the frame of the song that it begins at. Play, Stop and a jump end a slice early, so none lies at two places. A window reads the new ones with `Session::effect_history`, as often as it likes. The newest 1,023 are kept, which is about 5.5 seconds of a song at 48 kHz.

Ceiling in Limiter sets a peak limit. The detector uses eightfold oversampling. If a peak at the highest frequency falls halfway between observations, the nearest reading is only cos(π/16) times the peak. Rounding down to 98% leaves about 0.175 dB of headroom. The limiter also checks the meter’s fourfold interpolation filter and uses the higher reading. Under continuous limiting, a 1 kHz sine wave sits about 0.18 dB below the ceiling. `Session::effect_loudness` gives the momentary and short-term loudness of what one hears now, and the integrated loudness, true peak and greatest reduction of all that the song has played. These three stand while the song stands, and only `restart_effect_loudness` and another alternative begin them anew.

## Bounce, export and measurement

A worker measures the in-memory render in blocks without writing a temporary file.

- `Session::bounce_as` keeps the full mix, including buses, Stereo Out and current solos. `Session::bounce` is the short form without Normalize, as a 48 kHz WAV. `export_named` takes audio from tracks or regions, before sends and outputs, and names the files after a `NameTemplate`. `export_names` says these names before anything is written.

- `bounce_in_place` uses the same render path. It writes to the project file store and creates a recording that remembers the original tempo and follows tempo. It copies output, sends and send level curves to the new track. If the file omits volume and pan, it also copies the fader, pan and their curves.

- Each job captures the project and range at submission, even when queued. Once all files arrive, one `Editor::group_within` creates “Bounce in Place”. If the source track is gone, Moss appends the result. When replacing whole tracks it preserves tracks edited since submission.

- Without a window, use `ExportOptions::default()` and `InPlaceOptions::default()` for defaults. `Session::export_named(source, folder, options, &NameTemplate::default())` writes a set of files. `source` is `BounceSource::Tracks(ids)` or `BounceSource::Regions(ids)`.

  For a bounce in place, call `Session::bounce_in_place(source, options)` with the same kind of `source`.
- All three operations and `Session::bounce` return a `JobId` on successful submission. `bounce_jobs()` yields IDs and progress in queue order. `cancel(id)` cancels only that job.

  Before queuing a WAV, Moss checks that the selected range fits the 4 GB limit at the file's bit depth and sample rate. Measurements use the limit for 32-bit stereo at 48 kHz. Moss checks any extra length it can determine before rendering. Once the tail is known, it checks the final length before preparing the samples for the file.

  When `tick()` reports `Changed.jobs`, call `take_finished()` once to drain all completed IDs and results, including failures and cancellations. Successful results list new tracks, regions, file paths, recording hashes and notices.

  Every render runs at 48 kHz. For a bounce or an export, the worker then measures loudness, converts to 44.1 kHz if chosen, normalizes and writes the file. The filter of [resample.rs](../../../crates/media-files/src/resample.rs) keeps everything up to 20 kHz and leaves less than -100 dB of what does not fit. True peak belongs to what is written, so Moss reads an M4A file back for it. `BounceResult::levels` has both numbers for each file.

  For a mix bounce, the worker estimates the time of its current pass from the samples processed so far. The control bar advances within each pass. The bounce completes when the checked file is in place.

  With a project window open, `Workspace::tick` collects the results. Other callers in the same session cannot collect them again.

**A file uses several cores.** For a bounce, an export, a bounce in place, a measurement of the mix or a freeze, threads help the one that renders: one less than the computer has cores, at most seven, and fewer than there are strips. In each block they share all strips whose inputs are complete and where one of Moss’s own devices is next. The [helpers](../../../crates/audio-engine/src/renderer/helpers.rs) and the rendering thread take one strip after the other, beginning with the one that took longest in the block before, and play its own devices up to the next plug-in or the end of the strip. Everything that touches more than one strip, such as sums, sends and side chains, stays on the rendering thread, in the order of the tracks. So the number of threads changes no sample.

Waking a thread takes time too. So at most one helper wakes for each 0.05 ms that these strips took in the block before. Less than that, such as an EQ between two plug-ins, the rendering thread does alone. If other programs need the fast cores, helpers land on slow ones and can hold up the rendering thread. So it looks now and then whether they have saved any time. If not, it goes on alone for a while, and for twice as long the next time.

A strip is never divided. A file with a single one, such as an exported or frozen track without a side chain, gets no faster. Renders for collaborators run in the background, so they get no helpers. Playback has none either.

`Session::levels` and `normalize_regions` return job IDs. `tick` waits for `Files` to finish reading and stretching. A worker measures peak, true peak, linear RMS and integrated loudness over the original region window, excluding region gain and fades. Internal cuts use the same ramps as playback. At the outer edges, true peak uses adjacent samples from the recording.

`take_levels` retrieves the results. Normalization rechecks the windows and gain, uses the highest true peak or loudness in each group as its reference and updates gain for the group in a single edit.

### Frozen tracks

`Session::freeze_track` puts a job into the same queue. It renders one track in front of its fader, from the start of the song until its last sound has died away, into `freeze/<track>-<key>.wav` in the project folder. From then on the track plays this file, and none of its plug-ins runs. `Session::unfreeze_track` deletes the file, and `freeze_state` says how a track is.

- **The folder is the only list of frozen tracks.** The name says for which track the file is and [how the track sounded](project-model.md#frozen-tracks). There is at most one file for each track. It gets its name when it is complete, so what a cancelled job, a full disk or a crash leaves behind never counts. Opening the project deletes such rests. It also deletes the files of tracks that are gone. Older versions of Moss leave the folder alone.
- **Each [alternative](project-model.md#project-alternatives) has files of its own.** Those of Main are in `freeze`. Any other has a folder in there, with its ID as 32 hexadecimal digits. So an edit, Unfreeze or another freeze in one leaves the files of the others alone. A new alternative begins with copies, which take no space on a Mac if its disk can clone files. When you go to another alternative, its files count, as after opening the project, and no notice says that a track sounds different. A file that both have goes on playing.
- **The file has the settings that the project has.** Before the render, the plug-ins of this track and of those that steer it save their settings, and only those: another plug-in may be waiting for its user. If that fails, or takes longer than 60 seconds, the track is not frozen. After the render they save once more, and the key is compared. If the track or the tempo has changed, the file is thrown away. A freeze waits while somebody records.
- **A file never lacks anything.** Where a bounce adds a remark, a freeze fails: a plug-in or a recording that is missing, a sound of somebody else that has not arrived, or a gap from a plug-in.
- **Not every track can be frozen.** Refused are tracks without an unmuted region or longer than an hour, those with Record Enable, Input Monitoring or an auditioned take, those with more than one output of their instrument, and those that need a newer Moss.
- **What the side chains hear is in the file.** Active inserts with a side chain can hear a track, and that track can be steered by others. An edit of one of them is not refused. If it changes what the detector hears, the frozen track becomes `Changed`, and it is frozen again when the edit is undone. The detector does not hear the fader and pan of its own source, but those of tracks that play into the source. Solo never reaches a detector, so it changes nothing. What is played live on a steering track, from a keyboard or a microphone, is not in the file either. If a steering track is frozen, its file is used and its plug-ins stay unloaded. If it has just been unfrozen, the render waits until its plug-ins play. A freeze keeps one performance, so another render of the same notes, as by a plug-in that never plays twice alike, does not make the track `Changed`.
- **The song goes on during the tail.** In other renders it stops at the end, except [where Freeze of a Reverb or a Delay holds a sound](#what-collaborators-hear-rendered-audio). So curves go on moving, and a detector hears what the other tracks play then. A tail ends after two seconds of silence. With a side chain, or if a curve of an insert goes on after the last region, only 30 seconds end it, because a gate can open again.
- **Save As** copies the files of all alternatives. A freeze that is under way starts again in the copy.
- **Only what lies in front of the fader is in the file.** `sounds/frozen_tracks.rs` keeps it in memory, and the planner puts it behind the last insert. Fader, pan, mute, solo, sends, groups, stacks and buses stay live. Collaborators get the same renders as before, from plug-ins that run offline. Recording, playing on a keyboard, input monitoring, listening to a take and opening a plug-in window need an unfrozen track, and say so. The Write mode leaves the curves of its inserts alone.
- **Nothing is silent while a track is unfrozen.** The file is heard until the plug-ins play or have failed. The same happens if a collaborator, an undo or Moss itself changes what the track plays. Its state is then `Changed`, and a notice says so. The file stays in the folder, so undoing the change freezes the track again, as soon as nobody records or plays on it. The first edit of your own that changes what the track plays deletes it. Only after a change of the tempo is the track silent until its plug-ins play, because the file would run out of step. While somebody records here, everything stays as it is.
- **A bounce takes the file with it when it is ordered.** So it sounds as it did then, also if the track is unfrozen meanwhile. The file goes into every bounce that has all regions of the track with the last sounds. Those that cut it off, take only some of its regions or bypass the effects render the originals with plug-ins that run offline. If a plug-in does not run here, the file is used even if it is cut off. What the file lacks at its end is below −90 dB. A sound that goes on for more than 30 seconds after the last region is the exception: the file fades it out there, as every bounce does.
- **What changes a frozen track is refused before it begins.** That is so for Join, Flatten and Merge, Normalize Region Gain and Bounce in Place, unless the latter leaves its sources as they are.
- **A refusal carries what helps.** The session gives each message a `Notice`, which can have an `Offer`: Unfreeze for exactly the tracks of an `EditError::Frozen`, or Freeze Again for all that have changed. `Workspace::is_open` says whether the offer still has something to do, so an old message never has a button without effect. The timeline checks a drag at each step with `Editor::check_not_frozen` and ends it with one message. Agents get the ids in `Problem::frozen`.
- **Several tracks at once** go through `freeze_tracks` and `unfreeze_tracks`, which take the tracks inside of stacks along. `can_freeze`, `can_unfreeze` and `changed_since_freeze` say what the commands have to do. `freeze_job` has the progress of one track.

## Risks

- **Rendering by source can differ from continuous track playback.** Compressors, reverbs and portamento depend on preceding material that a render lacks. The same applies to effects on recordings. Running plug-ins live can sound slightly different from the rendered file a collaborator plays.
- **Time-stretch quality.** Moss uses Signalsmith Stretch (MIT, with a Rust wrapper). Its author recommends duration factors of 0.75–1.5 [Source]. Listen with your own material to judge quality.
- **Rendering takes extra memory.** A second process for a large sampler can add several GB. Moss renders at most two regions at once and only on the same instrument track. Effects process one region at a time.
- **Incomplete plug-in settings.** Some plug-ins omit settings from saved state and sound different on reload. The render process exposes this immediately.
- **Missing sampler notes.** Some samplers drop notes during fast rendering [Source]. Those notes will be missing from the collaborator’s file. Moss has no real-time rendering option yet.

## What remains unverified

- Sampler render speed with content loaded. Earlier tests loaded no presets and some plug-ins produced no audio.
- Whether plug-in licenses allow sharing renders with collaborators. This is generally like exporting audio, but we have not checked individual licenses.
