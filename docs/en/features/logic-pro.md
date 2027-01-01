# Logic Pro conventions and choices in Moss

[中文](../../zh/features/logic-pro.md)

This comparison is for Logic Pro users and people designing the Moss interface. For instructions, see [Key commands and mouse gestures](../guide/key-commands.md).

## Principles

1. Logic Pro users should be able to keep their habits. Key commands, mouse gestures, window layout and terminology follow the defaults in Logic Pro 13 with the U.S. keyboard layout.
2. Simultaneous edits follow the [collaboration rules](collaboration.md). See [Deliberate differences from Logic](#deliberate-differences-from-logic) for other choices and their reasons. Any difference that is missing from that list, from [Current limitations](../guide/key-commands.md#current-limitations) and from [Still to check](#still-to-check) is a bug.
3. **Leave keys free for missing features.** If a key has a purpose in Logic, Moss reserves it for that purpose.
4. Avoid Apple’s names, icons, images, sounds and manual text. Do not reverse engineer Logic. Use only Apple’s public [user guide](https://support.apple.com/guide/logicpro/welcome/mac) and default key command list.

## Window

```text
┌────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ Inspector  Mixer  Editor  │ Transport │ LCD │ 1234  Metronome │ Master volume                      │
│ Microphone │ Alone Together ? │ Share │ Project Audio  People  History  Messages                   │
├───────────────┬───────────────────────────────────────────────────────────────────────┬────────────┤
│ Inspector     │ Edit Functions View Catch Pointer Pencil Scissors Gain Drag Snap Zoom │ Project    │
│ Region        │ Track headers │ Ruler (cycle, optional punch strip, bars)             │ Audio,     │
│ Track         │ M S R         │ Regions                                               │ People,    │
│ Channel strip ├───────────────┴───────────────────────────────────────────────────────┤ History or │
│               │ Piano Roll, Audio Editor or mixer                                     │ Messages   │
└───────────────┴───────────────────────────────────────────────────────────────────────┴────────────┘
```

- **Project Audio** opens on the right with F. Each file has one row, even when a cycle recording has several takes. Color shows the parts the song plays. Gray shows the rest. Sort by date, name or length, or choose Unused to find recordings you can reuse. The line below Add at Playhead tells you where the new region will go.
- **The control bar** groups controls by purpose on rounded backgrounds of equal height. Groups cover panel switches, transport, LCD, count-in and metronome, collaboration and right-hand panels. The 1234 button controls the count-in. Like the metronome, it turns purple when active. The transport includes Rewind, Forward, Stop, Play, Record, Cycle and Autopunch.
- Hover over an icon button or a zoom slider to see its name and key command. The zoom sliders are at the right end of the toolbar, in the Tracks area and in the Piano Roll. As the window narrows, Key goes first, then CPU, master volume, Rewind and Forward, then the Share label and LCD division. Last, a number takes the place of the faces in Together. A small ring to the left of master volume shows progress for loading, rendering and file transfers. Hover to see individual jobs. Bounces retain a text display because you start them yourself and can cancel them.
- **Dropouts** replaces CPU for ten seconds after a device underrun or a late plug-in block. It adds both counts since the project opened, including across stops and changes of alternative. Hover to see the plug-in count and which track in the open alternative had the most late blocks.
- **Gain** shows a yellow line and a dB value over an audio region. Drag up or down to change selected audio regions together. Others see the change when you release.
- Moss green marks playback, keyboard focus, the chosen tool, and switches, checkboxes and list rows that are on or selected. Open panel buttons and selected tracks are gray. Cycle, Solo, input monitoring and a [Keyboard Transpose](instruments-and-routing.md#play-in-another-key) other than 0 are yellow, Mute is blue, and the count-in and metronome are purple. Red marks recording and errors.
- **Menus** include Moss, File, Edit, Track, Navigate, Record, Mix, Functions, View and Window. On Windows and Linux there is no Moss menu. Settings is in Edit, and updates and Report a Problem are in Help. The Tracks area also has Edit, Functions and View. With notes selected, transposing from the menu changes only those notes. Unavailable commands such as Cut appear gray.
- **Minimize** with ⌘M.
- **Focus** in the mixer still lets Space play. Cut and Delete leave regions alone. Click the Tracks area to resume editing there. Settings opens in its own window, where single letters leave the project alone.
- **The interface** is in English or Simplified Chinese and [follows the computer](../../../README.md#language) unless you choose. The Chinese window and the Chinese edition of these documents use the terms of Logic Pro in Chinese. This table gives their English equivalents.

## Terminology

| Use | Avoid |
| --- | --- |
| Track, region, channel strip | Audio track for every track type, “clip”, plug-in rack |
| Cycle | Loop (reserved for repeating a region) |
| Split, trim, join (⌘J) | Cut apart, crop, merge (except in Flatten and Merge) |
| Bounce, bounce in place | Export the whole song, render |
| Take, take folder, comp | Untranslated English take and comp in Chinese text |
| Alias | Reference, linked copy |
| Transient, flex marker | Drum hit, anchor |
| Fade in, fade out, crossfade | Alternative fade terms or untranslated crossfade in Chinese |
| Count-in, metronome, snap, division | Countdown, click, grid as substitutes |

## Deliberate differences from Logic

See [Key commands and mouse gestures](../guide/key-commands.md#current-limitations) for missing features and reserved keys.

### Working together

| Moss | Logic | Why |
| --- | --- | --- |
| Settings → Sharing lets you share locally or through a server | No equivalent setting | Existing shares keep their original server |
| Track selection and focus stay local. Other selections survive a collaborator moving, hiding or deleting a track, even during a drag | One editor | Each person can work on a different selection |
| Groups share names, colors, members and switches. Solo, record enable, automation mode and ⇧G stay local | One editor | One person can write automation while the other listens in Read |
| ⌘Z undoes your own work. If the same step is still blocked in this alternative on the next press, Moss leaves it in place and tries the step before it | Undo the last step | Undo must never silently remove another person’s work |
| The owner edits a third-party instrument’s notes and settings | One editor | Others may lack the instrument |
| Anyone with the matching plug-in can use Take Over from the plug-in slot, Piano Roll, shortcut menu or Track menu. ⌘Z reverses it | No other member | Work can continue while the owner is away |
| A region moved to someone else’s instrument track uses that instrument. On an empty track it can keep its borrowed instrument | The track determines the sound | The person moving it may lack the original plug-in |
| Moss saves each edit immediately. ⌘S marks History | ⌘S saves | Shared projects have no unsaved state |
| A project from a [template](../guide/key-commands.md#templates) is on disk at once, as Untitled 1 and so on, or with the name from the start window | It has no name until you save it | Moss has no unsaved projects |
| A closed [alternative](../guide/key-commands.md#project-alternatives) needs no copy of the song: all are in one history. Deleted ones can come back | Each alternative is a copy of its own. A deleted one is gone | Everybody in a shared project has the same alternatives, and nothing that a person deletes may be lost for the others |
| A card at the tab of an alternative, and pictures of all of them on one axis of time in Edit Alternatives | A list of their names | You see what is different without opening each one |
| A template has no undo history and none of the names of the people who worked on the song | One editor | Whoever gets a template or a project from it should not see who worked on the song before |
| A built-in instrument with someone else’s effects plays dry until the render arrives | One editor | Both people can keep editing notes |
| Third-party track effects render per region for collaborators | One editor | [Collaborators can listen without the plug-in](mixing.md#how-collaborators-hear-third-party-effects) |
| Plug-ins on buses and Stereo Out require local installation | One editor | Mixed audio belongs to no single region |

### Bars and beats

| Moss | Logic | Why |
| --- | --- | --- |
| In 6/8, 9/8, 12/8 and other signatures with groups of three eighths or shorter notes, the metronome plays the first beat of a bar high, the first of each other group lower and the rest softly. The ruler has longer lines for the groups. There is nothing to set | Beat Grouping in the Time Signature dialog sets the groups, also others such as 2+2+3 | You hear the two halves of a 6/8 bar at once, also in songs that you made before |
| A triplet division that does not fill the bar, or a group of three beats, has no lines, and nothing snaps to it. The beats take its place. Examples are `/6` and `/12` in 6/8, 9/8, 12/8, 3/8, 5/8 and 7/8, and `/6` in 3/4 and 5/4. A finer triplet has all their places: `/24`, or `/12` in 3/4 and 5/4. The tip of Division in the LCD names it. Quantize (Q) still uses the division you chose | The guide does not say what the ruler shows | Lines at uneven distances look like a broken ruler. Quarter triplets fill a bar of 4/4, but not one of 6/8 |

### Tracks and mixer

| Moss | Logic | Why |
| --- | --- | --- |
| Each person expands [track stacks](track-stacks.md) independently and can edit collapsed regions directly. Summing Stacks record MIDI on separate tracks | The main track can hold MIDI regions too | Each instrument’s owner controls its notes |
| Flattening a Folder Stack merges its fader into the subtracks | Remote control remains if the fader differs from 0 dB | Volume control stays clear after flattening |
| ⌘+ and ⌘− zoom horizontally, too | The default keys are ⌘→ and ⌘← | Most Mac apps have them |
| X, P or E pressed twice leads back to where you started. If X has put the mixer in the place of the editor, the second X brings the editor back | The guide does not specify | You can take a look at the mixer without losing the editor |
| With the Zoom tool (⌃⌥), a click on a region or note also goes back one zoom | The guide says to click the background | Zoomed in, there is often no empty place left |
| Contents always follow a section you drag | Suspend Content Connection can temporarily disconnect them | Resizing and splitting change only the section outline in this version |
| Moving and copying insert sections between others or at the end | Drop on a section to swap, or Command-drag to replace | Insertion protects existing material |
| Markers have only a position, name and color and follow the beat | Markers can have lengths, descriptions and absolute time locks | This version uses them to name positions |
| Instruments offer up to 16 output pairs. Extra outputs feed buses | The limit depends on the instrument. Extra outputs feed aux channel strips | Each bus already has independent mixing controls |
| Star plug-ins and sort them into your own groups directly in the slot menu, or in Settings → Plug-ins | Custom categories in the Plug-in Manager | Favorites stay one click away while mixing. The categories and manufacturers of the plug-ins stay as they are |
| Choose VST3 and CLAP side chains in the effect slot menu | Choose in the plug-in window | Third-party windows run in separate processes |
| A bus is a channel strip. There is no separate aux strip | Buses and aux strips are separate | One fewer concept. New Bus adds a strip |
| Buses cannot form loops. Menus omit routes that would create one | The guide does not specify | Simultaneous routing edits need a definite result |
| Modes such as Touch are personal and start in Read when a project opens | The project stores the mode | One person choosing Touch should never make another’s fader write |
| Everyone shares Off, labeled Off for Everybody | No other member | Ignoring curves on just one Mac would change the mix there |
| Instrument track plug-in automation lives only in regions. You cannot draw in the gaps | Both track and region automation | The render for others includes automation and travels with the region |
| One kind of bent automation line, with a dot in its middle to drag | Convex, concave and S-shaped curves, dragged with ⌃⇧ or the Automation Curve tool | The dot is easy to find, and tempo ramps have the same one. Automation lines can be dragged with ⌃⇧, too, as in Logic |
| Automation moved with regions returns to its old value right at the edge of the region. A curve with no matching control on the new track stays where it was, or on the clipboard after Cut, and a notice names it | Ramp Time sets how long the return takes. Logic asks what to do with orphaned automation | The music after the region sounds as before, and no curve gets lost |
| Control bar master volume stays local and out of bounces | Controls project master volume | People use different speakers. The Stereo Out fader belongs to the project |
| Reverb and Delay start at Dry 0%, Wet 100% on a bus fed only by sends | Set manually | The original sound already comes through the tracks |
| Each plug-in instance can restart separately. Take Over requires the same format | Audio Units | Different formats with the same name cannot read each other’s settings |

### Recording and takes

As in Logic, ⌃⌥⌘P or ⌥⌘-click in the ruler toggles [Autopunch](../guide/key-commands.md#autopunch). The red strip sits between Cycle and the bar numbers. With the default Auto Input Monitoring settings you hear the old audio before and after the range. Each cycle pass records only the part inside it.

| Moss | Logic | Why |
| --- | --- | --- |
| Draw the punch range in its own strip | You can also drag the cycle range into the punch strip | Moss keeps the two ranges separate |
| Moss refuses R if playback can’t reach the punch range, even on the next pass | The guide starts playback before punch-in and leaves this case open | You can move the playhead or change the range before playing |
| A key struck up to a sixteenth early moves to the left locator. A held key starts there too | The audio guide leaves MIDI open | A slightly early attack still makes it into the take |
| Each Mac keeps its own track input choices | The project stores them | Each person has a different audio interface |
| Right-click the Record button to choose Take Folder or New Region for overlapping audio. The button shows the mode. One choice covers cycle on and off and stays on each Mac | Overlapping Track Recordings in the project settings, with separate menus for cycle on and off | You see what the next recording will do. Each person can choose |
| In Take Folder mode, every audio region the recording overlaps gets the take. If recording starts earlier, the region grows to the left. Stopping less than a bar into the next region leaves it alone unless a complete Autopunch pass reaches into it. A pass is complete at punch-out or the cycle end, whichever comes first. [Looped, reversed and stretched regions](../guide/key-commands.md#what-becomes-a-take) stay out | The guide does not specify | Takes of a phrase stay together. Stopping late changes nothing in the next region |
| Hold the speaker button to hear a take with the rest of the song. Release to return to the comp | [Previewing a take](https://support.apple.com/guide/logicpro/preview-take-recordings-lgcp317d76de/mac) selects it and changes what the folder plays. Hold the [Solo tool](https://support.apple.com/guide/logicpro/mute-and-solo-regions-lgcp2217b80d/mac) on a region to hear it alone until you release | The same hold gesture lets you compare takes in the mix without changing the comp |
| Comp joins use a fixed 10 ms transition | Uses the project crossfade setting | The transition stays the same after flattening |
| Select a take or flatten to regular regions before using Flex on a comp | Flex works on comps | Markers belong to recordings |
| Only the person who recorded a take can delete it | No other member | Someone else may still need it |
| MIDI cycle recording merges the passes unless you choose Take Folder in the menu of the Record button. One choice covers cycle on and off and stays on each Mac | Separate project settings for cycle on and off, with more choices such as joining regions or adding tracks | Adding notes on each pass stays the default. Both kinds of recording are set in the same place |
| MIDI takes play as a whole. Outside the recorded part, each pass keeps the previous pass, starting with the original region | The guide does not specify | Notes across a join have no clear end, and no gap opens in a longer region |
| Flatten and Merge names the new region after the folder. A folder that plays one whole take needs no new file | Flatten and Merge makes one region from a new file | It is ready at once and saves disk space |
| Capture as Recording (⇧R) leaves out the bars you spent listening before and after you played. Like R, it misses notes played only on the keyboard in a plug-in window | With cycle off, Flashback Capture puts the MIDI it received during playback in one region | A take covering the whole playback would silence the old take where you only listened |
| After an Autopunch recording, ⇧R keeps the MIDI that the punch left out. If you never pressed R, ⇧R ignores the range | The guide does not say how the two work together | What you played before punch-in or after punch-out would be lost |
| One input menu offers mono and stereo with no “No Input” option | A separate format button sits beside the menu | Saves a click |
| With the built-in microphone and speakers, monitoring starts muted. Monitor Anyway allows it until you quit. About a second of continuous full-scale monitoring also triggers mute | Supports software monitoring | Prevents feedback. Monitoring uses local effects. You hear a collaborator’s exclusive plug-ins only in region renders |

### Audio and Flex

| Moss | Logic | Why |
| --- | --- | --- |
| Quantize Locked uses the first eligible recording in selection order | Choose a reference track | Tracks from one performance need to move together. See [Groups](instruments-and-routing.md#groups) |
| Stretch stays with an audio region and you can reset it anytime | Stretch writes a new file | Both people keep sharing the original |
| X-Fade acts like No Overlap for loops or complete coverage | Two additional shuffle modes | A crossfade needs adjoining ends |
| Flex Pitch shows values during a drag and commits on release | You can audition changes | Playback switches when background processing finishes. Each person can drag independently |
| The first flex marker, including one added by quantizing audio, turns on Follow Tempo only if the project tempo matches the recording throughout the region | Project tempo settings decide | Audio aligned to beats should stay aligned through BPM changes |
| Editing markers leaves copies and the other half of a split unchanged | The guide does not specify | Another person may be using that copy |
| A moving marker stops short of its neighbor | Markers can cross and cover overlapping sound | Merged edits need a definite order |
| In the editor, the first click on an unselected region or one of several selected regions selects it alone. The next click adds a marker | The guide does not specify | Changing regions should never add a stray marker |
| The shortcut menu can split at one transient | No such command | More precise cuts without moving the playhead |

### MIDI

| Moss | Logic | Why |
| --- | --- | --- |
| In shared projects, Moss automatically renders MIDI to audio after note edits on a third-party instrument | The instrument runs live throughout | People without the plug-in need the file |
| Track → Render Track for Others remakes that file | No equivalent | Some plug-ins sound different each time or give a poor first result |
| A dot in the LCD lights up when MIDI arrives. MIDI settings show the last input from each keyboard | The LCD shows the last incoming and outgoing message if you choose the Custom display | On a Mac on which MIDI works, the dot is always in view and needs no room. To check what a pedal sends, look in the settings. See [Current limitations](../guide/key-commands.md#current-limitations) for what the LCD does not show |
| [Keyboard Transpose](instruments-and-routing.md#play-in-another-key) is one setting for everything you play live and records the notes you hear | With no region selected, the MIDI Thru parameters of the Region inspector transpose live playing. A new region takes them over as its playback settings | It belongs to your keyboard and to no track, and everyone sees the notes that sound |
| MIDI FX random choices use the seed, song position and pitch. Arpeggios align to bars unless Restart says otherwise | Plays locally | Both people need the same step even from different playback starts |
| MIDI FX on third-party instruments follow note permissions. Changes produce a new sound version | No need to sync with others | A collaborator may lack the instrument |
| While a third-party instrument renders again, the region may show Older sound or Waiting for sound | No versions | Collaborators can tell old audio from a pending first render. Version in the inspector can pin a version |
| Splitting a region in the Tracks area leaves notes alone and asks no questions. Notes crossing the cut continue on the right | Asks whether to keep, shorten or split | Both regions show the same source and share notes |
| Effects and tempo-synced LFOs restart at each source start | Effects run continuously across the track | A source file can move without a new render when rendering conditions stay the same |
| After a cut through MIDI, people playing the file hear the cut first and the tail a few seconds later | Tails play immediately | The cut passage needs a separate render |
| One Sampler handles single files, slices and multiple zones. Zones sync separately. Round robins play in random order, three or more without a repeat | Two sampling instruments. Round robins play in order | People can edit different zones. A zone with a missing or damaged file stays silent |
| Quantization applies strength, swing and range in one operation | A region parameter you can change or disable anytime | Undo it or quantize again with a different division |
| Below the Piano Roll are velocity and MIDI controllers only | Can also show track automation | Draw track automation in the Tracks area |
| Sustain pedal bars move press and release together. One click holds the pedal for one grid step | The guide does not cover pedals separately | Separate events can leave sustain stuck on. Half-pedal values survive |
| Double-click a controller point to enter a value | Controllers use region automation. Double-click deletes a point | Large pitch bend values are hard to drag precisely. Delete with ⌫ |

### Files and bouncing

| Moss | Logic | Why |
| --- | --- | --- |
| MIDI import splits by track and channel. An empty project adopts tempo, time and key signature changes present in the file and keeps unspecified settings. With existing regions, Moss keeps project settings and reports how many changes it skipped | A tempo track can hold multiple tempos | Protect the existing song |
| MIDI export joins by track, expands loops and aliases and keeps trims and transposition | The guide asks you to convert loops and aliases first, then join by track | Original regions remain editable |
| Tempo jumps or ramps in sixteenth-note steps | Draw curves on the tempo track | MIDI export includes each tempo step you hear |
| Exporting an instrument track alone takes the main output only | Multiple outputs can go to separate files or additional tracks | Other outputs have their own buses |
| Files take track or region names with automatic numbering for duplicates | Combine naming rules | Preserve existing files |
| Track exports keep silence at both ends | Can trim trailing silence | Files align when placed at the same position |
| Bounce proposes the cycle range if cycle is on, or else the whole song. The time of the selected regions takes a click on **Selected Regions**. The file is always the whole mix of that time | Without a cycle, selected regions set the range by themselves | A region is often still selected after editing, and then a part of the song would be missing in the file |
| Bounce in place puts each file on a new audio track. Replacement deletes the original regions or entire track as selected. Moss keeps sources changed during rendering | Can place the result on a selected track | Instrument tracks cannot hold audio. A new track avoids processing the audio twice and preserves concurrent edits |
| Outside sends from Summing Stack subtracks block muting or deleting sources during bounce in place. Keeping sources mutes new regions | Bounce in place can mute original tracks | The file excludes outside reverb. Muting loses it and playing both doubles the dry signal |
| Combining regions across tracks into one file always includes each track’s volume, pan, mute and curves. The new track starts centered at 0 dB with the first track’s output and sends | The guide offers volume and pan automation in the file or copied to the track. It does not specify the combined case | One new track cannot control the mixed tracks separately |
| Freezing starts at once and always takes the sound in front of the fader | Starts with the next playback. Freeze Mode offers Pre Fader and Source Only | One command does one thing. The effects need the processor too |
| Freezing belongs to one copy of the project. An edit that changes the track’s sound marks it **Changed**. Undo can bring back a retained freeze file once it matches and the track is ready and idle | Written for one person | Others can edit the track at any time. An old file would play something else |

## Still to check

Check ⌘M and key forwarding from plug-in windows in a real Moss window. Check the following in Logic. Parentheses describe Moss.

1. If the later of two overlapping audio regions ends first, does the left one resume?
2. Does dragging the lower-right corner of a MIDI region past its original length extend or loop it? (It extends. Drag the upper-right corner to loop.)
3. What snap setting and overlapping recording behavior does a new project use by default?
4. Mid-bar, does comma go to the start of this bar or the previous one? (This bar, then the previous one on the next press. During playback the whole first beat counts as the start so you can reach the previous bar.)
5. Does scrolling horizontally during playback turn off Catch Playhead Position? Does pressing play again restore it? (Yes to both.)
6. What does a second Z do? What if nothing is selected? (Restore the previous view. Show everything.)
7. What do Shift-Space and U do without a selection? (Same as Space. Nothing.)
8. With cycle on, does Return go to the beginning or the left locator? (The beginning.)
9. Where is the initial cycle range? (Bars 1 through 4, off.)
10. In 7/8 and 6/8, does the metronome click on each eighth note? Does it accent the first beat? (Yes to both.) Does Logic accent the fourth eighth of 6/8 if nobody has set Beat Grouping? (Moss does.)
11. What if an earlier time signature change leaves a later one off a bar line? (It stays at its original time and starts a new bar there, shortening the preceding bar.)
12. When duplicating settings for nonadjacent tracks, does each copy follow its original? (All copies go below the last selected track.)
13. Is ⇧⌘U the default key command for flattening a track stack? The guide does not specify.

[Key commands and mouse gestures](../guide/key-commands.md) still needs checking against Apple’s guide. So far the key commands have been compared only with the original key list. [Region boundaries when editing notes](../guide/key-commands.md#region-boundaries-when-editing-notes) have been tried only in Moss.
