# Project model

[中文](../../zh/development/project-model.md)

[Measured] marks results from an M1 Max. [Source] marks information from documentation or source code.

A project is a folder such as `Song.moss`. Moss only appends to `changes.log`. The `files/` directory stores recordings, renders and plug-in settings by content hash. `local` holds the local identity and window information. `local-extra` holds input channels and other window options. `freeze/` holds the [sound of frozen tracks](rendering.md#frozen-tracks), also for this copy only. `unfinished/` holds recordings [until the disk has them](recording.md#until-the-disk-has-the-take). `changes.damaged-1` and so on keep what was cut off the end of a damaged log. Moss cuts the log only when the disk has confirmed that file. If the disk is full or broken, the song does not open, and the log stays as it is. Moss holds `lock` while the project is open. It writes changes to disk immediately. Cmd-S adds a marker in History and waits until the disk has confirmed the log. If a cloud drive or a backup has put another log in its place, Moss says so with the next edit and with every Cmd-S, and asks for Save As, which writes everything from memory.

On macOS, if the disk does not support a full flush, Moss uses ordinary sync for the project log, media files, downloads, exports, invitations and recording safety copies. Ordinary sync can leave data in the disk's cache.

An I/O error reading `local` stops the project from opening and keeps the saved identity, window settings and sharing invitation. Open the project again once the file is readable. If `local` is missing or its contents are malformed, Moss uses defaults for that file and still loads readable settings from `local-extra`. The start window can show the project even when it cannot read `local`.

- **Audio files** never change after the writer finishes. Rewriting audio, recording again or changing a sound creates a new file.
- **The project document** stores only the arrangement and references. Audio stays outside it. Only the document uses a CRDT to merge changes.
- **Every computer** derives the same arrangement from the same document. A BPM edit writes one value. Moss derives note timing and whether to stretch audio. If each object rewrote itself on receiving an event, both computers would make the change and overwrite each other.
- When Moss renders a version or saves plug-in settings, it writes a file reference into the project. For multiple versions of one recipe, it uses the newer version.
- **The start window** draws recent projects without opening them. `ProjectFolder::glance` reads `changes.log`, `local` and `local-extra`, takes no lock and writes nothing. If the end of `changes.log` is damaged, it shows what comes before. Only for the project at the top does it decode the recordings, a moment after it got there and one track after the other, until another project takes that place. When the window comes to the front, it reads the projects again whose `changes.log` has changed.

**Change formats.** Every change in `changes.log` carries a format number. If Moss does not recognize it, it stops at that change and asks for an upgrade. The project stays intact.

Changes that 0.2.1 understands keep format 1 so old and new versions can work together. Other changes normally use format 2. For example, 0.2.1 stops at the first track stack. Versions 0.2.2 through 0.2.6 accept format 2 and preserve unknown values. They stop at format 3, used for CLAP plug-ins and build identifiers for plug-ins written by agents. Versions up to 0.2.9 stop at format 4, used for [takes of notes](#take-folders-of-notes).

Format 5 is used when a change writes a `Placement` on a track born as a bus. Creating the stack alone does not need it. Templates check each change against all their parts, since a region can come before its main track. Moss accepts format 5 only in the hidden trial enabled with `MOSS_STACK_MIDI=1`.

If an older version could damage a new field or value when editing the project, raise the format number for that change in `Change::finish` in `change.rs`.

## Data model

| Object | Contents |
| --- | --- |
| Project | BPM, time signature and sample rate (fixed at 48 kHz) |
| Track | Kind (audio, software instrument, bus or Folder), name, color, parent stack, sibling order, volume, pan (except Folder) and mute |
| Plug-in slot | Track, position, plug-in ID and version, on/off state and settings. Each slot for an installed plug-in has an owner |
| Region | Sound choice (one value, see below), placement, left and right edges, loop, name, color, mute and gain. Audio also has fades, tempo following, transpose, fine tune, reverse and stretch. MIDI quantization, transposition and velocity edits change notes directly |
| MIDI source | Notes, controllers (sustain pedal, pitch bend, modulation wheel and aftertouch), total length, time signature at creation and source copied from |
| Audio source | File, recorded tempo and performer, fixed once written. Each **flex marker** and Flex Pitch note is a separate object |
| Take folder | BPM. Each **take** has a name and refers to a range of one recording or to a [MIDI source](#take-folders-of-notes). Each **comp** has a name and strokes that select takes for ranges. Later strokes cover earlier ones |
| Version | Output of a rendered segment of a plug-in chain. Records source, slots, recipe, file hash, gain, start sample, length, tempo and start of tail. Only the name can change |

- The edit entry point checks permissions such as plug-in ownership. Merging skips those checks.
- Solo, headphone volume, audio device and record enable stay on the local computer outside the document.

### Regions

- **One MIDI passage is one source.** A track can contain many sources.
- **Sound choice.** A MIDI region follows the latest sound or pins a version of the first render stage. An audio region references a recording directly or selects a take or comp in a take folder. It has no “latest” option.
- **Placement is one value.** It contains the track, the track supplying the sound, a source beat, the timeline beat where it lands and the layer. The **left and right edges** are separate values in source beats. For forward playback without stretch and with matching beat lengths, visible start = timeline beat + left edge − source beat. Stretch multiplies the beat difference by the duration factor. Reverse uses the right edge and measures the difference in the opposite direction.
- Two people can trim opposite ends at once. Both cuts survive and the sound stays aligned. Even if A switches versions or the project BPM changes, the cuts still select the same content.
- **With Follow Tempo off**, an audio beat can differ from a timeline beat. At constant tempos multiply (left edge − source beat) by current BPM ÷ recording BPM. A left trim or split also anchors the placement to the cut in the same change. Later BPM edits leave the cut in place.
- **The right edge can mean “end of source.”** Untrimmed regions use this setting. If A extends the MIDI source, the region grows too. A pinned region ends at the end of its version.
- **Splitting** creates two windows onto the same source without changing notes or prompting. A note crossing the cut keeps sounding on the right, as in an audio edit. Open either half in the Piano Roll. It highlights only that range and dims other notes. Shorten or split the note there.
- **Copying** follows Logic Pro. Option-drag makes an independent copy. For MIDI this creates a new source that remembers the original. Option-Shift-drag makes an **alias**, another window onto the same source. Edits to the original appear in the alias. Put it on another instrument track to play the same notes with a different sound.
- A recording file stays intact. A copy opens another window onto it. An independent copy also duplicates the comp if there is one. Aliases and split halves share the comp. The copied comp belongs to the copied region. Deleting or flattening that region removes the copied comp if nothing else uses it and nobody named it. The original folder stays intact.
- **Stretching.** Option-drag the lower right corner, or either lower corner for MIDI. Audio stores a duration factor (25%–400%) on the region. Each computer computes the same sound without a new source or file. MIDI scales positions and lengths of notes and controller events directly. Only someone who can edit those notes can do this. If other regions share the notes, Moss first gives this region its own copy.
- **Looping** has three settings. Turn it off, repeat to the next region or repeat to a specified beat. Moss derives repeats without creating objects for them.
- **Overlaps** work as in Logic Pro. An audio track plays one region at a time. The region that starts later wins regardless of when someone put it there. Ties go to the higher layer, then the later source start, then the greater region ID. Playback, the window and `read check` all use `Clip::height`.
- Trimming or extending the left edge recalculates start and stacking order. After a cut inside a loop, later repeats remember the original start to preserve stacking. Moving, copying or splitting stacked regions together preserves their relative order. Overlapping MIDI regions on an instrument track play together. Two perfectly aligned windows onto one source play their overlap only once. Otherwise two people splitting the same region at once would double the sound.

### Take folders of notes

- A take of notes is a whole MIDI source. `Field::NOTES` names it and `Field::OWNER` says who played it. `Field::TAKE` of a region names the folder. Such a take has no `Field::SOURCE`.
- **A region of notes always plays the notes of its own `Field::SOURCE`, whatever has been deleted.** The source also says which take is the chosen one. If somebody chose a take, or made an alias of it, while its player deleted it, the region goes on playing it and still lists it. Other regions with this folder do not (`Project::takes_of`). It becomes an ordinary take again when somebody chooses another one in that region or records over it, so nobody loses the way back. If its player deletes it once more, the region plays the newest take that is left.
- **A change that writes `Field::NOTES` has format 4.** Moss 0.2.9 and older do not see that a region has takes of notes. If they joined, stretched or copied such a region, the other takes would be in no region. So they stop at the first take and ask for an update. The steps that [prepare a large recording](recording.md#takes-of-notes), or a large copy of one, have format 4 too, so they never hold a part of one, which their Go Back would delete. An automatic step with format 4 that writes no `NOTES` is always such a part (`Change::prepares_takes`). So no other automatic step may ever get this format. What somebody has done there until then is merged like every edit made at the same time. All other changes keep their format, and Merge writes no takes.
- **`Field::LEFT` and `Field::RIGHT` of a take say which part of its source was played**, as for audio. Around it the take has copies of what was there before. The part begins with the first note, also if that was struck a little before the recording. It ends before an old downbeat that a late stop has left in the take. If both are the same, no note was played there, only a pedal or a wheel. They do not limit what the region plays. If several passes are recorded into empty space, the first one has them too. What a region had before its first take has neither. A copy of a take keeps them, and stretching a region stretches them. Both edges are exact as recorded and rounded to a tick after a stretch. If two people stretch a region at once, `LEFT` can end up behind `RIGHT`. Whoever reads a song must accept that and take the part as unknown. After a stretch to about a hundredth of the length, both can be the same although a note was played.
- If the source of a region belongs to no take of its folder, the region is an ordinary one. That happens when somebody gives a region notes of its own while somebody else records takes over it.
- **IDs.** The folder of a region gets the ID `ObjectId::folder_of(region, change that last wrote TAKE)`, and what the region had before gets `ObjectId::original_notes(folder, source)`. So two people who record over a region at once share a folder. If the region had other notes for each of them, both are in it.
- **Edits made at the same time** follow the rules for notes that were recorded with Merge. What a recording adds to a take counts note by note, and is heard if a region has its source (`Editor::played_in`, `Editor::contents`). A note was added if it was born between the `LEFT` and `RIGHT` of the recording, whatever has been edited since. If a simultaneous trim, stretch, deletion or conversion hides it, the Moss of the player shows it in a region of its own, which has all takes of the folder. A take that is deleted while somebody records into it comes back. A note that somebody only drew into it goes with it, and Moss tells the one who drew it.
- A region has one source. If somebody makes it independent while somebody else records takes over it, the later of the two edits gives the region its notes. A recording that loses gets a region of its own. Notes that were drawn into an independent copy that loses stay in the history only. Moss tells the one who drew them, but the message can be missing if a third person has cut the region at the same moment.
- Flatten and Unpack write `Field::SOURCE` together with `Field::TAKE`, even if the source stays the same (`Editor::put_again`). Otherwise a simultaneous recording could give the region its notes without its folder, and the take that has played would be in no region.
- Independent copies get a folder of their own with copies of all sources (`Editor::own_notes`). Aliases and the halves of a split share the folder. Regions that are cut and pasted together go on sharing one (`NoteCopies`).
- **`Field::HOLD_FROM` (56) and `Field::HOLD_TO` (57)** of a note or a controller event say over which edges somebody held it while recording takes. A recording over several regions gives each a source of its own, so what is held is cut into parts there. `HOLD_TO` is the edge over which a part goes on, and `HOLD_FROM` the edge over which it comes. A part in the middle has both. Each held key or controller gets an object ID at each edge that it crosses. The ID names no object. The recorder makes it (`Pass::divide`), and every copy of a note keeps it. `Project::performance_in` makes one sound of two parts if `HOLD_TO` of the one is `HOLD_FROM` of the other, the key or controller is the same and the one ends exactly where the other begins. It compares nothing else. So a copy or a repeat of a region strikes again, and whoever moves, shortens or transposes one part separates them. Without these fields nothing is joined, and songs without takes of notes sound as before.
- A release with `HOLD_TO`, which is a controller at zero, is one at an edge. It is left out if the other part goes on there. Otherwise it comes before a press that another region has at the same time. The recorder writes one where the next region begins on top of a region that goes on underneath. A join writes them, too.
- A split of a region cuts no note as long as both halves have one source. If one of them gets another source, by a join, a conversion or a recording, what is held over the split strikes again there, as with Merge. The renders of single regions strike the rest again, too.
- What comes over an edge is no attack, so quantize, humanize and the other timing tools leave it where it is. If the part before it is gone, because somebody has chosen another take there or moved the note, the rest is struck.
- **Apply MIDI Effects to Region** processes regions together over whose edge something is held, so only the real strike is transposed, repeated or given a random pitch. The result is cut at the edge again and keeps the IDs of the key that it comes from. An echo that sounds over the edge gets a new ID and a rest with velocity 0. If its own key is still held there, it takes the ID of that key, and its rest is struck like that of the key. If only one of the regions is selected, its notes keep their IDs at that edge. What nobody could join again there is refused if a key is held over the edge: steps, echoes, random notes, automated pitches, and two held keys on one pitch (`Editor::bake_windows`). If only a pedal or a wheel is held, steps are refused, and echoes end at the edge.
- **A part with velocity 0 makes no sound of its own.** It only lengthens the part before it. The recorder writes it if a key was let go a little late: the rest is at most a sixteenth long, and no longer than the key was down before the edge. So a hit just before the bar line is heard in the next region alone, too. Only a note with `HOLD_FROM` can have velocity 0. Playback does not judge by length or place, so no edit of a region makes a note fall silent or brings one back.
- Splitting a note makes a new attack: only the first piece keeps `HOLD_FROM`. A joined note has `HOLD_TO` of the one that ended last.
- Stretching a region stretches all its takes, also deleted ones, so that undo brings back a take that fits. A take whose recording was undone stays as it is, unless somebody has drawn into it since. If the change, its undo or its redo were larger than 4 MiB, Moss refuses and says that the folder has to be flattened first.
- A recording always brings sources and takes of its own into a region that was there before. What the region had is Take 1, also if it was empty: somebody else can be writing into that empty source at the same moment. Only a region that the recording itself creates is filled with the first pass.
- Undo and redo refuse if a later note or controller of somebody else could not be reached any more through any region or take. It does not matter which step created the source. Undo also refuses if somebody else has changed notes that came with the step itself, even if they went ahead [in steps of their own](recording.md#takes-of-notes).
- These folders have no comps. `Project::sections` gives one section for the whole region.

## Audio regions

`Editor` writes separate document values for the two fade curves, fade-out type, reverse and stretch ratio. The drag overlap mode stays in the local profile. Moves and cuts sync as one edit. `playback/track_renders.rs` appends bytes to the existing recipe only when the new settings are in use.

A recording that is added again begins where its first region began, so the count-in stays hidden. No field holds that place. `Editor::first_frame` reads it from the change that made the recording. Imported files and recordings that came with a template begin with their first frame.

## Channel strips and automation

| | |
| --- | --- |
| Track kinds | Instrument (`Instrument`), audio (`Audio`), bus (`Bus`) and the main track of a Folder Stack (`Folder`). Stereo Out has a fixed ID |
| Track | `OUTPUT` (absent means follow the default route), nestable `STACK`, `SHOWN` (visibility of ordinary buses and Stereo Out in the Tracks area, since buses in stacks and main tracks always have rows) and `IGNORES_AUTOMATION` |
| Send | A separate object with source track, destination, level, tap point and bypass state |
| Automation point | A separate object with parent track, send or plug-in slot, control or parameter, time, value and the bend of the line to the next point |
| Built-in effect parameter | A slot value with field number 1000 plus the parameter ID. Absence means the default |
| Region automation | A controller event in the region with plug-in identity, position, parameter number and the same bend |

Built-in instruments and effects run inside Moss. They need no installation and have no owner. Each parameter has its own project value in familiar units (Hz, dB, ms or %). Never change the number or meaning of a released parameter. Doing so changes the sound of old songs. The same applies to algorithms. If one changes how old settings sound, or an old Moss would play new settings in another way, it gets a new number in [algorithms.rs](../../../crates/project-model/src/playback/algorithms.rs), so that no Moss takes a rendered file of the other sound for its own. If a choice gets a new item, its stored number goes to the end, and `Parameter::at` or `Parameter::grown` gives it a place on curves that leaves the old items where they were: in Character of the Compressor, Digital is stored as 0 and stands at 0, Opto as 1 at 1, and VCA as 2 at a third. The later spaces of the Reverb stand right beside 0. `Parameter::fixed` marks a knob that takes no curve, because it changes the latency.

**There is one exception.** Since 0.2.15, the new Drums, Sampler, Compressor, Limiter, Gate, Reverb and Delay take the place of the old ones in every song, EQ and Gain do so only where they do something that 0.2.13 does not do in the same way, and a recipe carries a [number](rendering.md#what-collaborators-hear-rendered-audio) for each new sound. The rule holds for all other devices, and since that release for these again. What the MIDI effects do in another way [has a list of its own](../features/instruments-and-routing.md#older-songs-and-versions).

Since 0.2.15, Slicing cuts at the start of each attack, and stored Flex markers stay where they are. A recording that plays at another speed in Slicing therefore sounds a little different. A collaborator who plays the recording directly in 0.2.14 can still hear the beginnings of hits a few milliseconds early.

- **Bent lines.** `Field::LINE_BEND` (67) holds a number from −1 to 1 on the point or controller event where a line begins. Without it, or with any other value, the line is straight. After the share `x` of its time a line has covered `x(1 + c) / (1 + c(2x − 1))` of its way, with `c = 0.9 × bend`. Region fades have the same shape. For volume the way is the fader’s travel. Never change this shape after a release. Only `Curve` divides a line. The parts follow the same course, except that a volume below −96 dB counts as silence at the cut. Moss 0.2.10 and 0.2.11 keep the field, pass it on and play a straight line. Copies of tracks and independent copies of regions made there are straight. Tempo ramps use another field, see [How Moss stores tempo](#how-moss-stores-tempo).
- **The bands of the EQ.** Band `b` has the IDs from `100 × b` on, see `EqBand`. The Slope of a cut is stored as 0, 1 or 2 for 12, 24 or 48 dB/oct, as up to 0.2.13, and as 0.2, 0.4 or 1.4 for 6, 18 or 36. An older Moss rounds these to 12, 12 and 24. Up to 0.2.13, only the first four values of a band exist, and Band 1 and Band 8 are cuts whatever their Type is.
- `Device::Instrument` IDs 0, 1 and 2 mean Synth, Drums and Sampler respectively. Slots have no owner. Parameter IDs start at 2000. Curves use `Automated::Knob` on the track. Replacing the instrument and changing note permissions form one edit.
- ID 3 is the Wave Synth, which only a Moss started with `MOSS_WAVE_SYNTH=1` knows. Its knobs have the IDs from 4000. A pair of a source and a target has three values from 16384 on: `16384 + 1024 × source + 4 × target + part`. A modulation is assigned while its amount is stored or has a curve, also at 0. `Field::MACRO_NAMES` (117 to 120) holds the names of the macros. A knob back at its default is no longer stored. Every change of one of the three values writes all three (`Editor::put`), so two people who change the same pair at the same time get the values of one of them. One case can still end in a mixture: both have split the same region at the same place and changed that pair in one step, and one of them has gone on with the pair. If Moss puts that back, it writes only the values that differ.
- **Each menu of the Wave Synth is a list with room for later items.** Table has 128 positions and 40 items today, Play Mode 16 and 3. The stored number and a point of a curve count positions, so they mean the same in every version. `Session` tells `Editor` where the known items end (`Editor::set_knob_end`), and a value that somebody chooses stays below that. Points from a newer Moss keep theirs as long as nobody chooses another, also when they are moved, copied or cut. A Wave Synth with an item or ID that this Moss does not know stays silent and says so. It is not frozen or bounced. The older devices skip an ID they do not know. Drums and Sampler do both. An unknown ID from 2180 to 2999 or an unknown Sound silences the Drums, an unknown ID above 2040 the Sampler, and they skip any other.
- **A range never grows, and a default never changes.** A list says when it holds something newer, but a range does not: an older Moss plays a value beyond its end like the end. A point of a curve is a share of the range, so in a wider one it would mean another value. A knob that nobody has turned is not stored, so a new default would change old songs. A wider range is therefore a new knob with a new ID.
- **Knobs of the Drums.** `2100 + 5 × pad + k` are Tune, Decay, Tone, Level and Pan, as from the beginning. `2180` to `2187` belong to the whole kit. `2200 + 20 × pad + k` are the other 15 of a pad, from Sound to Choke, and the last 5 of each 20 stay free. `KNOBS` in `instruments/src/drums/parameters.rs` is the list, and `project-session/tests/catalog.txt` holds on to it. 0.2.14 and older keep the numbers that they do not know and play their own sounds with the first 80.
- **A preset writes every knob of its device**, and `set_pad` in `project-session/src/drums.rs` the 20 of one pad of the Drums. `write_as_a_whole` in `project-session/src/effects.rs` also writes a value that is there already, so of two people who load two presets at the same time, all hear one of the two. A knob that the preset has at its default goes from the song. `Loading` in `project-session/src/instrument_presets.rs` says for each device what belongs to a preset: for an Arpeggiator the drawn steps, for a Chord in the Mode Per Key the pitches, and for a Wave Synth the modulations and the names of the macros. Its modulations are too many for all of them. It writes those of the slot, of the preset and of every preset of ours. Only two presets that people have made themselves can end in a mixture, if one has a pair of a source and a target that no preset of ours has. Knobs that somebody wants elsewhere than the preset has them belong to it: `load_with` writes both in one step, also when the preset itself stands already. Root of the Transposer, the zones of a Sampler and the chords for single keys belong to the song.
- `project-session/src/wave_synth.rs` has one function for each step on a Wave Synth: `assign`, `unassign`, `draw_lfo` and `move_inside`. Two people who draw the same LFO at the same time get the points of both, because a new point takes a free number at random. The effects inside follow each other by their Place knobs. A move writes one of them, or all seven if there is no room left.
- **A built-in slot can remember a preset name.** `Field::PRESET` (121) holds the name for audio effects, MIDI effects and instruments. The sound still comes from the values stored in the slot. Older Moss keeps the field and does not write it, so after a load there the name is of an earlier sound. Moss therefore looks first at the knobs: a preset that is all there gives the name, see `preset_there` in `project-session/src/instrument_presets.rs`. A concurrent load from an older Moss can still mix knob values with the newer load.
- **Preset files are text.** `instruments/src/preset_text.rs` reads and writes them. Each device has its own profile folder under `Presets`, such as `Presets/Wave Synth` or `Presets/Reverb`. The `.mosspreset` filename gives the preset its name. `project-session/src/instrument_presets.rs` lists, saves and loads the files. Wave Synth's factory files are in `wave/presets/`, one per category.

  ```text
  moss preset 1
  device Wave Synth
  name My Growl
  category Bass
  macro 1 Brightness
  4102 35
  end
  ```

  The optional `good_for` line follows `category` and gives a short description of the preset’s use. A file with another device’s name belongs in that device’s folder. A Chord in the Mode Per Key has its pitches in the file (IDs 3100 to 3867). Any other Chord preset leaves those of the slot. An Arpeggiator has its drawn steps there (IDs 4032 to 4223). A line with a number has the ID of a knob and its value. Knobs at their default are left out, but not the amount of a modulation, because one of 0 is assigned, too. Never change this form or a default after a release. A newer Moss may add lines that an older one can do without: that one keeps them. A line that begins with a space or a tab belongs to the line before it. Behind a line that Moss does not know it is kept, whatever it says, and behind any other the file is refused. Empty lines mean nothing. For anything else, raise the number in the first line, and keep `end` as the last one. A file with an ID, an item or a number that this Moss does not know is listed, but neither loaded nor replaced. The same holds for one that Moss cannot open. The disk decides whether two names are the same, as for templates: many take “rock” for “Rock”, and an accent that is written in another way. One of ours is in the way in any upper and lower case, until a saved preset hides it. Loading finds the exact name first, and then one in other upper and lower case. It is one edit, which writes the name and everything that belongs to the preset. On a bus fed only by sends, Reverb and Delay load at Dry 0 and Wet 100, unless the preset itself has Dry 0. The zones of a Sampler and Transposer’s Root belong to the song, and no preset has them. All devices keep their curves. `favorites.txt` beside the folder has the stars, in the form of `plug-in-favorites.txt`.

  Each factory preset of the Wave Synth has four named macros that change what one hears, and answers to the mod wheel. In the same two bars of music all are equally loud, −18 LUFS. Other notes, the wheel and the macros move each of them away from that in its own way, and eight strong notes with everything turned up can go over 0 dBFS. In a bass, the sides are at least 14 dB softer than the middle below 120 Hz, but a macro such as Width changes that. `project-session/tests/wave_preset_sounds.rs` checks this. `cargo run --release -p moss-instruments --example wave_presets -- target/presets` writes a sound file of each and prints what it costs.
- Each `ZoneId` refers to a slot. Boundaries, velocities, root note and other zone settings merge as one value so concurrent trims cannot put the loop outside the zone. Key and velocity ranges include both ends. Frame ranges at 48 kHz exclude the right endpoint. `Files` retrieves samples by recording hash. Zones stay silent until their files arrive.
- **Each zone is a separate object.** It stores slot, file, root note, key and velocity ranges, start and end, loop start and end, crossfade length, reverse, volume, pan, fine tune and choke group. Concurrent changes to different zones both survive.
- Four more fields of a zone are written beside that value, because the value itself can never grow. `Field::LOOP_BOUNCE` (87) lets the loop run back and forth. `Field::LOOP_RELEASE` (88) says whether it goes on after the key is up. If it is absent, the zone comes from Moss 0.2.14 or older, and its loop keeps the length that it had there.
- **A round robin is a zone object without `Field::ZONE`.** `Field::TURN` (89) holds its settings and `Field::TURN_OF` (122) the zone that it takes turns with, which has the keys, velocities and choke group for all of them. It is silent while that zone is gone. `Project::zones` gives only first recordings, `Project::sounds` all of them. Older versions keep these objects and pass them on, but do not fetch their files.
- Global controls (mode, filter, envelopes, LFOs, velocity and polyphony) each have a slot value, just like built-in effects. The Sampler has the IDs 2000 to 2015 and 2040 since its beginning and 2041 to 2075 since 0.2.15. What a source does to a target is `7000 + 10 × source + target`. A later version may add IDs from 2041 on and items to its lists. A Moss that does not know them keeps the Sampler silent and says so.
- The slot’s `SIDE_CHAIN` stores a track ID. Deleting the track acts like None. Undo restores the connection.
- A bus stores the source track and output pair in `INPUT` and the instrument in `INPUT_SLOT`.

## Track stacks

- The main track of a Folder Stack has its own kind, `TrackKind::Folder`. It supports only name, color, order, volume, mute, automation and groups.
- A track’s `STACK` identifies its parent. The parent can be a Folder or any bus. A bus with children appears as a Summing Stack. A bus with neither children nor regions becomes an ordinary bus. When the parent disappears, children move up one level in their original order.
- `ORDER` compares only siblings. The Tracks area walks the tree from top to bottom, listing children immediately after their parent. Concurrent moves cannot break up a stack. A bus in a stack relationship always has a row.
- A track’s **default route** is the first Summing Stack bus going outward, or Stereo Out if none exists. An absent `OUTPUT` follows this route. Concurrent hierarchy changes, undoing moves and deleting buses all use the resulting hierarchy.
- `OUTPUT` stores an explicit choice, including Stereo Out inside a Summing Stack. Selecting the default clears the field. If the chosen bus disappears, the track follows the default until undo restores the bus. No Output keeps the output disconnected.
- Moss connects explicit outputs, sends, side chains and instrument output pairs first. It then connects default routes in internal track ID order. If a level would create a cycle, Moss tries the next level out and finally Stereo Out.
- Both the window and agents go through `Editor` and `Session`. Each operation takes one History row and one undo step. Use ⌘Z for manual edits and History for individual agent edits.
- Flattening a Folder Stack combines parent and child volume curves using all points from both. Below −20 dB, Moss interpolates by fader travel, so the sum in dB can curve. Where only one of the two moves, the new lines take over its bends. Where both move, they are straight. Moss adds points wherever sampling a segment shows an error over 0.01 dB, down to one tick. Between the samples the error can be a little larger. The fader floor limits very low levels.

### Regions on a main track

This is hidden for now. Set `MOSS_STACK_MIDI=1` to enable it for a trial.

- A MIDI region on the main track of a Summing Stack is stored once. Its `Placement` gives the main track as both `track` and `sound_from`. Every instrument track inside the stack, at any depth, plays it alongside its own regions. If the last subtrack leaves, the region stays visible and silent.
- `clips_on` gives what lies on a track. `played_on` gives what it plays, `played(id, track)` gives one region as that track plays it, and `all_played` gives each region once per player. `Project::players` finds the instruments in the stack. `Project::layers` holds the played regions by player, with `Clip::above` naming the main track they lie on. These are derived from the song.
- Plug-in curves are kept and rest while the region lies on the main track. They work again when the region lies on an instrument track. A knob stays where an earlier region of the instrument track has left it, as it would under a copy, and the files for others have it there, too. MIDI controllers, such as the pedal and pitch bend, reach every player.
- A file with the same recipe is right for every player. Any other older file may stand in only on the track where its instrument is or was. `Project::removed` derives the former track from the deleted slot’s `STRIP`. A template keeps each player’s files and the deleted slots needed to find them.
- Everyone may add, edit and delete regions on the main track. Everyone may edit their notes even if an alias lies on a friend’s track.
- Flatten gives the regions to the players below, even when the bus stays. Tracks with instruments of Moss keep aliases of the original notes. If there are none, the person who flattens gets the aliases on their tracks. Each other owner’s tracks share a copy. If an instrument of another owner, or one of Moss, also plays the original notes elsewhere, one would lock them for the other, so the tracks get copies. A track that already plays the other half of a split region gets the original notes, so a held note stays one. Loops set to end at the next region get fixed ends. Flatten is refused when nobody plays the regions. A note added at the same time as Flatten stays in the aliases and is missing from the copies. Nobody is told.
- A frozen player’s file includes regions from above. Local edits that would change it, including moving it out inside a folder, are refused until it is unfrozen. A friend’s edit that changes the freeze key makes the track play live.

## Channel strip groups

- Each group is a `Birth::Group` with the common name and color fields. Switches occupy fields 100 through 116 and merge independently. Volume, mute and region selection default to on. Write `Value::Flag(false)` explicitly to turn them off.
- Each member has a separate `Birth::Membership`. Concatenate the group and track IDs as two little-endian 128-bit values. The first 16 bytes of their SHA-256 digest form the membership ID. Deleting the group or track hides the relationship. Undo reveals it again.

[The window and Session](architecture.md#selection-and-linked-controls) handle temporary links. [Multitrack recording](recording.md#linking-multitrack-recordings) also checks timing and recording origin to identify regions from one performance.

## How Moss stores tempo

- Every object has a stable ID. Outside `project-model` use IDs instead of indexes. Time uses integer ticks (15360 per quarter note, displayed as 960 as in Logic Pro) to avoid differences from floating-point rounding.
- Time signatures only determine bar lines. `Bars` computes them. Changing a time signature leaves content in place.
- Project `Field::BPM` stores the initial tempo. Tempo changes are automation points at `Automated::Tempo` with values in BPM. They use the existing `add_points`, `change_points`, `move_points`, `delete_points`, copy, paste, undo and sharing operations. Agents learn one interface.
- At a shared position the tempo point with the greatest ID wins. `TempoMap` precomputes cumulative frame counts at 48 kHz and uses binary search in both directions.
- Point field 65 (`Field::BEND`) controls the transition. With no value the tempo holds and jumps at the next point. A value from −1 to 1 gives a ramp to the next point. Zero gives a straight line.
- Internally ramps use small steps, one per sixteenth note, as in Logic Pro. **Tempo is always piecewise constant.** Conversion takes only addition, subtraction, multiplication and division. Two Macs get identical numbers. Avoid functions such as `ln` and `powf` whose results can vary across system versions.
- Points at or before position 0 do not count. `BPM` determines the initial tempo. `set_bpm` changes that tempo. `set_tempo_at(tick, bpm)` changes the tempo in effect at the specified position.

`Project::bpm()` returns only the initial tempo. `Project::tempo()` returns the `TempoMap`. Constant-tempo projects keep their original recipes so opening one avoids a full recomputation.

| Conversion | Result |
| --- | --- |
| `frames_at(tick)`, `tick_at(frames)` | Convert between ticks and frames from zero. Positions before zero are negative. Both sides use `f64` |
| `bpm_at(tick)` | BPM at that position |
| `steady(start, end)` | Returns `Some(bpm)` only for a constant tempo throughout the range |
| `from(start, end)` | Extracts a tempo map with `start` as zero |

## Arrangement sections and markers

- Markers use `Birth::Marker { tick, author }`. Moves write `START`. Markers sort by time and then ID. `NAME` holds the name. Blank names display as “Marker 1”, “Marker 2” and so on in current order, counting named markers too.
- Sections use `Birth::SongSection { length }`. `RIGHT` and `LEFT` store edge offsets from their initial positions. Length equals initial length plus `RIGHT` minus `LEFT`. `NAME` and `ORDER` hold name and order.
- `COLOUR` stores `0xRRGGBB`. Copies and splits retain it.
- Moves, copies and removals share `rearrange`. It lists original time ranges in their new order and appends everything after the sections. Ranges include their left edge. The right edge belongs to the next range. Ranges that stay adjacent merge before cutting. Dropping in place creates no History entry. Multiple selections insert in song order.
- Both sides of a cut share a source. A loop split mid-pass finishes that pass before resuming full repeats. A recording with Follow Tempo off uses the old tempo map to locate the cut and plays from that cut at the new position. If the cut falls between source ticks, Moss stores the frame difference separately.
- A tempo change inside a loop preserves the beat spacing between repeats. For a fade crossing a cut, Moss records elapsed milliseconds. Copies work like Option-dragging regions. Notes and comps can change independently. Matching recipes reuse the original render.
- Track automation adds points at the join as needed. The left side ends at the value just before its cut. The right side starts at the value at its cut. Both points share a tick so a jump stays a jump. Empty curves stay empty. Instrument parameter curves stay in the source.
- A tempo ramp moved whole retains editable curvature. A split ramp or one whose start moves to zero becomes points at the steps of `TempoMap`. `BPM` stores the tempo at zero. Time signatures, key signatures, markers and chords travel with sections. A chord crossing a cut splits in two.
- One undo reverses the whole operation. Concurrent additions stay at their original times. For concurrent moves of one region, the later placement by change ID wins. When sharing, wrap the operation in `Editor::group_within(moss_sharing::MAX_CHANGE, …)` to roll back the whole step if the change or its undo is too large.

### Global track operations

| Operation | Purpose |
| --- | --- |
| `set_bpm(bpm)`, `set_tempo_at(tick, bpm)`, `set_tempo_of(id, bpm)` | Set the initial tempo, the tempo in effect at a position or a specific tempo point |
| `add_tempo_point(tick, bpm)` | Update an existing point or add one. Split a ramp to pass through the point. With `None` for `bpm`, use the existing tempo there |
| `clear_tempo_from(tick)` | Remove tempo changes from here on. Preserve the sound before this point |
| `add_points(Automated::Tempo, …)` and related methods | Add, change, move and delete tempo points |
| `bend_points(of, ids, bend)`, `bend_tempo_start(bend)` | Choose a ramp or jump. The second method handles the initial tempo |
| `write_tempo(changes)` | Replace points in a range with time, BPM and ramp at each position in one operation. Zero means initial tempo. `write_automation` rejects tempo and refers callers here |
| `Project::tempo_points()`, `tempo_point_at(tick)` | Read tempo points including the initial tempo |
| `Project::markers()`, `Project::song_sections()` | Read markers and sections in time order |
| `add_marker(tick, name)`, `rename_marker(id, name)`, `move_markers(ids, by)`, `delete_markers(ids)` | Edit markers. Moves take a signed tick offset |
| `colour_markers(ids, colour)`, `colour_song_sections(ids, colour)` | Set color. `None` means default |
| `add_song_section(name, length)`, `rename_song_section(id, name)` | Append a section or rename one |
| `resize_song_section(id, length)`, `split_song_section(id, at)` | Change length or split at a song tick and return the right half’s ID |
| `move_song_sections(ids, before)`, `copy_song_sections(ids, before)` | Insert sections and contents before the specified section or at the end for `None`. Copy returns new section IDs |
| `Project::song_section_has_content(id)` | Check for an overlapping region on any track |
| `clear_song_sections(ids)`, `remove_song_sections(ids)` | Clear regions or remove the whole time span |
| `Project::keys()`, `set_key(at, key, transposes)`, `move_key(from, to)` | Read, add, change, delete and move key signatures |
| `Project::chords()`, `chord_at(tick)` | Read chords in time order |
| `add_chord(at, length, chord)`, `set_chord(id, chord)` | Add or change a chord. `None` gives it one bar at most, stopping at the next chord |
| `move_chords(ids, by)`, `copy_chords(ids, by)`, `resize_chord(id, start, end)`, `delete_chords(ids)` | Move, copy, drag edges and delete |
| `move_and_resize_chord(id, start, length)` | Change position and length together. Cover only the final destination |
| `write_chords(range, chords)` | Replace chords across a range in one operation |

## Key signatures

- `KeySignature { fifths, is_minor }` spans seven flats to seven sharps in major or minor. Position 0 always has a key signature. The window shows C major if nobody set one. You can change it but cannot delete it.
- **An unspecified key differs from an explicit C major.** `Keys::at` gives the display key. `Keys::chosen_at` returns an explicit choice or `None`. Agents, pitch correction and MIDI export use the latter.
- When an unkeyed section moves after a keyed section, Moss writes “no key from here” at its start (`Flag(false)` in `Field::KEY_SIGNATURE`). The preceding key stops there.
- As with time signatures, time determines the object ID. Key signatures use a separate field, `Field::KEY_SIGNATURE`, on the same ID (`ObjectId::signature_at`). Concurrent changes at one position use the later write and History flags the conflict. Time and key signatures can change independently at any position. Older Moss versions pass this field through unchanged.
- MIDI file import and export include key signatures (meta event 0x59).

## Chords

- `Chord { root, kind, extensions, bass }` preserves spelling (C♯ differs from D♭). `Chord::parse` reads Logic Pro notation and common forms such as `maj7`, `M7`, `Δ`, `-7`, `ø`, `°7`, `♭` and `♯`. `Display` uses one canonical spelling that parses back to the same chord.
- `Chord::pitch_classes()` returns the chord tones. `Chord::of_pitches` finds the name of pitches that belong to one of the usual chords.
- Each chord starts as a separate `Birth::Chord { start, length, chord, author }`. Its origin `START` begins at `start`. Edge offsets `LEFT` and `RIGHT` begin at 0 and `length`.
- `LEFT` can be negative. Adding each offset to the origin gives start and end. Only the part within the song appears. If the edges meet or cross, the chord disappears. Gaps between chords are valid.
- Moving writes only `START`. Dragging an edge writes only that edge. Editing the symbol writes only `CHORD`. Concurrent edits to opposite ends both count, as do a move and a trim. Rewriting a sequence reuses IDs and skips writes for chords whose position, length and symbol stay the same.
- Concurrent writes can still overlap. `refresh_chords` sorts by start and limits each chord to the next start without writing back. Only moving the next chord away to leave a gap commits the previous chord’s right edge. At identical starts the newer chord shows and the other hides. Moving, changing the start of or deleting the visible chord also removes the hidden chord. Editing the symbol leaves it hidden.
- If one step creates a chord and moves or trims an existing one, a later move or trim of that existing chord by another person blocks undo and redo of the step. Undo also fails if a restored chord would cover or shorten one someone else added later. Symbol edits alone do not interfere.

## Flex markers and notes

- **A flex marker** records two frame numbers. One identifies the frame in the file. The other identifies the frame that would play at that moment without Flex. Audio between markers stretches or shrinks proportionally. Untouched sections still play sample for sample. Markers belong to the audio source. Moss derives `FlexMap` from the document and filters out markers that cross or coincide after a merge. Regions, waveforms, editors and renders all use that map for conversions. Keep the calculation in one place.
- The track stores the algorithm. If several regions share a source, editing markers first copies the source while keeping the file shared. Regions using the same take in one folder change together. Concurrent edits keep compatible markers in file order. If Follow Tempo is off, the first marker turns it on only when the project tempo matches the recording throughout the region. This keeps the sound unchanged.
- **Flex Pitch** writes only edited notes to the document. Each computer analyzes unedited notes locally. The recording ID and start frame determine the row ID. Initial values include the range and original pitch. Six adjustments merge independently. Splits and joins preserve boundaries even without tuning. At each boundary `Project::pitch_notes` gives priority to the saved note with the latest start.

| | |
| --- | --- |
| `from`, `to` | Start and end in file frames. Splits and joins update these |
| `heard` | Detected pitch in cents (key 60 = 6000). Fixed at creation |
| `shift` | Pitch offset in cents, ±2400 |
| `drift_in`, `drift_out` | Additional offset at each end in cents, tapering toward the middle, ±1200 |
| `vibrato` | Percentage. 100 keeps the original depth (1×), 0 removes it and 400 is the maximum (4×) |
| `gain` | Tenths of a dB, −600 to +120 (−60 to +12 dB) |
| `formant` | Formant shift in cents, ±1200. Zero preserves timbre |

- Each setting has its own field. The recording and `from` determine the ID. If one person edits pitch and the other edits gain on the same note, both changes survive.
- **Split** creates two rows. The left keeps only the initial drift and the right only the final drift. **Join** extends the first note’s row, keeps its settings and deletes the other rows. It can cross a breath but cannot skip another note. **Reset** deletes the row to reveal the analyzed note again.
- If overlapping edits mean that deleting a row would reveal another correction underneath, Moss writes settings for the original sound instead. If an edit covers the middle of a note, the exposed start and end become separate notes. Editing the start leaves the end alone. Drift stays only at the original outer edges.
- Moving a note also places markers at both ends of the preceding and following notes. A marker that anchors only a note end has `PITCH_END`. It does not count as an onset, take a number in `read flex` or snap to the grid. After onsets move, note ends keep their relative positions between adjacent onsets. Moss removes them only if they no longer fit.
- A note ending exactly at the next note’s start counts as one onset. Copies of recordings and transfers to other microphone tracks retain this distinction. Older projects treat markers without the field as regular markers. The next note move on that recording fills in the field from detected notes.
- If any microphone linked by Quantize Locked uses Flex Pitch, quantizing, swing, humanize, groove and alignment put the whole group in Flex Pitch, including tracks that used another mode. Pitch corrections elsewhere remain audible.
- Flex Pitch uses mode 3. Older versions play it as Polyphonic. Switching away keeps corrections but suspends them.
- The first independent edit of a tail exposed by an overlap retains its current values. Horizontal drags write flex markers. They skip endpoints outside the trim range.

### Flex Pitch operations

| Operation | Purpose |
| --- | --- |
| `Session::pitches(file)` | Read notes (start, end, pitch and deviation in cents) and the pitch curve |
| `Editor::tune_notes(clip, notes, edit)` | Transpose, fine-tune or adjust vibrato, drift at either end, gain and formant |
| `Editor::restore_pitch(clip, notes)` | Paste corrections and splits into a new recording, including those outside the trim range. Flex can be off on the destination track |
| `Editor::move_pitch_notes(clip, notes, all, left, right)` | Move or stretch selected notes using left and right offsets in audible frames and the full note list |
| `Editor::correct_pitch(clip, notes, scale, strength)` | Move toward the nearest semitone or scale tone |
| `Editor::split_pitch_note`, `join_pitch_notes`, `reset_pitch` | Split, join or reset |
| `Editor::notes_from_audio(clip, notes, optional_instrument_track)` | Write notes from the recording into a MIDI region |

- Edits require explicit regions and notes. Each operation takes one History row.
- If multiple recordings use the same file, read a specific recording with `Session::pitches_for(source)`. It does not start the analysis. Unless the track uses Flex Pitch, call `Session::pitches(file)` first. Both return `None` until the analysis is ready. Pass `Editor` a `PitchNote` with file frames `from` and `to` and pitch `heard` in cents.
- Set only the fields you want to change in `PitchEdit`. Vibrato uses percent, gain uses 0.1 dB and the other fields use cents. For relative transposition of a group, use `Editor::shift_pitch(clip, notes, cents)`.
- Pass region ID lists to `Editor::set_region_transpose` (±24 semitones) and `Editor::set_region_fine_tune` (±100 cents).

## Templates

A template is an ordinary project folder in `Templates/` of the profile. Its folder has its name. `template.rs` in the project model writes it, and `templates.rs` in the project session finds, renames and opens them.

- **Save as Template** takes a `Snapshot` on the main thread and writes it on a worker, and the window shows “Saving template…”. If you close the project while it writes, the template can still read the files it needs, including an untitled project’s temporary media. **New from Template** reads a snapshot from the template and writes it into the new project.
- If opening the new project fails after Moss writes it to its final folder, Moss reports the error and leaves the project on disk. Another copy of Moss may already have it open.
- A snapshot is not a copy of `changes.log`. It gathers what the project shows and plays, object by object, and writes the values as one or a few changes of `ChangeKind::Automatic`, which nobody can undo. Each part stays below the size that a sharing server accepts. The values are the same as in every other change, and `Change::finish` gives each change the lowest format that it needs. So an older Moss reads a template whenever it can read the song. Moss 0.2.10 reads all of them.
- `files/` gets only the files that the snapshot refers to. The disk shares their contents with the original where it can.
- **What remains besides visible content:** the window with its zoom, the input channels of the tracks, and for deleted tracks, takes and comps only that there was one, because colors and default names count them. Object IDs stay. They are random, and other objects and the names of renders are made from them. The settings files of plug-ins are copied as the plug-ins wrote them.
- **What goes:** older values, times and sessions of changes, labels, people, agents, marks in History, deleted objects, unused recordings and renders, the invitation and everything about a server. An unknown person owns a template. In a new project its place goes to the person who begins it. Their own plug-ins stay their own. Those of others belong to nobody, so nobody has to use Take Over.
- **Sharing.** Neither the folder nor an object identifies a shared project, only the random number in its invitation. A template has none, so two projects from one template get different ones, also on one server. Their changes have IDs of their own, too.
- **Crashes and errors.** A template is written as `.moss-unfinished-…` next to its place and gets its name when Moss has written all of it. When it replaces another, both exchange their names. Only what was there and locked at the beginning can be replaced: if something else has taken the name meanwhile, that stays and the save fails. The list skips what begins with a period, and the next save in that folder removes it. Moss deletes recordings before the log, because it finds the remains by their log. Where a disk cannot exchange names, as on Linux and Windows, Moss renames three times. A crash exactly between them leaves the old template as `.moss-aside-…`, with the time and its name. After a minute, the next look at the list or the next save gives it its name back (`bring_back`), or removes it if the new one is there. Before the new one gets its name, the disk has confirmed its audio files, their names and `changes.log`, so a power cut right after a save cannot damage them. If the disk refuses, the save fails and the old one stays.
- **Several at a time.** A template that is open as a project is locked, so nobody can replace, rename or remove it, or begin from it in another Moss. Within one Moss, saving, renaming and beginning wait until the same template is free. When a copy gets its turn to write, it is skipped if a newer copy has been chosen (`TemplateCopy::choose`). Moss confirms only a copy it wrote.
- **Files of the others.** A copy waits only for the files that sharing was getting when it was made. Sharing goes on getting them, also when the song stops needing them. After half a minute without progress on those files, Moss asks whether to keep waiting, save without them or cancel. The snapshot can also refer to files that sharing does not get, such as the renders of takes that nobody plays. If sharing can no longer fetch files for this copy, the save fails with a message (`Session::can_complete`).
- **The open project** stays open while a worker locks and reads the template and checks the files it will copy. Moss keeps the lock through the copy. If the template is itself the open project, Moss keeps that project's lock and reads its final edits and recordings after closing it.
- If a newer Moss has added objects that this one does not know, it saves no template and begins nothing from one, because it could not say what is missing.

## Concurrent editing and undo

### Why Moss implements its own CRDT

The document is a flat table, `(object ID, field) → value`. Each value carries a timestamp. The later one wins. Session IDs break ties. Opening a project generates a random session ID and records the author alongside it, so even one person on two computers gets a consistent order. The objects of a recording get a [session number of their own](recording.md#until-the-disk-has-the-take). This simple CRDT is a last-writer-wins map (LWW-Map).

Moss implements this table itself without Loro, Automerge or Yrs.

- We need only a table. The most complex features of those libraries handle collaborative text and movable lists.
- Undo, permissions and identifying the last editor all need timestamps. Our format exposes them directly.
- We also had concerns about library version changes, snapshot compatibility and undo overwriting other people’s work.

A prototype of about 170 lines [Measured] converged in all 2,000 randomized four-person sessions, including long offline periods, out-of-order delivery and duplicates. Deliberately breaking the merge rule made the tests fail. Merging 100,000 notes (300,000 values) took 55–62 ms. Compact encoding took 3.3 MB.

The cost is implementing storage and sync ourselves. Moss uses no snapshots or compression. Opening a project reads the entire change log, which History needs anyway. Reading and merging one million values took about 0.2 seconds [Measured]. Watch for out-of-order delivery, duplicates on reconnect and version upgrades.

### When two people edit at once

If you have already received a collaborator’s move into a stack, undoing stack creation tells you who moved which track.

| A and B act at the same time | Result |
| --- | --- |
| Drag one region to different places | The later placement wins. A single placement value prevents a combination neither chose. Moss tells the other person |
| Set the same volume, send level, pan, gain, mute, name or tempo | The later value wins. Moss tells the other person, and History flags both |
| Set anything else, such as a fade or the velocity of a note | The later value wins. History flags both |
| One drags a region and the other moves its section slightly later | The region goes with its section. Moss tells the one who dragged it |
| Trim opposite ends | Both trims survive |
| Drag and change gain | Both edits survive |
| Delete and edit | Deletion wins. Undoing it reveals the edit |
| A deletes a track and B adds a region to it | The region hides with the track and returns when the track returns |
| Split one region at different places | Both cuts survive. The computer that made the later cut repeats it on the remaining part to avoid overlaps. For an agent, Moss takes back the cut and alerts the agent because it still has the old region ID |
| A splits or joins regions (a section move can also split them). B moves a whole region, trims it or changes gain, fades or looping | Both edits survive. B’s changes apply to the resulting parts as if A had cut afterward. Parts move together. Trims and fades land on the appropriate parts. B’s computer supplies the edits as B’s step |
| Cut while the other person moves a section or drags the region away | Both survive. If they cannot merge, Moss repeats a human editor’s cut at the music’s current position |
| Split the same region or note at the same point, join the same regions or flatten the same take folder | Both computers derive the same ID, so the result appears once. It stays until both people undo. Later moves, trims, gain edits or deletions still count. A late duplicate writes only the initial state and cannot reset those changes. If joining needs a new recording, the first to reach the server stands |
| Both copy the same region | Both copies stay, as intended |
| Both rearrange sections by moving, removing or copying | The first change to reach the server stands. The later one is taken back as described below |
| One joins regions while the other joins one of them elsewhere or splits it | The same rule applies |
| One flattens a take folder while the other chooses a take, edits a comp or joins the folder to its other split half | The same rule applies. Subsequent edits to the new comp go back with it |
| A joins two regions and B adds, deletes or moves notes or edits velocity or controllers in one | Both survive. Joining copies notes into a new region. B’s computer reapplies B’s edit there as B’s step and follows further joins or splits by A. A join above 4 MiB goes out [in several steps](recording.md#takes-of-notes). Then B’s edit stays behind in the old region, which is deleted, and Moss tells B. Moss says nothing if B only deleted something, which is still there in the joined region |
| Both join the same regions, then each edits notes or records MIDI into the result | One new region contains both sets of notes. If one person undoes the join, the region uses the other person’s copied notes and carries new notes along. Different spacing makes the joins distinct, and so do other ends of a single looped region or its passes, so the later one goes back. This can happen after a move or trim or when only one person knows an intervening section was removed |
| A joins two regions or the loops of one, and B changes the gain, position, length or loop of one or deletes it | The join stands. B’s change drops out of the song and Moss tells B. If B moved all the joined regions by the same distance, the result moves too |
| A converts an alias to an independent copy while B edits its notes | The copy contains the notes from before B’s edit. Moss tells B |
| One rearranges sections while the other adds something later in the song, including markers, chords or time or key signatures, or records there | Both survive. The addition stays put. Moss tells the contributor which section now contains it. A performer sees the notice after recording |
| One rearranges sections and the other edits an existing chord in a section | When the section moves, the edited chord goes with it. If the section disappears, Moss tells the chord editor that the change did not survive |
| Both edit the same bar’s key or time signature | The later edit wins. Moss tells the other person, and History flags both |
| One edits a key or time signature and the other moves a different section there slightly later | The incoming section supplies its signature. Moss tells the earlier editor that their change has no effect. Undoing the arrangement change restores it |
| One changes the key inside a section and the other moves another section after it | The key applies until the next key signature, including the incoming section if it has no key of its own. Neither person gets a notice. Doing so would require extra signature writes or many notifications on every move |
| Both add chords at the same place | Both remain in the document. Each lasts only until the next starts. At equal starts the newer chord appears |
| One trims or deletes a region, deletes a track or joins regions while the other records into them | The recording survives. Moss restores deleted items and reverses joins. If no part shows it after a split or a take-back removes its region, it gets a region of its own and Moss tells the performer. An alias elsewhere counts as showing the recording. Moss never deletes the region it made. If someone undoes the edit that hid the recording, both regions play it until someone deletes one. A later deletion or join by the performer or someone who has received the recording stands |
| Write automation for the same control or tempo | Separate ranges both survive. For overlapping or touching ranges the first to reach the server wins. Deletes and pastes count as writes. Individual drags of different points both survive |
| Bounce the same material or make two connections that together form a feedback loop | The first to reach the server stands. Moss takes back the entire later step. A track, its regions and its enclosing Summing Stack count as the same material |
| Connect the same instrument output pair | The first connection wins. The other bus stays empty |
| Record onto one region | Both takes stay. The last to finish plays. First swipes create separate comps. Strokes on an existing comp merge |
| Edit pitch and gain of one note or edit different sample zones | Both edits survive |
| Put two stacks inside each other | Moss breaks one link using the output cycle rule |

**Timestamps** combine server-corrected time with a counter and never fall below the highest time seen. Offline, Moss uses the [last correction](sharing.md#changes-and-files). An inaccurate clock affects which change wins. All copies still converge.

**There is always a later time.** `Clock::see` follows a change only if a clock can show its time or people can have counted to it from there. It remembers the others and follows them once it has come close by itself. So it does not matter in which order changes arrive. What such a change has written stays, in every copy. Moss makes no write that would lose against it, so what Moss does by itself, such as writing down the ends of loops, does not fill the history. Nobody can begin an alternative inside one that has such a time, because each one has to be later than the one in which it begins.

**View repairs never write back to the document.** A merged document can contain inconsistencies, such as a region on a deleted track. The arrangement view handles these with fixed rules and leaves the document alone. An early openDAW approach let each client roll back independently. Copies silently diverged. A later prototype used rules that depend only on the final document [Source].

**Whoever loses a value is told by their own computer.** It has both edits as soon as the other one arrives, whichever the server got first, and compares them after everything else has been taken back or made again ([overwritten.rs](../../../crates/project-model/src/conflicts/overwritten.rs)). Only what the notice can say with both values is told: where a region lies, volume, send level, pan, gain, mute, names, key and time signatures, and the tempo of the song. For all else, a notice could only say that something is different, and it is hard to tell from a step which of its values its author has chosen. The notice names one value and counts the others, and one step makes one notice. Nobody is told about a value that they have undone themselves, that is the same, that somebody had seen and changed before, or that only came along: the half of a region and a joined one have copies of its values, and a section takes places, signatures and the tempo along. An undo is a choice, too, if the other person had seen what it undoes, and with any other undo the value from before counts again. An undo by somebody else can bring a value back in the same way.

**The place of a region is followed back to whoever has chosen it.** Many edits write it once more. Trimming a recording ties it to the timeline there, and when somebody else has moved it, Moss moves it along. Reverse, Stretch, Follow Tempo, Flex and undoing a trim say the place anew. So the notice names the drag because of which a region lies where it does, and the drag that is lost, whatever both have done afterwards.

**What is not told rightly yet:**

- A region lies elsewhere because several drags or trims of a recording were not put together rightly. Nobody is told.
- Both drag the same recording with X-Fade. Moss takes such a drag for a trim, so the region can end up where neither has put it, and nobody is told.
- Among three people, somebody splits a region that others change. Whoever loses can get the same notice twice, the second time for the other half. And nobody is told about a change of the half if Moss copies a change of the whole region onto it afterwards.
- Undoing a trim counts as a drag if the region has another speed or direction now, or the song another tempo. Undo, redo and undo again counts as a new choice, although nothing is different. Then somebody is told who has lost nothing.
- Among three people, somebody knowingly replaces a value, either with one that its author had before, or with one that is older and never counts. The first does not end the author's choice, so a later edit by a third person gives a false notice. The second does end it, so no notice comes.
- An agent drags a region and does something else in the same step, the drag has lost to an undo, and then that step is undone. The next drag by somebody else can give a false notice.
- The winner has also cut, joined or rearranged something, and that is taken back. As long as it is there, it hides the value, and afterwards the value counts as looked at.

**Use Mine is a new edit.** `EditConflict::lost` holds each lost value and the one that replaced it. `Editor::use_mine` ([use_mine.rs](../../../crates/project-model/src/conflicts/use_mine.rs)) writes them again as one step with the usual methods, so frozen tracks and other people’s plug-ins refuse as always. It works only while the values that replaced them are still there, which `Editor::is_replaced` says for the button in each frame. The region goes to the lost place as it is trimmed, stretched and turned round now. `lost` is empty if the notice counts a value that cannot come back this way, because the button would do less than the text says. A closed alternative and an edit of an agent get no button. An agent that wants its value back sets it itself.

### Taking back and reapplying edits

**When two changes cannot merge, the author’s computer takes back the later one.** Two section moves cannot merge field by field. Forcing them together can separate music from its section or play it twice. Moss uses these rules.

1. The first change to reach the server stands. All computers see that order.
2. Only the later author’s computer takes back the later change. A take-back is an ordinary new group of changes in History (“Take Back …”), like undo. The log alone still determines every copy, so copies cannot diverge. Dependent changes go back with it.
3. The take-back timestamp falls immediately after the original change. It overrides that change without overwriting later work by others. If Moss takes back an undo, it carries notes the author edited in the restored region after undo into the joined region. It tells the author if that fails. It also fills in missing notes in copies others made between the undo and the take-back.

   Moss saves take-backs immediately like any change. After a crash it can see which ones already ran, so it neither repeats nor misses them.
4. If someone else has already built on the change, both edits stand (“Keep …”). Moss tells both people what to check.
5. Moss never takes back recordings.
6. A notice tells the author who did what at the same time and what happened to their step. Agents also receive notice about their own steps.
7. Where possible, the author’s computer reapplies cuts, note edits and changes to regions someone else split or joined. It makes an ordinary edit on the current regions. Humans need no notice because no action is necessary. Agents remember note IDs, so Moss tells them when IDs change. If reapplication fails, for example because both edited the same note, Moss leaves things alone and tells the author.

Versions 0.2.3 and earlier never initiate a take-back but understand one from a newer version. If the older client’s change arrives later, it stays. The newer version tells the first editor what to check.

Opening a project decides nothing again. Moss judges two crossed edits when both have just arrived. What people do later can change how the two look: a region that somebody has deleted since then, knowing the join, would look as if the crossing had deleted it. So `changes.log` says how far this computer has looked, and the next start goes on from there. A project that Moss 0.2.13 or older has settled says less. When Moss opens it for the first time after that, it can still, rarely, take back or keep an old edit, or tell something late.

Until an author’s computer has decided, the others work out whether it will take its step back. If so, they do not reapply their person’s edits in it, because those would go with it. If the step stays after all, they do so then. `changes.log` says what they expect, in [record 7](#how-they-are-stored). Versions up to 0.2.13 do not write that down and forget it when a project or an alternative is opened. Then a note, a bend or a deletion can be missing in a joined region, with a general notice or none. If such a version has worked on a project, Moss works out once what it has not written down, from the steps, as if each had come alone.

An author who never opens the project again decides nothing. The step stays in the song then, and the others go on expecting it to go. If two people work in such a joined region at the same moment, an edit can be missing without a notice. When the author opens the project again, it usually comes back, but not always.

While a project is open, Moss takes two starts of Moss by one person for two people. So it can wait for a step to be taken back that its author keeps. If that person works on, still in the start of Moss that made the step, Moss sees that the step stays and puts back what it has hidden. When the project is opened again, Moss no longer waits. But it still puts nothing back before that person has worked on, now after any start: it cannot tell a new start from a second computer, which may still take the step back. Work where the older of the two steps was made does not count: then there are two computers, and that one has nothing to take back. Once Moss has been started again on that one, this cannot be told any more. Then both steps can stay, and what is in both is heard twice. If that person does nothing more in the song, a note that the step has hidden stays hidden.

When a computer repeats an edit by itself, its author still knew only what they knew the first time. For example, A records into a region and splits it while B trims that part off. By the time B’s computer repeats the trim on the parts, it has received the recording, but B had not heard it. So the recording gets a region of its own and Moss tells A. If B had received the recording before trimming it away, it stays hidden. It also stays hidden if it had already got a region of its own that someone then deleted, or if someone who had received it had hidden it before.

The repeated step stores which edit each of its values comes from. B’s computer writes this and A’s computer reads it, so both need a version newer than 0.2.8. With 0.2.8 on either side, the recording can still fall silent without a notice. Drawing out the edge of the region brings it back.

Some rare faults remain, as in 0.2.8. If A splits a region, deletes the second part and records a new ending while B trims the end, the ending can fall silent without a notice. A recording that its performer has trimmed away comes back, with a notice, if someone else splits the region at the same moment. One fault has an ignored test. In about one in 110,000 random songs edited by three people, and one in 300,000 edited by two, a region ends up in another section, a note plays twice or an added note disappears (`still_in_another_section_or_twice`). Everyone still gets the same song.

### Undo and history

- Ordinary undo applies only to your own operations and handles each group as a whole. Moss refuses if someone later changes, moves or deletes an affected value or any region the step split or created. It also refuses if a surviving region needs a track, source, take or comp the step created, or if a region would return to a track that has been deleted since. Moss explains who changed what.

  Redo uses the same checks. Redoing a join restores only the notes copied at the time, so new notes from someone else after undo block redo. If you press ⌘Z again and the same step is still blocked in this alternative, Moss leaves it in place and tries to undo your preceding step. Moss remembers the skip when you reopen the project or return to the alternative. A partial reversal could lose audio. If A splits a region and B trims the first half, a partial undo by A could remove the second half from the song.
- Undoing a deletion puts the object where it would be today if it had stayed in the song. It follows its section to the same relative position. A step that has been undone since, or an undo that has been redone, does not move it, unless somebody has moved sections in between. If the section is gone, it returns to the original time and the window explains why. Key and time signatures stay at their original times, also with an explanation.
- If both people delete the same region, note, plug-in or send, both must undo to bring it back. Undoing creation counts as deletion. An undo or redo that Moss takes back counts as if it never happened.
- Someone else may use an object just as its creator undoes creation, for example by sending to a bus, turning a knob or adding a sample zone. Moss tells that person. Redo restores both people’s work.
- Alongside its timestamp each value records **which operation originally wrote it**. Without that information, the first of two consecutive undos changes the timestamp and the second mistakes it for someone else’s edit. This happened in the prototype.
- Use History to undo static mixer volume, pan, mute and plug-in changes, including adding or removing plug-ins. ⌘Z does undo Take Over and sample changes in Sampler. It also undoes instrument replacement if either instrument is built in.
- The person who approved an agent can undo its step in History together with their own later changes that depend on it. Other members’ work stays protected. When the agent itself undoes, it must also protect later edits by the person who approved it. For one step, `partly: true` undoes only independent parts and lists what stays in `left_out`. `actions` undoes only the chosen actions of the request. The change records what each action wrote, even if a later one wrote over it, and the undo records which actions it took back. Moss replays the history with one change per action and undoes the chosen ones there by the same rules as whole steps. Redoing them and undoing the rest of the step work the same way. See [MCP undo rules](../agents/mcp.md#undo-and-redo).
- One gesture makes one group of changes. Moss writes it on release. During the drag, others see positions only as temporary information.
- See [what users can undo](../features/collaboration.md#undo-and-history).
- History contains every group of changes, with author, time and contents. It uses server arrival order for shared projects and local log order otherwise. It flags values both people changed while disconnected, even if they later undid those changes.
- Go Back to Here restores the state after group n, including other people’s notes and plug-in settings. Moss writes the difference as one **new** group without erasing any history. You can undo the return itself. Matching recipes bring back the audio files from that point too.

### Frozen tracks

The session [freezes a track, plays its file and unfreezes it](rendering.md#frozen-tracks). The model has these parts of it. Nothing about them is in `changes.log` or shared.

- `Project::freeze_key` says whether the file of a frozen track still sounds like the track. Its `own` half stands for what the track plays in front of its fader: recordings and rendered files as they are heard, notes after the MIDI effects, active plug-ins with their settings and automation. Its `around` half stands for the tempo, the time signatures and everything that the side chains hear: each strip of `Project::steering` with its regions, notes, plug-ins, mute and ways to the detector, and the levels on these ways. Of these strips, only what begins before `Project::freeze_end` counts, where the file ends at the latest. The fader, pan, mute, sends, names and stacks of the track itself change neither. A track has no key, and cannot be frozen, if it has no regions, uses more than one output of its instrument, or if it or something that steers it needs a newer Moss.
- `Editor::set_frozen` says which tracks play such a file. The editor then refuses an edit of your own that writes to one of them and leaves it with another `own` half (`EditError::Frozen`). It judges the whole gesture at its end, so an edit that ends where it began passes. Tempo changes pass, and so do undo, edits of others and what Moss writes by itself. A recording lands with `Editor::land`, because it must not get lost. `Editor::check_not_frozen` refuses in the same words what is more than one edit.
- `Editor::set_changed_since_freeze` says which tracks have a file and play live again. `Editor::take_edited` then returns those that an edit of your own has changed further, so that their files can go.

## Project alternatives

A project can hold several versions of a song beside each other, like the branches of git. A person finds them in **File → Project Alternatives**, see [the guide](../guide/key-commands.md#project-alternatives). In a shared project, everybody has the same alternatives, and each person opens the one that they want.

Versions up to 0.2.14 open every project in Main and offer nothing else. In a shared project, such a copy stays connected, and keeps and passes on what others do elsewhere, but it does not settle crossed edits there. Moss 0.2.14 also refuses to share a project with changes in or about an alternative that this person has made and no server has numbered.

All alternatives share one `changes.log`, one room and one sequence of server numbers. An `Editor` has one of them open, and its project, history and undo are about that one. Every project has **Main**, which is stored as it always was. Versions up to 0.2.11 know nothing else. [alternatives.rs](../../../crates/project-model/src/alternatives.rs) holds the rule and the format below. Both are permanent.

### Which change belongs where

1. Every change was made in exactly one alternative. A packed change names it. Everything else was made in Main, including every change to the list of alternatives.
2. An alternative begins with a change that holds its name, its parent and `Known`, a note of what its maker had of the parent at that moment. The ID of that change is the ID of the alternative. Main is 0:0.
3. A change belongs to the alternative in which it was made. It also belongs to every other alternative whose `Known` covers it, if it belongs to the parent of that one.
4. `Known` covers a change if it lists its ID by itself, or if it lists a change of the same session that is not older. A session sends its changes in the order of their dates, so whoever has one of them has all earlier ones. This holds on every way that a change can take: each one goes out behind the one before, the server takes none that follows one it has refused and keeps them all in one sequence, and everybody reads that from its beginning without a gap. It is wrong for two kinds, and `Known` lists each of these by itself: take-backs, which borrow the date of the change that they take back and have session numbers of their own, and changes of more than 4 MiB as stored. No server takes those, but it takes later ones of the same session.

It follows that:

- An edit changes only the alternative in which it was made.
- Work from before the split that reaches the maker later, such as a recording made on a train, belongs only to the parent.
- A take-back belongs only to the alternative in which it was written, and to those that begin there later. If an alternative begins when both crossed edits are there and the take-back is not, it shows both until the computer of whoever made the later edit has taken that one back there as well. The alternative does not have to be open for that. `ChangeId::behind` numbers the take-backs of an edit across all alternatives, because two with the same ID would be one change for the server. The next one gets a greater number than all that are there. In a song without alternatives, that is the number of 0.2.11, which counts them. Only the first ID always stays free for Main, because 0.2.11 takes that one there without asking.
- The rule looks only at the ID and the size of a change. So a change from a newer version has its place, too.

### How they are stored

All numbers are varints as in postcard, and an ID is its time and its session. The tests in `alternatives.rs` hold the exact bytes.

**A change made outside Main** is packed into a harmless one with format 1, the same ID, person 0, no agent, kind 7 (automatic), the label `Plug-in Settings`, no writes and the greatest number (2⁶⁴ − 1) as `seen`. The real person and the real `seen` are only inside. If the outer change named the person, versions 0.2.4 through 0.2.11 would take it for an edit in Main that knew everything up to its `seen`, and would lose an edit of that person without a word. If it named the real `seen` of somebody who had been offline, they would compare old edits of Main again, and sometimes take one back. Behind it come:

| Bytes | Meaning |
| --- | --- |
| `00` | Moss never takes this change back by itself |
| `05` | A packed change, variant 5 of `MixEdit` |
| ID | The alternative in which it was made |
| Length, bytes | The whole change as `Change::to_bytes` writes it in Main |

Versions 0.2.4 through 0.2.11 keep this and pass it on. History hides it there because of the label. Packing adds up to 100 bytes, which count towards the 4 MiB that the server accepts. A change that names Main here, has no complete entry, or does anything in 0.2.11 does not count as packed. It is a change of Main, with the same effect as in 0.2.11. If the contents have a newer format, another ID or damage, Moss refuses to open the alternatives to which the change belongs. All others stay open to edits.

**The list of alternatives** consists of changes of Main with format 1, person 0, kind 7, the greatest number as `seen` and no writes. Their labels are what 0.2.11 shows in History, as the work of somebody else. Behind them come `00`, `06` for variant 6, the real person, and one of these:

| Bytes | Contents | Label |
| --- | --- | --- |
| `00` | Name, ID of the parent, `Known` | `New Alternative “Slow”` |
| `01` | ID of the alternative, new name | `Rename Alternative “Slow” to “Slower”` |
| `02` | ID of the alternative, `01` for deleted or `00` for restored | `Delete Alternative “Slow”`, `Restore Alternative “Slow”` |

`Known` is two lists of IDs: the last change of each session, and those listed by themselves. A name and each list start with their length. The greatest ID decides the name and whether the alternative is deleted, in whatever order the changes arrive. Deleting only hides an alternative. A beginning whose parent is not older does not count, and an alternative is there only once all its parents are. Moss ignores entries that it does not know, a new name or a deletion of Main, and anything behind these bytes. A change that does anything in 0.2.11 is no entry of the list, whatever is behind it.

A name is one line of at most 128 bytes. Moss shows as much of a longer one, and “Untitled” if nothing is left. New Alternative refuses a beginning of more than 4 MiB, because the others would get the edits in there but never the beginning. In a shared project it also refuses while a step that is too large to send changes the song, or while Redo can bring such a step back: the others would begin with another song. A copy made with Save As is not a shared project.

**The open alternative** is record 5 of `changes.log`, with 16 bytes: time and session, big-endian. Zeros stand for Main. The last one counts. It is local, like records 2 to 4, and `read_log` in 0.2.11 skips it. If only this record cannot be written, a new alternative is there and open all the same.

**What this person has heard of** in Main is record 3 as before. It names a change, and its place in the whole log counts: everything up to there has been looked at. For any other alternative, record 6 says the same: the ID of the alternative, and then that of the change, both written as in record 5. What was written down about a parent counts for the alternative, too, if both had the same song at that moment. It does not count after that, because what was taken back or made again in the parent can be missing in the alternative. Steps of this person that are too large to share make no difference here. Versions up to 0.2.11 skip record 6. They take record 3 as a place in Main and would keep quiet about everything before it, so Moss never writes that about what was looked at elsewhere. For 0.2.11, a packed change is one of Main, so record 3 can name one of these. Moss writes the same bytes as 0.2.11, but each time it has looked at new edits of others, not only when there was something to tell. So while two people work at the same time, 25 bytes come with nearly every edit that arrives.

**Edits that are expected to go** are record 7. The computer of their author will take them back, so nothing is told about them here, but if one stays, Moss still has to look at it. These are all bytes of the record, with *n* edits:

| Bytes | Contents |
| --- | --- |
| 4 | The length of what follows the sum, 17 + 32 *n*, little-endian |
| 4 | The sum: the first bytes of the SHA-256 of what follows |
| 1 | `07` |
| 16 | The ID of the alternative, as in record 5, so zeros for Main |
| 32 for each edit | Its ID, then that of the one because of which it goes, both written as in record 5 |

The last record counts, also an empty one, and those of a parent count as with record 6. It says two things: these edits are expected to go, and no other step before it in the log is. Only steps that their author’s Moss would take back can go, such as cuts, joins and changes to sections. So Moss writes the record when the list has changed, and also when it has looked at such a step of somebody else and the list is the same. If the same look writes record 3 or 6 as well, that stands behind it, and both are one write. A log ends at its first damaged record, so after a crash record 3 or 6 is never there without the list that belongs to it. If only the list is there, the next start looks at the same steps again. [Record 8](#how-they-are-stored) stands in front of them only if the look has also made a change. The list costs 25 bytes each time, and 32 more for each edit that is expected to go. Opening an alternative in which nothing has come since then writes none.

If both edits of a pair are of one person, it is in the list as well. Moss does not wait for these after the next start, see [above](#taking-back-and-reapplying-edits).

- Versions up to 0.2.13 skip record 7, as every kind of record that they do not know, and write only record 3 or 6. So if one of these is about steps behind the last record 7 that can go, an older version has looked at them. Moss looks at each of them again, as if it had come alone, and then writes record 7. An edit of the old list that has stayed meanwhile is looked at as well.
- Moss skips a record 7 of any other length, and goes by the one before. So a later version that has more to say must use another length or another kind of record, and never the same length with another meaning.

**What belongs together** is record 8. Some records are only true together: a change of somebody else and its number, or a take-back, the edit that Moss makes again after it, and the note that it has looked at both. If Moss stopped between two of them, the next start would take one for the whole, and the edit would be missing for good, or a change would never arrive. So Moss writes such records at once, with this one in front. For *n* records behind it, these are all bytes:

| Bytes | Contents |
| --- | --- |
| 4 | The length of what follows the sum, 1 + 4 *n*, little-endian |
| 4 | The sum: the first bytes of the SHA-256 of what follows |
| 1 | `08` |
| 4 for each record | The sum of that record, in their order |

`read_log` compares the sums with those of the records behind it:

- If all of them are there, they count.
- If the file ends before that, or the next record is torn, the log ends in front of record 8. What is left of the group is cut off when the project is opened. Then everything arrives and is settled as if it had only come now. If the file ends exactly behind a record, nothing was damaged and nobody is told. Otherwise the rest is kept beside the log and the person is told, as with any torn record.
- If a whole record with another sum follows, an older version has written there after a crash. It does not know record 8 and has taken the start of the group as it is. Then record 8 counts for nothing, because cutting would delete the work of that version.

New changes of others are in groups of at most 64, each with its number. So if one place in the log is damaged later, at most 63 changes in front of it are lost with it, also in a song that has arrived at once. A change that comes alone costs 17 bytes more that way, and each further one in its group 8. All that arrive in the same moment are one write. If the disk refuses it, none of them counts, and they come again. Moss also writes one for each look at crossed edits that has made a change, and none if a look has only noted something. Edits of the person themselves have none, because each is one record. Only if they edit or record before Moss has looked at everything that has come, record 3 or 6 follows the edit and says how far Moss has looked, and both are one write with record 8 in front. Without it, the next start would take the edit as a sign that all before it has been looked at. If the disk refuses them, the edit is not made. What Moss writes in front of some edits, such as record 2 or the notes of a large edit that goes out [in several steps](recording.md#takes-of-notes), changes nothing in the song without them. If the disk refuses the group of a look, the song shows its result already. So Moss tells the person, keeps the group in memory and tries writing it again after 10 seconds, then after 20, and then every 40 seconds. A slow disk can make the pauses longer. If a flush is still running when a retry is due, Moss tries as soon as the flush ends. The append can hold up the window, just as it can during an edit. If another file has replaced the log, Moss asks for Save As. If another record comes first, Moss writes the group in front of it. Until the group is written, the others get nothing from here. Save As leaves the folder behind, so it tries once more to write the group there. If the disk refuses it again, the others get nothing from Save As either. If nothing is written any more before Moss quits, the next start decides again.

After a power cut, the server must not have more of what was made here than the log. An edit that comes back from there has arrived like one of somebody else, so Moss settles nothing for it any more, and a second look could decide something else under the same ID. In random songs full of crossed edits, one in seven of the power cuts that took edits which the server had already ended in another song that way. So in a shared song, the others get an edit only when the disk here has confirmed it, see [Until the disk has the take](recording.md#until-the-disk-has-the-take). If the disk has not answered after two seconds, the edit goes out all the same, and then a power cut can still do this. Versions up to 0.2.13 do not wait. A crash of Moss alone or a full disk does not do this in any version, because Moss sends only what it has written.

Versions up to 0.2.13 write an edit and the record 3 or 6 behind it one after the other. If one of them stops in between, nobody is told of some of what has come, and after a recording Moss can leave out what it would have done for it, such as bringing back the region that somebody else has deleted meanwhile.

Versions up to 0.2.13 skip record 8 and read the others as before. A later version must never give it another meaning, and it must not hold back anything that is not written in the same moment.

**A step skipped by Undo** is record 9 with a 32-byte payload. It holds the alternative ID and then the step’s change ID, both as in record 5. Other lengths are ignored. It removes that step from keyboard Undo when read in log order. A later Redo can put it back. If you began an alternative, it inherits its parent’s skips up to its Begin change. Save As keeps these records in order with the edits. They stay in the local log. Versions 0.2.10 through 0.2.14 skip them and read the rest.

### Opening, copying and sharing

- Opening an alternative is the same as closing the project and opening it with that one, so both show and tell the same. Moss reads the log again. With 100,000 changes and ten alternatives, that took 59–68 ms on a Mac mini (`examples/speed.rs`). If each of the ten begins in the one before, the last one takes about twice as long. The folder, the session, the clock, the counter of object IDs and the changes to send stay. If Moss cannot read the log, nothing changes, and it asks the person to use Save As: that writes a copy from memory, where everything still is.
- Changes that do not belong to the open alternative stay in memory as they are stored. They count in `Editor::seen`, `Editor::unsent` and `Editor::take_outgoing` like all others.
- `Editor::open` opens the one that was open last. If that cannot be opened, it opens Main and says why.
- `Editor::read_alternative` reads another one and changes nothing. `Editor::go_to` then writes record 5 and opens it. The session needs the two apart, see [Going to another alternative](#going-to-another-alternative).
- `AllSongs` is for whoever only looks at them, such as the card at a tab and Edit Alternatives. It takes no lock, writes nothing and works on any thread. It reads `changes.log` once and then makes one song at a time, because a large one needs a lot of memory. Ten alternatives with 100,000 changes took 141–154 ms that way, and 778–810 ms with `read_alternative` for each. The log needs 62 MB meanwhile, and each song 4 MB. The window makes all of them once in the background after the project is opened. Later it reads the log again when one is left, when a sound file needed by a picture arrives, or when a card or Edit Alternatives shows a picture that needs an update. It makes only the songs affected and keeps their pictures and the last change in each, even when a picture is unavailable. If the log cannot be read, the prior picture stays and a visible card tries again after a second. A picture of 2,000 regions takes about 0.4 MB.
- [Crossed edits](#when-two-people-edit-at-once) are settled in the open alternative in every tick, and in the closed ones a little later, while the song goes on. Closed alternatives can still be settled when the open one is locked, including before Save As. Settling waits during a gesture or recording and needs a writable project. `Editor::is_settled` and `Editor::awaited` speak of the open one only.
- For a closed one, `Editor::plan_settling` takes along what another thread needs. There, `ToSettle::settle` reads the log and settles a copy of the alternative in memory. `Editor::keep_settled` then writes all that has come of it as one group with [record 8](#how-they-are-stored) in front, and adds the changes to those that go to the others. There they wait for the disk like [every edit in a shared project](recording.md#until-the-disk-has-the-take). The open song, its Undo and its notices stay as they are. If the disk refuses the group, the song does not show it, so the next look finds it again. Only the result of a look at the open alternative stays in memory for an append retry. The result also counts for nothing if anything was written while the copy worked, or if the project goes on in another folder since Save As. Settle only one at a time: two copies of the same log take the same edit back under the same ID. With 100,000 changes, each of up to 30 alternatives took 0.2–0.3 s on the other thread, and at most 0.1 ms on that of the window (`examples/speed.rs`, on Linux with four cores).
- `Editor::to_settle` says which closed ones need that. Two edits only cross for good when the server has numbered both. So an alternative needs a look if something has got a number since the last one, and if that says something about it: a change that belongs to it had no number then, or has come since. In random songs, that left out 88% of all looks, and nothing would have come of any of them. An edit in Main never asks for a look at another alternative, and a song that nobody has shared is never read for this.
- [sharing/settling.rs](../../../crates/project-session/src/sharing/settling.rs) does it one after the other, when no number has come for 2 seconds, or 5 seconds after the first one. A thread reads and settles, and a tick never waits for it. With 31 closed ones and 100,000 changes, that took 0.2 seconds each. With something crossed in each of 30, all of them took 12 to 37 seconds. The longest tick took 12 milliseconds, while the song stayed on its server. A result is thrown away if somebody has edited or recorded here meanwhile. After a recording, or up to five times in a row after an edit, the thread starts again at once, and then it waits for the next pause. So while somebody edits without a break here, it can take longer than those 5 seconds. An alternative that is damaged or needs a newer Moss is left alone until something new belongs to it. If the disk fails, or the thread comes to a bad end, the person hears that once, and Moss tries again after 2 seconds, then after 4 and so on, at last once a minute. A move to another server tries it at once. The authors here are told with the name of the alternative, but not again of what they were told in another one, also not when they go there: it was in the song before that was split. After a new start, Moss does not know that any more, and can say it a second time. Agents are not told, because their step numbers belong to the open alternative. The person sees “For Codex: In the alternative “Slow”: …”.
- On another server and in a copy, all edits count as seen, and what has crossed before would stay. So Save As settles all alternatives first and waits for that. If the disk refuses it, Moss makes the copy anyway, and says which alternative the person has to check there. Once all is settled, it asks the disk for what is left, so that even what was settled at the last moment goes there before it goes to the others. A move to another server does the same without the pauses. It also waits for people who are there and whose Moss still has to take something back or to make it again, also in the open one. After 10 seconds, only somebody who records holds it up, and Moss names them and the alternative. Up to 0.2.14, Moss never settles anything outside Main, so nobody waits longer for those. To find out whose Moss still has work there, [others.rs](../../../crates/project-model/src/editor/others.rs) reads the alternative as they have it, for everybody who has met an edit of somebody else and has done nothing there since. In 3,000 random songs, it missed nobody. 39% of those that it named had nothing to do: that they have looked shows only in an edit. Then the move waits its 10 seconds, or, if they record, until they stop.
- Save As copies all alternatives and gives each of them the new name. This works also while one is open that is locked because it holds something newer. In a shared song it first waits for the [files of all of them](sharing.md#file-transfers), as moving to another server does. Save Anyway does not wait. A template holds only the open alternative and waits for the files of that one.
- Once the source is ready, a worker writes the copy while the window shows “Copying project…”. If the project or its files change meanwhile, or a disk retry for the original is still running, Moss removes that copy and makes another one at once. The window waits for this one, so that nobody who works in the song can hold up Save As. If sharing has started or moved meanwhile, Save As stops, because leaving a share needs its own question. If a copy fails, the source stays open. A close requested during the copy goes ahead after a successful save.
- Sharing, connecting, joining with an old copy and moving to another server work from every open alternative, and nothing about alternatives needs a connection. Save As keeps the open alternative in the copy.
- An alternative has only what its maker had of the parent at that moment. When you join a shared project, New Alternative waits for the server to number the copy’s first change, the one Moss makes when you join. If the start of the server’s history has arrived and that number is still missing, reopening the shared copy keeps the wait. If you stop sharing, New Alternative can use what has arrived.
- Alternatives of others arrive like any other change, and so do new names and deletions. Two people can give the same name before they hear of each other, and then both alternatives stay. Whoever has an alternative open that somebody else deletes stays in it and can go on. `Sharing::take_changes` tells them once, with `Offer::RestoreAlternative`, and `Editor::alternative_deleted_by` says who it was. If a newer Moss edits the open one, it locks as it does when it is opened, with a notice, and nobody records into it any more.
- A step that is too large for the server can belong to several alternatives, and Undo takes it back only in the open one. So the notice names all that have it and are not deleted. `Editor::alternatives_with` finds them.
- `Changed::project.other` also stands for a change to the list, and `Changed::alternatives` says that something has come into a closed one. The window then draws tabs, menu and Edit Alternatives anew, and reads the pictures again that this is about.

### Going to another alternative

[session/alternatives.rs](../../../crates/project-session/src/session/alternatives.rs) does what closing and opening does, but the window, the lock of the folder, the engine and the plug-in processes stay. A test goes through random songs and compares both ways. The order matters:

1. Check that nothing is under way that would write into the wrong song: recording, recovery, import, export, bounce, bounce in place, freeze, join, a measurement or an agent’s import.
2. Read the other alternative, and see whether the disk has room for what follows.
3. Ask for changed plug-in settings and read open plug-in windows for changes that were not reported. Wait up to two seconds without progress and ten seconds overall. If a plug-in gives none, refuse and name it. Any settings saved here belong to the alternative that is still open.
4. End what a hand holds or listens to: fader and knob rides, auditions, previews. What they write belongs to the song that is left, and so do the frozen tracks that play live after an edit. If a fader ride does not fit on the disk, refuse, and the ride goes on. Otherwise Play Together ends as well, because [the room plays only Main](sharing.md#who-is-where).
5. Write record 5 and open the other one. If step 3 or 4 has written something, Moss reads the log once more before that. Only then does automation go to Read, and a recording that was undone before it landed is thrown away, or a crash would offer it to the other song.
6. See which tracks are [frozen](rendering.md#frozen-tracks) there. Give the plug-ins their settings, or start and end them. A plug-in whose settings are the same in both gets them again if a curve, a knob or a controller has moved something that the other song does not set. Then the engine sends the automation curves again, because it skips values that it has sent already.
7. Go on in the same bar, if the song plays.

Solo, record enable, the selection, the cycle and the zoom stay, as with Go Back. A key that is held down goes on.

The window does its part around this. It refuses while a button of the mouse is held, because the release would edit the other song. It closes menus and text fields. Afterwards, it calls off what still waits: new tracks for their audio device, a Sampler for the hits of a file or for the next key. Whatever you add to the window that finishes later has to end in `ProjectWindow::song_changed` or compare `Editor::alternative` with the one it began in.

MIDI files are read and written on workers. An import lands only if its project and alternative are open when the read finishes. An export takes the regions that were selected before the Save panel opened. It reads what is in them after the panel returns, if both still match. The write can then finish while another alternative is open.
