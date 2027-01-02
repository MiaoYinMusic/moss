# Mixing with automation, built-in effects, buses and sends

[中文](../../zh/features/mixing.md)

## Add tracks

**Click + above the track headers or press ⌥⌘N, choose a card and click Create.** The new tracks go below the selected track. One ⌘Z removes all of them, with their instruments. A song without tracks shows the same cards in the Tracks area. The [key commands](../guide/key-commands.md) choose and create without the mouse.

- **Instrument** lists Moss’s own instruments and your plug-ins, with the same [stars and groups](instruments-and-routing.md#favorites-and-plug-in-groups) as the slot menu. Type to search. Leave it at Empty to choose later. A single new instrument opens its window.
- **Input** shows what the input device in Settings offers. Settings → Audio → Test Input shows the level of each one, and says what to check if none of them moves. If you leave it alone, the track follows Settings. If the input that you chose is gone when you click Create, Moss makes no track and says so.
- **Details** has the name, color, output, number of tracks, Input Monitoring and Record Enable. Moss remembers on this Mac whether it is unfolded. An output that you chose there, Input Monitoring and Record Enable do not count while Details is folded. The output of a bus is on its card.
- **Several tracks at once** can be up to 64. Tracks called Vocal become Vocal 1, Vocal 2 and so on. Audio tracks get inputs side by side. If there are too few, Moss says so. The other tracks then follow the input in Settings, and Input Monitoring and Record Enable stay off for them.

## Select tracks

**The Tracks area and mixer share the same selection.** The brighter track has focus. The inspector follows it and new tracks go below it. Selected tracks temporarily move together even with groups off. Each person has a separate selection.

| Action | With several tracks selected |
| --- | --- |
| Mute, solo, record enable, input monitoring | Tracks follow the switch you click. Volume moves by the same decibel change and pan by the same offset |
| Rename, change color, Flex mode or automation mode, expand or collapse automation curves, delete automation | Applies to all eligible selected tracks. Renaming gives them the same name |
| Choose output, add a send, create a group, insert an effect | All use the same settings. Open, adjust, replace or remove existing effects individually |
| Choose audio input | Moss assigns consecutive mono or stereo inputs from top to bottom, skipping other track types. If inputs run out, all original assignments stay in place |
| Export, bounce in place, render again | Moss uses the selected tracks and skips any it cannot process |

## Signal flow

```text
 Instrument/audio ─► Effects ─┬─► Fader ─┬─► Pan ─┬─► Output ─► Bus or Stereo Out
                              │          │        └─ Send (post-pan, default)
                              │          └─ Send (post-fader)
                              └─ Send (pre-fader)

 Bus ─► Effects ─► Fader ─► …   Stereo Out ─► Effects ─► Fader ─► Monitor volume ─► Audio interface
```

- **[Track stacks](track-stacks.md)** control several tracks. A Folder Stack’s volume and mute reach the first level of strips that carry audio. Volume applies once per path. Mute also cuts pre-fader sends and side chains. A Summing Stack mixes through a bus. Rerouted outputs bypass it.
- **A bus is a channel strip.** Logic separates buses and aux channel strips. Moss combines them. Choose New Bus to add one.
- Stereo Out always exists. You cannot delete it. Tracks without an explicit output feed the nearest enclosing Summing Stack or, outside one, Stereo Out.
- Mute silences all three kinds of send.
- Each track has up to 8 sends. As in Logic, new sends start at −∞.
- **Routing cannot form a loop.** When you add a send or change its destination in the Mixer, Moss skips other linked strips that would form a loop. Moss rejects the edit if the strip you click would form a loop. If simultaneous edits complete a loop, Moss breaks it at one point by a fixed rule. Once the server order arrives, Moss rolls back the later step and tells its author.
- Delete a bus and the tracks feeding it switch to the nearest enclosing Summing Stack or to Stereo Out. Sends to the bus fall silent. Undo restores both.
- **Solo** affects only you. Moss keeps paths downstream from the soloed track and upstream paths that feed it. Solo a vocal and you still hear its reverb. Solo the reverb and you hear only the reverb.
- Delay compensation follows each path. Where signals meet, earlier arrivals wait for later ones.

See Instruments and routing for [side chains](instruments-and-routing.md#side-chains) and [multiple instrument outputs](instruments-and-routing.md#multiple-outputs-from-one-instrument).

## Built-in effects

Moss includes EQ (8 bands), Compressor, Gate, Reverb, Delay, Limiter and Gain. Their panels open in the project window.

Click the name of the preset in the window of an EQ to set all of its knobs for a purpose, such as a lead voice, a kick or a hum of the mains. Hold the pointer over a preset to see what it is good for. The side chain stays. On the sound it is meant for, a preset is about as loud as no EQ. In presets with a Range, the Threshold suits a track with peaks of about −6 dBFS. On a quieter track, turn it down.

On a bus fed only by sends, Reverb and Delay start at Dry 0%, Wet 100% because the original sound already comes through the tracks. Elsewhere they start at Dry 100%, Wet 25%.

The window of an instrument or effect of Moss names the preset that was loaded last, also after Undo or when somebody else has loaded another one. The song remembers the name. If some knobs are elsewhere, there is a dot in front of the name. The Synth shows the name on a button in the panel header and says “(Edited)” behind it instead. If the song has no name, because an older Moss loaded the preset or nobody has loaded one, you see the preset that is closest to the knobs. If none is close or two are equally close, it says Default, and the button of the Synth says Presets.

**Update together if a third-party effect follows an instrument or effect of Moss.** Drums, Sampler and the built-in effects sound different from those of Moss 0.2.14 and older, EQ and Gain only if they do something that it cannot do. Whoever still has the older one hears the file that Moss renders for others with the new sound, but the instruments and effects that run on that computer with the old one. Behind a Sampler whose LFOs or random values move something, or with settings of its samples that the older version does not know, and behind an EQ with a side chain that it does not listen to, that version finds no file and plays the track without the third-party effect. The other way round, Moss plays the file of the older version and shows Older sound, until the owner has updated and rendered again.

### Compressor, Limiter, Gate and Gain

**Click the preset name to open the browser and choose by purpose.** Hold the pointer over one to see what it is good for. A preset sets all knobs in one step of the history. The side chain stays, and a knob with an automation curve goes on following it. The Thresholds suit a part with peaks near −6 dB. If the reduction meter hardly moves, lower the Threshold.

**The panel of the Compressor shows the last eight quarters while the song plays**: in silver what comes in, in green what goes out, in gold what is taken away, and in white a side chain. When the song stops, they stay there. Beside them you see how the settings answer to one hit, as an example, and the curve with a dot at the level of now. **Max** is the greatest reduction since you have opened the panel or another alternative. Click it to begin anew.

**Pull Threshold, Attack, Release, Knee and Ratio right in the picture**, or turn the knobs below, which are the same settings. Escape during a pull gives the old value back.

The presets of the Compressor are about as loud as the sound without it, so you hear what they do. **Match Loudness** does the same for your own track. Play a part and click it. It listens for five seconds, or until you stop the song, then sets Makeup Gain and turns Auto Gain off, in one step of the history. A second click or another preset calls it off. Agents can use it, too. **Auto Gain** only guesses from the knobs.

| Character | What it is good for |
| --- | --- |
| Digital | Does what the knobs say. The gain stands still between the crests of a bass note, so low notes stay clean |
| Opto | Soft, and slower to let go after a long loud part. For voices and bass |
| VCA | The louder the hit, the faster it grips. Behind it, the level that it measures falls at an even pace, by 10 dB in the time of Release. So it lets go sooner than Digital after most hits. For drums, buses and picked bass |

- **Range** limits how far a Compressor turns down. **Hold** keeps the reduction for a while before Release begins.
- **Lookahead** lets the Compressor or Gate see a hit before it comes. Moss makes up for the delay. No curve can move this knob, because every track would jump with it.
- **Delta** plays only what the Compressor or Limiter takes away. That of the Limiter is never louder than its output, so it stays below the Ceiling, too. **Listen** plays what steers the Compressor or Gate. Everybody in the song hears Delta and Listen. The window shows a notice with a button to end them.
- **Limiter**: raise Input Gain until the song is loud enough. No peak passes the Ceiling, also not between the samples, and it stays 0.1 to 0.2 dB below. With Auto Release a short peak is forgotten at once and a loud part is not. A lookahead of 6 ms is cleaner on deep bass.
- **Gate**: a gate that has opened stays open for at least 25 ms, so a dying note does not chatter. With Mode on **Duck** it turns the track down while the side chain sounds, by the Range.
- **Gain** also sets Mid and Side apart, plays one side on both, and removes an offset with DC Filter. **Bass Mono** makes everything below its frequency the same on both sides. It is gentle: an octave below, 7 dB of the sides are gone.

**You can also set a Threshold while the song stands or counts in.** Play an instrument, or speak into an input that you hear. Compressor, Limiter and Gate show the reduction of now, Gate also Open or Closed, or Ducking on Duck, and Compressor and Gate the dot on the curve. Gain shows its bars, the stereo picture and Correlation. A moment after the last sound they go back to the dash. A sound below −60 dB counts as silence. The last eight quarters, Max, Integrated, True Peak and Peak Change count only what the song plays. Short-Term and Momentary wait, but for up to three seconds after Play they can still include what you played just before.

**Limiter** shows the peaks in silver and the limited signal in green. Gold shows the tips it cuts off. Pull Input Gain or Ceiling in the picture. **Max** shows the greatest reduction since you first opened the window or another alternative, or last clicked Max. Click it to clear the reading. Loudness shows Integrated, Short-Term, Momentary and True Peak. The measurement continues across Stop and Play until Reset, and begins anew when you open another alternative. To measure the whole song, go to its beginning, click Reset, then play it through.

**Gate** shows the recent signal and when the gate opens or closes. Beside it are an example of how it handles a hit and a curve with both the opening and closing thresholds. Pull Threshold, Hysteresis and Range in the pictures, or Attack, Hold and Release in the example.

**Gain** shows the input and output levels. Peak Change is the highest output peak minus the highest input peak since Play, or since you opened the window. The stereo picture shows the output. Pull Balance on the rail or Stereo Width at either tip. Below the picture, a negative Correlation reading warns that the sound gets quieter in mono.

A very fast Release still follows the waves of a deep bass and roughens it. Digital and VCA without Auto Release are clean from 50 ms on. Opto needs about 75 ms for 42 Hz, and the lowest string of a five-string bass is not quite clean even at 150 ms.

Moss 0.2.14 and older opens such a song and keeps all of these settings, but plays its own older sound. It plays VCA as Opto, and leaves out Range of the Compressor, Hold of the Compressor, Lookahead, Delta and the new knobs of Gain. **A Gate on Duck plays there as a gate**: the track is quieter by the Range until the side chain sounds.

### The bands of an EQ

Each of the eight bands can be a Bell, a Low or High Shelf, a Low or High Cut, a Notch or a Tilt. A new EQ begins with a low cut and a high cut that are off, two shelves and four bells. To show a band's settings below the graph, click its strip button or point. When Tab has reached the points, Left and Right choose the band.

**Drag a point** sideways for Frequency and up or down for Gain, or for Q on a cut with Q. Dragging an off band turns it on. Turn the mouse wheel over a point to change its Frequency, or double-click the point to type it. Drag either of the two Q grips sideways to change the width of the band. Press Esc during a drag to restore the old settings.

**Analyzer** shows the input spectrum as a line and the output as a shaded area. Choose **Before**, **After** or **Before and After**. **Scale** sets the graph to ±6, ±12 or ±24 dB. The thick curve shows what you hear. When automation or the sound moves a band, a thin curve stays where the knobs are. On a band that follows the sound, **Now** shows its current gain.

- **Channels** limits a band to Left, Right, Mid or Side, for example to cut the low notes only at the sides.
- **Range** lets a bell or a shelf follow the sound. The louder its own frequencies are, the further the band moves, up to the whole Range. A Range below 0 dB turns a sharp or booming note down only while it is there. Set a Range with its knob, then drag the grip at its end up or down to adjust it.
- **Threshold** sets the level at which the band begins to move. Drag its mark along the meter. Attack and Release set how fast the band moves. While the song plays, press **Set from Sound** on a band with a Range to listen for three seconds and set its Threshold. If you stop playback sooner, it takes what it has heard, if there was sound. If somebody changes the Threshold meanwhile, or what the band hears or how far it moves, it sets nothing and says so. The button is dim while it cannot listen; click it to see why.
- **Solo** lets you hear the selected band alone. Press Solo again or close the notice in the graph to hear the whole EQ. Solo also ends when the band or the EQ is turned off, or when the band becomes a Tilt, and does not come back by itself.
- **Side Chain** in the header lets another track move the bands that have a Range. The bass can make room for the kick at 60 Hz only.
- **Auto Gain** makes up for the loudness that the bands add or take, so that you hear their tone and not their level. It follows the knobs, not the sound, and counts on the spectrum of a full mix. On a single voice or a bass, a few dB can remain.
- **Amount** scales the Gain of bells, shelves and tilts and the Range of bells and shelves. At 0% only cuts and notches remain. At 200% Gain and Range double up to the band's limits.

Moss 0.2.14 and older opens such a song and keeps all of these settings, but does not play Auto Gain, Amount, Channels or Range. A band of another type sounds there like the band it was at first: a bell on Band 1 becomes a low cut.

### Reverb

**Click the name of the preset in the window and choose by purpose.** There are 17 for voices, drums, bass, guitars, piano, strings, pads and a whole mix. On a track each is about as loud as the sound without Reverb. A preset sets all knobs in one step of the history. A knob with an automation curve goes on following it. On a bus fed only by sends each preset sets Dry to 0% and Wet to 100%, and there some are louder than others.

**The panel draws the tail as a landscape.** From left to right is the time, from the front to the back are the lows and the highs, and the height is how loud it begins. At the end of the bright line each frequency has lost 60 dB. The lines on the left are the first reflections, and the grey one is the dry sound. While the song plays, each new sound runs along the tail as a crest, **Reverb Level** says how loud the tail is without the dry sound, and in gold you see how far Ducking turns it down.

**Pull the grips in the picture**, or turn the knobs below, which are the same settings. Low Decay and High Decay also go up and down, which sets their frequency. The others are Decay, Pre-Delay, Low Cut and High Cut. During a pull a grey line stays where the tail ended before. Escape gives the old values back.

| Type | What you hear |
| --- | --- |
| Room, Chamber, Hall | Single reflections first, then the tail. A sound on the left begins on the left |
| Plate, Foil | Dense at once, without single reflections. The highs of Foil die away sooner, so it is warmer |
| Bloom | Swells slowly into a cloud, for pads and long notes |

- **Distance** moves the sound away from you without changing how loud it is. At 0% you hear only the first sound, at 100% only the tail.
- **Decay** is the time of the middle frequencies. **Low Decay** says how long the lows below Low Decay Frequency last compared with that. **High Decay** is the time at Damping Frequency, and the highs above that are shorter still. You can type it in seconds. Automation and agents call this knob Damping, which counts the other way: more Damping, less High Decay.
- With **Pre-Delay Sync** the reverb waits for the note in Pre-Delay Note and follows the tempo. A note longer than one second is halved until it fits.
- **Ducking** turns the tail down while something plays, by up to this many decibels, and Ducking Release says how soon it comes back. It needs no side chain and no threshold.
- **Freeze** holds what rings at that moment, and you can play over it. The panel then says Held, and the knobs that do nothing to a held sound are pale. If nothing rings, there is nothing to hold. Stop ends the hold. Switch Freeze off and on again for a new one. If a hold goes on behind the last region, so do a bounce and a frozen track, until automation switches Freeze off. After 30 seconds the hold fades out there.
- **Shimmer** lets a part of the tail climb by an octave each time it comes round.
- While automation moves **Size**, one space blends into the next. The tail gets shorter, and a held note can get softer.

### Delay

**Click the name of the preset in the window and choose by purpose.** There are 13 for voices, guitars, drums, bass, synths and pads. Hold the pointer over one to see what it is good for. On a track, with the sound it is meant for, each is about as loud as the sound without Delay. A preset sets all knobs in one step of the history. A knob with an automation curve goes on following it. On a bus fed only by sends each preset sets Dry to 0% and Wet to 100%.

**The panel draws each echo as a wall.** From left to right is the time, with the bars of the song below, and the height is how loud the echo is. From the front to the back of a wall are the lows and the highs, so you see what Low Cut, High Cut and Character take away each time it comes round. The bright line over the walls shows how the echoes fade, and the grey bar on the left is the dry sound. When left and right are not the same, each has a lane of its own. While the song plays, a wall lights up when you hear its echo, **Delay Level** says how loud the echoes are without the dry sound, and in gold you see how far Ducking turns them down.

**Pull the grips in the picture**, or turn the knobs below, which are the same settings. They are Time, Right Time, Wet at the first wall, Feedback at a later one, Low Cut and High Cut. With Sync on, a time goes from note to note. During a pull a grey line stays where the echoes were before. Escape gives the old value back.

| Character | What becomes of an echo |
| --- | --- |
| Digital | It stays as it is |
| Tape | It sways in pitch, saturates, and gets a little darker each time it comes round. Modulation says how worn the machine is |
| Analog | It is darker the longer the time is, and a little squeezed, as in an old pedal |

- With **Dual** the right side has its own time, in Right Note or Right Time. **Ping-Pong** sends each echo to the other side.
- **Low Cut** and **High Cut** shape every echo, also the first. At 20 Hz and 20 kHz they are off.
- **Time Change** says what you hear while the time or the tempo changes in Digital. Crossfade goes over to a new time in the same pitch. Glide bends the pitch, as on a tape. The other machines always glide. If a line of automation moves Time, the pitch bends with Crossfade, too.
- **Drive** saturates the echoes. It does not change how fast they fade away: Feedback does that, and the cuts take their part each time. With Feedback above 100% the echoes build up and can go on for minutes. Moss holds them at about full scale.
- **Diffusion** washes the echoes, until they become a room.
- **Ducking** turns the echoes down while something plays, by up to this many decibels, and Ducking Release says how soon they come back. It needs no side chain and no threshold.
- **Input** says how much of the sound goes into the echo. To throw a single word, draw Input at 0% and raise it to 100% on that word. Its echoes ring on.
- **Freeze** repeats the last sounds in the echo without an end, and you can play over them. The panel then says Held and draws the loop up to the right edge, and the knobs that do nothing to it are pale. A new Time does not make the loop longer. If nothing has just sounded, there is nothing to hold. Stop ends the hold. Switch Freeze off and on again for a new one. If a hold goes on behind the last region, so do a bounce and a frozen track, until automation switches Freeze off. After 30 seconds the hold fades out there.

Moss 0.2.14 and older opens such a song and keeps all of these settings, but does not play Character, Drive, Modulation Rate, Diffusion, Dual, Width, Input, Freeze and Ducking.

## Who can do what in a shared project

| Control | Who can edit it | What your collaborator hears |
| --- | --- | --- |
| Volume, pan, mute and their automation | Everyone | The same mix. Values travel with the project |
| Built-in effects | Everyone. Each knob merges independently | The same effects. Each Mac runs them locally |
| Routing and levels for buses, sends and Stereo Out | Everyone | The same settings. Third-party effects depend on local installations |
| Parameter automation for an instrument and plug-ins after it | The instrument owner | The same sound. The render includes the curves |
| Plug-in parameter automation on audio tracks, buses and the main output | Everyone can draw it | The same sound on audio tracks. Buses and the main output require the plug-in. See [Third-party effects](#how-collaborators-hear-third-party-effects) |
| Third-party effects | The owner | Tracks sound the same through rendered files. Buses and the main output require the plug-in. See [Third-party effects](#how-collaborators-hear-third-party-effects) |

⌘Z skips static fader and pan changes. It covers automation points, sends and routing.

**Master volume on the control bar sets your listening level alone.** It stays local and out of exports. The Stereo Out fader in the mixer belongs to the shared project and supports automation.

## Automation

As in Logic, there are two kinds of automation.

- **Track automation** follows time. When you move or copy regions, it stays or goes along, as you choose. Use it for volume, pan, mute, send levels, built-in effect knobs and third-party plug-in parameters on audio tracks, buses and the main output.
- **Region automation** belongs to the contents of a region and moves with it like notes. It controls third-party plug-in parameters on instrument tracks. For parameters with no events in the region, the render uses the instrument track’s values at the region start. If the same source inherits different values at different positions, each needs its own file. Logic allows both kinds for these parameters. Moss uses region automation alone.

Both kinds use the same drawing tools. When you draw plug-in parameters on an instrument track, Moss puts each point in the region under the pointer. Pasting starts at the playhead. You cannot draw outside a region. The first click on an empty curve places a point at the region start. Loops and aliases share points. Only the first pass displays them.

Parameter names include their group in the plug-in, such as “Filter Cutoff” or “Mod Matrix 2 Source”. Many plug-ins have several parameters called “Source”.

| Action or position | How the curve behaves |
| --- | --- |
| Points | Each point has its own time and value. Simultaneous edits to different points both survive |
| Between points | Volume follows a straight line along the fader’s travel, so it looks straight on screen. Pan and parameters change linearly. You can [bend these lines](#bend-a-line). Mute changes in steps |
| Before the first or after the last point | The nearest end value holds |
| Fader with points | The fader follows the curve. In Read, dragging leaves the curve intact and the fader springs back on release. Without points the fader sets a fixed value |
| Vertical step | Two points at the same time or one tick apart |
| Written curves | Moss removes redundant points whose deviation from a straight line is too small to hear |
| Mode | Read, Touch, Latch or Write. Every track starts in Read. **Each person chooses independently** so A choosing Touch cannot make B’s fader write |
| Turn automation off | The track ignores its curves. Everyone shares this setting to hear the same result |

With playback stopped, Touch, Latch and Write place one point at the playhead only if a curve already exists.

After a click in Touch, or once you let go in Latch, a knob keeps writing its value until playback stops. Loading a preset into the device ends that, and what was written stays. The knob goes to the value of the preset, or back to its curve if it had one. In Write, the value of the preset is written from there on. If you undo the preset while the song plays, Write goes on with the value from before it, and what the preset wrote until then stays. Undoing something else changes nothing about what is being written. A knob that you still hold stays in your hand.

If two people write the same control over separate ranges, both passes survive. If ranges overlap or touch, the first pass to reach the server wins. Moss rolls back the entire later step and names the control and bar in a notice. For example, if one person writes bars 2–4 and the other writes bars 3–6, Moss won’t splice the second half onto the first curve.

Touching ranges count because each pass adds a neighboring point to restore the original value. A pass that holds its final value extends to the next point. Deleting a range, clearing a lane, pasting a series of points and moving automation with regions all count as writes. The same applies to tempo, including both endpoints. Dragging separate points individually still edits them independently.

See [Collaboration](collaboration.md#when-two-people-edit-at-once) for rollbacks, exceptions and notices.

During MIDI recording, Moss remembers plug-in knob movements until the notes enter a region. It writes both together for one undo. Cycle passes merge into the same region. A later pass replaces the parts you rewrite. Moss skips movements outside the region and tells you. Discarding the recording discards the movements too.

### Bend a line

Drag the dot in the middle of a line to bend it, for a swell or a filter that opens late. With ⌃⇧ you can drag the line itself if the pointer is far enough from both points. A label shows how far it is bent, up to 100%. Double-click the dot to make the line straight again.

- The bend belongs to the line between two points. Move either point and it stays.
- A new point on a bent line, or a new part of the curve, leaves the rest as it was.
- Copied points take a bend along if both ends of the line are selected.
- Short lines have no dot. On a shallow line, ⌃⇧ needs about 14 pixels between the points. Zoom in to make room. The shortest lines cannot be bent at any zoom. Mutes, vertical steps and lines that are level, or nearly so, cannot be bent. Over the regions, a nearly level line can be bent once the track is taller. In region automation, both ends must be in the same region.
- Moss 0.2.10 and 0.2.11 keep the bend and pass it on, but play and show a straight line.

### Move automation with regions

Settings → Automation decides what happens to track automation when you drag, nudge, repeat, cut or paste regions. The shortcut menu of an automation lane has the same three choices under Move Track Automation with Regions.

| Choice | What happens |
| --- | --- |
| Never | The automation stays |
| Always | The automation under the regions goes along, on every lane of the track that has points or changes there. Loops count with all their passes |
| Ask | Moss asks each time, if there is automation to take along. This is the default. Select Don’t ask again to keep your answer as Always or Never |

- **At the new place**, the automation replaces what was there. It ends at the edges of the region, and outside them nothing changes. A copy leaves the original automation in place.
- **At the old place**, a line joins the values on either side. Switches such as mute keep the value from before.
- **On another track**, volume, pan and mute go to the same control. A send goes to the send to the same bus, an effect knob to the same effect. If the track has no such control, the curve stays on its track and a notice names it.
- **Cut** asks at once, and Paste puts down what you cut. The curves are then on the clipboard and no longer on the old track. If you paste onto a track without a matching control, undo the cut, or paste again onto a track that has it. After Copy, Paste asks. Delete leaves the automation in place.

One undo takes back the regions and their automation together.

## How collaborators hear third-party effects

On a channel strip, successive plug-ins from one owner render together, including built-in effects before and between them. A third-party instrument render stops before a side chain or a built-in effect with active knob automation. Moss processes the remaining effects separately.

| Position | What Moss does |
| --- | --- |
| Same owner’s effects immediately after the instrument | Renders them with the instrument. See [Collaboration](collaboration.md#while-you-wait-for-a-new-sound) |
| Later groups of effects and every group on an audio track | The owner’s Mac renders each region **as it sounds**, including region gain, fades, stretch, Flex and tails. The next group takes the previous file as input |
| Buses and Stereo Out | The mix belongs to no single region, so Moss cannot render it per region. The plug-in runs wherever installed, using the owner’s settings. People without it hear the mix without it and see an indicator on the strip |

Moving or copying by whole bars, looping a region or splitting it in place can reuse existing audio if the rendering conditions stay the same.

**While a new render is pending**, after an edit or while the owner is offline, Moss tries these in order.

1. An older file of this region, if the only change lies behind the end of a region, for example in a curve, or if a device of Moss sounds different since then. Otherwise the matching passage from an older file of the same recording with the same effects, adjusted for the current gain. Moss shows Older sound before the region name.
2. Audio without the missing effects. Later effects still run. Moss shows Without effects before the region name. Hover over the region to identify the missing plug-in. The region keeps playing.

Moss **runs your plug-ins live** when this computer can run every plug-in on the strip. If another person’s effects follow yours, Moss plays their file only when your plug-ins are in it as they are now (changes that lie only behind the end of a region do not count), their windows are closed and you have no unsaved plug-in changes. This lets you hear their effects too. Otherwise yours run live and you miss their part.

A rendered file enters partway down the strip. It skips effects already in the file and passes through later effects as usual. Playback compensates for the earlier latency.

Renders differ slightly from live playback. Each region renders separately, so compressors and tempo-synced effects restart at each region’s beginning.

**A region pinned to a version** plays a file and skips effects already in it. Parameter curves still run because later effects and the next region continue along those curves.

**Only the instrument owner can draw plug-in parameter curves on an instrument track**, even for someone else’s later effects. The curves belong to the region contents that person controls.

Moss renders automatically only in shared projects. In other projects, choose Track → Render Track for Others. For automatic renders, **Moss waits 1 second** after your last change before rendering a third-party instrument and the same owner’s effects that render with it. It waits 3 seconds for other groups, including every group on an audio track and those after a built-in instrument. This avoids making many files during one knob turn. Recording and playback continue. When the owner is offline, someone with the same plug-in version can render instead.

If a side chain keeps a region from rendering, Moss names the track to render first.

Each render covers the whole affected region. A four-minute stereo render at 48 kHz and 24 bits takes about 69 MB before tails. Moss keeps older files so History can restore earlier sounds. The project grows over time. Pause between sound adjustments so your collaborator can hear each change.

## Freeze tracks

A frozen track plays an audio file of its sound in front of the fader. Its plug-ins don’t run, so they need no processor. Choose Track → Freeze Track or right-click the track header. With a [track stack](track-stacks.md) selected, Moss freezes the tracks in it. The control bar shows the progress, and you can cancel it there. To unfreeze it, choose Track → Unfreeze Track or right-click the track header.

- Fader, pan, mute, solo and sends stay live, with their automation. So do groups and buses.
- Moss refuses changes to the regions, notes, plug-ins and plug-in automation of a frozen track. The message offers Unfreeze. In the mixer the plug-ins look bypassed and don’t open. You can still copy regions from a frozen track with ⌥-drag, and edit muted regions.
- What its [side chains](instruments-and-routing.md#side-chains) hear is in the file, so a kick still ducks a frozen bass. You can go on editing the kick. An EQ listens only with a bell or shelf that has a Range, also one from a curve. Without it, such an edit leaves the bass frozen.
- When a collaborator, an undo, a new tempo or an edit of the kick changes the track’s sound, Moss marks it **Changed**. It returns to live playback once that sound is ready. If Undo makes a retained freeze file match again, Moss can return the track to **Frozen** once the file is in memory and the track is ready and idle. To render new files for tracks that are still changed, click **Freeze Again** in the message or choose **Track → Freeze Changed Tracks**. When none are left, the button goes away.
- Freezing applies only to your copy of the project. The others don’t notice it. The file stays in the project folder until you unfreeze the track, or edit it after it plays live again.
- Moss can’t freeze a track without unmuted regions or longer than an hour, with more than one instrument output in use or with a plug-in that is missing here. Turn off Record Enable and Input Monitoring first.

## Export and bounce in place

A bounce captures the full mix, including buses, Stereo Out and current solos.
The control bar shows progress through rendering and writing. For M4A, it also shows progress while Moss reads the file back to check it.

### Export tracks or regions

- Moss takes audio from the track, bypasses sends and output routing and ignores mute and solo switches. Including volume and pan also includes mute automation. Normalization brings each file to a true peak of 0 dBTP, measured across both channels and between samples. Overload protection lowers only files above 0 dBTP.
- Include Audio Tail starts off in the export dialog. Turn it on to keep reverb, delay and other tails. Track exports by an agent always include them. For multiple tracks with tails, volume and pan on, Moss first calculates the mix. For both whole-song and cycle exports, files end on the same frame after reverb, delay and other tails decay. Muted tracks and tracks still audible after a Stereo Out fade continue to their own ends.
- If another track in the mix lacks audio, export still works. Each track ends with its own tail, as in a single-track export. To reconstruct the original sound, combine the strips that feed Stereo Out directly, including returns, and pass the sum through the Stereo Out effects and fader. A muted track still sounds in its own export.

### Bounce in place

- When both people bounce the same material in place, the first operation to reach the server stands. The later author’s Mac rolls back their operation. This also applies if one person selects a whole track and the other selects regions on that track or its enclosing Summing Stack. For subtracks with extra sends, see [Track stacks](track-stacks.md).
- Moss adds the result as a new recording that remembers the original tempo and follows project tempo changes. It copies outputs, sends and send level curves to the new track. If the file excludes volume and pan, Moss copies fader, pan and curves too.
- If the file includes volume and pan, the new track starts at 0 dB with pan centered. Sends taken before the pan now receive the volume or pan in the file. Leave this option off to preserve those sends. If a track has an active pre-fader send, Moss refuses to mute, delete or replace the sources with this option on or when combining tracks. Bounce one file per track without volume and pan, bypass the send, or bounce to a new track with Source set to Leave. Combining tracks into one file always includes each track’s volume, pan, mute and curves.
- If all tracks are muted, Moss lets them sound for the bounce and mutes the new track. Folder Stacks that still control it keep controlling volume and mute. The file includes the other stacks’ volume and mute. The new track takes the first track’s routing. Bounce separately for different routes.
- Moss remembers the project and range at the start, even for queued jobs. It adds one Bounce in Place step to History only after all files are ready. If a source track disappears, Moss appends the new track. Whole-track replacement keeps tracks edited in the meantime.
- For regions alone, Moss checks regions and plug-ins. Renaming a track or moving its fader still allows muting or deleting the regions. Faders and curves outside the file take their values at completion. The recording syncs as usual. Your collaborator needs no plug-ins. Effects already in an instrument file cannot be bypassed individually.
- Moss skips muted regions in a selection. If all are muted, it asks you to unmute them first. Region export includes covered passages. Bounce in place takes only what you originally heard.
- If moving a source region away would uncover others, Moss tells you which regions would sound. Tails and region removal never extend other loops. Moss flags silent files and keeps their sources when bouncing in place.

If a new render is still on its way, Moss first asks you to retry later. On retry or when the owner is offline, Moss uses what you hear now and tells you. Other bounce errors and measurements leave the retry available. A bounce set to delete source regions mutes them instead so you keep the originals.
