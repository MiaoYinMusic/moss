# Edit a project

[中文](../../zh/agents/editing.md)

Group related edits in [one request](actions.md#one-request). Where an action requires a separate request, send it alone. Find names in the [action list](action-list.md). [Read the project](reading.md) first to check IDs and ranges.

## Write regions

Give `add_audio` a `recording` from [read audio](reading.md#project-audio) and a song position `at`. For example, replace the ID in `{"do":"add_audio","recording":"0123456789ab","at":"5","track":"t2"}`. Moss plays the file to its end at its original speed, even for a take or a trimmed sample. A recording begins where the music began, behind its count-in. `trim_region` can uncover that. In a song made from a template, a recording that came with the template begins with its count-in, because the song does not know where the music began. An import begins with its first frame.

- Omit `track` for a new audio track at the bottom. If the given track is an audio track with room, Moss uses it. Otherwise it creates one directly below, in the same stack. Muted regions and loop repeats take up space. Edges can touch.
- The reply gives `region`, `track`, `new_track` (true or false), `start` and `end`. One Undo also removes the new track.
- To fetch someone else’s unused file, use `add_audio` itself. If the length is known, Moss adds the region while the file is on its way. Otherwise Moss asks for the file and reads its length. If asked to try again, check `read audio` first. Moss does not add a file while you record, and refuses one that is damaged, that it cannot read on this system yet, or that nobody has. Send edits that need analysis in a separate request after adding the file.

- `add_region` creates a MIDI region of the given `length`. Notes can extend past the end. Moss keeps their full lengths but cuts playback at the right edge. In this case the right edge stays fixed and the region must last at least 1 tick. The reply lists notes that extend past the end in `past_end`, numbered from 1 in `read region` order.
- If no notes extend past the end, Moss omits `past_end`. The region can still grow when you append notes. Use `add_notes` to add notes to an existing region.
- Note positions use song time by default. With `relative:true`, position `1` means the region start. Moss counts bars along the song’s bar lines, keeps the region start’s offset from the bar line, then counts beats in the destination bar’s time signature. For a length, copy interval or drum `step` in `bars`, Moss counts whole bars along the actual bar lines and uses the bar it reaches for any fraction.
- `drums` accepts pad names or General MIDI drum names. Built-in Drums accepts only keys it can play. `Low Tom` uses pad key 41 in Drums and General MIDI key 45 on other instruments.
- For a drum `step` in beats, each step follows the local time signature. `repeat_bars` includes the first bar. All repetitions must fit inside the region. Start every note in the first bar. Both the note starts and the region start must fit at their offsets in shorter bars. If they don’t, try moving the region to a bar line before repeating it.

This example repeats the first bar for a total of four bars. Drum steps default to sixteenth notes. `X` marks an accent.

```json
{"do":"add_notes","region":"r1","relative":true,"repeat_bars":4,
 "notes":[["1","1 beat",["C3","E3","G3"],90]],
 "drums":{"kick":"X...x...x...x...","snare":"....x.......x..."}}
```

## Notes and controllers

| Action | How to use it |
| --- | --- |
| `split_notes` | Give `regions` and optionally `choose`. Supply a list of song positions in `at` or divide each note into 2 to 500 equal `parts`. Moss combines cut points across regions that share notes and cuts once at each position. `added` counts new notes |
| `join_notes` | Within each region, combine selected notes of the same pitch. Keep the first velocity and extend to the latest end. `removed` counts the notes this eliminates |
| `remove_overlaps` | When selected notes of the same pitch overlap, shorten the earlier one to the next start. Leave simultaneous starts alone |
| `change_notes` | Move selected notes together by a signed length `by`, keeping their spacing. Omit `start` when using `by` |
| `stretch_midi` | Stretch notes and controllers together in `regions`. Give the target `length` or the `ratio` of new length to old. `left:true` fixes the right edge. Each entry in `changes` gives the new range and says whether the region now has independent content |

- Choose one velocity edit for `change_notes`. Set all velocities with `velocity`, scale by a percentage with `scale_velocity` or add an integer from −126 to 126 with `add_velocity`. For example, `"add_velocity":-10` lowers every velocity by 10. Differences stay intact until individual values reach 1 or 127. Both leave a [note with velocity 0](reading.md) as it is.
- The `choose` filter can match just some regions in `split_notes`, `join_notes`, `remove_overlaps`, `change_notes`, `delete_notes`, `transpose`, `legato`, `change_speed`, `quantize`, `swing`, `align`, `apply_groove` and `humanize`.
- `without_match` lists region IDs with no matches. Moss omits it if all regions match. The filter fails only if no notes match in any region. Naming a region someone else has locked still fails. For `pitch` in `choose`, give one pitch or the lowest and highest pitches.
- Use `numbers` to include only those numbers or `except` to exclude them. Both require a single region. For note or controller edits, `linked_regions` lists regions that change because they share content. This includes aliases in `without_match` or `left_out`.
- When regions grow automatically, `grew` gives new end positions by ID. Moss counts shared notes once across selected aliases. `split_notes` uses cut points from every alias. If different edges on regions sharing notes would give conflicting results for `legato` or `change_speed`, use `make_independent` first.
- Stop recording before editing notes in existing regions.
- Use `transpose` with `semitones` to shift MIDI notes by semitones. `12` or `-12` is an octave. Moss refuses a region if one of its chosen notes would leave keys 0 to 127. For regions given by name or as `selected`, the whole request then fails. With `all`, a track or a range, the other regions move, and `left_out` lists the refused ones. An alias with room still moves the notes that it shares with a region in `left_out`. For a whole recording, use `transpose` in `set_region`. Use `steps` and `scale` to move MIDI or Flex Pitch notes by scale degrees. For example, `{"do":"transpose","regions":"r5","steps":2,"scale":"C major"}` moves E to G and F to A. F♯ stays a semitone above the transposed F and becomes A♯.
- Scales follow `correct_pitch`. Both actions also accept `set_key` notation such as `Am`, `Bb` and `F#m`. Moss preserves vibrato and cent offsets from the nearest key. `notes_moved` counts moved notes. `outside_scale` lists notes originally outside the scale. `unisons` lists pairs of different notes that now sound on the same key at the same time. Each list holds up to 50 rows. `more_outside_scale` and `more_unisons` count the rest.
- Each drum key plays a different drum. With `all` or a range alone, Moss skips drums and lists them in `left_out`. Name the region or track to transpose drums. `changed_drums` lists the ones that changed. Use `take` only for recordings.
- `write_controller` and `delete_controller` accept a controller number or a name from the reply, such as `pressure`, `controller 74` or `pitch bend`.
- Put `write_controller` points before `to`. If Moss restores the previous value at `to`, `restored` gives that value. With no previous value, pitch bend, pressure, modulation wheel and pedals return to 0. Other controllers get no return point.
- A value of 0.5 or higher presses the pedal. If you delete a release event while the pedal was down, Moss releases it at the start of the deleted range.

## Regions

In `move_regions`, `"by":"-1 bar"` counts back one bar and keeps the offset from the bar line. Fractions use the bar you reach. For example, start at bar 1 with a change to 3/4 at bar 2. Then `1.5 bars` spans the first bar plus one and a half beats.

| Action | How to use it |
| --- | --- |
| `move_regions` | Set `track` to the destination of the top row. Row spacing stays intact. The default `overlap:"layer"` stacks regions. `trim` cuts away covered material underneath. `crossfade` also crossfades adjoining recordings. If trimming would affect a region whose notes someone else has locked, the request fails. Results include `tracks` and `at`. Trims also report `trimmed`, `deleted` and `split_off`. Moss omits regions whose only change is a new loop count caused by a change to the next region. `at` gives the requested position. The crossfade starts at the midpoint of the overlap. `trimmed` lists every shortened region. Regions moved together keep their stacking order |
| `copy_regions` | Use `track` and `overlap` as for a move. You can also specify the enclosing track stack to copy each region to its original track. Give `to` to place copies over existing regions. For multiple copies, each later copy overlaps the previous one according to `overlap`, as in separate requests |
| `move_regions` and `copy_regions` | Set `"automation":true` to move or copy the track automation under the regions, replacing the matching curves at the destination. The default (`false`) leaves track automation in place. Instrument parameter curves always travel with the regions. `left_out` lists any curves that couldn’t go along and explains why |

- Send `{"do":"capture_midi"}` alone to keep what the person played on a MIDI keyboard or with Musical Typing during the latest playback. You can do this after stopping. Starting playback or moving the playhead during playback clears the previous performance. `regions` lists the IDs of new or updated regions. Pass `step` to `undo` to take them back together. In the history this step is always called Record. The request fails if nothing new was played.
- `set_region` stores `gain_db` on MIDI regions. A live instrument can’t apply this gain. The reply lists affected regions in `gain_not_heard.regions`. Use `volume_db` in `set_strip` for the whole track or `velocity` in `change_notes` for the notes.
- Set `loop_until` in `set_region` to a position, `"next"` or `"off"`. For a position, Moss checks the next start on the same track only when the action runs. Only `"next"` follows later changes.
- If the position goes past the next start, `loop_until` in the reply gives the earlier stop by region ID. With no room, a named region gives an error. A bulk selection lists it in `left_out`. To change duration, set `stretch_percent` or `follow_tempo` in one `set_region` action and set the loop in another.
- Turning on a MIDI loop fixes the length of each pass. Turning it off keeps that length. Note and controller edits leave it unchanged. Use `trim_region` to move the edges.
- With `to`, `copy_regions` starts there. Otherwise, Moss searches after the originals at intervals of `every` until the whole group fits on its destination tracks. Repeat the request or set `times` from 1 to 500. The default is 1.
- The default interval spans the whole selection. A region that loops to the next region counts as one pass. Each round sorts copies by original start time. Each `at` entry corresponds to one entry in `regions`. The name in `as` refers to the first copy.
- Give `join_regions` at least two regions per track, or one that repeats with Loop. All passes of that one become a region with the loop off. Each track gets one region in the same undo step. Include any region that plays between them or move it away. Moss can also ask you to include the other half of a split if joining would change its sound. Unmute muted regions or leave them out.
- MIDI and unchanged consecutive parts of one recording join at once. You can use `as` for a single result. A broad selection can leave out a track, such as one with a single looped region. Check `left_out` for the reason.
- MIDI regions that a plug-in plays need the same gain, and only the owner of the plug-in can join them. Halves of one split with the same gain are the exception. Everyone can join those.
- A MIDI note or pedal held over from the other half of a split starts again at the split, unless both halves join. The Note Repeater and an Arpeggiator with Latch no longer stop at the end of each loop pass.
- If any track needs a new recording, send `join_regions` alone without `as`. Join MIDI separately from audio that needs a new recording. With `all` or a range, check `left_out` for tracks Moss refused before starting. The tracks accepted into the job change together. Read `result.regions` from the [job](actions.md#background-jobs).
- The new recording sounds the same. It includes region gains, fades, crossfades, gaps, Flex and pitch edits, Transpose, Reverse, Stretch and every loop pass. Moss records before track processing. Plug-ins, fader, sends and automation still apply during playback. Follow Tempo is on if any source region had it on. Moss keeps the old files. Undo to edit individual parts and fades again.
- `duplicate_part` preserves the link between split halves. When you copy part of a recording, ordinary fades keep only the portion in range. Try to include the entire crossfade when copying one.
- If you include the seam and only part of each side, the mix stays the same inside the range. Neither recording extends beyond it. Moss 0.2.3 shortens the fade to the remaining length when it opens the project. If you include only one side and omit the seam, the other recording stays behind. Fades apply only to recordings. Editing one end leaves the other unchanged.
- After `split_regions` or `slice_at_hits` splits a loop, only the last piece keeps looping. The reply maps original IDs to looping region IDs in `repeats`. To split every pass, turn off looping, make the passes with `copy_regions` and then split them.
- For audio regions, `set_region` also accepts `gain_db` (−30 to 30 dB), `transpose` (−24 to 24 semitones), `fine_tune` (−100 to 100 cents), `fade_in_curve` and `fade_out_curve` (−99 to 99), `fade_type` (`out`, `crossfade`, `equal_power` or `s_curve`), `reverse` and `stretch_percent` (25 to 400). Put a crossfade on the earlier region and set its length with `fade_out_ms`. Splitting inside a fade or copying both sides of a seam with `duplicate_part` keeps the original fade progress and length. Moss 0.2.3 shortens it to the remaining length.
- `read details` distinguishes the reverse switch from actual playback direction, `reversed`. With Slicing or Polyphonic Flex on, reversed regions play forward. `set_strip` lists them in `plays_forward`.
- To play a region backward, move it to a track with Flex off or bounce it first with `bounce_in_place`.

### Takes and comps

| Action | How to use it |
| --- | --- |
| `pack_takes` | Pack audio `regions` on one track into a take folder. Give `track` to gather recordings from several tracks there first. Take numbers follow creation or import order. The result gives `region`, original region IDs in take order in `packed` and the count in `takes`. You can use `as` |
| `unpack_takes` | Unpack `regions`. The current performance stays on the original track. Other takes start muted. Use `new_tracks:true` for a separate track per take. Each region uses the name of its take. Entries in `regions` and `tracks` correspond one to one |
| `edit_take` | Give `region` and a `take` or `comp` number from `read takes`. Set `name` to rename it or use an empty string to restore the original name. When `delete:true` deletes a take, `changed_comps` lists the comps that used it. Reread numbers after deletion. Shared folders change together. Only the person who recorded a take can delete it |

- MIDI regions can have takes too. `read takes` gives the number of `notes` in each. Use `choose_take`, `edit_take`, `flatten_takes` or `unpack_takes` without `new_tracks`. MIDI takes play as a whole. `comp` and `pack_takes` are for audio. `read region` with `take` shows the notes of another take without choosing it. Choose the take before you edit its notes.
- To let the person hear a take without choosing it, use [`audition_take` in `transport`](mcp.md#local-transport).
- `read takes` lists only what the region exposes. You can pass those parts straight back to `comp`. A completely hidden take has `hidden:true` and keeps its number.
- `choose_take` and `comp` apply together across Quantize Locked recordings of the same pass. `moved_with` lists regions that follow. If a microphone lacks the matching take from that pass, the action fails without changing anything.
- Each take in `comp` must cover its entire specified range. With `new:true`, Moss first saves what you hear as a new comp, then applies `parts`. Omit `parts` to save a copy alone. The result gives the region ID and comp number.
- By default `flatten_takes` makes one region per part. If a looping comp has gaps or multiple parts, turn off looping first. The transition still lasts 10 ms from the seam. Moss 0.2.3 plays a centered crossfade.
- For **Flatten and Merge**, send `{"do":"flatten_takes","regions":"r4","merge":true}` alone. You can include MIDI and audio folders together. Each folder becomes one region with the folder’s name. With `all` or a range, check `left_out` for folders Moss refused before starting. If the answer has a `job`, read `result.regions` from it. When the folders play whole takes, no new file is needed and `done[0].regions` is available at once. Undo to edit the takes again.
- If flattening conflicts with choosing a take or editing the comp, the server keeps the whole step it receives first. Moss takes back the later step and any subsequent steps that build on the same comp. The author receives `taken_back` in `yours`.
- The same rule applies when flattening one half of a split conflicts with rejoining the halves using `join_regions`. `moved_with` also includes other regions that follow on a track you named.

## Automation

- Give `write_automation` one of `points`, `line` or `hold`. Use dB for volume and sends, and −100 to 100 for pan. Built-in audio effects, MIDI effects and instruments use each knob’s own units.
- Use `read knobs` for names, ranges and units. Curves and `knobs` in `add_effect` and `set_effect` use the same names, such as `Kick Level` in Drums. Plug-in parameters use 0 to 1.
- If every choice looks numeric, use text for both knobs and automation. Examples include `"+1"` for Octave B and `"2"` for Unison. The `value` and `fixed` fields in `read knobs` are zero-based indices. Write the choice text back.
- Copy `value` from `read automation` or `returns_to`. Use `exact` when present to copy the precise knob or pan position.
- An item of a list that needs a newer Moss has `unknown` and an `exact` raw position. A write that gives a raw position past the last known item is refused whole. Use a newer Moss to copy it.
- Lines are straight in the control’s travel. To bend the line to the next point, add a third entry from −1 to 1, as in `["5", -60, 0.5]`. Above 0 it moves most at its beginning, below 0 most at its end. `read automation` gives `bend` for each point whose line is bent. Mute switches at its points and takes no bend.
- Two values at one position make a jump. Mute fades out over 4 ms starting at the point. Volume reaches silence at −96 dB. A point written at `to` lands 1/16 tick before it. At `to`, Moss returns to the old curve or fixed setting by default. With `keep_last:true` it holds the last value until the next existing point. If Moss returns to a different value at `to`, `returns_to` gives its setting and position (`at`).
- Deleting a range excludes `to` and preserves the curve outside it. If only equal boundary points remain from this deletion or the original write, Moss sets the fader or knob to that fixed value and removes the curve.
- Give `delete_automation` only a `target` to delete a whole curve. Other curves keep running. `points_on_curve` counts remaining points. For `thin_automation`, `tolerance` is a percentage of full travel from 0 to 100. Choices and switches use zero tolerance.
- On instrument tracks, regions store plug-in parameter curves. The instrument owner controls them. All loop passes share a curve. Before writing or deleting a range, turn off looping and use `copy_regions` to make independent passes. When you delete automation, locked points stay in place. `left_out` lists their regions and owners.

## Edit several channel strips at once

| What to change | Actions and arguments |
| --- | --- |
| Instrument | Give `add_track` both `kind:"instrument"` and `instrument`. On an existing track use `add_effect`. Built-in instruments are Synth, Drums and Sampler. For Drums, use drum names in `add_notes.drums`. The fifth entry in each note you read also gives the drum name |
| Track stack | Give `create_track_stack` a list of `tracks`, a `kind` (`folder` or `summing`) and, if you like, a `name` and a `colour` (`#RRGGBB`). Use `flatten_track_stack` to unpack a stack or `convert_folder_stack` to turn a Folder Stack into a Summing Stack. Both take the main track as `track`. In `move_tracks`, set `stack` to the destination stack or `null` for the top level. Duplicating or deleting a main track includes all subtracks. The `tracks` field in the `delete_track` reply lists every deleted track |

- Give `set_strip`, `set_output`, `add_send`, `add_effect`, `delete_track` and `duplicate_track` either `track` or `tracks`.
- Lists follow the supplied order. They must contain at least one entry and no duplicates. If any named track is unsuitable, the whole request fails. Singular results and `as` refer to the first item. The plural fields `tracks`, `sends` and `slots` give all IDs.
- Duplicates appear together in the given order below the last original track. The first channel strip determines the initial wet/dry mix for inserted effects. `duplicate_track` copies locally installed plug-ins. You own them on the new tracks. When you duplicate track settings with ⌘D, Moss skips other people’s plug-ins.
- When you delete a bus, surviving channel strips that fed it switch to their enclosing Summing Stack or Stereo Out. In the `delete_track` reply, `outputs` gives each new destination by channel strip ID. `lost_sends` lists the strip, send and former destination. `lost_side_chains` lists the strip, slot and former side chain source. `affected` lists deleted tracks and all strips that changed destinations or lost connections.

```json
{"label":"Organize the drums","actions":[
  {"do":"set_strip","tracks":["Kick","Snare"],"colour":"#3A7BD5","flex":"slicing"},
  {"do":"set_output","tracks":["Kick","Snare"],"to":"Drums"},
  {"do":"add_send","tracks":["Kick","Snare"],"to":"Room","level_db":-12},
  {"do":"add_effect","tracks":["Kick","Snare"],"effect":"EQ"}
]}
```

- In `set_strip`, `automation` switches automation only on the named channel strips. Both collaborators share this setting. Use `name` to give several tracks the same name, then distinguish them by short ID. The `to` field in `set_output` means the same as `output` in `set_strip`.
- Each named strip gets the specified value. For relative changes use `volume_by_db`, `pan_by` or `level_by_db`. Each stops at its own limit. Omit the corresponding absolute value. Other linked members move by the same amount as the first named member of their group. Each moves only once.
- Setting the level directly to −96 dB silences the whole group. When you raise it from silence, members that already had an audible level stay put. For multiple targets, `volume_db`, `pan`, `mute` and `level_db` give results by track or send ID, as in `"volume_db":{"t1":-10,"t2":-10}`. For one target these fields give the value directly.
- Sends link by position regardless of destination bus. `add_send` adds a send to every named channel strip. On other linked strips, it adds one only if the same position is the next free slot.
- Give `set_send` a `send` or `sends`. Or give `send` and `tracks` to change sends at the same position on those tracks. You can change level, bus, tap position and bypass. `remove_send` takes one `send` and also removes the linked sends at the same position. The default is `take_along:true`. Use `alone:true` or `take_along:false` to ignore groups.
- `moved_with` lists other tracks that actually followed the change. `left_out` explains which levels automation controls.
- `set_track_inputs`, `monitor_tracks` and `arm_tracks` prepare tracks for a recording. They change only this Mac and have no shared history or undo number. All three take `tracks`. In `set_track_inputs`, `first` starts at 1. Moss assigns consecutive inputs in track order, two channels per track with `stereo:true`. `monitor_tracks` is the I button of audio tracks, which lets the person hear the input. Give it and `arm_tracks` an `on` value. You can turn off linking in `arm_tracks` too.
- Send these three alone or at the end of a request, after all edits. So one request makes new tracks that are ready for a recording:

```json
{"label":"Two microphones","actions":[
  {"do":"add_track","kind":"audio","name":"Left","as":"left"},
  {"do":"add_track","kind":"audio","name":"Right","as":"right"},
  {"do":"set_track_inputs","tracks":["left","right"],"first":1},
  {"do":"monitor_tracks","tracks":["left","right"],"on":true},
  {"do":"arm_tracks","tracks":["left","right"],"on":true}
]}
```

- Moss checks track names before it commits the edits. If a name is missing, Moss rolls back the whole request. Fix the name and send the whole request again.
- If one of the three fails while applying local settings, for example because microphone permission was denied, the edits stay and keep their `step`. Its entry in `done` has an `error`, and Moss skips the ones after it. Send only the unfinished actions again, with a fresh ID. If you sent the action alone, the request fails.
- If tracks compete for an input, `arm_tracks` gives it to the first one you name. If saving inputs fails, both input assignments and record enable states stay unchanged.
- If macOS has denied microphone access, `monitor_tracks` cannot turn on, and neither can `arm_tracks` if that would enable a hardware audio input. This includes tracks that follow through groups and track stacks. The result and `read strip` show the actual inputs, monitoring and record enable states. `moved_with` also identifies tracks that lost record enable. These actions only prepare for recording.
- Always send `solo_tracks` alone. It applies only to this Mac. Give `tracks` and `on`. Groups follow by default. Use `alone:true` to change only the named tracks. Send just `on:false` to clear all solos. The `tracks` and `moved_with` fields list named and linked tracks respectively that actually changed, with their `soloed` states.

## Freeze tracks

```json
{"label":"Freeze the band","actions":[{"do":"freeze_track","tracks":["Bass","Keys"]}]}
```

- A [frozen track](../features/mixing.md#freeze-tracks) plays a file of its sound in front of the fader, on this Mac only. Give `track` or `tracks`. With the main track of a stack, Moss freezes the tracks in it. Send `freeze_track` alone and [check the job](mcp.md#check-or-cancel-a-job). `result.tracks` lists the frozen tracks, and `remarks` says why others stay live. There is no `step`, because the song does not change.
- An edit of the regions, notes, plug-ins or plug-in automation of a frozen track fails as a whole. The error names the tracks, and `frozen` lists their IDs. Send `unfreeze_track` alone, then the edit again. It answers at once with `tracks`, and with `remarks` for those that stay frozen. If the person froze the track, say that you unfroze it, or freeze it again when you are done.
- `set_strip` for volume, pan and mute, the sends and their automation work as before.
- A frozen track plays live again when others, an undo, a new tempo or an edit of a track that its side chain hears change its sound. Moss does not refuse such an edit. `read project` then shows `"freeze":"changed"`. Use `freeze_track` to freeze the track again.

## Groups

For `add_group` and `set_group`, give the full membership in `tracks` and only the switches to change in `settings`. The default for `set_strip` is `take_along:true`. The `moved_with` field lists other strips that changed. Use `alone:true` or `take_along:false` to change just the named strips. The window selection and local master switch for groups have no effect on these actions.

## Effects and routing

- In `add_effect`, `effect` can include a vendor and format, as in `"Acme Echo (AU)"`. If names match more than one device, Moss lists the choices. Give `set_effect` a `slot` or `slots`.
- In replies to `add_effect` and `set_effect`, `knobs` lists the knobs you supplied, and the Q that comes along with a new Type of an EQ band. If you gave a `preset`, it also lists those that differ from their defaults and those that a curve or somebody’s hand moves. All others are at their defaults. Each slot ID and knob name leads to the stored setting `fixed` and display `text`. During automation or a manual adjustment, `heard` gives the actual value too. Specify each knob only once.
- Every built-in instrument and effect has [presets](#presets), and `read presets` says in `good_for` what each one is for, except for the Synth. `knobs` go on top of the `preset`, as in `{"do":"add_effect","track":"Voice","effect":"Reverb","preset":"Vocal Hall","knobs":{"Decay":"3 s"}}`. A preset sets every knob, and in an Arpeggiator also the drawn pattern, so load it before you turn single knobs. The side chain, the curves, the samples and Root of a Transposer stay. The chords for single keys of a Chord stay, too, unless the preset is `Per Key` and brings its own. On a bus fed only by sends, Dry stays at 0% and Wet at 100%. Only a preset that has Dry at 0% itself brings its own Wet. A `Scale` in `knobs` switches off `More Scales` of the preset.
- The presets of Compressor, Limiter, Gate, Gain and EQ suit a part with peaks near −6 dBFS. If yours is quieter or louder, move `Threshold` of a Compressor or Gate by as much, `Input Gain` of a Limiter the other way, or use `set_threshold_from_sound` for each band of an EQ with a Range. Gain has no threshold. These need a `side_chain`: `Duck to Side Chain` of the Compressor, `Kick Ducks Bass`, `Kick Ducks Pads` and `Voice Ducks Music` of the Gate, `Room for the Kick` and `Room for the Voice` of the EQ.
- To throw one word into the echo, load `Vocal Throw` in a Delay with `Input` at 0 and write 100 on that word with `write_automation`. `Freeze` of a Delay or Reverb holds only what sounds when it goes from Off to On during playback, so write that moment as a curve, too.
- `match_loudness` listens to a Compressor for five seconds of the song and sets its Makeup Gain and turns Auto Gain off, so that the track is as loud as without it. Set the other knobs first, start playback at a typical part and send `{"do":"match_loudness","slot":"s1"}` on its own. The `job` returns `makeup_db`. Playback that stops earlier ends the listening, and what was heard until then counts. It refuses if the Compressor is off, if the person is trying a preset in it, if a curve moves Makeup Gain, Auto Gain or Mix, and if somebody turns another knob of the Compressor, draws a curve for one, changes its side chain, bypasses it, moves it to another track or opens another alternative while it listens. Then send it again. `step` is `null` if the knobs were right already.
- To move an effect, leave space at the destination. When you reorder or remove effects on one track, remaining curves follow their instances. Moss refuses to move a plug-in with parameter curves between tracks if either is an instrument track. `replace_effect` keeps the side chain for Compressor, Gate, EQ and third-party effects. For a built-in effect without a side chain, `lost_side_chains` lists the old connections.
- In `set_effect`, set `side_chain` to a track or bus ID, or to `null` to disconnect it. `set_strip` accepts `output:"No Output"`. Output pair 1 of a multi-output instrument stays on the original strip. Give `add_output_bus` or `remove_output_bus` a `pair` or `all:true`. If a bus you want to remove has subtracks, unpack it first. Otherwise the request removes nothing.
- `add_eq_band` adds a filter to an EQ without asking which band is free, as in `{"slot":"s1","knobs":{"Type":"Notch","Frequency":"50 Hz","Q":30}}`. The knobs have the names of `read knobs` without the band. What you leave out gets its usual value. The answer gives the number of the band in `band`. To change it later, use `set_effect` with names such as `Band 3 Gain`. Moss takes a band that nobody has set. Only if there is none, it takes one that does nothing or is off. If no band is free, turn off one without a curve first. A cut on one channel needs one of the bands 3 to 6.
- A bell or shelf of an EQ with a `Range` follows the sound. `set_threshold_from_sound` finds its `Threshold`, as in `{"slot":"s1","band":3}`. Set the Range first, and start playback at a part where the band has something to do. Moss listens for three seconds of the song, or until playback stops. The `job` then returns `threshold_db`, at which the loudest moment moves the band by its whole Range, scaled by Amount, or by less if that moment is shorter than the Attack. If the band heard nothing, nothing changes. Moss refuses at once if the EQ or the band is off, if the band is no bell or shelf, if a curve moves its Threshold, if Amount is 0%, or if the person is trying a preset in that EQ. If that becomes true while it listens, if somebody changes the band’s `On`, `Type`, `Frequency`, `Q`, `Channels`, `Range` or `Threshold`, or `Amount` or the side chain, or if you open another alternative, the job ends with an error and nothing changes.
- Use the same effect actions for MIDI effects. Their positions count separately from 1. For example, send `{"do":"add_effect","track":"Bass","effect":"Arpeggiator","knobs":{"Rate":"1/8 D","Swing":"60%"}}`. Give `set_midi_chord` the Chord `slot`, an input note name in `key` and up to six note names in `notes`.
- `set_midi_pattern` draws the pattern of an Arpeggiator, as in `{"do":"set_midi_pattern","slot":"s2","steps":"x.xxC-LH","velocity":[100,60,80,60]}`. In `steps`, each letter is one step: `x` next note, `.` rest, `-` tie, `C` all keys, `L` lowest key, `H` highest key. `velocity`, `length` (Step Length), `pitch`, `hits` and `chance` (Step Chance) take a list of whole numbers. Every lane you give is replaced as a whole. `steps` also sets how long the pattern is. `velocity` and `pitch` can have another length and then repeat on their own. With `from`, counted from 1, only the given steps change. The answer shows the whole `pattern`, without lanes in which nothing is drawn.
- `apply_midi_effects` writes notes into the specified `regions` and bypasses the track’s MIDI effects. Moss processes muted and audible regions separately. Notes in overlapping regions stay with their original regions. A sustained note across a split remains one note, and so does a key held over the edge of two recorded regions. If you name only one of those, steps, echoes and random notes are refused. Name both, also if only the pedal was held there. Otherwise echoes end at the edge. The arpeggiator processes chord notes together.

### Drums

- `set_pad` gives one pad another sound with all its 20 knobs: `{"do":"set_pad","slot":"s1","pad":"Snare","kit":"Long Low"}`. `kit` names a factory preset. `from` names another pad to take, of that kit or without `kit` of this slot. The kit Studio has each pad as in new Drums. The other pads and the knobs of the whole kit stay.
- Use the same pad names in `add_notes.drums`, `set_pad.pad`, `set_pad.from` and the `group` in `read knobs`. For example, `hat` and `Closed Hi-Hat` both name Closed Hat.
- The reply lists in `knobs` the Sound and what differs from the default. Curves go on and win over the new values, so `automated` lists the knobs of this pad that have one. Use `delete_automation` if they no longer fit.
- To load a whole kit, give `set_effect` a `preset`.
- For single knobs use `set_effect`, as in `{"Snare Sound":"Brush","Kick Sweep":"12 st","Room Decay":"0.8 s"}`. The knobs of a pad begin with its name, the eight for the whole kit have none. Changing only Sound keeps the other knobs of the pad.
- To make a kit fit a song, load the nearest one, swap single pads, then turn few knobs. Read `{"kind":"knobs","slot":"s1","group":"Snare"}` before that, because all knobs of Drums are four pages.

### Wave Synth

The Wave Synth is not finished. Only a Moss that was started with `MOSS_WAVE_SYNTH=1` offers it and these actions. “Synth” is always the older instrument.

| Action | What it does |
| --- | --- |
| `modulate` | Lets a `source` such as LFO 1 move a `target` such as Filter Cutoff by an `amount` from −100 to 100 percent of the knob’s travel. With `both`, which the window calls Both Ways, it moves to both sides of the knob. `via` names a second source that turns the amount up. On an assigned pair, what you leave out stays. `remove:true` takes it off |
| `draw_lfo` | Gives `lfo` 1 to 4 a ready `shape`, or a cycle of 1 to 16 `points` with `time`, `level` and `curve`. The points replace the old ones |
| `move_effect_inside` | Puts one of the seven effects inside the instrument at a `position` from 1 to 7. The reply lists the new order |

- A preset also brings the modulations and the names of the macros, and `macro_names` in the same action comes on top of it. The replies of `add_effect` and `set_effect` list only the knobs that you gave, because a preset sets hundreds.
- All other knobs are in `set_effect`, such as `{"Osc A Table":"Glass","Filter On":"On"}`. Its `macro_names` names the four macros, as in `{"Macro 1":"Wobble"}`. Knobs and modulations keep the names Macro 1 to Macro 4 for you.
- Curves on an amount use the name of the modulation as `knob`: `{"slot":"s1","knob":"LFO 1 to Filter Cutoff"}`.

### Presets

Use `read presets` with a slot ID or a built-in device name such as Reverb. Pass a listed `name`, including a preset saved by the person, as `preset` in `add_track`, `add_effect`, `replace_effect` or `set_effect`. It replaces the whole sound. `knobs` in the same action come on top of it. In `set_effect`, curves stay. `replace_effect` makes a new slot without them. A Sampler preset has the knobs but no samples, so the zones of the slot stay, too. A misspelt name brings up the three closest ones.

| Action | How to use it |
| --- | --- |
| `save_preset` | Saves the sound of `slot` under `name` for this device. If the name exists, the action fails unless you set `replace:true`. An instrument whose presets have categories needs a `category`. Effects take none, also if the presets that come with Moss have one. Optional `good_for` says what the preset is good for in a few words |
| `edit_preset` | Give the `preset` and the name of its `device`, such as Reverb. Give a new `name`, change `starred`, or move the file of a person’s own preset to the Trash with `delete:true`, not on Windows yet |

Send `save_preset` and `edit_preset` alone. Preset files are local to the profile and Undo leaves them in place. Ask before replacing a file with `replace:true` or moving one to the Trash. Factory presets can be starred or saved under a new name.

### Other people’s plug-ins

- Reads, checks and measurements distinguish two cases. If the sound is “on its way”, read again in a few seconds. If it won’t arrive, you see “missing here”. This can happen with someone else’s plug-ins on buses or Stereo Out. If the owner is offline, Moss tells you who needs to connect.
- When you can’t change another person’s plug-in or the notes it plays, `owner` identifies the owner. The reason explains your options. Adjust the fader, write channel strip automation, add your own effects, ask the owner to edit, or use `copy_regions` to copy the regions to your own instrument track and edit the copies.
- If someone else’s instrument still plays the regions after `move_regions` or `copy_regions`, `played_by` lists the instrument and owner.
- If this Mac has the plug-in, send `take_over` on its own. It works like Take Over in the window. Plug-ins that must stay together change owners together. Agree with the owner first, as they lose editing access. The change takes one step in history and you can undo it.

### Plug-in parameters and undo

- Send `set_parameter` alone. Use `parameter` and `value` to change one parameter or `parameters` to change up to 32 on one plug-in, as in `{"slot":"s3","parameters":{"Cutoff":0.7,"Resonance":0.2}}`. Keys can be names or IDs. Values range from 0 to 1.
- If any argument fails validation, nothing changes. Moss sends values to the plug-in one at a time. It saves separate history entries under one step number. Undo reverses them together. A misspelled name brings up the three closest matches. A plug-in saves all knob settings together, so you can’t undo just one knob. Each slot accepts only one request at a time.
- If a person just turned a knob, Moss first saves those settings to that person’s history. While a previous save is pending, `ActionRunner::perform` returns `NotYet`. Retry the original request after the next tick. Moss also saves on window close so the next person never gets credit for the previous edit.
- An accepted request returns `pending_step`. Moss saves each actual change separately. For a parameter request, `read history` shows only the last entry for the step. Moss queues a snapshot as it sends each value. Even if the reply arrives late, Moss uses the original author instead of guessing from the current counter. Check `parameter_steps` in `read history` for requests under the same agent name for the same person. Pages start with the newest requests. After reopening, only steps saved in history remain available.
- Find the matching `pending_step`. Wait for `finished:true` and check `step`. On success the numbers match. If the plug-in refuses, exits or saves no separate state, `step` is `null` and the reply explains why. The same happens to knobs that are still waiting when somebody else takes over the plug-in.
- If someone turns a knob before the plug-in takes its snapshot, both reads may return the same combined settings. Moss assigns those settings to the person. The agent can’t undo them. This also returns `step:null`. Check history and knobs before retrying. If the same slot changes later, undo those later changes first. The agent can’t undo a person’s edits.

## Sampler

- Give `add_zone` a `slot` and either a `region` or a `recording` from `zones` or `details`. Both use the whole source recording. Or send a separate file import job with `path`. `add_zone` covers C-2 through G8 (MIDI 0–127), even when other zones exist. The root is C3 (60), or for an imported file the pitch that Moss hears in it. Give `set_zone` a `zone` and the fields to change. Use seconds for times. Set `loop_seconds:null` to turn off looping. `loop_in_release` lets the loop go on after the key is up, and `back_and_forth` turns it around at each end, without a crossfade. `crossfade_seconds` needs that much of the file outside of the loop. If Slice mode is active at the playhead, moving a shared edge trims the adjacent zone too.
- `add_round_robin` gives a `zone` another recording that takes turns with it, from a `region`, a `recording` or a `path`. Cents, gain and pan start as those of the zone. In `read zones` it follows its zone with `round_robin_of`. Change its trim, loop, cents, gain and pan with `set_zone`. Root, keys, velocities, choke and slices belong to the first zone. `remove_zone` on that removes all of them and names them in `round_robins`.
- With `path`, send `add_zone` or `add_round_robin` alone and poll its `job`. If the file is missing, the job reports the path and adds no sample.
- `find_loop` listens to one `zone` and sets a loop with its crossfade in the steady part. Setting the loop turns off Back and Forth. `map_by_pitch` listens to the samples of a `slot`, sets root and cents and puts the borders between keys in the middle. A round robin gets the cents that bring it in tune with its zone. A sample whose file is missing or cannot be read keeps its keys, and so do the recordings that take turns with it. `result.left_out` gives each `zone` and the `reason`. A sample without a steady pitch also keeps its keys and is not listed there. Send each alone and poll its `job`. If Moss finds nothing, it says so and changes nothing.
- Give `slice_zone` a `zone` and a method. Use `by:"equal"` with `count`, `by:"transients"` with `sensitivity` (0–100), `by:"beats"` with `division` and optional `tempo`, or `by:"frames"` with a `frames` list. Positions are absolute file frames at 48 kHz. Without `first`, Moss looks for the lowest free run from C1. If none fits, the action makes no changes. Set `first` to share keys on purpose, or remap or remove the other samples. Choose `mapping` (`chromatic`, `white` or `black`). The reply lists each slice’s ID, key, start and end. `shares_keys_with_other_samples` warns when another sample sounds on the same keys. Changed ranges lose their loops.
- For one edit, use `set_zone` with `key`, `insert_frame`, `border_frame` or `join_left:true`. Move or remove a border by naming the slice to its right. Occupied keys swap.
- `map_zones` assigns consecutive keys starting at `first`, from the lowest current root to the highest. Give `slice_region` an unmuted audio `region`. By default it slices at transients and writes matching MIDI notes. If the last loop pass plays only in part, Moss also cuts at the loop end.

## Flex Pitch

- Give `set_strip` the setting `flex:"pitch"`. Each Flex Pitch action accepts `take` to edit a specific take. Specify the take number when a comp is playing. All regions that use the take play the change. The reply lists them in `linked_regions`.
- Give `correct_pitch` a `region`, a scale such as `scale:"A minor"` and a `strength` percentage. Omit the scale to use the song’s local key signature. Give `set_pitch` a list of `numbers`. You can set `pitch` or `shift_cents` and adjust `drift_in`, `drift_out`, `vibrato`, `gain_db` and `formant`.
- Give `move_pitch_notes` a `by` offset or set `at` and `length` for one note. Numbers start at 1. Counting back in bars works as in `move_regions`. Expose any trimmed note edges before moving them.
- Reread numbers after splitting or joining. To undo a split with `reset_pitch`, select both halves. If a split remains, the reply includes `split_kept:true`. Give `notes_from_audio` an existing instrument `track` or omit it to create one.
- Without `scale`, `correct_pitch` uses the key signature at each note’s midpoint. The reply lists the keys in `scale` and gives `key of the song` in `scale_from`. For transposed regions, Moss uses the pitch you hear. If the song has no key, the request fails. Supply `scale`.

## Tempo, time signatures and sections

When `set_signature` changes meter mid-bar, the reply includes `shortened_bar` (with `bar` and `length`) and `later_bars_renumbered:true`.

| Action | How to use it |
| --- | --- |
| `edit_change` | Set `kind` to `tempo`, `signature` or `key`. Identify the existing change with `at`. Give `to` to move it or `delete:true` to delete it. For a time signature, `to` uses the bar number after the move, just as when you drag it in the window. At the start of the song you can only change the value |
| `set_tempo` | When you insert a tempo point in a ramp, omit `bend` to continue the ramp. The result gives position, tempo and bend |

`remove_sections` ignores duplicate IDs and removes each section once. A `write_tempo` ramp changes tempo every sixteenth note from its start. A ramp no longer than a sixteenth note jumps to the new tempo at its end.

## Keys, chords and colors

- Give `set_key` a position `at` and a `key` such as `"Am"` or `"Bb major"`. It lasts until the next key signature. The reply gives the end, as in `{"at":"1","key":"Am","to":"9"}`.
- Key signatures leave recordings and notes unchanged. Use `"remove"` to delete a change. At the song start, replace the key or undo the step that set it. With `transpose_chords:true`, chords starting in the range move from the old key to the new one. `chords_transposed` counts them.
- If the original key is unknown, Moss refuses to transpose chords. You can also move or delete a key signature with `edit_change` and `kind` set to `key`.
- If nobody has chosen a key, Moss leaves it unset instead of assuming C major. `look` omits `keys`. Like Logic Pro, the window displays C until someone chooses a key.

`write_chords` replaces chords from `from` up to but excluding `to`. Give each row a position, a chord symbol and optionally a length. Without a length, the chord lasts until the next row. The last chord ends at `to` or at the end of the bar if you omit `to`. Use `N.C.` for a gap.

```json
{"do":"write_chords","from":"1","to":"5","chords":[["1","Am7"],["2","D7/F#"],["3","Gmaj7"],["4.3","N.C."]]}
```

- Add one chord with `add_chord`. Give `set_chord` a short ID in `chord` to edit `symbol`, `at` and `length` together. `copy_chords` copies chords and gaps from `from` up to but excluding `to` and places them at `at`. `times` sets the number of copies.
- Give `delete_chords` a list of IDs in `chords` or a range with `from` and `to`. A range cuts away only the part inside it.
- In `set_section` and `set_marker`, `colour` accepts `#RRGGBB` or the track menu colors Red, Orange, Yellow, Green, Blue, Purple and Pink. Use `default` to restore the default color.

## Quantize, swing and align

| Action | How to use it |
| --- | --- |
| `flex_marker` | Give an audio `region` and either a transient number `hit` from `read flex` or a source frame number `frame`. Move it to a song position with `to` or by a signed length with `by`. Omit both to anchor it in place. Use `delete:true` to remove the marker. `held` lists neighboring transients that stay fixed. `moved_with` lists other Quantize Locked regions that share the markers. An active Flex mode stays on |

- All five actions below accept `choose`. With this filter, only notes or transients starting at or after `from` and before `to` change. Controllers stay put. For recordings, use `hit` numbers from `read flex`. Unselected transients stay in place. Each locked microphone has its own transients. Unselected ones on that track also stay fixed. Transients less than 20 ms apart count as one hit.
- For example, `{"do":"quantize","regions":"r1","grid":"1/16","strength":80,"choose":{"except":[3,7,12]}}` keeps hits 3, 7 and 12 in place and moves the rest 80% of the way to the grid. Only MIDI notes support `pitch` and `velocity` filters.
- Moss collects note starts and audio transients, calculates their destinations and moves them together. It changes note starts and places flex markers on recordings, preserving pitch. If no transient moves, Moss adds no markers and leaves Flex and tempo following alone. `flex_enabled` lists tracks where Moss turned on Flex. `follow_tempo_enabled` lists regions where it turned on tempo following.
- If any Quantize Locked microphone uses Flex Pitch, it keeps its tuning and the others switch to Flex Pitch too. Otherwise the group uses Slicing. `switched_to_slicing` lists tracks that changed from another mode.
- When you move Flex Pitch notes, markers that only anchor note ends appear in `items` in `read flex`. They stay out of `hits`, take no transient numbers and skip quantization. A note end that coincides with the next start counts as one hit. `hits_moved` includes transients that move along with the markers on either side.
- Moss skips tracks with reversed regions to preserve playback direction. It also skips files that are missing or damaged, or that it cannot read on this system yet. Naming an affected target gives an immediate error. Moss waits only for loading or analysis. If any microphone file is missing from a Quantize Locked pass, the whole group stays put. A grid of `"1 beat"` follows time signature changes.
- Notes and controllers can’t move into muted parts or beyond playable edges. `could_not_move` counts events that couldn’t move. `controllers_moved` counts controllers that moved.

| Action | What it does |
| --- | --- |
| `quantize` | Uses the same grid and strength calculations as the window. `swing` places the second step of each pair (1–99%). `strength` sets how far to move (0–100%). `range` uses displayed ticks. Add `min_ms:15` to move only starts at least 15 ms from the grid. Moss measures the distance to the swung grid across tempo changes before applying strength. For Quantize Locked tracks, `moved_with` lists linked audio regions |
| `swing` | Moves the midpoint of each pair of steps from 50% to the specified percentage. It bends time without snapping to the grid, preserving small variations in timing |
| `align` | Moves starts toward those on another track, such as bass toward kick. Reference regions stay fixed even within the selection. Use `make_independent` first for regions sharing their notes. Unmatched starts move in proportion between matches. Beyond the outer matches, the original region edges serve as anchors |
| `apply_groove` | Reads how early, late or strong each step is on one track and applies that groove to others. As with `quantize`, it first moves each start to the nearest step. Choose a grid fine enough to separate the fastest notes. A multi-bar groove keeps steps separate by bar even across time signature changes |
| `humanize` | Varies timing or velocity at random. At least one of `timing_ms` and `velocity` must be positive. The same seed gives the same result. Notes stop at region edges and shorten at the end if needed. The region never grows. Notes already extending past the edge keep their length |

- **“Make the whole song swing.”** Use `swing` with `regions` set to `"all"`. Set `grid` to the note value to swing in pairs (`"1/8"` or `"1/16"`) and `amount` to a percentage from 25 to 75. Notes, pedals, pitch bends and audio transients move together without snapping to the grid. Recordings keep their pitch. One request takes one history row. To adjust the swing later, use the same `regions` and `grid`. Put the current percentage in `now` and the new one in `amount`.
- **“The drums and bass are out of time.”** Use `align` with the bass in `regions`, drums in `to` and the person’s choice of `strength`. Set the maximum distance to a drum hit with `within` (default `"1/32"`). Starts that close move directly toward the hit. Starts in between move in proportion.
- Moss edits a source only once even if aliases or loops use it in several places. All five actions list regions sharing content with other selected regions and looped regions, including looped audio, in `shared_or_looped`. You hear the change everywhere the source plays. `linked_regions` lists unselected aliases.
- Actions calculate the grid from named or selected regions. The Piano Roll uses open regions. For a note in several selected places, Moss uses the earliest start in the selection. It also moves each controller and each transient in a recording pass only once.
- Overlapping Quantize Locked groups form one group. Moss follows shared microphones to the last one. All follow the first reference track. Alignment and groove references use actual playback times on every pass. A note that sounds from a trimmed left edge counts. A note continuing across a split doesn’t.
- As a reference for `align` or `apply_groove`, a comp gives the transients of the take selected for each part. The five actions and `flex_marker` can’t move a recorded comp itself. Choose a single take or use `flatten_takes` first. A Quantize Locked group shares the first recording’s transients. Unnamed microphones follow too. `moved_with` lists them. `reset_flex` and Flex Pitch note moves follow the same links.
- On locked tracks, regions that sound together less than 50 ms apart count as one pass. They share markers by file frame, preserving timing differences between microphones. Different file lengths, trims and splits can move together. Every loop pass counts. If recordings from one pass drift apart by 50 ms or more, differ in stretch or tempo, or have misaligned loops that prevent a joint move, Moss leaves the entire pass alone. Named targets give an error with the difference. Bulk selections report them in `left_out`.
- Match the recordings first or turn off `quantize_locked` for the group. The `flex` setting in `set_strip` also applies across locked tracks. When `flex_marker` moves a hit, neighboring markers that only hold positions give way within 20 ms.

## Files and measurements

- Read [Background jobs](actions.md#background-jobs) first. Before finishing a slice or a bounce in place that mutes or deletes originals, Moss rechecks the sound sources. Changes to regions, tempo, effects in use, side chains, incoming signals, or volume, pan and automation included in the file cancel the entire edit. Submit it again.
- A new Sampler track has its own channel strip. The sample already includes the effects. Moss leaves behind the original track’s volume, pan, mute, output, sends and effects. See `remarks`.
- `export` (including stems), `bounce_in_place` and `slice_region` first check the sounds you would hear in the result. If a file is downloading, missing or damaged, or if Moss cannot read it on this system yet, Moss names one file and gives the total if several are affected. It writes none of the batch. Use `read check` to identify the files. On Linux and Windows, `bounce_in_place` is not available yet, so use `export`.
- Moss also stops if someone else just edited a plug-in or its notes and the new sound hasn’t arrived. It tells you whose sound is coming or who is offline. It ignores muted or buried regions and, for mix exports, tracks that don’t reach Stereo Out. If you intend to proceed without the missing sounds, add `"without_missing":true` to the action. Moss uses older sounds when available and notes them in `remarks`. In this case `original:"delete"` only mutes the original regions and keeps them in the project. Even with this option, `slice_region` needs every recording used by the region when rendering starts.
- A bounce from the window still allows missing sounds and warns you afterward. If new audio is on its way, Moss refuses the first attempt. Check `remarks` for track and mix measurements and `error` for an audio region alone. For a download, check progress and measure again when it finishes. For a missing file, ask someone who has it to connect or recover the original.
- With several `tracks` in `export`, files last as long as the mix, including tails even with `from` and `to`. A track that rings out beyond the mix, such as a muted track exported separately, gets a longer file. For a single track, the file ends with its own tail.
- To recombine stems, choose channel strips that feed Stereo Out directly, including reverb and delay returns. Leave out the original tracks feeding those buses to avoid counting them twice. Stems exclude processing on Stereo Out itself. Moss exports a named muted track separately and notes its absence from the mix in `remarks`. A silent track with no instrument gets a separate line with its name.
- `export` writes 32-bit float WAV at 48 kHz, as loud as the song is. Choose `bits` 16 or 24, `sample_rate` 44100 or `file:"m4a"` (AAC with 256 kbit/s, without `bits`, only on a Mac). `normalize:"on"` brings the true peak to 0 dBTP, or to -1 for M4A, and `"overload_protection"` only turns down what is above that. `levels` in the result has `loudness_lufs` and `true_peak_dbtp` of each of the `files`, in the same order, with `null` for silence. These are the numbers of `measure`, but a file of the mix or of `tracks` includes its tail, which `measure` leaves out, and up to 30 seconds of what rings in from before the range, not 10. So they can differ where something rings on.
- `export` writes the whole song, or the part between `from` and `to`. In place of them, `range` takes what a person can choose in **File → Bounce → Project or Section…**: `"song"`, `"cycle"`, also while the cycle is off, or `"selected"`, the time from the first start to the last end of the regions that the person has selected. The file is still the whole mix of that time. `regions:"selected"` is something else: it writes a file for each of these regions.
- With `tracks` or `regions`, `name` says how `export` calls each file, such as `"{number} {name} Night Drive"`. `{name}` is the name of the track or region, and `{number}` the number that a person sees beside the track, with at least two digits. Buses that are not shown there have the numbers after the last one. Default is `{name}`. If two files would have the same name, the second one gets a 2. `files` in the result has the paths. The mix is always `Mix`.
- With `"include_tempo":true`, a WAV file of `export` says its tempo, its number of quarter notes and its time signature, in the `acid` chunk, which some programs for loops read. A file with a tail, or whose length is no whole number of beats, is marked as one that does not repeat. If the tempo changes in a file, it says none of this, and `remarks` says so. M4A has no place for it.
- Each export goes into a new `Export N` folder in the project. Cancellation removes the folder if empty. A named track without exportable regions or a named region outside the range stops the whole request. For bulk selections, `left_out` lists regions outside the range.
- For a bounce in place that mutes or deletes the originals, use export instead if a bus receives input from outside the group. If subtracks send outside the group, bounce them separately or use `original:"leave"` to keep the original sound and mute the new regions. If a source track has an active pre-fader send, set `files:"track"` and leave `include_volume_pan` off, so the fader and pan stay on the channel strip. Or bypass the send first.

### Measurement and normalization

- Measure a mix or track. `Stereo Out` means the mix, including local solos. A single track measurement ignores solo, includes pan and excludes send returns. Mix measurements and exports note local solos in `remarks`. For a single track, Moss explains if a mute on the track, stack or bus, or a disconnected output, keeps it out of the mix.
- For track and mix exports, bounces and measurements, Moss plays earlier material first so sustained sounds carry into the range. Exports and bounces include tails from the preceding 30 seconds. Measurements use 10 seconds. If a Reverb or a Delay holds a sound in that time, Moss also includes tails from that far before the hold, and before an earlier hold that this one has caught. Held notes and notes sustained by the pedal play from their starts. Moss goes back at most 60 seconds and reports any lost attacks in `remarks`.
- This lead-in stays out of the measurement or file. When processing only the right half of a split, Moss includes notes crossing the split and excludes tails of other notes from the left half. In `bounce_in_place`, `remarks` identifies tracks and slots that lose side chain signals. For sustained notes across a split, bounce both halves together with `files:"one"` to avoid overlapping tails.
- Measuring a Folder Stack combines its channel strips into one signal, including mutes and automation. Measurement runs in the background. Rendered audio stays in memory. Moss writes no file and shows no export notification. `remarks` groups identical notices by track or row number. It covers mutes, absent instruments, missing or outdated audio and inactive effects. This includes samples that haven’t arrived yet but that notes already trigger.
- Peak, RMS and six frequency bands use dBFS. The bands divide at 60, 120, 500, 2,000 and 8,000 Hz. Silence gives `null`. `true_peak_dbtp` measures true peak between samples in dBTP with fourfold oversampling under ITU-R BS.1770 Annex 2. Tables for `tracks` and `each` omit this column.
- `loudness_lufs` gives integrated loudness using the same meter as region measurements. It’s `null` for less than 400 ms of audio or a level below the gate.
- `tracks` measures several tracks in list order. Set `each` to a length such as `"1 bar"` or `"1 beat"`, or to `"section"`. Moss measures only the part within range. For `"hit"`, select one audio region or audio track. Each measurement runs from one transient to the next, up to 250 ms. With `tracks` or `each` you get `columns` and `rows`. Each row gives `track`, `from`, `to`, `peak_dbfs`, `rms_dbfs`, `loudness_lufs` and `bands_dbfs` in that order.
- Each row lists six bands from low to high according to `band_edges_hz`. Transients add `seconds` from the song start and `strength`. Loudness filtering continues across intervals on the same track. The limit is 500 rows per request. Split longer measurements by track or time.
- Give `normalize_regions` either `true_peak_dbtp` or `loudness_lufs`. Set `group` to `all`, `per_track` or `individually`. Normalization replaces existing region gain. The default `all` applies the same gain to every region. The reply gives final `gain_db` by region ID and lists limited and skipped regions separately. Skipped regions keep their original gain.

### Templates

- `save_template` keeps the project as it is now as a [template](../guide/key-commands.md#templates). Give only a `name`, never a path. The project does not change. After a successful save, `result.template` gives the name and `remarks` names plug-ins that did not give Moss their last settings. Read `{"kind":"templates"}` for the names that exist.
- If a template of this name exists, Moss refuses. Ask the person before you set `"replace":true`. Nobody can undo that.
- If the same Moss instance accepts a newer save for the same template before this one gets its turn to write, the older job ends with an `error`.
- Moss also refuses during a recording, while files of the others are on their way, and if the template is open as a project.
- Agents cannot begin a project from a template, because they work only in the open project. A person does that in **File → New from Template**.

### Import

- Give `import_audio` and `import_midi` a `path` and song position `at`. Audio also accepts an existing `track`. If someone deletes that track during import, `remarks` tells you which new track holds the recording.
- For audio you can replace `path` with `paths`. Give 1 to 64 files and omit `track`. Moss creates one track per file in order, all starting together. One job takes one undo step. If one file fails, Moss imports none of them. Both `tracks` and `regions` follow file order.
- MIDI imports list skipped content in `remarks`. They always create tracks at the end of the top level, regardless of the window selection.
- `do` checks whether the path is absolute and has no hidden parts. Poll `job` for file errors. If a file is missing, the job reports its path and makes no edit.
- Use only absolute paths the person supplies. Moss opens files for reading only. It rejects directories. Neither the supplied path nor the path after resolving links may contain a file or folder name that starts with a dot. Remember that imported files also go to collaborators.
