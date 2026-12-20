# Key commands and mouse gestures

[中文](../../zh/guide/key-commands.md)

Click the area you want to edit, then use the keys in the tables. See [Region boundaries when editing notes](#region-boundaries-when-editing-notes) near the end and [Current limitations](#current-limitations) for reserved keys and missing features.

⌃ means Control, ⌥ Option, ⇧ Shift, ⌘ Command and ⌫ Backspace. In text fields you can type normally, including spaces. Moss treats the Chinese punctuation ，。；·／ as comma, period, semicolon, backtick and slash respectively. On Linux, use the keys in the Linux column: ⌘ becomes Ctrl, ⌃ becomes Ctrl+Alt, ⌥ is Alt and ⇧ is Shift. Five keys move instead, so that they do not clash with another command or a key the desktop keeps: ⌃⌘B is Ctrl+Alt+Shift+B, ⌥⌘A is Ctrl+Alt+Shift+A, ⌃⌘F is Ctrl+Alt+Shift+F, ⌃L is Ctrl+Alt+Shift+L and ⌃⌘⌫ is Ctrl+Shift+Backspace. Mouse gestures with ⌘ use Super, those with ⌥ use Alt and those with ⌃ keep Ctrl, as [Moss on Linux](linux.md#command-click-is-super-click) explains. Same means the key or gesture is the one a Mac uses. Keys named in the Result column are Mac keys. The Linux column covers what Moss has today, so the keys under [Current limitations](#current-limitations) are Mac keys only. Not on Linux yet marks a command whose feature [Moss on Linux](linux.md) lists as not available there yet.

## Transport and ruler

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Transport | Space / ⇧Space | Space / Shift+Space | Play or stop / play from the start of the selected regions. With no region selected, both work alike. Click Stop to stay in place. Click again to return to the beginning or the left cycle locator |
| Transport | Return / ⌥Return | Enter / Alt+Enter | Go to the project start / end of the last region |
| Transport | , / . | Same | Go to the previous or next bar line. During playback, press comma on the first beat to go back a bar |
| Transport | / | Same | Enter a position. Return confirms and Esc cancels. Focus returns to the previous editing area |
| Transport | C / K / ⇧K | C / K / Shift+K | Toggle cycle / metronome / count-in. In Settings, Count-in offers Off, 1 Bar (default) or 2 Bars. It sounds only before recording |
| Cycle | U / ⌘U | U / Ctrl+U | Set the locators from the selection and turn on cycle. U rounds both ends to bar lines. ⌘U keeps exact positions. Selected sections, markers or chords set the range too. With no selection the range stays put |
| Ruler | Click or drag in the lower half, or ⇧-click empty track space | Click or drag in the lower half, or Shift-click empty track space | Move the playhead |
| Ruler | Drag a range in the upper half | Same | Turn on cycle. Drag an end to resize or the middle to move. Click to toggle. ⇧-click to adjust the nearer end. Turning cycle off keeps the range. With cycle on, playback starts at the left locator |
| LCD | Drag a number vertically / double-click it | Same | Increase or decrease / type a value. Show bars, beats, divisions and ticks, elapsed time or both. The tempo display shows and edits the tempo at the playhead. Click Key to edit the current key signature. Narrow windows hide Key |

## Global tracks

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Global tracks | Right-hand button above track headers or G / ⌥G | Right-hand button above track headers or G / Alt+G | Toggle global tracks / choose which to show. From top to bottom they are Arrangement, Marker, Tempo, Signature (time and key) and Chord. On first opening a project on this Mac, Moss reveals existing sections, markers, key changes or chords, including newly received shared content |
| Global tracks | View menu | Same | Toggle individual rows. ⇧⌘A, ⇧⌘K and ⇧⌘T toggle Arrangement, Marker and Tempo. Moss saves visibility separately for each person |
| Sections and markers | Right-click → Color | Same | Recolor the selection. Default restores colors by name for sections and gray for markers |
| Sections | Click + in the header / double-click / right-click | Same | Append an 8-bar section / rename / choose Intro, Verse, Chorus, Bridge or Outro |
| Sections | Drag / ⌥-drag / drag a boundary | Drag / Alt-drag / drag a boundary | Move the section with all track contents between sections / copy / change length only |
| Sections | ⌘T / ⌫ / U | Ctrl+T / Backspace / U | Split at the playhead / clear contents, then press again to remove that time / cycle the section |
| Markers | ⌥' / ⌃⌥' / ⌥⇧' | Alt+' / Ctrl+Alt+' / Alt+Shift+' | Create at the nearest bar line to the playhead / exactly at the playhead / at the start of the first selected region with its name. The + in the Marker header uses the nearest beat |
| Markers | ⇧' / ⌥⌫, drag / ⌥-drag / ⌥-click | Shift+' / Alt+Backspace, drag / Alt-drag / Alt-click | Rename / delete the marker at the playhead. Move / copy / jump to the marker |
| Markers | ⌥, / ⌥. and ⌃⌥C, ⌃⌥, / ⌃⌥. | Alt+, / Alt+. and Ctrl+Alt+C, Ctrl+Alt+, / Ctrl+Alt+. | Jump to the previous or next marker and set locators. ⌃⌥C cycles the current marker. ⌃⌥, and ⌃⌥. cycle the previous and next markers |
| Tempo | Double-click or use Pencil / drag a point vertically / horizontally | Same | Add a tempo point / change tempo / change position |
| Tempo | Drag a step corner / double-click the dot halfway along a ramp | Same | Make a ramp and bend it / return to a step. You can also right-click and choose Ramp to Next Tempo |
| Tempo | ⌘C / ⌘V / ⌫ | Ctrl+C / Ctrl+V / Backspace | Copy selected points / paste at the playhead / delete. You can change the opening tempo but cannot delete it |
| Time and key signatures | + on Signature / right-click | Same | Add a time or key signature in the playhead bar / the clicked bar. Time signatures occupy the upper half and keys the lower half |
| Time and key signatures | Double-click empty space or click with Pencil / double-click a signature / drag / ⌫ | Double-click empty space or click with Pencil / double-click a signature / drag / Backspace | Add / edit / move to a bar line / delete. You can edit the opening signatures but cannot delete them |
| Key signatures | Choose the tonic and major or minor, or type a key such as Bbm | Same | By default, chords starting here and before the next key transpose together. Clear Transpose Chords to change the signature alone. Recordings and MIDI notes stay unchanged. Like Logic, Moss shows C for an unset key. Press Return or click OK in the dialog to set C major. Esc leaves it unset |
| Chords | + or Navigate → Create Chord / double-click empty space, use Pencil or right-click → Create Chord | Same | Add the current key’s tonic chord at the snapped playhead / clicked grid position. It lasts up to one bar and stops at the next chord. The editor opens immediately. Esc keeps the new chord. If a chord already starts there, Moss opens it instead |
| Chords | Double-click or right-click → Edit Chord… | Same | Type a name such as F#m7/A or choose Root, Type, Extensions and Bass. Return confirms and Esc cancels |
| Chords | Tab / ⇧Tab | Tab / Shift+Tab | Confirm and go to the next / previous chord. At the end, Tab proposes one more bar, or one step with beat or division snap. Without a change, Tab, Return or OK extends the previous chord. Esc, Cancel or clicking outside cancels the proposal |
| Chords | ⇧-click / ⌘A / drag / ⌥-drag / ⌥-click | Shift-click / Ctrl+A / drag / Alt-drag / Alt-click | Toggle selection / select all chords / move selected chords / copy / jump to the chord start |
| Chords | Drag a boundary / ⌘X, ⌘C, ⌘V / ⌫ | Drag a boundary / Ctrl+X, Ctrl+C, Ctrl+V / Backspace | Resize both sides of a shared boundary together / cut, copy, paste at the playhead / delete. Chords can have gaps. A newly placed chord covers any overlap |

## Snap and zoom

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Tracks area | ⌘G / backtick | Ctrl+G / backtick | Toggle Snap to Grid / Catch Playhead Position. Snap offers Smart, Bar, Beat and Division |
| Tracks area | Z | Same | Fit the selection or show everything if nothing is selected. Press again to restore the view |
| Tracks area and Piano Roll | ⌘→ / ⌘←, ⌘↓ / ⌘↑ | Ctrl+Right / Ctrl+Left, Ctrl+Down / Ctrl+Up | Zoom in / out horizontally, in / out vertically |
| Tracks area and Piano Roll | ⌃⌥-scroll or pinch | Ctrl+Alt-scroll or pinch | Zoom horizontally around the pointer |
| Dragging | Press ⌃ / ⌃⇧ after starting the drag | Press Ctrl / Ctrl+Shift after starting the drag | Snap to a division or a finer step / snap to a single displayed tick. Holding ⌃ before clicking opens a menu |
| Shortcut menus | Two-finger click, right-click or ⌃-click | Two-finger click, right-click or Ctrl-click | Open menus on track headers, regions, empty track space, the Piano Roll, channel strips and plug-in slots. Clicking an unselected item selects it first. Clicking a selected item keeps the full selection |

## Projects, windows and tracks

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Project | ⌘N / ⌘O / ⌘W | Ctrl+N / Ctrl+O / Ctrl+W | Open the start window / open a project / close the project |
| Project | ⌘S / ⇧⌘S | Ctrl+S / Ctrl+Shift+S | Add a marker in History / save a separate copy |
| Project | ⌘Z / ⇧⌘Z / ⌃⌥⌘Z | Ctrl+Z / Ctrl+Shift+Z / Ctrl+Alt+Z | Undo / redo / show or hide History. Undo during recording discards the current recording |
| Window | ⌘, / ⌘Q | Ctrl+, / Ctrl+Q | Open Settings / quit. In Settings, ⌘W closes Settings. ⌘， also opens Settings |
| Window | I / X / P or E | Same | Toggle the inspector / mixer / editor. P and E open the same pane. MIDI selections show the Piano Roll and audio selections show the Audio Editor |
| Tracks | ⌥⌘N / ⌥⌘A / ⌥⌘S | Ctrl+Alt+N / Ctrl+Alt+Shift+A / Ctrl+Alt+S | Choose a track type / create an audio track / create a software instrument track |
| Tracks | ⌘D / ⌘⌫ | Ctrl+D / Ctrl+Backspace | Duplicate settings in order without regions. Moss selects the copies together below the last selected track. ⌘⌫ deletes selected tracks. For multiple tracks or tracks with regions, confirm the track and region counts once |
| Tracks | ⇧Return | Shift+Enter | Rename selected tracks, as with a double-click on the name |
| Tracks | ↑ / ↓, M / S | Up / Down, M / S | Select previous / next track, mute / solo |
| Tracks area | ⇧↑ / ⇧↓ | Shift+Up / Shift+Down | Anchor the selection at the focused track and move its other end. ↑ or ↓ alone returns to one track |
| Track headers and channel strip names | Click / ⇧-click / ⌘-click | Click / Shift-click / Super-click | Select one / select from focus to here in the current view order / toggle a track. Removing focus shifts it to the next selected track. One track must stay selected |
| Track stacks | ⇧⌘D / ⇧⌘H / ⇧⌘G / ⇧⌘U | Ctrl+Shift+D / Ctrl+Shift+H / Ctrl+Shift+G / Ctrl+Shift+U | Choose a type / create a Folder Stack / create a Summing Stack / flatten the enclosing stack |
| Track stacks | Click the triangle, ⌥-click for all | Click the triangle, Alt-click for all | Expand or collapse. Turn off View → Follow Track Stacks to expand and collapse stacks in the mixer separately from the Tracks area. Double-click an overview block to expand or click once to select every region beneath it |
| Track headers and channel strip names | Hold ⌥ with the selection gestures above | Hold Alt with the selection gestures above | Keep the region selection. Otherwise Moss selects the tracks’ regions and matching regions in their groups |
| Track headers | Click a selected track’s number / drag selected tracks / click without dragging | Same | Change focus only / move together in order / select one on release |
| Track headers | Double-click a name / right-click → Track Color… | Same | Rename / choose a color. Drag volume or pan to adjust. ⌥-click to reset |

## Arrange regions

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Regions | ← / →, ⌥⇧R | Left / Right, Alt+Shift+R | Select previous / next, rename. Double-clicking the region title also renames it |
| Regions | ⇧-click / drag from empty space / click empty space | Shift-click / drag from empty space / click empty space | Toggle selection / make a marquee selection / deselect without moving the playhead |
| Regions | Drag the middle / ⌥-drag / ⌥⇧-drag | Drag the middle / Alt-drag / Alt+Shift-drag | Move / copy / create a MIDI alias. ⌃A turns an alias into an independent copy |
| Regions | Drag the lower half of either edge / upper half of the right edge | Same | Trim / loop. Hover for the loop symbol. Drag right to repeat and see the count. The drag snaps to whole passes and stops at the next region on the track. Selected regions loop together. Regions already looping to another position stay unchanged. Drag the right edge of the last pass to change the count or drag back to the first pass to turn looping off |
| Regions | ⌃M / ⌃L / ⌘R | Ctrl+Alt+M / Ctrl+Alt+Shift+L / Ctrl+R | Mute / loop to the next region or project end / repeat |
| Regions | ⌘A / ⌘C / ⌘X / ⌘V | Ctrl+A / Ctrl+C / Ctrl+X / Ctrl+V | Select all / copy / cut / paste on the selected track at the playhead. Repeated pastes follow one another. When stopped, the playhead moves past the pasted material. If it sits inside the original or a copy, the paste follows that region to avoid overlap |
| Regions | ⌘T / ⌘J | Ctrl+T / Ctrl+J | Split at the playhead / join regions on one track. With no selection, split all regions crossing the playhead. For audio, you can only rejoin pieces you split earlier |
| Tracks area | Click Scissors in the toolbar, then click a region | Same | Split at the pointer. Click the arrow next to Scissors to return to the Pointer tool |
| Regions | Semicolon | Same | Move the start of the selection to the playhead |
| Regions and notes | ⌫ or Delete / ⌥← / ⌥→ | Backspace or Delete / Alt+Left / Alt+Right | Delete selection / nudge left / nudge right |
| MIDI | ⌥↑ / ⌥↓ | Alt+Up / Alt+Down | Transpose up / down one semitone |
| Software instrument channel strip | Click MIDI FX | Same | Insert an effect. Click its name to open the panel. Drag to reorder. Arpeggiator and Chord each have eight presets |
| MIDI region inspector | Apply MIDI Effects to Region | Same | Write the result to selected regions, remove sustain events used by the arpeggiator, keep other controllers and bypass MIDI effects on the same track. ⌘Z restores everything in one step |
| More in the region inspector, Piano Roll toolbar | Q-Swing, Q-Strength, Q-Range | Same | Set swing, strength and distance from the grid, then use Quantize |
| MIDI and audio | Q | Same | Quantize selected regions, including mixed MIDI and audio selections, in one undoable step. The Tracks area uses the LCD division. Editors use their own grids, except Smart in the Audio Editor also uses the LCD division. Moss enables Flex on audio tracks as needed. If audio has yet to download to this Mac, only MIDI gets quantized |

## Piano Roll and Musical Typing

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Software instrument track | Double-click empty space / the middle of a region | Same | Create a one-bar MIDI region / open the Piano Roll |
| Piano Roll | ← / →, ⌘A, ⌥⇧↑ / ⌥⇧↓ | Left / Right, Ctrl+A, Alt+Shift+Up / Alt+Shift+Down | Select previous / next note, select all notes, transpose up / down an octave |
| Piano Roll | ⌘C / ⌘X / ⌘V | Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste notes. The earliest note lands at the playhead. Moss keeps spacing, pitch, velocity and length and selects the pasted notes. You can paste across regions and tracks |
| Piano Roll | ⌘R / semicolon | Ctrl+R / semicolon | Repeat selected notes immediately after the selection / move its start to the playhead. Repeat uses the span from earliest start to latest end rounded up to the Piano Roll grid and selects the new group |
| Piano Roll | ⌘T / ⌘J | Ctrl+T / Ctrl+J | Split only selected notes crossing the playhead / join selected notes by pitch from earliest start to latest end with the first note’s velocity |
| Piano Roll | In-window Functions → Force Legato / Remove Overlaps | Same | Extend or shorten each selected group to the next selected start. Notes starting together change together. The last group stays intact. Remove Overlaps shortens only notes overlapping the next selected note of the same pitch |
| Piano Roll | Double-click or ⌘-click empty space, ⌘-drag | Double-click or Super-click empty space, Super-drag | Draw a note, drag to set its length |
| Piano Roll | ⇧-click, drag a marquee, drag notes or their ends | Shift-click, drag a marquee, drag notes or their ends | Select several, move or resize. ⌥-drag to copy. ⇧-drag to lock direction |
| Piano Roll | Drag a velocity bar / click or drag keys / click or drag in the lower ruler | Same | Change velocity / audition / move the playhead |
| Piano Roll | Choose Pencil in the toolbar or hold ⌘ | Choose Pencil in the toolbar or hold Super | Click empty space to draw notes. Draw controllers below. With Pencil selected, hold ⌘ to switch temporarily to Pointer |
| Below the Piano Roll | Click the name on the left | Same | Choose Velocity, Sustain, Pitch Bend, Modulation, Expression, Volume, Pan, Channel Pressure or another controller in the region. A dot marks those in use. The choice survives region changes. Delete All and Thin Out at the bottom affect only this controller in this region |
| Below the Piano Roll | Drag the upper edge / right-click | Same | Adjust height / open commands for this controller |
| Sustain | Click empty space / drag either end of a bar / drag the middle | Same | Hold for one step / move the press or release / move the whole bar. Bars stop at their neighbors. Drag with Pencil to draw a hold of any length |
| Other controllers | Click the line or double-click empty space / drag a point / double-click a point | Same | Add a point / change time and value, removing crossed points / type a value. ⇧ locks direction, ⌥ copies and ⌃ adjusts finely. Pitch Bend snaps to 0 near the center |
| Other controllers | Drag with Pencil | Same | Draw steps on the grid. Hold ⌃ for finer steps. Moss writes only changes and returns to the previous value afterward |
| Controllers | ⌘A / ⌘C / ⌘X / ⌘V, ⌫, ← / →, ⌥← / ⌥→, ⌥↑ / ⌥↓ | Ctrl+A / Ctrl+C / Ctrl+X / Ctrl+V, Backspace, Left / Right, Alt+Left / Alt+Right, Alt+Up / Alt+Down | Use the same keys as for notes. ⌥↑ / ⌥↓ changes values. Add ⇧ for ten times the step. Paste at the playhead to replace the existing range. You can paste to another controller type |
| Computer keyboard | ⌘K | Ctrl+K | Show or hide Musical Typing. Playing keys take priority while open. Space and R still work |
| Musical Typing | A W S E D F T G Y H U J K O L P ; ' | Same | Play 18 consecutive semitones from left to right. You can also click the keys |
| Musical Typing | Z / X, C / V, Tab, 1 / 2 | Same | Lower / raise octave, decrease / increase velocity, hold for sustain, bend down / up |
| Plug-ins | V | Not on Linux yet | Hide or restore plug-in windows. If there is no previous set, open the selected track’s plug-ins |

## Recording and take folders

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Recording | Input at the top of the channel strip | Not on Linux yet | Choose one input channel or a pair for this audio track in the inspector or mixer |
| Input monitoring | ⌃I | Not on Linux yet | Toggle I on selected audio tracks, just like clicking I in a header or strip. Hear only the input through track effects, fader, pan, sends and output. The file records dry audio. Settings → Audio → Software Monitoring starts on, so record-enabled tracks also monitor. Record → Auto Input Monitoring starts on too. When monitoring through R alone, you hear regions during normal playback and input while stopped or recording. Both settings stay local. Monitoring uses only local effects. If you monitor directly through your interface, turn off Software Monitoring to avoid hearing two copies |
| Recording | ⌃R | Not on Linux yet | Toggle record enable for one or more selected tracks. ⌥-click R to turn off R on the others. All armed audio tracks and the instrument tracks the keyboard plays record together. Each gets its own region and one undo covers all tracks. When recording tracks share a MIDI source, Moss first makes an independent copy of each alias that will receive overdubs. Only the last track armed for a given audio input records it. Changes to R or selection during recording apply next time |
| Recording | R / Space / ⌘. | Not on Linux yet | Start recording. Press R again to end recording and keep playing. Space stops and keeps the recording. ⌘. discards it and returns to the previous position. ⌘。 also discards it |
| Recording | Record audio with cycle on | Not on Linux yet | Each pass becomes a take in the same folder. The folder opens when you stop, with the newest take on top and playing. During recording you can still see the previous pass behind the current one. From the second pass on, Moss skips the final pass only if it is incomplete and shorter than one bar |
| Recording | Record over an audio region with cycle off | Not on Linux yet | Usually adds a take. Recording only the middle creates a comp with the new middle and the original ends. For looped, reversed or stretched regions, Moss puts the new recording in a separate region |
| Take folder | Triangle left of title, double-click region body or ⌥F | Triangle left of title, double-click region body or Alt+F | Expand or collapse. Lower tracks move down to make room |
| Take folder | Swipe across a take | Same | Use this take for that passage. Release the mouse to apply the edit. Undo it in one step. Several passages make a comp. Each join starts a 10 ms transition that survives flattening |
| Take folder | Drag an edge of the chosen passage / drag its middle | Same | Move the join to lengthen one side and shorten the other / move the whole block. Hold ⇧ to leave silence behind |
| Take folder | Click an unused passage / ⇧-click a chosen passage | Click an unused passage / Shift-click a chosen passage | Use that take here, or the whole take if there is no comp / replace with silence |
| Take folder | ⌥Q or the switch to the right of the title | Alt+Q or the switch to the right of the title | Toggle Quick Swipe Comping. With it off, one click selects a whole take |
| Take folder | ⇧⌘↑ / ⇧⌘↓ | Ctrl+Shift+Up / Ctrl+Shift+Down | Select the previous / next take or comp |
| Take folder | Arrow right of title or right-click a take | Same | Choose a take or comp, create a comp, rename, delete, flatten or unpack |
| Take folder | ⌃⌘F / ⌃⌘U / ⌃⇧⌘U | Ctrl+Alt+Shift+F / Ctrl+Alt+U / Ctrl+Alt+Shift+U | Pack selected audio regions into a take folder / unpack with unused takes muted / unpack to new tracks |

## Audio and Flex

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Audio | ⇧⌘I | Not on Linux yet | Import an audio file at the playhead |
| Audio | Drag an upper corner or ⌃⇧-drag either edge | Drag an upper corner or Ctrl+Shift-drag either edge | Set fade in or fade out length in milliseconds. Drag the line vertically to change curvature. ⌃-click the line for a menu with Remove Fade. For a fade out, the menu also offers Out, X, EqP and X S. The last three center on a join and play as Out without one. Drag either upper corner at a join to resize the whole crossfade. Each side can span up to the shorter region’s length. Split inside a crossfade and both pieces continue along the original curve. Click a line to select the region under the pointer. Dragging the line changes the left region’s fade out |
| Regions | Drag menu above the tracks | Same | Overlap keeps overlaps. No Overlap trims covered material underneath. X-Fade cuts halfway through each overlap with an adjacent audio region you can hear and adds an equal-power crossfade only at the two ends of the dragged group. This setting affects only mouse drags on your Mac |
| Audio | ⌃⌥G | Ctrl+Alt+G | Normalize Region Gain sets gain by peak or integrated loudness. Measure together, by track or by region. Loudness needs at least 400 ms. If a group has measurable loudness, shorter regions get the same gain. Moss skips silent files and limits gain to ±30 dB |
| Audio | Inspector → More → Reverse | Same | Play the trimmed passage backward from its end at the left edge. Flex Time suspends reverse. Flex Pitch allows reverse without moving the region. Flatten take folders first so each region has one recording |
| Regions | ⌥-drag the lower-right corner, or either lower corner for MIDI | Alt-drag the lower-right corner, or either lower corner for MIDI | Stretch selected regions by the same ratio. MIDI and tempo-following audio use beats. Other audio uses seconds. Audio keeps its pitch. For audio regions, you can also double-click Stretch in the inspector and enter 25 to 400. Use 100 to reset. Moss makes MIDI aliases independent before changing notes and controllers |
| Audio | ⌃F | Ctrl+Alt+F | Toggle Flex on selected audio tracks. On first use Moss analyzes the sound. Clear drum hits get Slicing and other audio gets Polyphonic. Turning Flex off and on keeps the algorithm |
| Audio | Track header or Audio Editor → Flex Pitch | Same | See notes and curves for a solo voice or instrument. Drag vertically to transpose, ⌥⇧-drag to fine-tune, drag horizontally to move or drag edges to resize. Tall tracks also allow vertical dragging |
| Flex Pitch | Six handles | Same | From left to right, the top row has Drift In, Fine Pitch and Drift Out. The bottom row has Gain, Vibrato and Formant. ⌥-click a handle to reset |
| Flex Pitch | ⌘A, marquee selection, ⌥-arrow | Ctrl+A, marquee selection, Alt-arrow | Select all, select a group, move by semitone or grid step. ⌥⇧↑ and ⌥⇧↓ move an octave |
| Flex Pitch | Scissors, ⌘J, Delete | Scissors, Ctrl+J, Delete | Split, join or reset selected notes. Right-click to correct pitch, restore original pitch, remove vibrato or convert to MIDI |
| Flex Pitch | Scale Quantize, Pitch Correction | Same | Choose a root and scale. Pull notes toward the nearest scale tone at 0–100% strength |
| Audio | Region inspector → Transpose, Fine Tune | Same | Transpose the whole region by ±24 semitones and fine-tune by ±100 cents, even with Flex off |
| Audio | Double-click a region’s middle or select it and press E | Same | Open the Audio Editor with every region on that track. Dotted lines mark detected transients |
| Audio Editor | Click or drag in the upper half of the waveform | Same | First turn on Flex Time and select only this region. Then a click in its first pass adds a flex marker at the pointer, or on the transient under the pointer if there is one. Drag to stretch or compress audio on both sides up to the next marker or region edge |
| Audio Editor | Click or drag in the lower half of the waveform | Same | With the same settings, add up to three markers. One goes at the pointer. On each side, Moss anchors the nearest transient before the next marker or region edge, if one exists |
| Audio Editor | Double-click a marker or click it and press ⌫ | Double-click a marker or click it and press Backspace | Delete the marker |
| Audio Editor | ⌘A | Ctrl+A | Select all regions on this track. With several selected, click one to select it alone |
| Audio Editor | Right-click | Same | Delete a marker, split at this transient, quantize, slice or reset Flex |
| Audio Editor | ⌘→ / ⌘←, ⌘↓ / ⌘↑, Z, ⌘G | Ctrl+Right / Ctrl+Left, Ctrl+Down / Ctrl+Up, Z, Ctrl+G | Zoom horizontally, change waveform height, show all, toggle snap. At maximum zoom you can see individual samples |
| Audio | Functions → Slice at Transient Markers / Slice at Flex Markers | Same | Split selected regions at every transient / flex marker, then select all slices |
| Audio | Functions → Reset All Flex Edits | Same | Remove all markers from selected regions to restore the original recording. This also works on slices split at markers |

## Automation

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Automation | A or the button above track headers | Same | Show or hide automation. One curve overlays each track, initially volume |
| Automation | Parameter name in the track header / Read | Same | Choose which parameter the lane shows. A ● marks parameters that already have a curve / choose Read, Touch, Latch or Write, or turn automation off |
| Automation | Parameter menu | Same | Browse by effect. Open an effect with more than 30 parameters to see Search Parameters. Last Touched identifies the last plug-in parameter you adjusted if it belongs to this track |
| Automation | Triangle on the left of the header, + / × | Same | Expand additional lanes below the track, add a lane / close one |
| Automation | Click an empty track / click a curve / double-click empty space | Same | Create a curve without changing the sound / add a point on the line / add a point at the pointer |
| Automation | Double-click a point or select it and press ⌫ | Double-click a point or select it and press Backspace | Delete it |
| Automation | Drag a point / drag the line between points / drag empty space | Same | Move and overwrite points you cross / add and move a point / select points in a time range |
| Automation | ⇧-click / ⌥-click / ⌥-drag | Shift-click / Alt-click / Alt-drag | Toggle selection / select this point and all later points / copy selected points |
| Automation | Press ⌃ after starting a drag | Press Ctrl after starting a drag | Adjust the value in finer steps |
| Automation | Pencil / ⌥ with Pencil | Pencil / Alt with Pencil | Draw a curve / draw steps, one per division |
| Automation | ⌘C / ⌘X / ⌘V | Ctrl+C / Ctrl+X / Ctrl+V | Copy, cut or paste at the playhead, including onto a different curve |
| Automation | ⌃⌘⌫ / ⌃⇧⌘⌫ | Ctrl+Shift+Backspace / Ctrl+Alt+Shift+Backspace | Delete the visible curve / all curves on the selected track. The Mix menu can also clear every track, remove redundant points and add points at region boundaries |
| Automation | In Touch, Latch or Write, drag a fader or knob during playback | Same | Write automation. Touch glides back to the old curve on release. Latch holds until you stop. Write begins writing when playback starts. Plug-in window knobs work the same way |

## Mixer and instruments

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Mixer | ⇧-click a channel strip name / ⌘-click a name | Shift-click a channel strip name / Super-click a name | Select a range / toggle individual strips. Selected strips link temporarily |
| Mixer | Group below the output | Same | New Group groups the selected strips. Click a group name to join or leave. In Group Settings…, click the name to rename it and press Return to confirm |
| Mixer | ⇧G / Groups Active | Shift+G / Groups Active | Suspend or resume groups for yourself. Suspended strips show Groups Off |
| Mixer | Click a send slot / drag the adjacent knob | Same | Select or create a bus. Choose Post Pan, Post Fader or Pre Fader / set the level. ⌥-click the name to bypass or the knob to return to 0 dB |
| Mixer | Click the output slot | Same | Route to Stereo Out, a bus or a new bus |
| Channel strip | Instrument slot | Same | Find Synth, Drums and Sampler at the top. Click Presets or the current preset name in the panel header to change sounds |
| Sampler | Drag a file or audio region | Same | Drop on the panel, an empty instrument track header or empty space below the headers. Regions include track effects |
| Sampler | Drag waveform handles or drag zone values vertically | Same | Trim, loop, crossfade, change pitch, velocity range or choke group |
| Audio region | Right-click → Convert to New Sampler Track | Same | Choose Hits or Flex Markers. Moss mutes the original and creates a MIDI region on a new track to trigger slices at their original positions |
| Mixer | + / − beside a multi-output instrument slot | Same | Connect the next available output pair to a new bus / remove the last output bus |
| Mixer | Side Chain | Same | Choose a track, bus or None in the Compressor or Gate header or in the slot menu of a VST3 or CLAP effect with a side chain input |
| Mixer | Output slot → No Output | Same | Turn off direct output while keeping sends and side chains |
| Mixer | Audio FX slot | Same | Built-in EQ, Compressor, Gate, Reverb, Delay, Limiter and Gain come first, followed by Audio Units, VST3 and CLAP. Buses and Stereo Out accept these too |
| Built-in effects | Drag a knob or EQ point / ⇧-drag / ⌥-click / double-click | Drag a knob or EQ point / Shift-drag / Alt-click / double-click | Adjust / fine-tune / reset to default / type a value. Double-clicking an EQ point turns off that band |
| Built-in effects | Right-click a knob | Same | Show or delete its automation |

## Import, export and bounce

Drag an audio or MIDI file over Tracks to see where each region will land and how long it is. Drag audio over a track header to see where Moss will create or fill a Sampler, or over the open Sampler to preview the waveform and duration before dropping.

| Area | Key or gesture | Linux | Result |
| --- | --- | --- | --- |
| Import MIDI | ⌘I or drag from Finder | Ctrl+I or drag from the file manager | File → Import → MIDI File… places the file at the bar line nearest the playhead. Drop files at the bar line nearest the pointer, even alongside audio. Each file takes one undo. Moss reads only formats 0 and 1 with quarter-note timing. Moss creates a software instrument track for each channel with notes in each file track. Split files larger than 64 MiB or files whose import or undo change exceeds 4 MiB |
| Export MIDI | ⌥⌘E | Ctrl+Alt+E | File → Export → Selection as MIDI File… exports selected MIDI regions from the bar containing the earliest region. If no regions are selected, Moss uses the MIDI regions inside selected stacks, by subtrack. Format 1 uses 960 ticks per quarter note. Channel assignment skips channel 10. Export omits plug-in parameter automation |
| Export tracks | ⌘E / ⇧⌘E | Ctrl+E / Ctrl+Shift+E | File → Export uses selected tracks / all tracks with regions, including subtracks in [track stacks](../features/track-stacks.md). Each track gets one file. With ⌘E on a Folder Stack’s main track, each enclosed strip gets a file. A Summing Stack’s main track gives one mix file. Starts align with the mix. Mute and solo switches have no effect. To reconstruct the mix, choose strips feeding Stereo Out directly (including bus returns) and include volume, pan and tails. Output is 48 kHz stereo WAV, 24-bit or 32-bit float |
| Export regions | Menu | Same | File → Export → Regions as Audio Files… writes one WAV per region. Separate export and bounce in place keep audio outside region boundaries that contributes to crossfades even with tails off |
| Bounce in place | ⌃B / ⌃⌘B | Ctrl+Alt+B / Ctrl+Alt+Shift+B | File → Bounce uses selected regions / selected tracks. Create new audio tracks or replace sources |
| Bounce | ⌘B | Ctrl+B | Bounce to WAV. Moss uses the cycle range when cycle is on and the whole song otherwise. You can edit the start and end |

## Region boundaries when editing notes

- Regions and notes share one clipboard. The last copy or cut wins. Pasting regions into the Piano Roll or notes into the Tracks area does nothing.
- In a regular region, pasting, repeating or moving notes to the playhead can extend the right edge to the first bar line that fits the whole group. If the group ends on a bar line, the region ends there. It cannot grow left. If the start is too early, the edit exceeds project bounds or the extension would hit another region on the track, the menu item turns gray. The key command gives a warning and the whole group stays unchanged.
- Turning on a MIDI region loop fixes the length of each pass. Turning looping off keeps that right edge. A note starting inside a pass cannot extend it even if you drag its end into the next pass. The note keeps its full length but playback cuts off at the pass end. When drawing, moving a note or its left edge, pasting, repeating or moving to the playhead, only notes starting at or beyond the right edge extend the pass to a bar line that fits them.
- Moss 0.2.3 and earlier did not save MIDI loop pass lengths. When Moss opens a project it fills them in from the displayed lengths and keeps them through undo of note edits. In a shared project it waits for a connection and two seconds without new edits from others to protect their trims. Read-only projects stay unchanged.
- When recording into a looped or trimmed MIDI region, Moss keeps the played position if input quantization would move a note start to or beyond the right edge of the pass.
- Edits to aliases and loop repetitions change the same source. When the playhead sits in a repetition, you edit the matching position in the first pass. You can edit notes during playback. Stop recording before you edit them. Each edit takes one undo, including ⌥-drag copies.

## Current limitations

| Key or gesture | Missing feature |
| --- | --- |
| Audio Units | Moss lists only AUv2 and AUv3 instruments (aumu), effects (aufx) and MIDI-controlled effects (aumf) registered by the system for the current architecture. MIDI-controlled effects receive their instrument track’s MIDI. Panners, generators, offline-only plug-ins and MIDI processors are unsupported. Only mono or stereo main buses work |
| B / T / ⌃⌘P | Browser / tool menu / global plug-in search and insertion. For now, click an empty slot to search |
| Tab | Switch focus between editing areas. Click with the mouse for now |
| ⇧R | Capture what you just played without starting recording |
| ⌃⇧-drag adjacent region edges | Create a crossfade in one drag. You can resize an existing one |
| Apply Last Fade | Apply the previous fade to selected regions. You can select several audio regions and enter milliseconds together in Fade In and Fade Out in the inspector |
| ⌃⌥X / ⌃⇧R / ⌃[ / ⌃] | Crossfade / reverse / trim the region start or end to a transient |
| F, ⌃⌥⌘P | Drag flex markers directly in the Tracks area, automatic punch recording |
| Other automation features | Curved lines, Trim and Relative modes, moving track automation with regions, separate automation snap settings, automation event list |
| Other Flex features | Monophonic, Rhythmic, Speed and Tempophone algorithms, stretching a marquee selection together, ⌥-dragging a marker without moving audio, restoring a marker’s original position, snapping to another track’s transients, manually adding or removing transients |
| D, O, Y, N, W, L, number keys | Reserved for the List Editors, Project Files, Smart Controls, Score Editor, Audio File Editor, Live Loops and numeric commands |
| Chords | Moss has no Session Players, chord groups, preset progressions, scales or chord entry from a MIDI keyboard. Repeat chords with ⌥-drag or copy and paste |
| Global tracks | Scale a group of tempo points proportionally, smooth or average tempos, drag a cycle range into a marker, copy markers via the clipboard, marker list, number keys to jump to markers, ⌥/ to enter a marker |
| Snap, LCD and cycle | Tick, frame or sample snap modes, custom displays, dragging backward to create a skip range |
| Takes | Delete other comps, export takes, audition unused takes directly |
| Audio Editor and Drag | File and tempo tabs, separate waveforms for stereo channels, automatic page scrolling during playback, Shuffle L and Shuffle R |
| Plug-ins and track stacks | Audio Units side chain inputs, Patch and Smart Controls |
| MIDI | Activity display in the control bar (see MIDI settings for now), importing program changes, polyphonic key pressure and system exclusive messages |
| Export | Filename templates, Project Audio Browser, option to write tempo information to WAV files |

The team **does not plan to add** Dolby Atmos, a sound library, virtual session players, stem separation, a built-in AI assistant and Logic Remote.
