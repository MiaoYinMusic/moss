# Built-in instruments, MIDI effects, side chains, multiple outputs, Audio Units and groups

[中文](../../zh/features/instruments-and-routing.md)

New software instrument tracks start empty unless you choose an instrument in [New Track](mixing.md#add-tracks). Click an empty Instrument or Audio FX slot to search. On an occupied slot, click the left side to switch the plug-in on or off, the middle to open its window or the right side to replace or remove it. The menu lists your [favorites and groups](#favorites-and-plug-in-groups) first, then Moss’s own plug-ins, recent choices, categories and manufacturers. Type to search all of them. Audio Units, VST3 or CLAP appears only when the same name has several formats. Scan or disable plug-ins in Settings → Plug-ins.

Different formats of the same plug-in cannot share settings. Take Over requires the same format.

## Favorites and plug-in groups

**Star the plug-ins you use often and sort them into groups of your own.** Both appear at the top of the slot menu.

- Click the star at the right end of a plug-in, or press ⌘D to star the highlighted one. If that one is scrolled out of sight, ⌘D only shows it. The rows stay where they are, so a second click takes the star back. The next time you open the menu, the plug-in is under Favorites. In search results it comes first.
- Right-click a plug-in to choose its groups or make a new one, such as Vocals. A plug-in can be in several groups. Each group has a row that opens like a category.
- Right-click a group to rename, move or delete it. It moves past the next group that the menu shows. Deleting a group keeps its plug-ins and their stars.
- The menu shows only what fits the slot. A group with nothing for this slot has no row.
- The VST3, Audio Units and CLAP versions of a plug-in each have a star and groups of their own.
- Settings → Plug-ins has the same stars and shortcut menus. Choose Moss, Favorites or a group beside the search field to see what is in it. Groups… also makes, renames, moves and deletes groups.
- Favorites and groups belong to this Mac and work in all projects. They never reach the people you share with and have no undo step.
- A plug-in that isn’t installed at the moment keeps its star and groups. Settings counts it as not available, like one that hasn’t been scanned.

Moss keeps them in `plug-in-favorites.txt` in the profile. If the file is damaged, Moss tells you, leaves it alone and works without favorites. Move the file aside to start a new list.

## Play from a keyboard

**One keyboard can play several instrument tracks at once.** A MIDI keyboard, Musical Typing and the keys on the left of the Piano Roll all play the instrument tracks with R on. Selecting another track with R off leaves that track silent. If no instrument tracks have R on, the keyboard plays the selected instrument track. Held keys and pedals release on their original tracks.

Keys you hold on a MIDI keyboard or in Musical Typing light up on the left of the Piano Roll.

### Play in another key

**Keyboard Transpose moves what you play by up to 24 semitones.** At +2 you play in C and hear D. It works for every MIDI keyboard and for Musical Typing, on top of its octave keys.

- Set it with − and + in the Musical Typing panel (⌘K), in Settings → MIDI or in the Record menu. Double-click the value to return to 0.
- While it is not 0, a yellow button above the tracks shows it, such as +2 C→D. Click it to change or reset the value.
- You record what you hear. The Piano Roll lights D and Learn Key in the Sampler takes D.
- A key you hold keeps its note until you release it, even if you change the value meanwhile. Notes beyond the range of MIDI stay silent.
- Regions, keys you click in the Piano Roll, drum pads you click, pedals, wheels and knobs stay as they are.
- The value belongs to this Mac. It applies to all projects, survives a restart, never reaches the people you share with and has no undo step.

The [Transposer](#midi-effects) MIDI effect does something else. It changes the sound of one track, including its regions, for everyone in the project. The region keeps the notes you pressed.

## Built-in instruments

Only the owner of a third-party instrument can edit its notes and settings. Others hear a rendered file. **Built-in instruments have no owner.** Each Mac generates the sound locally. Both people can edit notes, turn knobs and hear changes immediately. Start with these instruments when writing together or asking an agent to arrange music.

| Instrument | What it does |
| --- | --- |
| Sampler | Plays audio files. Use one file as in Logic’s Quick Sampler, or map several files to pitch and velocity zones as in Sampler. It has a filter with drive, three envelopes, two LFOs, round robins, glide and 17 presets |
| Synth | Uses subtractive synthesis with two oscillators, noise, a filter, two envelopes and one LFO. Presets include bass, pad, electric piano, pluck and lead sounds |
| Drums | Synthesizes 16 pads of kicks, snares, claps, hi-hats, toms, cymbals and percussion on General MIDI keys. Has 32 sounds to choose for each pad, a room for all of them and 14 kits |

Synth and Drums generate sound in real time without samples. You can play immediately in an empty project without finding or licensing samples.

When you stop, jump or cycle back, Synth and Sampler’s Classic mode release keys. Drums decay naturally. One Shot and Slice fade briefly. Playback restores the modulation wheel at the starting position. Starting midway through held notes brings them in, except for drums, One Shot and Slice.

In Synth, drag the first and last points of the Amp or Filter envelope for attack and release. Drag the decay point across for decay and up or down for sustain. Drag the flat line for sustain alone. In Sampler, open the Amp tile and drag the points for attack, hold, decay and sustain, or release. Double-click a knob to type a value. In One Shot and Slice, Gate makes the release grip available.

### Use Drums

Click the name of the kit to choose one of 14 kits. A click tries a kit, Return keeps it and Escape brings the old one back. Or step through them with the arrows beside it. A kit sets all knobs of all pads. All kits are equally loud on the same beat, so you compare the sounds and not the levels. Cmd-Z brings the old one back.

In a song with these Drums, use the same version of Moss together. Older versions know only Tune, Decay, Tone, Level and Pan of each pad. A kit loaded there turns these five and leaves all other knobs, so what you hear is neither the old kit nor the new one. Load a kit here to set everything again.

| Kit | Good for | Sound |
| --- | --- | --- |
| Studio | Any song | Natural drums in a small room. New Drums sound like this |
| Dry Pocket | Funk and soul | Short and close, without a room |
| Deep Room | Rock | Low toms that ring in a large room |
| Brush Room | Ballads and jazz | Brushes, a soft kick and a long ride |
| Soft Tape | Songwriters | Dark, warm and a little worn |
| Long Low | Hip-hop | A long, deep kick, a wire snare and thin hats |
| Sub Trap | Trap | A driven deep kick, very short hats and claps |
| Bright Club | House | A tight kick and snare with bright open hats |
| Warehouse | Techno | A hard kick in a dark room |
| Dusty Crate | Boom bap | The Studio drums, as if sampled from an old record |
| Tin Roof | Chiptune and small sounds | Thin and rough, without lows |
| Gated Hall | 80s pop | Snare and toms in a hall that stops at once |
| Zap Electro | Electro | A kick and toms that fall fast from high up |
| Hand Drums | Percussion to add | Congas, a block and shakers without a deep kick |

**Each pad shows the beginning of its sound, and beside the pads you see the whole hit of the chosen one.** Both are drawn from what Drums plays, without the room and the effects of the kit. The lines behind the hit are softer strikes.

- **Click a pad** to choose and hear it, louder near its top and softer near its foot. Option-click only chooses it. While the song plays, the pads light up and a line runs through the hit.
- **Pull Decay, Hold and Sweep right in the picture**, and the names of Body, Strike, Noise and Room up or down to set their levels. Escape during a pull gives the old value back. The knobs below are the same settings.
- Click Layers, Shape, Response or Room & Vary to open more knobs. A pale one does nothing for the sound of this pad, but keeps its value for another sound.
- **Mix** shows Level, Pan and Room of all pads together. Drag a bar sideways.
- **Click the name beside Sound to try another one.** Sounds has 32, and Kits has this pad of each kit with all its knobs. The arrow keys go through the list, and you hear each one, in the song or, if it stands still, alone. Return keeps it. Escape brings the old one back. Reset Pad sets the pad as in the loaded kit.
- **Right-click a pad** to copy, paste or reset it, or Option-drag it onto another one. A pasted pad keeps its key. ⌘Z takes a chosen, pasted or reset sound back.
- **After a click on a pad**, Cmd-C and Cmd-V copy and paste this pad, and the arrow keys choose another one. Space, Return, Musical Typing and the other keys of the song work as before, but those for regions, such as Delete, wait. Click anything else, and Cmd-C copies the selected region again.
- With the keyboard, press Tab until the pads have the frame. The arrow keys choose a pad, Return strikes it, and Cmd-C and Cmd-V copy and paste it.

What the knobs do:

- **Each pad has 20 knobs.** Five are always in view, the others in Layers, Shape and Response. An [agent](../agents/editing.md#drums) can turn all of them, too.
- Sound chooses for example a Deep Kick for the Kick pad or a Conga for a tom. The other knobs count from there.
- A sound has up to three layers with a level each. Strike is the first contact, Body the skin or shell with its pitch, and Noise the wires, metal or air. Noise Decay changes the length of the noise alone.
- Sweep starts the pitch that many semitones away and Sweep Time sets how fast it arrives. Attack fades a hit in and Hold keeps it up before it decays. Drive makes a pad denser and rougher. Filter takes highs away below 0 and lows above 0.
- Room is how much of a pad goes to the room. Vel Range is how many decibels a soft hit is quieter, and Vel Tone how much duller it is. Pads with the same Choke number end each other, as the hi-hats do.
- **Eight knobs are for the whole kit.** Room Decay, Room Level and Room Gate shape the room. Glue holds the kit together like a compressor, Kit Drive saturates it and Lo-Fi makes it sound like an old sampler. Kit Level comes last.
- Vary makes no two hits in a bar quite the same, as with a real drummer. The same bar always sounds the same, for everybody and in each bounce. At 0 all hits are equal.

### Use Sampler

- Drag an audio file or a whole audio region to the Sampler panel, to an empty instrument track header or one with Sampler, or to the empty space below the headers to create a track. Drop several files together to give each one its own key. Dragging a region includes its track effects and leaves the original untouched.
- In the region menu, choose Convert to New Sampler Track · Hits or Convert to New Sampler Track · Flex Markers. Moss slices at transients or flex markers, creates a track and writes a MIDI region that plays the slices in their original order and timing. It keeps the original start and loop end. Cuts and notes line up to the frame. Above 92 slices, Moss asks you to split the region first. The original stays muted.
- The first file covers the keyboard. Its root is its pitch, or C3 if it has none. Adding another moves the first zone to C2 only if its key and velocity ranges still have their defaults. New zones take the lowest free key from C2 up. Leave enough free keys for the whole drop.
- In Sample, choose a recording in the picker to hear it alone at its root. When names repeat, the picker adds the root key. For a loop in Classic, hold Play to hear it. In One Shot and Slice, press Play again to stop. Stop, removing the zone or closing the window also ends the preview. The preview stays out of MIDI recordings and bounces and is unavailable while recording notes.
- An imported file gets the root of its pitch and the cents that bring it in tune, if it has one steady pitch and lasts up to 30 seconds. A file with a single hit loses the silence in front of it, but never its end. A file with neither stays as it is.
- Drag the Start and End grips to trim. In Classic, choose a forward or back-and-forth loop and drag Loop Start and Loop End. Hold Option to move both ends of the trim or loop together. Double-click a grip or its label to type seconds. A forward loop has a Crossfade field, and a grip on the wave as soon as the fade has a length. Choose what happens after release, or use Find Loop to find a loop and fade. Choose Another File… clears the old loop and resets its playback options. Escape cancels a drag.
- Pinch or Control-Option-scroll to zoom at the pointer. On Windows and Linux, use Ctrl-scroll. Scroll sideways or drag the bar to pan. Click the waveform and press Z to switch between the whole sample and a closer view. When zoomed, Whole Sample shows the whole file.
- Choose Slice to show the tools. Under Cut By, choose Transients and set Sensitivity, Beats and a division, or Equal and a number of parts. Double-click the tempo to enter BPM. Moss uses the recording tempo when available, otherwise the project tempo. If hits outnumber keys, the strongest hits win.
- In Slice, click a slice on the wave to choose and hear it. Left and Right go through all slices of the file, also over a gap. The list of samples has one line for each row of slices that touch. With By Hand, a click inside the chosen slice cuts it there. Drag a border to move it. To remove it, pull it past its neighbour, or click it and press Delete. A border that you move or remove sets Cut By to By Hand. Leave at least 1 ms on each side. Cutting clears loops on changed ranges. Reverse plays a slice backwards in place.
- Set First Key and choose Chromatic, White or Black to assign keys from left to right. Automatic cuts look for a free run of keys. Set First Key yourself to layer samples. Select a slice and press Play to hear it. Change Key or click Learn Key and play a note with MIDI or Musical Typing. An occupied key swaps the two slices.

The Sample page has Classic, One Shot and Slice. Classic plays while you hold a key and can loop. One Shot and Slice play to the end unless Gate is on. Changing mode leaves the zones in place. When you switch back to Classic, notes you already released stay out of the loop.

In Mapping, drag a zone, its edges or its corners to set where it plays on the keyboard and at which velocities. Hold Shift to go only one way. Drag the root dot to change its pitch reference. Click a zone, then press Left or Right to choose another zone, or Delete to remove the selected zone. The card below has the same as numbers, together with Gain, Pan, Fine, Reverse and the choke group. Zones in one choke group cut one another off, and the map marks those of the chosen zone. Use Layer Fade to blend neighbouring velocity layers. Map from C1 in the Map menu puts one sample on each key from C1 up, from the lowest current root to the highest. Map by Pitch spreads readable samples with a steady pitch. While a file is still loading or downloading, it asks you to wait. A zone whose file is missing or cannot be read says so on the map.

### Presets and what they turn

A preset of the Sampler turns knobs and leaves your samples alone, so any preset goes with any sample. Point at one in the list to read what it is for. Each is about as loud as the plain sound of its mode.

| Preset | Good for |
| --- | --- |
| Plain Notes | Any sample on the keys |
| Whole Hits | Hits that play to the end |
| Loop Pieces | Slices on the keys |
| Velocity Piano | Soft and hard keys. Velocities near a border hear both |
| Sub Slide | 808s that slide |
| Legato Bass | One bass note at a time |
| Vocal Chop | Singing cut into pieces |
| Tight Break | Short, clean drum loops |
| Crate Break | Loops from an old sampler |
| Living Hits | Repeated hits that vary |
| Worn Keys | Lo-fi keys and melodies |
| Slow Pad | A wide pad from any sound |
| Gated Pad | Eighths out of long chords |
| Glass Pluck | Short, bright melodies |
| Riser | Leading to the next part |
| Moving Start | A new place with each note |
| Telephone | Voices on a small speaker |

All 79 parameters have controls. Presets, [automation](../agents/editing.md#automation) and agents can set them too.

- **Playing.** Play Mode chooses Poly, Mono or Legato. Glide slides from note to note. Bend Range, Tune and Fixed Pitch set the pitch. Gate lets One Shot and Slice stop when the key goes up. Start Offset begins later in the sample. Layer Fade blends neighbouring velocity zones.
- **Sound.** Slope makes the filter 12 or 24 dB steep. Drive warms and distorts, and a sample stays about as loud. Sample Rate and Bits sound like an old sampler.
- **Modulation.** The matrix has rows for LFO 1, LFO 2, Random, Mod Env, Velocity, Key, Mod Wheel and Pressure. Drag a cell to set how much its source moves pitch, cutoff, level, pan or Start Offset. LFOs run in Hz or in note values. Routes to Level only turn it down. Option-click a cell to end its route.

### Several recordings of one sound

A snare that repeats exactly sounds like a machine. Give a zone up to 16 recordings that take turns. They share its root, keys, velocities and choke group, and each has its own trim, loop, cents, gain and pan. Moss chooses at random. With three or more, none plays twice in a row, and with two, none three times. From the same start the song sounds the same on every Mac and in each bounce. If you start later in the song, the first hits from there can take other turns. In Mapping, choose a zone and click Add in Round Robin. Click a row to choose that recording, then open Sample to edit it.


### Songs and versions before 0.2.15

- **A song from there opens here** with the same zones, pitch and loop tempo. It sounds better, and a little different: samples played higher no longer fold into noise. Release and decay fall like a real sound, so they seem about half as long. The modulation wheel makes vibrato. Choked and ending notes no longer click.
- **A song from here opens there.** It keeps everything, but plays the old knobs in the old sound, and always the first recording of a round robin. A track duplicated or a template saved there loses the other recordings and the loop switches. Somebody there does not download the other recordings, so a copy made there lacks them. A preset loaded there sets 17 knobs and leaves the rest.
- A track that was frozen there plays live until somebody freezes it again. If a third-party effect follows the Sampler, [update together](mixing.md#built-in-effects).

Files stay silent on your collaborator’s Mac until they arrive. Zones show progress. Export and measurement list regions with missing samples, checking only zones in use. Bounce in place keeps those source regions.

### Third-party effects after a built-in instrument

Anyone can edit the notes. The effect owner renders the built-in instrument and effects together for collaborators. Until the render arrives, they hear the dry sound. See [How collaborators hear third-party effects](mixing.md#how-collaborators-hear-third-party-effects).

## MIDI effects

Only Moss’s built-in MIDI effects can go before an instrument, up to eight of them. They run from top to bottom. Only people who can edit the instrument’s notes can edit, bypass or remove these effects. Regions record notes before processing.

| Effect | What it does |
| --- | --- |
| Arpeggiator | Choose order, rate (1/4 to 1/32 including triplets and dotted values), octaves, length, Swing and Latch. Variation reorders the notes, for example with a pedal note or each one twice. A pattern of up to 32 steps sets rhythm, accents and pitch |
| Chord | Play a chord with one key and transpose it as a unit, or store a different chord for each key. Voicing moves the voices close together or apart. Strum spreads them like a guitar |
| Transposer | Transpose up to ±24 semitones, then fit notes to the key of the song, one of 19 scales or notes of your own. Scale Steps moves along the scale, for a second voice |
| Velocity | Curve fits a keyboard that is too hard or too soft. Dynamics brings all notes closer to Center or further away. Also scale, fix or limit velocity, or vary it by pitch |
| Note Repeater | Create echoes with controls for repeat count, interval and successive changes in pitch. Velocity Step sets the velocity change for each repeat. Velocity Ratio lets them fade evenly. Spacing speeds them up or slows them down. Chance leaves out some, each for the whole chord |
| Randomizer | Human Timing and Human Velocity vary notes as a player does: errors drift, and a chord stays together. Chance leaves out notes. Pitch, Random Velocity and Delay add random variation, with a seed |

Low Key and High Key limit Chord, Velocity, Note Repeater and Randomizer to a part of the keyboard. Notes outside pass unchanged. So the left hand can play chords and the right hand a melody, or only the hi-hat of a kit changes.

A good order is Chord, Arpeggiator, Note Repeater, Transposer, Velocity, Randomizer. Chord before a Transposer with Song Key plays the chords of the key. If nobody has [chosen a key](global-tracks.md#key-signatures), Song Key means C major.

### Draw a pattern in the Arpeggiator

The upper half shows the notes that come out, the lower half the steps that make them. Before you play you see an example of four keys. After that the window shows your keys, and the step that sounds lights up.

- Choose a lane below the steps: Step, Velocity, Step Length, Pitch, Hits or Step Chance. Draw across it in one go. Hold ⇧ to give all steps the first value, or ⌥ to set them back.
- Click the sign under a step to make it a rest or a note again, and drag to do the same with its neighbors. Right-click it for a tie, the whole chord, the lowest or the highest note.
- Pull the end of the ruler to set Steps, and the end of a lane to give Velocity or Pitch a length of its own. Pull the second line above to set Swing.
- One stroke is one step to undo. Esc while you draw gives back what was there.

### Build a chord in the Chord

Choose a key on the upper keyboard, then click keys on the lower one to build what it plays. A green key sounds. Click it again to take its voice away. There are up to six voices, each at most two octaves from the key. With Close and Bass or Open and Bass the lowest note is added by Voicing, so it has no voice to take away. Each click is one step to undo.

On the right you see the same notes in time. Pull the last note to set Strum, and the grip beside the highest one to set Velocity Tilt.

With Mode on Per Key, each key has a chord of its own. A dot marks the keys that have one. All others are silent. Choose a key with a click or play it on your MIDI keyboard, then click its notes below, here without the limit of two octaves. Store for Key takes what the six voices of Transpose make of this key. One chord is one step to undo. While a song plays, the key you edit stays open and has a green edge.

### Map keys in the Transposer

The upper keyboard shows two octaves of input keys. A line from each key shows what it becomes below. A grey line marks a note corrected to the scale. A line ending in a cross marks a note left out. The played keys light up while they sound.

Pull the grip on the ruler to set Transpose. Choose a scale from the Scale menu. With Song Key selected, the window shows the key of the song. Click a key below to add its tone to the scale or take it away in every octave. The scale becomes Own Notes. One click is one step to undo.

### Shape the touch in Velocity

The left side shows the last sixteen strikes. The thin line shows the velocity that came in, and the bar shows what went out. The curve is on the right. Before you play, the window shows an example.

Pull the handle on the curve to set Curve. Pull the handles of Maximum and Minimum up or down, and that of Center below the curve left or right. Minimum wins if it is higher than Maximum. A dot on a bar marks a velocity at a limit. The bars for notes outside Low Key and High Key are outlines.

### Place echoes in the Note Repeater

The first bar is the original note. The bars to its right show the echoes in time. Their height shows velocity. If Pitch changes, the echoes form a staircase. An echo left out by Chance is an outline. Before you play, the window shows an example. As you play, each echo lights up while it sounds. A note outside Low Key and High Key has no echoes, and it does not replace the picture of a note inside.

Pull the Interval grip under the first echo or the Repeats grip at the end of the row. In the window, Interval runs from 1/32 T to 1/4 D. Pull the Velocity Ratio grip up or down to change how quickly the echoes fade. When the staircase is visible, pull its Pitch grip up or down.

### Vary notes in the Randomizer

The left side shows sixteen example notes, then the last sixteen notes you play. The thin mark shows the input velocity. The bar beside it shows the resulting velocity and delay. A note left out by Chance is an outline. The latest note lights up while it sounds. The readout shows its delay and velocity change, or a dash if it was left out.

On the right, pull Human Timing and Delay left or right, and Human Velocity and Random Velocity up or down. Human Timing only makes notes later. Its grip sits at the latest time Human Timing can add. Delay is shown as a time in milliseconds or seconds. It follows the tempo, so the same setting lasts longer at a slower one. Click the die for a new Seed.

### Patterns and presets

Every effect has presets, from 12 to 20. The list shows what each of them is good for. A preset replaces all settings of the effect and the whole pattern. Root of the Transposer and the chords for single keys stay.

A pattern of the Arpeggiator has six lanes. Each step plays the next note, a rest, a tie, the whole chord, the lowest or the highest note. The other lanes set its velocity, Step Length, pitch, number of hits and Step Chance. Steps sets the length of the pattern. Velocity Steps and Pitch Steps give these lanes a length of their own, so accents move against the rhythm.

Restart decides when a pattern begins again: at each bar, every 2, 4 or 8 bars, only where a new time signature begins (Song), or with each new chord. If you have drawn a pattern that is longer than that, it first plays to its end, in whole bars.

Catch helps hands that aren’t exactly on the beat. A new chord can play a step it just missed if the Arpeggiator had no chord for that step. A chord that begins a little before one waits up to 8 ms for its other keys, whatever the tempo. It also plays if you let go sooner. Catch 0 turns both off. Latch keeps the notes after you release the keys.

To use Catch when changing chords, lift all the old keys before pressing the new ones. Lift the sustain pedal too if it is holding the old chord. If you overlap the chords, the step can still play a note from the old chord.

Human Timing can only delay notes, so the whole track plays later by about twice its value in ticks on average. Two Randomizers on different tracks drift together when their input, settings and position among Randomizers match. Choose another Seed for a second player. Put a Randomizer after an Arpeggiator, or its delays only change which step a chord reaches.

The echoes of a Note Repeater end with their region, and so does a strum. Make the region longer to hear all of them.

Turning a knob of the Arpeggiator, or of an effect behind it, lets the current arpeggio note finish at its original length. Echoes already set off by the Note Repeater play on in the same way, also after you let go of the key. A knob of an effect before them changes the held notes at once.

### Older songs and versions

Songs from version 0.2.14 and earlier sound the same, except here:

| What changed | The old way |
| --- | --- |
| Transposer with a scale: a key midway between two notes of the scale goes down | Outside Notes set to Nearest ↑ |
| Arpeggiator: a chord that comes slightly late or early plays its step | Catch: 0 |
| Two Randomizers, or two Arpeggiators in random order, on one track no longer draw the same numbers | None |
| Octaves above the highest key no longer leave holes, and very many echoes no longer silence a track: some are left out | None |
| Arpeggiator with automation of Rate or Swing: now and then a note more or less where the steps move | None |
| Without an Arpeggiator, a pitch shared by held keys or echoes keeps sounding through earlier releases and ends at the last release. The first Arpeggiator in a chain keeps shared pitches in its input chord the same way. Its steps keep their own lengths, and sustain and Latch still hold the input chord as before. In very dense passages, some new overlaps may be left out | None |

**Update together.** Before using **Apply MIDI Effects to Region** with a drawn pattern, Strum or More Scales, update everyone to Moss 0.2.15 or later. Released versions through 0.2.14 that can open the song keep these settings but ignore them in playback and when writing notes with this command. An older copy can write notes where the pattern has rests and bypass the rack. Those edits reach everyone in a shared project. Updating leaves the written notes in the region. If someone changes Scale in an old version, a newer copy uses that choice when More Scales is Off.

### Results stay the same

Apply MIDI Effects to Region writes the result as ordinary notes for further editing and bypasses the effects. If you held a key or the pedal from one recorded region into the next, select both. The arpeggiator uses the sustain pedal to hold the input chord. When applying it, Moss removes pedal events inside the region so they won’t sustain every step.

Without an active arpeggiator, pedal events stay. Other controllers always stay. One undo restores notes, pedal events and effects. Turn loops into independent regions first. You can apply effects to overlapping regions together.

Random choices repeat for the same settings, musical input and rack order. Each draw also depends on the effect’s position among slots of its kind, including bypassed slots before it. Play count makes no difference. Arpeggio steps align with the song’s bar lines. Starting midway through a loop or region lands on the same step.

A key plays only once per tick at the last velocity. Region notes and live keys form one arpeggio. A key held by both counts once. Live playing and region playback each have independent key releases and pedal events. The end of a region clears only its notes.

With Latch on, release all keys and lift the pedal on one side. The next key replaces only that side’s latched chord, regardless of what the other side holds. Live keys, pedal state and latched chords survive jumps, cycle returns and knob changes. Switching tracks releases only live keys. Stopping playback releases everything.

### Notes for third-party effects

On an instrument track, an Audio FX plug-in with a note input hears the track’s notes, pedal and wheels after MIDI effects. Use it for a vocoder that plays the notes or a filter that opens with each key. This works for VST3, CLAP and MIDI-controlled Audio Units. Notes arrive together with the sound they belong to, even if plug-ins before the effect add latency.

If a VST3, CLAP or Audio Units plug-in sends notes, the effects after it hear those notes in place of the track’s. This lets a third-party MIDI effect in an Audio FX slot drive a vocoder in a later slot. It leaves the instrument unchanged because the instrument comes first. To change what the instrument plays, use the built-in MIDI effects above.

Many plug-ins have a note output but never use it. The effects after them keep hearing the track and switch over at the first note that the plug-in sends. Every start of playback begins with the track again. After a plug-in without any audio output, such as a CLAP note effect, effects hear only what it sends.

An effect hears notes only on the Mac that plays the instrument live. After somebody else’s instrument, which comes as a file, it hears none.

## Side chains

Use the Side Chain menu in the title bar of the Compressor, Gate or EQ window. For VST3 and CLAP effects, choose Side Chain in the channel strip’s effect slot menu. Choose a track, a bus or None.

- The signal comes **after effects and before the fader**. Fader level and volume automation leave it unchanged. As with sends, muting the source cuts the signal, including through mute automation.
- **Solo leaves the side chain active.** When you solo the bass, the kick still triggers compression on it. You hear only the bass, with the same compression as before.
- Choose No Output to silence the trigger track while keeping its sends and side chains active.
- As with sends, routing cannot form a loop. Delay compensation aligns the side chain with the audio entering that slot.
- The built-in Compressor and Gate both support side chains. Each has Filter 2 for low or high cut and Listen to hear only the filtered trigger. Both draw the trigger as a white line over the sound. In an EQ, a side chain moves [the bands that have a Range](mixing.md#the-bands-of-an-eq). VST3 and CLAP effects with a side chain input also work.

Moving or copying an effect carries its side chain along. Replacing it with Compressor, Gate, EQ or a third-party effect keeps the connection. Other built-in replacements disconnect it. Moss can check a third-party effect for a side chain input only after loading it. Deleting the source track disconnects it. Undo restores it.

A VST3 effect starts again when you connect or disconnect its side chain. VST3 and CLAP instruments start again when you connect or disconnect an extra output. Moss first saves your settings. If you are still turning a knob, it waits up to 10 seconds for you to let go. If Moss cannot save your changes, the plug-in keeps running. Moss tells you that the routing change is still waiting.

A side chain after a third-party instrument separates the following effects from the instrument render. A trigger change requires a new render, except for an EQ whose bands cannot move. Exporting only the receiving track or bouncing it in place leaves the trigger out of the file. See [Mixing](mixing.md#how-collaborators-hear-third-party-effects).

## Multiple outputs from one instrument

Click **+** beside the instrument slot to create a bus named by the plug-in and connect the first free extra output pair. Click **−** to delete the bus on the highest connected pair. Flatten it first if it has subtracks. The bus can also receive sends.

An instrument can have up to 16 output pairs. The first stays on its own channel strip. Each extra pair can feed at most one bus. The bus shows the source track and output pair. Unconnected pairs stay silent.

- Renders for others include one file per connected extra pair. The files belong to one version and switch together. Older Moss versions play only the first pair.
- Export and bounce in place count only the first pair on the instrument track. The other pairs belong to their buses.

Replacing the instrument or deleting the track leaves the buses disconnected. Undo reconnects them. Duplicating a track alone leaves the original buses on the original instrument. Duplicating a whole stack reconnects copied instruments to their copied buses. If two people claim one pair together, the first connection wins and the other bus stays empty.

## Groups

Drag one channel strip’s fader to move others in the group while preserving their differences.

- Each group has a name and switches for volume, mute, pan, sends 1–8, color, region selection, Quantize Locked, solo, record enable and automation mode. Volume, mute and region selection start on.
- If two people each add a track at the same time, both tracks stay. A track can belong to several groups.
- Faders move by the same number of decibels. Pan moves by the same offset. Faders can reach −∞. If you hit a limit and drag back, Moss remembers the differences until you release the mouse.
- Each track writes its own automation curve. Curves survive ungrouping.
- Solo, record enable and automation mode are personal settings. Linking them affects only you.
- **Quantize Locked** keeps drum tracks from the same performance in phase. They share the first track’s transients and move by the same amount. For recorded or imported regions that play together, Moss compares their positions in the source recordings. They must stay less than 50 ms apart at both ends of the overlap, with no more than 1 ms of drift. Moss ignores overlaps shorter than both 50 ms and half the shorter passage.
- The Slicing algorithm in Flex also cuts at each file’s own transients alongside the shared markers. These extra cuts can differ across tracks.
- ⇧G temporarily disables all groups for you alone.

If two locked groups share a microphone, take selection, comp edits, Flex mode and timing changes link across both groups. Trims can differ. If tempo or loops disagree, the whole performance stays put. Quantization preserves Flex Pitch and ignores markers that anchor only note ends when finding starts.

## Current limitations

- Audio Units effects cannot use side chain inputs.
