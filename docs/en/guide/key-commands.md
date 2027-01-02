# Key commands and mouse gestures

[中文](../../zh/guide/key-commands.md)

Click the area you want to edit, then use the keys in the tables. See [Region boundaries when editing notes](#region-boundaries-when-editing-notes) near the end and [Current limitations](#current-limitations) for reserved keys and missing features.

⌃ means Control, ⌥ Option, ⇧ Shift, ⌘ Command and ⌫ Backspace. In text fields you can type normally, including spaces, and with AltGr where the keyboard has it. Moss treats the Chinese punctuation ，。；·／ as comma, period, semicolon, backtick and slash respectively.

Holding the shortcut for Rename Marker, Go to Position or Rename Regions keeps the text that was in the field when it opened. A letter pressed in the field still repeats.

On Windows and Linux, use the keys in the column **Windows and Linux**. ⌘ is Ctrl, ⌥ is Alt, ⇧ is Shift and ⌃ is Ctrl+Shift. No key needs Ctrl and Alt together, because on many keyboards the two are AltGr, which types a sign such as @ or €. Alt+Shift takes their place. Same means that the key or gesture is the one a Mac uses.

Some keys differ from this rule, so that they do not clash with another command or a key that other programs keep:

- ⌥⇧R is F2, ⌃L is Ctrl+L, ⌃⌥' is Ctrl+', ⌃A is Ctrl+Shift+C and ⇧⌘A is Ctrl+Shift+J.
- ⌥⌘A is Shift+A, ⌥F is Shift+F, ⌃I is Shift+I and ⌃⇧⌘U is Shift+U.
- ⌃⌘B, ⌃⌘F and ⌃⌘U are Alt+Shift with the same letter. ⌥Space is Alt+Shift+Space, and ⌃⇧⌘⌫ is Alt+Shift+Backspace.

With the mouse, Ctrl stands for ⌘ and Alt for ⌥. Ctrl-click also adds to a selection wherever ⇧-click does, and only the right button opens a shortcut menu. Shift with the wheel scrolls sideways.

Keys named in the Result column are Mac keys. The Windows and Linux column covers what Moss has today, so the keys under [Current limitations](#current-limitations) are Mac keys only. Not on Windows and Linux yet marks a command whose feature is missing there. See [Moss on Windows](windows.md) and [Moss on Linux](linux.md).

## Transport and ruler

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Transport | Space / ⇧Space | Space / Shift+Space | Play or stop / play from the start of the first selected section, marker or chord, or the earliest selected region if none of those is selected. With no such selection, Shift+Space works like Space. Click Stop to stay in place. Click again to return to the beginning or the left cycle locator |
| Transport | Return / ⌥Return | Enter / Alt+Enter | Go to the project start / end of the last region |
| Transport | , / . | Same | Go to the previous or next bar line. During playback, press comma on the first beat to go back a bar |
| Transport | / | Same | Enter a position. Return confirms and Esc cancels. Focus returns to the previous editing area |
| Transport | C / K / ⇧K | C / K / Shift+K | Toggle cycle / metronome / count-in. In Settings, Count-in offers Off, 1 Bar (default) or 2 Bars. It sounds only before recording. In 6/8, 9/8 and 12/8 both also accent each group of three beats |
| Transport | R / ⇧R | R / Shift+R | [Start recording / Capture as Recording](#recording-and-take-folders). If you played along without pressing R, press ⇧R during playback or after stopping. Starting playback or moving the playhead during playback clears the previous performance |
| Cycle | U / ⌘U | U / Ctrl+U | Set the locators from the selection and turn on cycle. U rounds both ends to bar lines. ⌘U keeps exact positions. Selected sections, markers or chords set the range too. With no selection the range stays put |
| Transport | ⌃⌥⌘P or ⌥⌘-click in the ruler | Alt+Shift+P or Ctrl+Alt-click in the ruler | Toggle [Autopunch Mode](#autopunch). The button follows Cycle. Switching off keeps the range |
| Transport | ⌃⌥⌘I | Alt+Shift+I | Set Punch In Locator by Playhead. Set the left end and turn on Autopunch |
| Transport | ⌃⌥⌘O | Alt+Shift+O | Set Punch Out Locator by Playhead. Set the right end and turn on Autopunch |
| Ruler | Click or drag on the bar numbers, or ⇧-click empty track space | Click or drag on the bar numbers, or Shift-click empty track space | Move the playhead |
| Ruler | Drag a range at the top | Same | Turn on cycle. Drag an end to resize or the middle to move. Click to toggle. ⇧-click to adjust the nearer end. Turning cycle off keeps the range. With cycle on, playback starts at the left locator |
| LCD | Drag a number vertically / double-click it | Same | Increase or decrease / type a value. Show bars, beats, divisions and ticks, elapsed time or both. The tempo display shows and edits the tempo at the playhead. Click Key to edit the current key signature. Narrow windows hide Key. On a Mac, the dot above the arrow at the right end lights up for a moment when a MIDI keyboard sends something, also while the song stands still |
| LCD | Click Division | Same | Choose the length of a division, from quarter notes to 1/128 triplets. The lines and snapping follow it. Divisions under **Do not fit** have no lines in the time signature at the playhead. There the beats take their place |

## Global tracks

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Global tracks | Right-hand button above track headers or G / ⌥G | Right-hand button above track headers or G / Alt+G | Toggle global tracks / choose which to show. From top to bottom they are Arrangement, Marker, Tempo, Signature (time and key) and Chord. On first opening a project on this Mac, Moss reveals existing sections, markers, key changes or chords, including newly received shared content |
| Global tracks | View menu | View menu, or Ctrl+Shift+J / K / T | Toggle individual rows. ⇧⌘A, ⇧⌘K and ⇧⌘T toggle Arrangement, Marker and Tempo. Moss saves visibility separately for each person |
| Sections and markers | Right-click → Color | Same | Recolor the selection. Default restores colors by name for sections and gray for markers |
| Sections | Click + in the header / double-click / right-click | Same | Append an 8-bar section / rename / choose Intro, Verse, Chorus, Bridge or Outro |
| Sections | Drag / ⌥-drag / drag a boundary | Drag / Alt-drag / drag a boundary | Move the section with all track contents between sections / copy / change length only |
| Sections | ⌘T / ⌫ / U | Ctrl+T / Del / U | Split at the playhead / clear contents, then press again to remove that time / cycle the section |
| Markers | ⌥' / ⌃⌥' / ⌥⇧' | Alt+' / Ctrl+' / Alt+Shift+' | Create at the nearest bar line to the playhead / exactly at the playhead / at the start of the first selected region with its name. The + in the Marker header uses the nearest beat |
| Markers | ⇧' / ⌥⌫, drag / ⌥-drag / ⌥-click | Shift+' / Alt+Backspace, drag / Alt-drag / Alt-click | Rename / delete the marker at the playhead. Move / copy / jump to the marker |
| Markers | ⌥, / ⌥. and ⌃⌥C, ⌃⌥, / ⌃⌥. | Alt+, / Alt+. and Alt+Shift+C, Alt+Shift+, / Alt+Shift+. | Jump to the previous or next marker and set locators. ⌃⌥C cycles the current marker. ⌃⌥, and ⌃⌥. cycle the previous and next markers |
| Tempo | Double-click or use Pencil / drag a point vertically / horizontally | Same | Add a tempo point / change tempo / change position |
| Tempo | Drag a step corner / double-click the dot halfway along a ramp | Same | Make a ramp and bend it / return to a step. You can also right-click and choose Ramp to Next Tempo |
| Tempo | ⌘C / ⌘V / ⌫ | Ctrl+C / Ctrl+V / Del | Copy selected points / paste at the playhead / delete. You can change the opening tempo but cannot delete it |
| Time and key signatures | + on Signature / right-click | Same | Add a time or key signature in the playhead bar / the clicked bar. Time signatures occupy the upper half and keys the lower half |
| Time and key signatures | Double-click empty space or click with Pencil / double-click a signature / drag / ⌫ | Double-click empty space or click with Pencil / double-click a signature / drag / Del | Add / edit / move to a bar line / delete. You can edit the opening signatures but cannot delete them |
| Key signatures | Choose the tonic and major or minor, or type a key such as Bbm | Same | By default, chords starting here and before the next key transpose together. Clear Transpose Chords to change the signature alone. Recordings and MIDI notes stay unchanged. Like Logic, Moss shows C for an unset key. Press Return or click OK in the dialog to set C major. Esc leaves it unset |
| Chords | + or Navigate → Create Chord / double-click empty space, use Pencil or right-click → Create Chord | Same | Add the current key’s tonic chord at the snapped playhead / clicked grid position. It lasts up to one bar and stops at the next chord. The editor opens immediately. Esc keeps the new chord. If a chord already starts there, Moss opens it instead |
| Chords | Double-click or right-click → Edit Chord… | Same | Type a name such as F#m7/A or choose Root, Type, Extensions and Bass. Return confirms and Esc cancels |
| Chords | Tab / ⇧Tab | Tab / Shift+Tab | Confirm and go to the next / previous chord. At the end, Tab proposes one more bar, or one step with beat or division snap. Without a change, Tab, Return or OK extends the previous chord. Esc, Cancel or clicking outside cancels the proposal |
| Chords | ⇧-click / ⌘A / drag / ⌥-drag / ⌥-click | Shift-click or Ctrl-click / Ctrl+A / drag / Alt-drag / Alt-click | Toggle selection / select all chords / move selected chords / copy / jump to the chord start |
| Chords | Drag a boundary / ⌘X, ⌘C, ⌘V / ⌫ | Drag a boundary / Ctrl+X, Ctrl+C, Ctrl+V / Del | Resize both sides of a shared boundary together / cut, copy, paste at the playhead / delete. Chords can have gaps. A newly placed chord covers any overlap |

## Snap and zoom

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Tracks area | ⌘G / backtick | Ctrl+G / backtick | Toggle Snap to Grid / Catch Playhead Position. Snap offers Smart, Bar, Beat and Division |
| Tracks area | Z | Same | Fit the selection or show everything if nothing is selected. Press again to restore the view |
| Tracks area and Piano Roll | ⌘→ / ⌘← or ⌘+ / ⌘−, ⌘↓ / ⌘↑ | Ctrl+Right / Ctrl+Left or Ctrl++ / Ctrl+−, Ctrl+Down / Ctrl+Up | Zoom in / out horizontally, in / out vertically |
| Tracks area and Piano Roll | Drag the two sliders at the right end of the toolbar | Same | Zoom vertically / horizontally. The selected region or note stays in its place if it is in view. As the Piano Roll toolbar narrows, it hides the sliders first, then moves Q-Swing, Q-Strength and Q-Range into the Quantize menu |
| Tracks area, Piano Roll and Audio Editor | ⌃⌥-scroll or pinch | Ctrl-scroll or pinch | Zoom horizontally around the pointer |
| Tracks area, Piano Roll and Audio Editor | ⌥-drag down / up on the bar numbers in the ruler | Alt-drag down / up on the bar numbers in the ruler | Zoom in / out horizontally around the place where you pressed. The playhead goes there. Esc brings back the earlier view |
| Tracks area, Piano Roll and Audio Editor | ⌃⌥-drag around an area / ⌃⌥-click | Ctrl+Alt-drag around an area / Ctrl+Alt-click | The Zoom tool. Fill the view with the area / go back one zoom. In the Tracks area and the Audio Editor, the click also takes back what Z did. It works on regions and notes, too, and changes nothing in the project. A flat area zooms only horizontally and a narrow one only vertically. The Audio Editor zooms only horizontally |
| Dragging | Press ⌃ / ⌃⇧ after starting the drag | Press Ctrl / Ctrl+Shift after starting the drag | Snap to a division or a finer step / snap to a single displayed tick. On a Mac, holding ⌃ before clicking opens a menu. Holding ⌃⌥ gives the Zoom tool |
| Shortcut menus | Two-finger click, right-click or ⌃-click | Right-click | Open menus on track headers, regions, empty track space, the Piano Roll, channel strips and plug-in slots. Clicking an unselected item selects it first. Clicking a selected item keeps the full selection |
| Shortcut menus | ⌃Return, only in the list of presets | Menu key or Shift+F10 | Open the menu of the selected regions, or of the track if none is selected, or that of the Piano Roll or the Audio Editor. In the start window it is that of the chosen project, and in the list of presets that of the loaded one |
| Open menus | ↑ / ↓, Return, Esc | Up / Down, Enter, Esc | Mark an item, choose it, close the menu. ← / → also move the mark in a list with several columns. Until the menu closes, key commands do not reach the project |
| Menus of the window | A Mac has them at the top of the screen | F10 or, on Windows, Alt alone, then Left / Right, Up / Down, Enter, Esc | Open the first menu, go to another menu, mark a command, run it, close. F10 also closes them |
| Menus of the window | | Alt+F / E / T / N / C / M / U / V / W / H | Open File / Edit / Track / Navigate / Record / Mix / Functions / View / Window / Help. While a menu is open, the letter alone does it |
| Window | The green button of the window | F11 | Turn full screen on or off |

## Projects, windows and tracks

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Project | ⌘N / ⌘O / ⌘W | Ctrl+N / Ctrl+O / Ctrl+W | Open the start window / open a project / close the project |
| Start window | Return / ⌘Return | Enter / Ctrl+Enter | Create a project with the name in the field / open the project at the top. The button that Return presses now shows ↩, or Enter on Windows and Linux |
| Start window | ↑ / ↓ | Up / Down | Go through the templates and on to the recent projects. There, Return opens the marked one |
| Start window | Tab / Home, End, Page Up, Page Down | Same | Change between the field and the list / go to an end of the list or on by a page |
| Start window | ⌘J / Escape | Ctrl+J / Escape | Join a project / go back one step. **File → Join Project…** does the same from an open project |
| Project | ⌘S / ⇧⌘S | Ctrl+S / Ctrl+Shift+S | Add a marker in History / save a separate copy |
| Project | File → Save as Template… / New from Template | Same | Keep the project as a starting point / begin a new project from one. See [Templates](#templates) |
| Project | File → Project Alternatives | Same | Keep several versions of the song beside each other. See [Project alternatives](#project-alternatives) |
| Project | ⌘Z / ⇧⌘Z / ⌃⌥⌘Z | Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y / Alt+Shift+Z | Undo / redo / show or hide History. If somebody has built on your last step, Undo says so, and a second Undo leaves that step and undoes the one before. Undo during recording discards the current recording |
| Window | ⌘, / ⌘Q | Ctrl+, / Ctrl+Q | Open Settings / quit. In Settings, ⌘W closes Settings. ⌘， also opens Settings |
| Project Audio | F / ⌘F | F / Ctrl+F | Show or hide the file list / open it and select the search text. Search for words in the file name or the person’s name. Unused shows files that no region and no Sampler zone uses |
| Project Audio | ↑ / ↓, ← / → | Up / Down, Left / Right | Select a file, collapse or expand its uses and takes. Click a region to find it in the song. Selecting a region in the song also selects its file. While the list has the focus, keys such as Delete, ⌘Delete and ⌘R leave regions and tracks alone |
| Project Audio | ⌥Space / click the large waveform | Not on Windows and Linux yet | Play or stop the selected file / listen from that point. A take’s button starts at that take and plays through to the end of the file. Space still controls the song |
| Project Audio | ⌘Return in the list / Add at Playhead | Ctrl+Enter in the list / Add at Playhead (see below) | Place the file on the selected audio track. A recording begins behind its count-in, and dragging the left edge of the region uncovers it. One that came with a template begins with the count-in. If the file won’t fit or you selected another kind of track, Moss creates a track below it. ⌘Z undoes both steps |
| Project Audio | Drag a file to the Tracks area / + | See below / not on Windows and Linux yet | Reuse the file at the snapped position on an audio track or on a new track at the bottom. A recording begins behind its count-in here, too. As with files from the Finder, you can also drop it on a Sampler, an empty instrument track header or empty space below the headers / import an audio file. You can also drop files from the Finder on the list to import them at the playhead |
| Window | I / X / P or E | Same | Toggle the inspector / mixer / editor. P and E open the same pane. MIDI selections show the Piano Roll and audio selections show the Audio Editor. If the mixer has taken the place of the editor, or the other way round, the same key or button brings back what was there before |
| Tracks | ⌥⌘N / ⌥⌘A / ⌥⌘S | Alt+Shift+N / Shift+A / Alt+Shift+S | Open New Track / create an audio track / create a software instrument track |
| New Track | S / A / B | Same | Create a software instrument track / an audio track / a bus. A song without tracks shows the same cards in the Tracks area, and the keys work there too. While Musical Typing is open, its letters play notes |
| New Track | ← / →, Return, Esc | Left / Right, Enter, Esc | Choose another card / create the track / close the dialog. A double-click on a card also creates the track |
| New Track | ↓ / Tab / ⇧Tab | Down / Tab / Shift+Tab | Open the Instrument, Input or Output of the chosen card / go to Name, Number of Tracks and back to the cards, or the other way round. Tab needs Details to be unfolded |
| New Track, instrument list | Type / ← / → / ↑ / ↓ / ⌘D | Type / Left / Right / Up / Down / Ctrl+D | Search / go through All, Favorites and your groups / highlight another instrument / star it. Return takes the highlighted one. Esc closes only the list |
| New Track | Return / Esc in Name or Number of Tracks | Enter / Esc in Name or Number of Tracks | Create the tracks / close the dialog. See [Add tracks](../features/mixing.md#add-tracks) |
| Tracks | ⌘D / ⌘⌫ | Ctrl+D / Ctrl+Backspace or Ctrl+Del | Duplicate settings in order without regions. Moss selects the copies together below the last selected track. ⌘⌫ deletes selected tracks. For multiple tracks or tracks with regions, Moss shows the track and region counts. Press Return (Enter) to delete or Esc to cancel |
| Tracks | ⇧Return | Shift+Enter, or F2 with no region selected or in the Mixer | Rename selected tracks, as with a double-click on the name |
| Tracks | Menu | Same | [Freeze Track / Unfreeze Track](../features/mixing.md#freeze-tracks) for the selected tracks and those in selected stacks. A right-click on a track header offers the same. Track → Freeze Changed Tracks freezes again every frozen track that has changed |
| Tracks | ↑ / ↓, M / S | Up / Down, M / S | Select previous / next track, mute / solo |
| Tracks area | ⇧↑ / ⇧↓ | Shift+Up / Shift+Down | Anchor the selection at the focused track and move its other end. ↑ or ↓ alone returns to one track |
| Track headers and channel strip names | Click / ⇧-click / ⌘-click | Click / Shift-click / Ctrl-click | Select one / select from focus to here in the current view order / toggle a track. Removing focus shifts it to the next selected track. One track must stay selected |
| Track stacks | ⇧⌘D / ⇧⌘H / ⇧⌘G / ⇧⌘U | Ctrl+Shift+D / Ctrl+Shift+H / Ctrl+Shift+G / Ctrl+Shift+U | Open Create Track Stack / create a Folder Stack / create a Summing Stack / flatten the enclosing stack |
| Create Track Stack | F / S | Same | Create a Folder Stack / a Summing Stack, also while Musical Typing is open |
| Create Track Stack | ← / →, Return, Tab, Esc | Left / Right, Enter, Tab, Esc | Choose the other card / create the stack / go to Name and back to the cards / close the dialog. A double-click on a card also creates the stack. See [Track stacks](../features/track-stacks.md#the-create-track-stack-dialog) |
| Track stacks | Click the triangle, ⌥-click for all | Click the triangle, Alt-click for all | Expand or collapse. Turn off View → Follow Track Stacks to expand and collapse stacks in the mixer separately from the Tracks area. Double-click an overview block to expand or click once to select every region beneath it |
| Track headers and channel strip names | Hold ⌥ with the selection gestures above | Hold Alt with the selection gestures above | Keep the region selection. Otherwise Moss selects the tracks’ regions and matching regions in their groups |
| Track headers | Click a selected track’s number / drag selected tracks / click without dragging | Same | Change focus only / move together in order / select one on release |
| Track headers | Double-click a name / right-click → Track Color… | Same | Rename / choose a color. Drag volume or pan to adjust. ⌥-click to reset |

On Windows and Linux, Project Audio lists recordings and where they are used. Moss cannot decode audio files there yet. Once a file shows **Can't be read yet**, Add at Playhead and Ctrl+Enter report the problem, and you cannot start a drag. While the file is still loading, you can add it or start a drag if Moss already knows its length. Dropping checks the file again. Any region you add stays silent there.

### Start window

- **At the top** is the project that you opened last, with its regions and its playhead. Click another one in the list to see that one there. A double-click opens it. A project opens where its playhead stopped, or at the first bar if it has no regions.
- **A green dot** on a badge says that this person is in the project now. While the start window is in front, Moss asks the servers of these projects every ten seconds. It does not ask for projects that you left or for which you chose **Stay Offline**. Dots need a project in the session list of a server in **Settings → Sharing**. A project that you only joined by invitation has none.
- **Join** takes an invitation, which opens one project, or a server link, which shows all listed projects of a server. At the top you see who is in the chosen session, or the regions of your copy if you have one. A copy gets the name of its session if that is in the list. If you left a project, the first click on **Rejoin** says what will be sent, and the second one rejoins.
- **Right-click a project** in the list, or its picture at the top, to show it in the Finder or file manager, remove it from the list or move it to the Trash (not on Windows yet). **Remove from List** leaves the project where it is, and opening it brings it back to the list. Before **Move to Trash…**, Moss asks. For a shared project, it also says if only you have it, or if the others may not have everything in your copy. Other people’s copies and any server copy stay, including the copy on the server inside Moss. For a project shared from this Mac, others can sync again once you restore it and resume sharing.
- **Reopen Last Project** skips the start window if the last project is available. A recent project whose disk does not answer in time is marked **Not found**, and comes back by itself as soon as the disk answers.

### Project alternatives

Try another arrangement or mix without a second project. Every project has **Main**, and each alternative has its own tracks, regions, tempo and mix.

- **Make one.** **File → Project Alternatives → New Alternative…** asks for a name. The new one begins with the song as it is, and you go on in it. Now each alternative has a tab beside the name of the song, at the top of the window, and **+** behind them makes the next one. In a narrow window, long names are cut short. After that, a menu at the end, such as **3 More**, holds the tabs without room.
- **Change over.** Click its tab, or choose it in **File → Project Alternatives**. Playback goes on in the same bar, and plug-ins that both have go on running, each time with the settings of that alternative. Undo and History belong to the one that is open. Moss opens a project with the one that was open last.
- **Compare.** Rest the pointer on a tab, and a card shows that alternative without opening it: its regions, the last change, tempo, key, length and tracks, and in one line how it differs from Main. **File → Project Alternatives → Edit Alternatives…** shows all of them below each other on one axis of time. Facts that are not as in Main are brighter, and a thin line shows where Main ends. A waveform is there if Moss has loaded the file since you opened the project.
- **When Moss asks you to wait.** You can’t change over while you record or drag something, while Moss imports, bounces, freezes or writes something, if the disk is full, or if a plug-in doesn’t hand over its settings. Moss says which it is, and nothing has changed.
- **Organize.** Click the arrow in the open tab, or right-click any tab, for **Rename** and **Delete**. In **Edit Alternatives…**, ↑ / ↓ select a row and Backspace deletes it if it can be deleted. When renaming, Return keeps the new name and Escape keeps the old one. Moss keeps deleted alternatives so you can bring them back with **Restore**. Deleted alternatives that are closed appear under **Deleted Alternatives**. To delete the one that is open, open another one first. Main always stays, with its name.
- **Frozen tracks.** A new alternative begins with the same [frozen tracks](../features/mixing.md#freeze-tracks). After that, each one has its own.
- **Gray in the menu**, and with a dim tab, is an alternative that somebody has edited with a newer version of Moss. Update Moss to open it.
- **In a shared project**, everybody has the same alternatives, and each of you opens the one you want. A new one, a new name and a deletion show up for all, also what you did without a connection. **People** says [who is in which one](../features/collaboration.md#see-where-everybody-is), and **Go There** opens it. Whoever joins begins in Main, and can make an alternative once the whole song has arrived. If somebody deletes the one you have open, you can keep working in it. Its tab name is crossed out, and the tab’s card says why. When you open **Edit Alternatives…**, its row is selected and says **Deleted**. Click **Restore** there or in the notice to bring it back for everyone. Restore it before renaming it. If two of you choose the same name at once, both stay, and one of you can rename theirs. [Play Together](../features/collaboration.md#listen-together) works only in Main, so it ends when you open another alternative, and is gray there.
- **With Moss 0.2.14 or older**, somebody in a shared project works only in Main. They stay connected and keep everything, but don’t see the other alternatives. They have to update to open them.
- **Files** are there once for all alternatives. Project Audio says “Not used here” about a file that only another alternative plays, and leaves it out of Unused. While one is gray in the menu, Moss can’t tell what it plays, so Unused stays empty.

### Templates

- **Save.** **File → Save as Template…** asks for a name. If a template has this name, Moss asks before it replaces it. The open project stays as it is, also if you share it.
- **Begin.** Choose a template in **File → New from Template**. Or select it in the start window, type a name for the project and click **Create**. A double-click begins at once. Moss checks the template before closing the open project. If the template is open in another copy of Moss, you see why and can keep working in the open project. The new project goes where other new projects go. It has a copy of everything, so nothing that you do there changes the template.
- **A template has what the project has when you save it.** That includes tracks, routing, plug-ins with their settings, automation, regions with their recordings and takes, tempo, keys, chords, sections and markers. If a plug-in does not give Moss its latest settings, the template keeps any settings already saved and Moss names the plug-in. To save only your tracks and sounds, delete the regions first and undo that afterward.
- **It leaves out the past.** There are no steps to undo, deleted material, unused recordings, invitations or names of the people who worked on the song. Names that you see in the project stay, for example of tracks and regions.
- **Organize.** Right-click a template in the start window to rename it, move it to the Trash (not on Windows yet), or find it with **Show in Finder** on a Mac, **Show in File Explorer** on Windows or **Show in Files** on Linux. To open the folder of all templates on a Mac, choose **File → New from Template → Show Templates in Finder**. On Windows and Linux, open **File** and choose **New from Template > Show Templates in File Explorer** or **Show Templates in Files**.
- Templates are ordinary project folders. If you open one with **File → Open…** or in your file manager, you change the template itself.
- If files of the others are still on their way, Moss can wait for them. The template keeps the project as it was before the wait. After half a minute without progress, Moss asks whether to keep waiting, save without the missing files or cancel. If you choose **Stop Sharing** while Moss waits, it ends the save and tells you. Saving a template with the same name ends an earlier wait.
- If you quit before a template is saved, Moss asks first. During a recording, stop first.

## Arrange regions

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Regions | ← / →, ⌥⇧R | Left / Right, F2 | Select previous / next, rename. Double-clicking the region title also renames it |
| Regions | ⇧-click / drag from empty space / click empty space | Shift-click or Ctrl-click / drag from empty space / click empty space | Toggle selection / make a marquee selection / deselect without moving the playhead |
| Regions | Drag the middle / ⌥-drag / ⌥⇧-drag | Drag the middle / Alt-drag / Alt+Shift-drag | Move / copy / create a MIDI alias. ⌃A turns an alias into an independent copy |
| Regions | Drag the lower half of either edge / upper half of the right edge | Same | Trim / loop. Hover for the loop symbol. Drag right to repeat and see the count. The drag snaps to whole passes and stops at the next region on the track. Selected regions loop together. Regions already looping to another position stay unchanged. Drag the right edge of the last pass to change the count or drag back to the first pass to turn looping off |
| Regions | ⌃M / ⌃L / ⌘R | Ctrl+Shift+M / Ctrl+L / Ctrl+R | Mute / loop to the next region or project end / repeat |
| Regions | ⌘A / ⌘C / ⌘X / ⌘V | Ctrl+A / Ctrl+C / Ctrl+X / Ctrl+V | Select all / copy / cut / paste on the selected track at the playhead. Repeated pastes follow one another. When stopped, the playhead moves past the pasted material. If it sits inside the original or a copy on a track that you paste to, the paste follows that region to avoid overlap. Undo and Redo of that paste move the playhead back and forward if it is still where the last step left it |
| Regions | ⌘T / ⌘J | Ctrl+T / Ctrl+J | Split at the playhead / join selected regions on each track, or one region with its repetitions. With no selection, ⌘T splits all regions crossing the playhead |
| Tracks area | Click Scissors in the toolbar, then click a region | Same | Split at the pointer. Click the arrow next to Scissors to return to the Pointer tool |
| Regions | Semicolon | Same | Move the start of the selection to the playhead |
| Regions and notes | ⌫ or Delete / ⌥← / ⌥→ | Del or Backspace / Alt+Left / Alt+Right | Delete selection / nudge left / nudge right |
| MIDI | ⌥↑ / ⌥↓, ⌥⇧↑ / ⌥⇧↓ | Alt+Up / Alt+Down, Alt+Shift+Up / Alt+Shift+Down | Transpose up / down one semitone or one octave, also from Functions. A region, or the notes selected in the Piano Roll, moves only if every note stays between C−2 and G8. A message names the regions that stay. Regions that show the same notes, such as aliases, move or stay together. The halves of a split region do not hold each other back |
| Software instrument channel strip | Click MIDI FX | Same | Insert an effect. Click its name to open the panel. Drag to reorder. Each effect has [presets](../features/instruments-and-routing.md#patterns-and-presets) |
| MIDI region inspector | Apply MIDI Effects to Region | Same | Write the result to selected regions, remove sustain events used by the arpeggiator, keep other controllers and bypass MIDI effects on the same track. ⌘Z restores everything in one step |
| More in the region inspector, Piano Roll toolbar | Q-Swing, Q-Strength, Q-Range | Same | Set swing, strength and distance from the grid, then use Quantize |
| MIDI and audio | Q | Same | Quantize selected regions, including mixed MIDI and audio selections, in one undoable step. The Tracks area uses the LCD division. Editors use their own grids, except Smart in the Audio Editor also uses the LCD division. Moss enables Flex on audio tracks as needed. If audio has yet to download to this Mac, only MIDI gets quantized |

### Join regions

Select at least two regions on each track and press ⌘J. Each track gets one region. If another region lies between them or would sound different after the join, select it too or move it away. This can include the other half of a split. Unmute muted regions or leave them out. Flatten MIDI take folders first. If a plug-in plays them, give the regions the same Gain first. Unless they are halves of one split, only the owner of that plug-in can join them. If audio needs a new recording, join MIDI separately.

A single region also works if Loop repeats it. All its passes become one region with Loop off, even if the last pass is cut off. If you select only this region, its menu says **Join Loops into One Region**. Other regions with the same notes or recording stay as they are.

Joining MIDI writes out the notes of every pass. A note or pedal held over from the other half of a split starts again at the split, unless you join both halves. The Note Repeater and an Arpeggiator with Latch no longer stop at the end of each pass.

Consecutive pieces of one recording fit back together without a new file if their settings still match and you hear no fade between them. For other audio, Moss makes a new recording on the same track. It sounds the same. The file includes region gains, fades, crossfades, silence in gaps, Flex and pitch edits, Transpose, Reverse, Stretch and every loop pass.

Moss records the sound before the track’s plug-ins, fader, sends and automation. They still work on the new region. Follow Tempo is on if any of the original regions had it on.

Press ⌘Z to restore the original regions on all tracks in one step. This lets you change the individual parts and fades again. Moss keeps the old files.

## Piano Roll and Musical Typing

The Piano Roll shows all notes of the region, and they become larger when you make its pane higher or wider. Once you zoom or scroll, your view stays. Zooming only horizontally leaves the height of the keys to Moss, and the other way round. However far you zoom out, the keys reach the bottom of the pane.

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Software instrument track | Double-click empty space / the middle of a region | Same | Create a one-bar MIDI region / open the Piano Roll |
| Piano Roll | ← / →, ⌘A, ⌥⇧↑ / ⌥⇧↓ | Left / Right, Ctrl+A, Alt+Shift+Up / Alt+Shift+Down | Select previous / next note, select all notes, transpose up / down an octave |
| Piano Roll | ⌘C / ⌘X / ⌘V | Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste notes. The earliest note lands at the playhead. Moss keeps spacing, pitch, velocity and length and selects the pasted notes. You can paste across regions and tracks |
| Piano Roll | ⌘R / semicolon | Ctrl+R / semicolon | Repeat selected notes immediately after the selection / move its start to the playhead. Repeat uses the span from earliest start to latest end rounded up to the Piano Roll grid and selects the new group |
| Piano Roll | ⌘T / ⌘J | Ctrl+T / Ctrl+J | Split only selected notes crossing the playhead / join selected notes by pitch from earliest start to latest end with the first note’s velocity |
| Piano Roll | Functions in the Piano Roll → Force Legato / Remove Overlaps | Same | Extend or shorten each selected group to the next selected start. Notes starting together change together. The last group stays intact. Remove Overlaps shortens only notes overlapping the next selected note of the same pitch |
| Piano Roll | Double-click or ⌘-click empty space, ⌘-drag | Double-click or Ctrl-click empty space, Ctrl-drag | Draw a note, drag to set its length |
| Piano Roll | ⇧-click, drag a marquee, drag notes or their ends | Shift-click or Ctrl-click, drag a marquee, drag notes or their ends | Select several, move or resize. ⌥-drag to copy. ⇧-drag to lock direction. If notes of the same pitch overlap, a selected one lies on top, so you can drag its covered end |
| Piano Roll | Drag a velocity bar / click or drag keys / click or drag in the lower ruler | Same | Change velocity / audition / move the playhead |
| Piano Roll | Choose Pencil in the toolbar or hold ⌘ | Choose Pencil in the toolbar or hold Ctrl | Click empty space to draw notes. Draw controllers below. With Pencil selected, hold ⌘ to switch temporarily to Pointer |
| Below the Piano Roll | Click the name on the left | Same | Choose Velocity, Sustain, Pitch Bend, Modulation, Expression, Volume, Pan, Channel Pressure or another controller in the region. A dot marks those in use. The choice survives region changes. Delete All and Thin Out at the bottom affect only this controller in this region |
| Below the Piano Roll | Drag the upper edge / right-click | Same | Adjust height / open commands for this controller |
| Sustain | Click empty space / drag either end of a bar / drag the middle | Same | Hold for one step / move the press or release / move the whole bar. Bars stop at their neighbors. Drag with Pencil to draw a hold of any length |
| Other controllers | Click the line or double-click empty space / drag a point / double-click a point | Same | Add a point / change time and value, removing crossed points / type a value. ⇧ locks direction, ⌥ copies and ⌃ adjusts finely. Pitch Bend snaps to 0 near the center |
| Other controllers | Drag with Pencil | Same | Draw steps on the grid. Hold ⌃ for finer steps. Moss writes only changes and returns to the previous value afterward |
| Controllers | ⌘A / ⌘C / ⌘X / ⌘V, ⌫, ← / →, ⌥← / ⌥→, ⌥↑ / ⌥↓ | Ctrl+A / Ctrl+C / Ctrl+X / Ctrl+V, Del, Left / Right, Alt+Left / Alt+Right, Alt+Up / Alt+Down | Use the same keys as for notes. ⌥↑ / ⌥↓ changes values. Add ⇧ for ten times the step. Paste at the playhead to replace the existing range. You can paste to another controller type |
| Computer keyboard | ⌘K | Ctrl+K | Show or hide Musical Typing. Playing keys take priority while open. Space, R and ⇧R still work. Drag the title bar or an empty part of the panel to move it |
| Musical Typing | A W S E D F T G Y H U J K O L P ; ' | Same | Play 18 consecutive semitones from left to right. You can also click the keys |
| Musical Typing | Z / X, C / V, Tab, 1 / 2 | Same | Lower / raise octave, decrease / increase velocity, hold for sustain, bend down / up |
| MIDI keyboards and Musical Typing | Record → Keyboard Transpose +1 Semitone / Keyboard Transpose −1 Semitone / Reset Keyboard Transpose | Same | From zero, choose +1 Semitone once to play C and hear C♯. Choose it twice to hear D. Also − and + in the Musical Typing panel and in Settings → MIDI. Double-click the value to reset it. These commands have no keys. See [Play in another key](../features/instruments-and-routing.md#play-in-another-key) |
| Plug-ins | V | V, for the instruments and effects of Moss | Hide or restore plug-in windows. If there is no previous set, open the selected track’s plug-ins |

## Recording and take folders

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Recording | Input at the top of the channel strip | Not on Windows and Linux yet | Choose one input channel or a pair for this audio track in the inspector or mixer |
| Input monitoring | ⌃I | Not on Windows and Linux yet | Toggle I on selected audio tracks, just like clicking I in a header or strip. Hear only the input through track effects, fader, pan, sends and output. The file records dry audio. Settings → Audio → Software Monitoring starts on, so record-enabled tracks also monitor. Record → Auto Input Monitoring starts on too. When monitoring through R alone, you hear regions during normal playback and input while stopped or recording. [Autopunch](#autopunch) switches at the locators. Both settings stay local. A smaller I/O Buffer Size in Settings → Audio shortens the delay but asks more of the computer. Monitoring uses only local effects. If you monitor directly through your interface, turn off Software Monitoring to avoid hearing two copies |
| Recording | ⌃R | Ctrl+Shift+R | Toggle record enable for one or more selected tracks. ⌥-click R to turn off R on the others. All armed audio tracks and the instrument tracks the keyboard plays record together. Each gets its own region and one undo covers all tracks. When recording tracks share a MIDI source, Moss first makes an independent copy of each alias that will receive overdubs. Only the last track armed for a given audio input records it. Changes to R or selection during recording apply next time |
| Recording | R / Space / ⌘. | R / Space / Ctrl+. | Start recording. Press R again to end recording and keep playing. Space stops and keeps the recording. ⌘. discards it and returns to the previous position. ⌘。 also discards it |
| Recording | ⇧R | Shift+R | **Capture as Recording** keeps the part from the first note or controller movement to the last, extending the region to the playhead if a key or the sustain pedal is still down. Like R, it picks up MIDI keyboards and Musical Typing but can’t hear the keyboard in a plug-in window |
| Recording | Record audio with cycle on | Not on Windows and Linux yet | Each pass becomes a take in the same folder. The folder opens when you stop, with the newest take on top and playing. During recording you can still see the previous pass behind the current one. From the second pass on, Moss skips the final pass only if it is incomplete and shorter than one bar |
| Recording | Record over audio regions | Not on Windows and Linux yet | Add a take to every region the recording overlaps. Recording only the middle creates a comp with the new middle and the original ends. See [What becomes a take](#what-becomes-a-take) |
| Recording | Record MIDI with cycle on | Same | By default every pass goes into the same region and you hear the earlier ones. With **Take Folder** each pass becomes a take. See [MIDI takes](#midi-takes) |
| Record button | Right-click, or Record → Overlapping MIDI Recordings | Same | Choose **Merge** (default) or **Take Folder** for notes. The button looks the same in both |
| Record button | Right-click, or Record → Overlapping Audio Recordings | Not on Windows and Linux yet | Choose **Take Folder** (default) or **New Region** for the next recording. A small plus on the red dot means New Region. Hover over the button to see the mode |
| Take folder | Triangle left of title, double-click region body or ⌥F | Triangle left of title, double-click region body or Shift+F | Expand or collapse. Lower tracks move down to make room |
| Take folder | Hold the speaker button before the name of a take | Same | Hear the take in place of the comp with the rest of the song. A recorded movement of a plug-in knob is not part of an audition, except in audio rendered with it. The knobs go on as the folder plays them. During playback, the playhead must be inside the take. If the song stands still, the take plays once from its start, or only the part inside the active cycle. Release to return to the comp and, if the song stood still, to where the playhead was. MIDI controllers such as volume can stay where the take left them, as after playing on a keyboard. Only you hear the take, and the folder keeps its choice |
| Take folder | Swipe across a take | Same | Use this take for that passage. Release the mouse to apply the edit. Undo it in one step. Several passages make a comp. Each join starts a 10 ms transition that survives flattening |
| Take folder | Drag an edge of the chosen passage / drag its middle | Same | Move the join to lengthen one side and shorten the other / move the whole block. Hold ⇧ to leave silence behind |
| Take folder | Click an unused passage / ⇧-click a chosen passage | Click an unused passage / Shift-click a chosen passage | Use that take here, or the whole take if there is no comp / replace with silence |
| Take folder | ⌥Q or the switch to the right of the title | Alt+Q or the switch to the right of the title | Toggle Quick Swipe Comping. With it off, one click selects a whole take |
| Take folder | ⇧⌘↑ / ⇧⌘↓ | Ctrl+Shift+Up / Ctrl+Shift+Down | Select the previous / next take or comp |
| Take folder | Arrow right of title or right-click a take | Same | Choose a take or comp, create a comp, rename, delete, flatten, **Flatten and Merge** or unpack |
| Take folder | ⌃⌘F / ⌃⌘U / ⌃⇧⌘U | Alt+Shift+F / Alt+Shift+U / Shift+U | Pack selected audio regions into a take folder / unpack with unused takes muted / unpack to new tracks |

**Flatten Take Folder** gives you a region for each part of the comp. **Flatten and Merge** gives you one region with the folder’s name. You can select MIDI and audio folders together. An audio comp needs a new recording. A folder playing one whole take needs no new file. Press ⌘Z to edit the takes again.

### Autopunch

To replace bars 3 and 4, put the playhead at the start of bar 3 and press ⌃⌥⌘I (Alt+Shift+I on Windows and Linux). Move it to the start of bar 5 and press ⌃⌥⌘O (Alt+Shift+O). Both commands turn on Autopunch.

In the red strip between Cycle and the bar numbers, drag in an empty spot to draw a new range. Drag the middle to move the range or either end to resize it. ⇧-click to move the nearer end to the pointer. It snaps like Cycle. The range and switch come back when you reopen the song on this Mac. They stay yours in a shared song.

With Cycle off, put the playhead at bar 2 and press R. If the count-in is on, it plays first. With the default monitoring settings, you hear the track’s old audio, your input for bars 3 and 4, then the old audio again. You hear the input throughout with **I** on, or with Software Monitoring on and Auto Input Monitoring off. Record stays lit past bar 5. Press Space or Stop to finish, or R to finish and keep playing.

- Moss keeps only the part you record inside the range. Start inside to record from there. If you press R while playing past the range and Cycle brings you back to it, recording waits for the next pass. If playback can’t reach the range, Moss refuses R. Stop before reaching it and nothing is added. Finish recording before changing Autopunch.
- After ending the recording, press ⇧R to keep what you played on an instrument and the punch left out. What you recorded inside the range stays as it is. Pressing R clears what you played before it. If you never pressed R, ⇧R ignores the range.
- With Cycle on, each pass records only the part of the range it reaches. Each complete audio pass becomes a take, even if the range is shorter than a bar. MIDI follows your choice of Merge or Take Folder.
- A held key starts at the left end. A note struck up to a sixteenth early moves there too. Notes stop at the right end. MIDI Quantize keeps attacks inside the range.

### What becomes a take

- **Take Folder.** Every audio region on the track that the recording overlaps gets it as a take, however short the overlap. This includes a recording that begins just before the region ends. The folder grows to hold a longer recording. Without an overlap, the recording becomes a new region, even if it touches another one.
- One exception covers stopping late. If you stop less than a bar into the next region and that region goes on, it stays exactly as it is, plays its own beginning and gets no take. If no other region holds the recording, it becomes a new region. With Autopunch, the pass is complete at punch-out or the end of the cycle, whichever comes first. That doesn’t count as stopping late.
- All takes in a folder play with the gain, Transpose and fades of the region. When the folder grows, the fades move to its new ends.
- Muted regions are ignored. Where regions lie on top of each other, the upper one gets the take. If they begin together and the recording begins before them, all of them get it and grow, so that the upper one stays on top. Looped, reversed and stretched regions cannot hold takes. If one is already playing where the recording begins and nothing else can hold the take, the recording becomes a region on top of it. Moss mutes one that begins later, unless you stop less than a bar into it. Autopunch never mutes one that plays on past the recording, even if you stop early: the recording goes on top as a new region, as with **New Region**, and you hear the old sound again where it ends. If a region loops to the next region, a recording that begins after it still ends the loop.
- **New Region.** The recording becomes a region of its own on top. Older regions stay unchanged. With cycle on, the passes of this recording share a new take folder. Of overlapping regions you always hear the one that begins last, so Moss cuts the new region where an older one begins during the recording. If you stop over the next region and the tempo gets faster before the recording appears, you hear that region again from where you stopped. All parts are selected, and one undo removes them. With cycle on, each part chooses its take separately.
- The choice applies to all armed tracks. It stays on this Mac after a restart, outside the project and its undo history. A recording keeps the mode it began with, even if you change the mode meanwhile or recover it after a crash.

### MIDI takes

Choose **Take Folder** under Overlapping MIDI Recordings to keep each performance apart, notes, pedals and controllers included.

- **With cycle on**, each pass in which you play something becomes a take. A pass spent listening or just letting go of a pedal or pitch wheel adds nothing. **With cycle off**, one recording is one take. An existing region becomes Take 1, even an empty one. A pass in which you only move a pedal or a wheel is kept as a take too, but does not play if another pass has notes.
- **An early first beat.** With Autopunch and MIDI Quantize both off, a note that you strike up to a 32nd before the cycle jumps back moves to the first beat of the next pass, if you hold it longer after the jump than before it and play in that pass. Otherwise it stays at the end of its own pass and stops at the jump. At the edge between two regions, the same comparison counts, see below.
- While you record, you hear only what you play now on that track. The region and the passes before it are silent until you stop. With Autopunch this applies only inside the range.
- The newest take plays. If you stop less than a bar into a later pass, Moss keeps that take but plays the one before it. A region that you only reached in that short pass goes on playing what it had.
- A take holds all of the region. Outside the part you record, the first pass keeps what the region played, and each later pass keeps the pass before it. So you still hear a lead-in from before the cycle and, if you stop early, the end of the previous pass. Plug-in knob movements go into the take that plays.
- When you record across regions, a key or pedal held into the next region gives it a take, too. Letting go of a key up to a sixteenth late does not. The end of such a note only sounds if you play something there, too, and never on its own if you choose another take in the first region. In the Piano Roll it has velocity 0. A hit just before the bar line belongs to both regions, so it is still heard if you repeat only the second one. If you play nothing else in the first one, a note up to a 32nd early counts as the downbeat of the second, provided more of it lies behind the bar line than before it. A region where you play nothing stays as it is. Fixed-length loops keep repeating under the new recording.
- Click a take, or swipe across it, to choose the whole take. MIDI takes have no comps. ⌃⌘U unpacks them on the same track, but not to new tracks. You cannot pack MIDI regions into a folder.
- The Piano Roll, quantize, transpose and export work on the take that plays. Double-click a take in the open folder to edit it. Stretching a region stretches all its takes. If that is too much for one step, Moss asks you to flatten the folder first.
- A copy of the region has its own takes. An alias and the halves of a split share them, but each can play a different one.
- In a shared song, everybody needs a Moss newer than 0.2.9. An older one [stops at the first MIDI take](../features/collaboration.md) until it is updated.

This choice stays on this Mac too, and a recording keeps the mode it began with.

## Audio and Flex

If a recording is too quiet, turn up the region with the Gain tool, Gain in the inspector or ⌃⌥G (the input level is set on the audio interface).

The waveform is as high as the region’s Gain makes it. A red line along its lower edge shows where the gain lifts the sound above full scale (0 dBFS).

On Windows and Linux, Moss cannot read audio files yet. Audio regions are silent there, and Flex cannot analyze them.

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Audio | ⇧⌘I | Not on Windows and Linux yet | Import an audio file at the playhead |
| Audio | Drag an upper corner or ⌃⇧-drag either edge | Drag an upper corner or Ctrl+Shift-drag either edge | Set fade in or fade out length in milliseconds. Drag the line vertically to change curvature. ⌃-click the line for a menu with Remove Fade. For a fade out, the menu also offers Out, X, EqP and X S. The last three center on a join and play as Out without one. Drag either upper corner at a join to resize the whole crossfade. Each side can span up to the shorter region’s length. Split inside a crossfade and both pieces continue along the original curve. Click a line to select the region under the pointer. Dragging the line changes the left region’s fade out |
| Regions | Drag menu above the tracks | Same | Overlap keeps overlaps. No Overlap trims covered material underneath. X-Fade cuts halfway through each overlap with an adjacent audio region you can hear and adds an equal-power crossfade only at the two ends of the dragged group. This setting affects only mouse drags on your Mac |
| Audio | Gain tool | Same | Hover over an audio region to see its gain. Drag up or down to change all selected audio regions by the same amount |
| Audio | ⇧ or ⌃ during a Gain drag | Shift or Ctrl during a Gain drag | Make fine adjustments |
| Audio | ⌥-click with Gain | Alt-click with Gain | Reset selected audio regions to 0 dB |
| Audio | Escape | Same | Cancel the Gain drag and return to the Pointer tool |
| Audio | ⌃⌥G | Alt+Shift+G | Normalize Region Gain sets gain by true peak (dBTP) or integrated loudness (LUFS). Measure together, by track or by region. Loudness needs at least 400 ms. If a group has measurable loudness, shorter regions get the same gain. Moss skips silent files and limits gain to ±30 dB |
| Audio | Inspector → More → Reverse | Same | Play the trimmed passage backward from its end at the left edge. Flex Time suspends reverse. Flex Pitch allows reverse without moving the region. Flatten a take folder first. Use Flatten and Merge to reverse the whole comp as one region |
| Regions | ⌥-drag the lower-right corner, or either lower corner for MIDI | Alt-drag the lower-right corner, or either lower corner for MIDI | Stretch selected regions by the same ratio. MIDI and tempo-following audio use beats. Other audio uses seconds. Audio keeps its pitch. For audio regions, you can also double-click Stretch in the inspector and enter 25 to 400. Use 100 to reset. Moss makes MIDI aliases independent before changing notes and controllers |
| Audio | ⌃F | Ctrl+Shift+F | Toggle Flex on selected audio tracks. On first use Moss analyzes the sound. Clear drum hits get Slicing and other audio gets Polyphonic. Turning Flex off and on keeps the algorithm |
| Audio | Track header or Audio Editor → Flex Pitch | Same | See notes and curves for a solo voice or instrument. Drag vertically to transpose, ⌥⇧-drag to fine-tune, drag horizontally to move or drag edges to resize. Tall tracks also allow vertical dragging |
| Flex Pitch | Six handles | Same | From left to right, the top row has Drift In, Fine Pitch and Drift Out. The bottom row has Gain, Vibrato and Formant. ⌥-click a handle to reset |
| Flex Pitch | ⌘A, marquee selection, ⌥-arrow | Ctrl+A, marquee selection, Alt-arrow | Select all, select a group, move by semitone or grid step. ⌥⇧↑ and ⌥⇧↓ move an octave |
| Flex Pitch | ← / → with a note selected | Left / Right with a note selected | Select the previous / next note. With no note selected, these keys select regions |
| Flex Pitch | Scissors, ⌘J, Delete | Scissors, Ctrl+J, Delete | Split, join or reset selected notes. Right-click to correct pitch, restore original pitch, remove vibrato or convert to MIDI |
| Flex Pitch | Scale Quantize, Pitch Correction | Same | Choose a root and scale. Pull notes toward the nearest scale tone at 0–100% strength |
| Audio | Region inspector → Transpose, Fine Tune | Same | Transpose the whole region by ±24 semitones and fine-tune by ±100 cents, even with Flex off |
| Audio | Double-click a region’s middle or select it and press E | Same | Open the Audio Editor with every region on that track. Dotted lines mark the start of each detected transient, or its loudest moment if an edge of the region cuts through it. A stereo recording shows the left channel above the right one. One waveform stands for both if they sound the same, if the editor is low or in Flex Pitch |
| Audio Editor | Click or drag in the upper half of the waveform | Same | First turn on Flex Time and select only this region. Then a click in its first pass adds a flex marker at the pointer, or on the transient under the pointer if there is one. Drag to stretch or compress audio on both sides up to the next marker or region edge |
| Audio Editor | Click or drag in the lower half of the waveform | Same | With the same settings, add up to three markers. One goes at the pointer. On each side, Moss anchors the nearest transient before the next marker or region edge, if one exists |
| Audio Editor | Double-click a marker or click it and press ⌫ | Double-click a marker or click it and press Del | Delete the marker |
| Audio Editor | ⌘A | Ctrl+A | Select all regions on this track. With several selected, click one to select it alone |
| Audio Editor | Right-click | Same | Delete a marker, split at this transient, quantize, slice or reset Flex |
| Audio Editor | ⌘→ / ⌘← or ⌘+ / ⌘−, ⌘↓ / ⌘↑, Z, ⌘G | Ctrl+Right / Ctrl+Left or Ctrl++ / Ctrl+−, Ctrl+Down / Ctrl+Up, Z, Ctrl+G | Zoom horizontally, change waveform height, show all, toggle snap. At maximum zoom you can see individual samples |
| Audio | Functions → Slice at Transient Markers / Slice at Flex Markers | Same | Split selected regions at every transient / flex marker, then select all slices |
| Audio | Functions → Reset All Flex Edits | Same | Remove all markers from selected regions to restore the original recording. This also works on slices split at markers |

## Automation

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Automation | A or the button above track headers | Same | Show or hide automation. One curve overlays each track, initially volume |
| Automation | Parameter name in the track header / Read | Same | Choose which parameter the lane shows. A ● marks parameters that already have a curve / choose Read, Touch, Latch or Write, or turn automation off |
| Automation | Parameter menu | Same | Browse by effect. Open an effect with more than 30 parameters to see Search Parameters. Last Touched identifies the last plug-in parameter you adjusted if it belongs to this track |
| Automation | Triangle on the left of the header, + / × | Same | Expand additional lanes below the track, add a lane / close one |
| Automation | Click an empty track / click a curve beside its dots / double-click empty space | Same | Create a curve without changing the sound / add a point on the line / add a point at the pointer |
| Automation | Double-click a point or select it and press ⌫ | Double-click a point or select it and press Del | Delete it |
| Automation | Drag a point / drag the line between points / drag empty space | Same | Move and overwrite points you cross / add and move a point / select points in a time range |
| Automation | Drag the dot in the middle of a line / ⌃⇧-drag the line between its points / double-click the dot | Drag the dot in the middle of a line / Ctrl+Shift-drag the line between its points / double-click the dot | [Bend the line](../features/mixing.md#bend-a-line) / the same / make it straight again |
| Automation | ⇧-click / ⌥-click / ⌥-drag | Shift-click or Ctrl-click / Alt-click / Alt-drag | Toggle selection / select this point and all later points / copy selected points |
| Automation | Press ⌃ after starting a drag | Press Ctrl after starting a drag | Adjust the value in finer steps |
| Automation | Pencil / ⌥ with Pencil | Pencil / Alt with Pencil | Draw a curve / draw steps, one per division |
| Automation | ⌘C / ⌘X / ⌘V | Ctrl+C / Ctrl+X / Ctrl+V | Copy, cut or paste at the playhead, including onto a different curve |
| Automation | Settings → Automation, or right-click a lane → Move Track Automation with Regions | Same | Choose Never, Always or Ask for [automation under regions you move or copy](../features/mixing.md#move-automation-with-regions) |
| Automation | ⌃⌘⌫ / ⌃⇧⌘⌫ | Ctrl+Shift+Backspace / Alt+Shift+Backspace | Delete the visible curve / all curves on the selected track. The Mix menu can also clear every track, remove redundant points and add points at region boundaries |
| Automation | In Touch, Latch or Write, drag a fader or knob during playback | Same | Write automation. Touch glides back to the old curve on release. Latch holds until you stop. Write begins writing when playback starts. Plug-in window knobs work the same way |

## Mixer and instruments

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Mixer | ⇧-click a channel strip name / ⌘-click a name | Shift-click a channel strip name / Ctrl-click a name | Select a range / toggle individual strips. Selected strips link temporarily |
| Mixer | Group below the output | Same | New Group groups the selected strips. Click a group name to join or leave. In Group Settings…, click the name to rename it and press Return to confirm |
| Mixer | ⇧G / Groups Active | Shift+G / Groups Active | Suspend or resume groups for yourself. Suspended strips show Groups Off |
| Mixer | Click a send slot / drag the adjacent knob | Same | Select or create a bus. Choose Post Pan, Post Fader or Pre Fader / set the level. ⌥-click the name to bypass or the knob to return to 0 dB |
| Mixer | Click the output slot | Same | Route to Stereo Out, a bus or a new bus |
| Channel strip | Instrument slot | Same | Find Synth, Drums and Sampler under Moss. |
| Sampler | Drag a file or audio region | Not on Windows and Linux yet | Drop on the panel, an empty instrument track header or empty space below the headers. Regions include track effects |
| Sampler | Drag waveform handles or drag zone values vertically | Same | Trim, loop, crossfade, change pitch, velocity range or choke group |
| Sampler, Mapping | Click a zone, then ← / → or ⌫ | Click a zone, then Left / Right or Del | Choose the previous or next zone, or remove the selected zone |
| Sampler, Sample | Click the waveform, then Z | Same | Switch between the whole sample and a closer view |
| Drums | Click a pad / ⌥-click / ⌥-drag / right-click | Click a pad / Alt-click / Alt-drag / right-click | Choose and hear it, louder near its top / only choose it / copy it to another pad / copy, paste or reset it |
| Drums, when Tab has reached the pads | Arrow keys / Return / ⌘C and ⌘V | Arrow keys / Enter / Ctrl+C and Ctrl+V | Choose a pad / strike it / copy and paste it |
| Arpeggiator, in the pattern | Drag / ⇧-drag / ⌥-drag / right-click the sign of a step | Drag / Shift-drag / Alt-drag / right-click the sign of a step | Draw the steps of this lane / give all of them the first value / set them back / choose what the step plays |
| Arpeggiator, when Tab has reached the pattern | ← / → and ↑ / ↓, Page Up / Page Down / Return / ⌫ | Left / Right and Up / Down, Page Up / Page Down / Enter / Del | Choose a step and change its value, by 10 with the page keys / type the value, or open the menu in the lane Step / set it back |
| Chord | Click a key above / a key below | Same | Choose the key that one plays / add a voice there or take it away |
| Chord, when Tab has reached a keyboard | ← / → and ↑ / ↓ / Return / ⌫ | Left / Right and Up / Down / Enter / Del | Go by one key or by an octave / add a voice or take it away / only take it away |
| Transposer, lower keyboard | Click a key / right-click it | Same | Add its tone to the scale or take it away / open the menu for the tone |
| Transposer, when Tab has reached the lower keyboard | ← / → and ↑ / ↓ / Return | Left / Right and Up / Down / Enter | Go by one key or by an octave / add the selected tone to the scale or take it away |
| Transposer | Drag the ruler grip left or right | Same | Set Transpose |
| Velocity | Drag the Curve, Maximum or Minimum grips up or down / drag the Center grip left or right | Same | Set the curve, the velocity limits or the center |
| Audio region | Right-click → Convert to New Sampler Track · Hits / · Flex Markers | Not on Windows and Linux yet | Cut at the hits / at the Flex markers. Moss mutes the original and creates a MIDI region on a new track to trigger slices at their original positions |
| Mixer | + / − beside a multi-output instrument slot | Same | Connect the next available output pair to a new bus / remove the last output bus |
| Mixer | Side Chain | Same | Choose a track, bus or None in the Compressor, Gate or EQ header or in the slot menu of a VST3 or CLAP effect with a side chain input |
| Mixer | Output slot → No Output | Same | Turn off direct output while keeping sends and side chains |
| Mixer | Audio FX slot | Same | Built-in EQ, Compressor, Gate, Reverb, Delay, Limiter and Gain come first, followed by Audio Units, VST3 and CLAP. Buses and Stereo Out accept these too |
| Plug-in slot menu | Click the star / ⌘D | Click the star / Ctrl+D | Add the plug-in, or the highlighted one, to your [favorites](../features/instruments-and-routing.md#favorites-and-plug-in-groups) at the top of the menu, or remove it |
| Plug-in slot menu | Right-click a plug-in / a group of your own | Same | Choose its groups or make a new one / rename, move or delete the group |
| Built-in effects | Drag a knob, an EQ point or a grip in a picture / ⇧-drag / ⌥-click / double-click | Drag a knob, an EQ point or a grip in a picture / Shift-drag / Alt-click / double-click | Adjust / fine-tune / reset to default / type a value. Double-click an EQ point to type its Frequency. The wheel over a point also turns Frequency. Esc during a drag gives back the value from before |
| EQ, when Tab has reached the points | ← and → / ↑ and ↓ / ⌥↑ and ⌥↓ / Return / ⌫ | Left and Right / Up and Down / Alt+Up and Alt+Down / Enter / Del | Choose the band / turn Gain, or Q on a cut / turn Q / type Frequency / turn the band off |
| Panel header of a built-in instrument or effect | Click Presets or the current preset name, then point at a line | Same | Load settings for a purpose, or see what a preset is good for. A click tries the preset, Return keeps it and Esc gives back what was there. In the Synth, a click loads the preset at once, and the list has no descriptions |
| Built-in effects | Right-click a knob | Same | Show or delete its automation |

## Import, export and bounce

Drag an audio or MIDI file over Tracks to see where each region will land and how long it is. Drag audio over a track header to see where Moss will create or fill a Sampler, or over the open Sampler to see the file name and what dropping it will do.

| Area | Key or gesture | Windows and Linux | Result |
| --- | --- | --- | --- |
| Import MIDI | ⌘I or drag from Finder | Ctrl+I or drag from the file manager | File → Import → MIDI File… places the file at the bar line nearest the playhead. Drop files at the bar line nearest the pointer, even alongside audio. Each file takes one undo. Moss reads only formats 0 and 1 with quarter-note timing. Moss creates a software instrument track for each channel with notes in each file track. Split files larger than 64 MiB or files whose import or undo change exceeds 4 MiB |
| Export MIDI | ⌥⌘E | Alt+Shift+E | File → Export → Selection as MIDI File… exports selected MIDI regions from the bar containing the earliest region. If no regions are selected, Moss uses the MIDI regions inside selected stacks, by subtrack. Format 1 uses 960 ticks per quarter note. Channel assignment skips channel 10. Export omits plug-in parameter automation |
| Export tracks | ⌘E / ⇧⌘E | Ctrl+E / Ctrl+Shift+E | File → Export uses selected tracks / all tracks with regions, including subtracks in [track stacks](../features/track-stacks.md). Each track gets one file. Under **Name** put together what the files are called, from your own text, `{name}` and `{number}`, the number that stands beside the track, such as `{number} {name} Night Drive`. Moss lists the names below. If one is taken in the folder that you choose, Moss shows the new names first and writes them after another click, or you choose **Another Folder…**. Existing files stay as they are. With ⌘E on a Folder Stack’s main track, each enclosed strip gets a file. A Summing Stack’s main track gives one mix file. Starts align with the mix. Mute and solo switches have no effect. To reconstruct the mix, choose strips feeding Stereo Out directly (including bus returns) and include volume, pan and tails. Output is 48 kHz stereo WAV, 24-bit or 32-bit float. **Include Tempo Information** writes tempo, beats and time signature into each file, for programs that look for loops. If the tempo changes in a file, Moss leaves that out and says so |
| Export regions | Menu | Same | File → Export → Regions as Audio Files… writes one WAV per region, with names like those of exported tracks. `{number}` is that of its track. Separate export and bounce in place keep audio outside region boundaries that contributes to crossfades even with tails off |
| Bounce in place | ⌃B / ⌃⌘B | Not on Windows and Linux yet | File → Bounce uses selected regions / selected tracks. Create new audio tracks or replace sources |
| Bounce | ⌘B | Ctrl+B | Bounce to one stereo file. Moss proposes the cycle range when cycle is on and the whole song otherwise. **Whole Song**, **Cycle Range** (also while cycle is off) and **Selected Regions** (from the first start to the last end of what is selected) fill in the start and end, and you can type both. A range that you chose by its name follows the song if somebody edits it meanwhile. It stays as it was if the selected regions get shorter or what you chose is gone. What you type or drag stays. In the picture you can also drag both edges, which snap to bars, or the whole range. Tab goes to the edges, rows, fields and buttons. ← and → move an edge to the next bar line on that side or choose in a row, Home and End move an edge as far as the picture goes. The two edges never meet. Return asks where to save the file and then bounces. Esc cancels. Choose WAV with 16-bit, 24-bit or 32-bit float on macOS, Linux or Windows. On a Mac you can also choose M4A (AAC, 256 kbit/s). The sample rate can be 44.1 or 48 kHz. 16-bit files get a very quiet noise (dither), so that soft sounds do not distort. **Overload Protection Only** turns the level down if the true peak is above 0 dBTP, and **On** brings it to 0 dBTP. For M4A it is -1 dBTP, because the encoder changes the peaks a little. Afterwards Moss says the loudness and the true peak of the file |

## Region boundaries when editing notes

- Regions and notes share one clipboard. The last copy or cut wins. Pasting regions into the Piano Roll or notes into the Tracks area does nothing.
- In a regular region, pasting, repeating or moving notes to the playhead can extend the right edge to the first bar line that fits the whole group. If the group ends on a bar line, the region ends there. It cannot grow left. If the start is too early, the edit exceeds project bounds or the extension would hit another region on the track, the menu item turns gray. The key command gives a warning and the whole group stays unchanged.
- Turning on a MIDI region loop fixes the length of each pass. Turning looping off keeps that right edge. A note starting inside a pass cannot extend it even if you drag its end into the next pass. The note keeps its full length but playback cuts off at the pass end. When drawing, moving a note or its left edge, pasting, repeating or moving to the playhead, only notes starting at or beyond the right edge extend the pass to a bar line that fits them.
- Moss 0.2.3 and earlier did not save MIDI loop pass lengths. When Moss opens a project it fills them in from the displayed lengths and keeps them through undo of note edits. In a shared project it waits for a connection and two seconds without new edits from others to protect their trims. Read-only projects stay unchanged.
- When recording into a looped or trimmed MIDI region, Moss keeps the played position if MIDI Quantize would move a note start to or beyond the right edge of the pass.
- Edits to aliases and loop repetitions change the same source. When the playhead sits in a repetition, you edit the matching position in the first pass. You can edit notes during playback. Stop recording before you edit them. Each edit takes one undo, including ⌥-drag copies.

## Current limitations

| Key or gesture | Missing feature |
| --- | --- |
| Audio Units | Moss lists only AUv2 and AUv3 instruments (aumu), effects (aufx) and MIDI-controlled effects (aumf) registered by the system for the current architecture. MIDI-controlled effects receive their instrument track’s MIDI, or the notes that a plug-in before them sends. Panners, generators, offline-only plug-ins and MIDI processors are unsupported. Only mono or stereo main buses work |
| B / T / ⌃⌘P | Browser / tool menu / global plug-in search and insertion. For now, click an empty slot to search |
| Tab | Switch focus between editing areas. Click with the mouse for now |
| ⌃⇧-drag adjacent region edges | Create a crossfade in one drag. You can resize an existing one |
| Apply Last Fade | Apply the previous fade to selected regions. You can select several audio regions and enter milliseconds together in Fade In and Fade Out in the inspector |
| ⌃⌥X / ⌃⇧R / ⌃[ / ⌃] | Crossfade / reverse / trim the region start or end to a transient |
| F | Drag flex markers directly in the Tracks area |
| Other automation features | Curves in the form of an S, Trim and Relative modes, automation trails and ramp time when moving regions, separate automation snap settings, automation event list |
| Other Flex features | Monophonic, Rhythmic, Speed and Tempophone algorithms, stretching a marquee selection together, ⌥-dragging a marker without moving audio, restoring a marker’s original position, snapping to another track’s transients, manually adding or removing transients |
| D, O, Y, N, W, L, number keys | Reserved for the List Editors, Project Files, Smart Controls, Score Editor, Audio File Editor, Live Loops and numeric commands |
| Chords | Moss has no Session Players, chord groups, preset progressions, scales or chord entry from a MIDI keyboard. Repeat chords with ⌥-drag or copy and paste |
| Global tracks | Scale a group of tempo points proportionally, smooth or average tempos, drag a cycle range into a marker, copy markers via the clipboard, marker list, number keys to jump to markers, ⌥/ to enter a marker |
| Snap, LCD and cycle | Tick, frame or sample snap modes, custom displays, dragging backward to create a skip range |
| Takes | Delete other comps, export takes. For MIDI, comps, packing regions into a folder and unpacking to new tracks |
| Audio Editor and Drag | File and tempo tabs, automatic page scrolling during playback, Shuffle L and Shuffle R |
| Plug-ins and track stacks | Audio Units side chain inputs, Patch and Smart Controls |
| MIDI | The last incoming message in the LCD (see MIDI settings for now), importing program changes, polyphonic key pressure and system exclusive messages |

The team **does not plan to add** Dolby Atmos, a sound library, virtual session players, stem separation, a built-in AI assistant and Logic Remote.
