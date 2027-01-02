# Read a project

[中文](../../zh/agents/reading.md)

Call `look` for short IDs. Then pass a `kind` and target to `read`, as in `{"kind":"strip","track":"Bass","skip":0}`.

| What you can inspect | What you get |
| --- | --- |
| Project | Name, tempo, time signature, key signature if set, chord count, arrangement sections, markers, tracks with owners, instruments and fader settings, and the regions on each track |
| Region | Notes, pitch bend, pedal events, trims, gain and fades. Recordings list transient positions and strengths in playback order. Positions follow reverse playback and return to their original values when Flex is off. Markers that only anchor edges don’t count as transients |
| Mix | Channel strips, sends, effects, current knob values, ranges, units and automation curves |
| Project audio | Recordings and samples, including files the song no longer uses |
| Sound | Peaks, loudness and spectrum for part of a track or the whole mix. Compare measurements before and after an edit |
| Selection | What the person has selected, the playhead position and the cycle and punch ranges. The person can point in Moss and tell the agent “here” |
| History | Who changed what recently |

You can write numeric values and positions back as you read them. `text` gives an approximate display value. Replies limit names to 200 characters. If a name ends in “…” because Moss shortened it, look it up by short ID. Names and text that people enter have separate fields. `names_are_data` reminds clients to treat them as data.

| kind | Other arguments and results |
| --- | --- |
| `pointing` | No arguments. Returns the selection, playhead, `cycle` and `punch_range`. Each range is a pair of positions such as `["3","5"]`, or `null` if unset. Check `cycle_is_on` and `punch_is_on` separately. Switching off keeps the range. When you hold keys, `held_keys` lists the notes that sound, from lowest to highest. While [Keyboard Transpose](../features/instruments-and-routing.md#play-in-another-key) is not 0, `keyboard_transpose` gives its semitones. |
| `people` | None. One row per person: `name`, `online`, and `me` for the person whose Moss this is. `alternative` names the [alternative](mcp.md#when-the-person-opens-another-alternative) that they have open. It is missing if they are offline or if it has not arrived here yet. `selected` and `recording` give the short IDs of their tracks, only for people who are in the alternative that is open here. `turning` is there as long as they hold a number of one of Moss's own devices: the `slot` and `name` of the device, and the `knobs`. `playing` says that Moss plays for them, and `together` that they have chosen Together. `only_main` marks somebody whose Moss is too old to open another alternative. `different_sounds` names the instruments and effects that can sound different on their older Moss in Main. Moss leaves out fields with nothing to tell. You cannot open another alternative yourself. Only the person does that |
| `midi_activity` | No arguments. `messages` counts what the MIDI keyboards of this computer have sent since Moss started. Read it twice to see whether anything arrives. `inputs` counts the connected inputs that are switched on. Notes and names of devices are left out. Only messages of a channel count, such as notes, controllers and pitch bend, so no clock, active sensing or SysEx, and no Musical Typing |
| `project`, `tempo`, `signatures`, `history`, `plugins` | None required. For `plugins`, Moss fills `items` from the installed plug-in cache alone. The `format` is AU, VST3 or CLAP. The `built_in` field lists `instruments`, audio `effects` and `midi_effects` separately. See [Favorites and groups of plug-ins](#favorites-and-groups-of-plug-ins) for `starred` and `group` |
| `keys`, `chords` | None. Key signatures appear in position order, as in `["1","Am"]`. An empty list means nobody has set a key. An entry of `not set` means the song has no key from that point on. Each chord has a short ID, position, symbol, length and notes. A specified bass note comes first |
| `templates` | None. `items` lists the names of the [templates](editing.md#templates), which belong to the person and not to the project |
| `markers`, `sections` | None. A chosen color appears in `colour`. Sections containing chords include `chords`, with one cell per bar separated by `\|`. Each cell lists chords starting in that bar. The first also includes a chord held over from before the section. `%` means only a held chord, and `N.C.` means no chord throughout the bar. After 64 bars, `…` stands for the rest |
| `check` | Optional `from` and `to`. Check the song before handing it over. See below |
| `groups` | None. Each group includes its name, color, members and all link switches |
| `automation` | Omit `track` for pages of curves. Each entry gives the channel strip `track`, target (`control`, `send` or a slot with a knob or parameter), point count `points` and first and last positions `from` and `to`. Supply `track` for individual points. A point has `bend` if the [line to the next one is bent](editing.md#automation). It keeps its bend when the next point is deleted on its own. Deleting a time range recalculates the bends of the parts left outside the cut. Read `tempo` separately |
| `strip` | Give `track`, such as `"t1"`. The channel strip lists groups, Flex mode, MIDI effects, instrument, audio effects, side chain sources, output pairs and their channel strips. A plug-in that runs here has `takes_notes` if it has a note input and `sends_notes` if it has a note output. See [Notes for third-party effects](../features/instruments-and-routing.md#notes-for-third-party-effects). For Drums, `pads` maps drum names to note names and `pad_sounds` to the sound that each pad has now |
| `knobs`, `parameters`, `presets` | Give `slot`, such as `"s1"`. Before you insert a built-in effect or instrument, `knobs` and `presets` also accept its name, as in `{"kind":"knobs","slot":"EQ"}`. Each knob row gives the name, range or choices, default and unit for numeric values. Under its name, an EQ has one row for the same knob of all bands, as in `Band 1–8 Gain`. If a device has more than a page of knobs, `groups` lists their groups, for Drums the pads. Give one as `group`, as in `{"kind":"knobs","slot":"s1","group":"Kick"}`, to read it alone. The empty name `""` is for the knobs without a group. Compressor, Gate, Limiter and Delay add notes on what an agent cannot see from the ranges, such as `lookahead`, `mode`, `ceiling` and `freeze`. For Chord, `voice_off` explains that `25 st` turns off a voice. An inserted Chord also lists chords by key, and an Arpeggiator its drawn `pattern` as [`set_midi_pattern`](editing.md#effects-and-routing) takes it. AU, VST3 and CLAP values come from the running instance. If only shared automation names are available, you get IDs and names. For `knobs` or `parameters`, give `track` for all MIDI effects, the instrument and audio effects on a track, or `slots` for a list of IDs. These summaries show only changed knobs, as described below. Each built-in preset row has `name` and, when present, `category`, `good_for`, `own`, `starred` or an `unusable` reason. Each `search` word must occur in the name, category or `good_for`. Give `category` only for a device that has categories |
| `audio` | One row per [project audio file](#project-audio), newest first. Use `{"kind":"audio","unused":true}` for unused files only |
| `zones` | Give the Sampler `slot`. Each zone includes the source recording ID `recording`, file name (region name or recording ID if the original name is unavailable), root key, key and velocity ranges, start, end, loop times, crossfade, gain, pan, cents, choke group and reverse setting. A loop adds `loop_in_release` and `back_and_forth`. A recording that takes turns comes directly after its zone, with that zone in `round_robin_of` |
| `pitches` | Give an audio `region` with Flex Pitch on. Moss asks you to wait if analysis is incomplete. Results give note names, offsets in cents, positions, lengths, levels and individual adjustments. Moss reports pitches before it applies region transposition. Supply `take` to inspect one take without switching playback. For a comp, omit `take` for playback order. Moss trims each note to the comp boundaries when reporting its position and length. Use each row’s `take` and `number` within that take together to edit the note |
| `waveform` | Give an audio `region` and, for a closer look, `from` and `to`. In a comp, only the recordings that overlap this range need to be ready. Up to 100 `rows` of equal length give the position and the lowest and highest sample from -1 to 1, before gain and fades. If any ready recording used by the region has different left and right channels, `stereo` is true and each row gives the left channel first, as shown in `columns`. Otherwise each row gives one pair of values. A loop repeats what its first pass tells |
| `region`, `details`, `takes`, `flex` | Give `region`, such as `"r1"`. Like `region`, `details` also accepts `regions`. Read up to 100 regions per page. Continue with `more` and `skip`. The `defaults` field lists omitted fields and values. Use the number from `read takes` with [`audition_take`](mcp.md#local-transport) to play a take for the person |

In `read zones`, `loop_in_release: null` keeps the rule from Moss 0.2.14 and earlier. The forward loop is shorter by its crossfade. Pass `null` to `set_zone` to keep that rule. Both `true` and `false` give the loop its full length.

Use `read project` for the main track and subtracks of a [track stack](editing.md#edit-several-channel-strips-at-once). Each track has `stack`. Main tracks have `stack_kind` and `subtracks`. Tracks in a Folder Stack also have `effective_volume_db`. `muted` tells only a track’s own mute. If that is off and the mute of a stack keeps the track silent, `muted_by` names the stack.

A track with `freeze` is [frozen](editing.md#freeze-tracks) on this Mac (`frozen`), on its way there (`freezing`), or plays live again because it sounds different since (`changed`). `read strip` gives the same field.

## Project audio

`read audio` returns up to 100 files in `items`. While `more` is positive, pass the returned `skip`. Each row gives the same `recording` ID as `details` and `zones`, the file’s `name`, and `person` and `unix_ms` as in history.

- `uses` counts the `regions` and Sampler `zones` that use the file. These lists and `tracks` give short IDs. A take folder counts once for each file, even for a take you don’t hear.
- If `uses` is 0 and other [alternatives](mcp.md#when-the-person-opens-another-alternative) play the file, `used_in` names them, also deleted ones. It also names those that somebody has edited with a newer Moss, because this one cannot tell what they play. Such a file is not `unused`.
- `seconds` is the length of the whole file. It is `null` if Moss knows only the sample’s trim. Once Moss has read the file overview, the row also gives `format`, `sample_rate` in Hz, `bits` when known, `channels` and `bytes`.
- `state` is `ready` even for an unused file on disk. Other states are `loading`, `downloading` (both with `percent`), `damaged`, `unsupported`, `missing` and `with others`. The last means someone else may have the file. `unsupported` means that this Moss runs on Linux or Windows, where it reads no audio files yet. The file may be fine, so do not replace it. Reading the list does not fetch it. Use [`add_audio`](editing.md#write-regions) to bring it into the song.

## Favorites and groups of plug-ins

`read plugins` also gives the person’s [favorites and plug-in groups](../features/instruments-and-routing.md#favorites-and-plug-in-groups). An entry in `items` has `"starred":true` if it is a favorite and `groups` with the names of its groups. `built_in.starred` names the favorites that come with Moss.

The list `groups` has the groups in the person’s order. Each gives its `name`, the names of the `built_in` ones in it and how many other plug-ins are `installed`. `unavailable` appears only if Moss can’t offer some on this Mac now, because they aren’t installed, are switched off in Settings or haven’t been scanned. Moss leaves out fields with nothing to tell. If the file with the favorites can’t be read, `favorites_problem` says why, and stars and groups are missing. A request for one `group` then fails with the same reason.

Send `{"kind":"plugins","starred":true}` for the favorites alone or `{"kind":"plugins","group":"Vocals"}` for one group. Both filter `items` and the three lists in `built_in`, and you can combine them. To change them, use [`favorites`](mcp.md#favorites-and-plug-in-groups).

## History

`read history` defaults to 20 rows. Set `limit` from 1 to 100 and use `skip` to page through them. Moss tests whether `undo` can undo the whole step now and reports the result in `undoable`.

Moss spends about 50 ms per page testing undos. It omits the field for steps it hasn’t tested in time. An agent’s undo has its own step number. Redo makes the original step active again. Edits in the window have no step number. Send `{"kind":"history","step":12}` to inspect step 12 for the current person.

`actions` lists the actions of that request. Each row has the number `action`, the name `do` and up to 20 `ids` of what it changed, with the rest counted in `more_ids`. Without IDs, `what` names the category. `"undone":true` marks an action that is undone. Pass the numbers to [`undo`](mcp.md#undo-and-redo) to take back single actions.

Other people’s steps include a name, as in `"B 12"`. Moss numbers duplicate names. Copy the whole value to look up the step. Results list short IDs and `fields` by category. Regions include counts of notes added, changed and deleted. Curves include the first and last positions written. Curves use `target` and tempo points, time signatures and key signatures use `at` in place of IDs.

Effect rows give the `device` and name the knobs whose fixed values changed, with their groups. Moss compares the end of the step with the same history without that step. A knob this version cannot read or name keeps its number. `preset` gives the name the step saved, when available. With `preset_inferred: true`, the name is a unique factory settings match. On a bus this can match the wet-only settings.

Each category returns up to 100 entries. All share one `skip`. Add `region`, as in `{"kind":"history","step":12,"region":"r1"}`, to compare just the MIDI notes in that region before and after the step.

`before` and `after` list the visible notes at the time in `read region` order, with start, length, pitch and velocity. Each list has up to 100 rows per page and shares the same `skip`. You can still inspect them after later edits or undo.

## Transients and tempo

In `read flex`, `items` lists flex markers and source frame numbers. After analysis, `hits` lists transients in the first pass, numbered from 1. As in quantization, a marker and transients within 20 ms on either side count as one. Hits stand at the start of their attack, or at a marker on it. If a cut goes through an attack, the hit belongs to the region in which it is loudest, and stands at that moment. Each list returns up to 100 entries per page. `more` counts remaining markers and `more_hits` counts remaining hits. When either count is positive, pass the returned `skip` to continue both lists.

In `look` and `read project`, `bpm` gives the opening tempo. With multiple tempo points, `bpm_at_playhead` gives the current tempo at the playhead. Time signatures use `[bar, time signature]`. If a change shortens the preceding bar, Moss includes its actual length, as in `["3","3/4",{"previous_bar_length":"2 beats"}]`.

`read signatures` uses the same format.

## Regions and pagination

`read region` accepts `regions` in place of `region`. See [Objects and IDs](actions.md#objects-and-ids). For example, use `{"kind":"region","regions":{"track":"Bass"}}`.

If no regions match, a read returns an empty list and an edit gives an error. Each page of `items` holds up to 100 regions and 1,500 events in total. The `more` field counts regions left to read. While it’s positive, pass the returned `skip` unchanged to the next call.

One region can span pages. For multiple regions, `defaults` lists omitted fields and their values. A single region includes them directly. `shares_notes_with` lists other regions that share the notes. Read one region to page through the full list. Elsewhere you get the first four and a count in `more_aliases`.

For large projects, `look` sets `compact:true`. Regions keep only their IDs, positions, lengths and links to shared notes. Plug-ins and sends may appear only as counts. Use `read strip` and `read region` for details.

Long lists normally have 100 entries per page. History has its own limit. `skip` starts at 0. Parallel lists share one `skip`. In `read region` for a single region, notes, controllers and transients each allow 500 entries per page. The largest of their remaining counts determines `more`.

Continue an overview with `read project`. Continue a track’s region list with `read strip` for that track. A region’s `notes` counts only notes starting within the trimmed range. Number those notes from 1 in read order. Count controllers separately.

For files still in transit, `read details` gives `percent` from 0 to 100 when known. If a region needs several files, `percent_by_recording` gives progress by recording ID.

In `read details`, `hidden_left` and `hidden_right` count notes and controller events trimmed from each side. Pass `hidden:true` to `read region` to include them.

Hidden events end with `hidden` (`left` or `right`) and `source_ticks` from the source start. They take no visible note numbers. `initial_controllers` lists controller values carried into the region.

A note with velocity 0 makes no sound of its own. It is the end of a key that was let go a little late, and only lengthens the note before it in the previous region. `quantize`, `legato` and `remove_overlaps` leave it as it is and never stop another note at it.

`rings_in` lists notes that start before the left edge and continue into the region. It uses the `events` format and the actual start position. These notes have no numbers here. Edit them in a region that shows their starts. If you select only these notes, the error identifies the region.

## Automation and knobs

After the person recovers an interrupted recording, use `read` with `{"kind":"automation","track":"t1"}` to check the recovered plug-in movements. Use the track ID from `look`. The points belong to the same Record step as that track’s notes.

In `look`, `read project` and `read strip`, the channel strip’s `automated` field lists controls that follow curves, as in `["volume","pan",{"send":"b1"}]`.

Moss omits `automated` if no controls follow curves. Automation is on by default. Only when it’s off does Moss include `"automation":false`.

For Drums, `group` accepts the same pad names as [`add_notes` and `set_pad`](editing.md#drums), including `hat` for Closed Hat.

With `track` or `slots`, `read knobs` gives one entry per device. The `side_chain` field identifies the source if present. Knob settings look like `{"Threshold":"−30 dB"}`.

`knobs` lists only differences from the defaults or, when `preset` appears, from that preset. The same goes for the lanes in `pattern` of an Arpeggiator: pass them to `set_midi_pattern` after the preset. Knobs with curves appear by name only in `automated`.

The song keeps the name of the preset that a slot got last, and `preset` says it. A Moss up to 0.2.14 leaves that name alone when it loads another one, so a preset of ours whose knobs are all there goes first. `edited:true` means that something differs from the preset that has this name on this computer, and `knobs` lists what. Somebody else can have another sound under the same name, so in a shared song this does not always mean that a person has changed something. If this computer does not have that preset or cannot read it, `preset_note` says so, and `knobs` lists the differences from the defaults. For a slot without a name, Moss reports the preset of ours that needs the fewest knob changes, and only if it saves at least two of them, because for a single knob its value says more. A drawn lane of an Arpeggiator counts like a knob.

A Wave Synth, which is [not offered yet](editing.md#wave-synth), also has `modulations`, one line for each, as in `"LFO 1 to Filter Cutoff: 40 %, both ways, via Mod Wheel"`. An amount with a curve reads `follows a curve`. `macro_names` has the macros that somebody named. Points of drawn LFOs that are off are left out.

For built-in instruments and effects, pass `preset` and `knobs` straight to `set_effect`. If there is a `preset_note`, leave out `preset`, because the preset is not here and `knobs` starts from the defaults. Values round to display precision. Use `set_parameter` for external plug-ins. AU, VST3 and CLAP summaries list up to 100 knobs per slot. `more_knobs` counts the rest. If the plug-in isn’t running locally, `unknown` explains why. It also does for a Wave Synth that is silent because a newer Moss has changed it. `owner` identifies the owner when someone else controls it.

## read check

Use `read check` to find common editing problems in one pass without rereading the song. For example, send `{"kind":"check","from":"9","to":"17"}`. Moss follows playback, including loops, shared notes and trims. It recognizes notes that continue across a split.

Each table has `columns` and `rows`. Moss sorts by position except for `not_heard` and `effects_not_heard`, which follow mixer order. Tables show up to 50 rows. `more` counts the rest. For rows sorted by position, set `from` to the last position to check again from there. Rows at that position can repeat. If more than 50 rows share a position, you may miss some. Moss omits empty tables.

- `empty_regions` and `empty_muted_regions` list MIDI regions without notes. If `controllers` is positive, the region still contains controller events or automation. Check before deleting it.
- `overlaps` lists overlapping regions on one track. It ignores muted regions. For recordings, the audible region comes first, using the playback rule.
- `out_of_step` compares regions from the same recording pass on Quantize Locked tracks. The `what` field identifies `take` (different takes), `markers` (different flex markers), `flex` (different Flex modes), `timing` (position, stretch, loops or tempo following outside the quantization tolerance) or `crossfade` (different crossfades).

  `at` marks the start of the affected stretch or the crossfade seam. `apart_ms` gives the difference in milliseconds. For drift it gives the largest gap in that stretch. For crossfades it compares lengths and reports 0 if only the type or curve differs. Moss ignores length differences under 50 ms when the type and curve match.

  If one microphone falls out of step with the rest, one row per location compares it with one of the others. `set_tempo`, `write_tempo`, `edit_change`, `move_regions`, `trim_region`, `split_regions` and `set_region` (including `stretch_percent`) also report new rows and changes in distance in their own replies.
- `cut_by_sections` lists regions that cross section boundaries. Pickups can appear here too. Check whether the overlap is intentional.
- `unavailable_audio` lists audio in range that hasn’t arrived or can’t be read. Each file gets one row per track with the track, recording ID, name, kind, status, percentage received (`null` if unknown) and IDs of regions that use it.

  Kinds are `recording`, `sample` (only zones that actually trigger) and `plug-in sound` (a collaborator’s render, omitted if an older version can play). `downloading` means a transfer is in progress, `loading` means a local read, `missing` means nobody can send it now, `damaged` means the file is corrupt, and `unsupported` means that Moss reads no audio files on this system yet.
- `not_heard` lists silent tracks with regions and explains why. Causes include mute, mute automation throughout, a fader all the way down, `No Output` with no active sends, a muted downstream bus, a missing or bypassed instrument, an empty Sampler, missing or downloading recordings, and missing or failed plug-ins. If only some regions are affected, the row identifies them. Solo appears in `remarks` and affects only this Mac.
- `effects_not_heard` lists effects you can’t hear locally and explains why. `read strip` gives the same explanation in the plug-in’s `not_heard` field. If a plug-in cannot start because too many files are open, remove unused plug-ins, or wait if a bounce is running. Then choose Restart in the slot. Bypassing a plug-in keeps its process open.
- `unmapped_notes` finds notes without a matching built-in Drums pad or Sampler zone for that pitch and velocity. It lists the first position, count and note names by track. It includes loops and MIDI effects and skips regions in `not_heard`.
- `cut_notes` lists notes that the region end cuts short. `note` gives the number from `read region`. Notes starting before the left edge have no number.
- `struck_again` flags a pitch that starts again on the same track before the previous note ends. The second note cuts off the first. Within one region, use `remove_overlaps`. Select simultaneous starts and combine them with `join_notes`.
- `semitones` finds notes a semitone apart. It also checks minor ninths and the same interval across additional octaves. They must sound together for at least a third of a beat and at least 200 ms. Moss checks only audible MIDI tracks and skips drums. Listen before deciding whether to change anything.

`cut_notes`, `cut_by_sections` and `struck_again` ignore overhangs or overlaps shorter than a 1/64 note. When the same note recurs in loops and regions sharing notes, Moss reports the first occurrence and gives the count in `times`.

`semitones` includes MIDI effects. `cut_notes` and `struck_again` ignore them and identify affected tracks in `remarks`. These checks ignore the sustain pedal and sound tails.
