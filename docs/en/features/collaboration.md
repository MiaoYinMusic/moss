# Work on a song together

[中文](../../zh/features/collaboration.md)

Choose a server in Settings → Sharing. Follow the [invitation steps](../guide/sharing-server.md#invite-others) to send your collaborator the project link. Anyone with the invitation can edit. Send it only to people you trust.

## How two people work together

1. A creates a project and writes a chord progression with a plug-in only A has. A sends B the link.
2. B can move and trim regions. Once the files arrive, B can hear A’s render even without A’s instrument.
3. Both see **the same arrangement**. When A moves a MIDI region, it moves for B too. When B cuts a passage, it disappears for A too.
4. B records vocals to the backing track on B’s computer. After the recording uploads, A can hear it.
5. When A edits notes or changes a sound, Moss keeps the previous render. Each MIDI region can follow the latest sound or use a version pinned under Version in the inspector.

## Who can change what

- Only the plug-in owner can change its settings or replace it. Others see its name in gray with a lock.
- Anyone can bypass or remove effects after an instrument. MIDI effects before it follow the instrument. If it has an owner, only that person can edit, bypass or remove them.
- The owner of the instrument a region uses can edit its notes. Built-in instruments have no owner, so everyone can edit their notes.
- If several instruments share a source, you need permission to edit notes on all of them. Otherwise, select the region on your own instrument and press ⌃A to make an independent copy first.
- Everyone can edit other material, including recordings, comps, region positions and track volume. Only the person who recorded a take can delete it. This holds for MIDI takes too. Choosing a MIDI take or joining MIDI regions changes notes, so the owner of the instrument does that. Everyone can join the halves of a split region again.
- Members with the same plug-in installed can choose Take Over. History records the change so work can continue after the original owner leaves.

Taking over an instrument also transfers the same owner’s effects that follow it, up to the first active third-party effect owned by someone else. Built-in and bypassed effects do not break the group. One ⌘Z returns them all. The previous owner gets a message naming the new owner, track and plug-in and explaining how to take it back.

If a required plug-in is missing or the owner is recording on that track, Moss blocks the transfer and explains why. Bypassed effects stay out of renders. If you lack one, it stays with its previous owner.

If you try to **write MIDI on someone else’s instrument track**, Moss blocks the edit and explains why. Copy the region to your own instrument track to edit it, or use Take Over if you have the plug-in. ⌘D skips other people’s plug-ins when duplicating track settings.

Move a region to a track with an instrument and that instrument plays it. If shared notes would have different owners, the moved region gets an independent copy. On an empty track, the borrowed instrument keeps playing. The inspector shows the instrument in use.

Solo, take auditions, headphone volume, audio device and record enable affect only your computer.

## While you wait for a new sound

If the instrument can run locally, you can hear it directly. Otherwise Moss plays the previous render and shows Older sound before the region name. If there is no earlier version, the region stays silent and shows Waiting for sound while the file is on its way. If a region has to play a damaged recording or render, it shows Damaged sound. Restore a complete copy. If part of the effects chain is missing, you hear the sound without that part, marked Without effects. See [Mixing](mixing.md#how-collaborators-hear-third-party-effects).

When the owner is offline, a collaborator with the same plug-in version can render for them. Ownership stays the same. Third-party plug-ins on buses and Stereo Out require a local installation.

In Main, **People** names the instruments and effects that can sound different on a collaborator’s older Moss. The warning is under their name while they are online and the affected devices are in use. Ask them to update Moss so you can compare the same sound.

## When two people edit at once

| What A and B do at the same time | Result |
| --- | --- |
| Drag one region to different positions | The later edit wins. Moss keeps a position as one value so it never combines two choices into a position neither person chose |
| Trim opposite ends | Both edits apply |
| Move a region and change its volume | Both edits apply |
| Delete and edit the same item | Deletion wins. Undo the deletion to see the saved edit |
| A deletes a track while B adds a region to it | The region hides with the track and returns with it |
| Each duplicates the same region | Both copies remain, one for each person |
| Rearrange sections and edit an existing chord in a section | Both edits apply. The edited chord moves with the section |
| Change the key or time signature in the same bar | The later change wins. History marks it |

Splitting one region at different positions leaves both cuts. Two cuts at the same position make one split. When both people move sections, the first operation to reach the server stands. Moss rolls back the later operation as a whole, including changes that depend on it.

If someone else has already built on that work, both operations stand. Moss tells you where to check. Recordings always survive. See the [simultaneous edits table](../development/project-model.md#when-two-people-edit-at-once) for more cases.

When Moss reports crossed edits together, it shows up to three details across the alternatives. Identical messages show how often they occurred. If there are more than three reports before grouping, a final message gives the total number of affected edits and points to Undo History.

### A step is not taken back yet

Only the Moss of the person who made an operation can roll it back, and only while it is connected and not recording. If that person has another [alternative](../guide/key-commands.md#project-alternatives) open, it takes a few seconds more. Up to 0.2.14, Moss does it only in Main. Until then, everybody else has both operations. A region can be in the wrong place, or music can play twice. If that lasts longer than five seconds, Moss tells you once, and an orange line appears below that person in People.

You don’t have to do anything. The line goes when their Moss has taken the step back, or has found that both can stay. If you open the project before that, you see the line again, without another message.

## Undo and history

⌘Z undoes your last step and ⇧⌘Z redoes it. If your collaborator trims the first half after you split a region, undoing the split would affect their work. Moss keeps the whole step and explains why. If you press ⌘Z again and the same step is still blocked in this alternative, Moss leaves it in place and tries to undo your preceding step. Moss remembers the skip when you reopen the project or return to the alternative. If both people delete the same region, both must undo before it returns.

⌘Z skips static mixer volume, pan and mute changes and plug-in edits, including adding and removing plug-ins. ⌘Z does undo Take Over, sample changes in Sampler, Match Loudness of the Compressor, Load Preset, a sound chosen, pasted or reset for a pad of Drums, steps drawn in the Arpeggiator, and a chord built on the keys of the Chord. The preset of an effect sets all knobs, so those that you turned after it go back too. It also undoes instrument replacement if either instrument is built in. Press ⌃⌥⌘Z to open Undo History, filter by author, hover over the step and click Undo.

While you still pull a knob or a grip, or draw in the window of one of Moss’s own devices, ⌘Z gives back what was there before, as Esc does, and takes back no other step.

History names the track of a volume, pan or send level change, with the old and the new value. For several faders it says how far they have moved, if all have moved equally far. For mute it says only whether the track was muted or unmuted. If one person moves the same control several times in a row, without a long pause, History shows one line from the first value to the last, such as “4 changes”. Click that to see each step. Undo on the line takes back all of them. If someone mutes tracks and soon unmutes them, History leaves these steps out, but not if someone else had switched them last. Anything else that History shows in between keeps the steps apart, even a move of another control. So Go Back to Here on a line gives what this line and those below it say. A line marked “Conflict” is different: it says what its author saw, and the song can have another value there. Everything stays in the project either way.

An agent counts as a separate author. ⌘Z skips its edits. In History you can undo a specific step by you or an agent you authorized. Moss also undoes your later changes that depend on it. If another member has edited that work, Moss refuses.

Moss saves as you work. Press ⌘S to mark a point in History or ⇧⌘S to save a separate copy. Go Back to Here returns the whole song to that step, including other people’s work. History records the rollback and you can undo it.

## See where everybody is

If a shared project has [alternatives](../guide/key-commands.md#project-alternatives), each of you can work in another one. As soon as somebody is not in Main, **People** says of everybody who is online in which one they are, in front of what they do.

- **Go There** opens the alternative of that person, as a click on its tab does. Playback goes on in the same bar, and your playhead does not jump to theirs. The button is dim while something keeps you where you are, such as a recording, and a click then says what.
- There is no button where you cannot go, and People says why: the alternative is still arriving, has been deleted, or needs a newer version of Moss.
- Somebody with Moss 0.2.14 or older is only in Main.
- People names the track that somebody has selected or records on only if you are both in the same alternative.

If somebody deletes the alternative that you have open, Moss tells you who it was. You stay in it and can go on. **Restore** in that message brings it back for all of you.

## See whose hand is on a knob

While somebody else turns a knob of one of Moss's own instruments or effects, the knob is violet in your window of that device, with their name. It stays until they let go, and up to half a second longer. If the knob is on a tile or a page that you have closed, a violet dot says that somebody is in there.

- You see it only if you are both in the same alternative.
- Nothing is locked. If you take the same knob, your own hand counts in your window, and no name stands there.
- What an agent turns has no name.
- Plug-ins from other makers, and the faders and pan knobs of the mixer, do not show it.
- Both of you need a version of Moss after 0.2.14.

## Listen together

A shared project has two halves in the control bar, **Alone** and **Together**. The one that is lit is what happens now or, while you record, what comes afterwards. With Alone, you listen on your own. With Together, anyone who has chosen it can play, stop, jump or set the cycle, and does so for everyone else there. Each computer plays its own audio. Only playback commands travel over the network for this feature, which is called Play Together. Playback starts a moment later, so everyone starts at the same time. It works only in Main, not in another [alternative](../guide/key-commands.md#project-alternatives). There, both halves are gray and say why when you rest the pointer on them.

When somebody chooses Together, idle collaborators in Main join automatically, including people who open the project later. Anyone already listening alone keeps playing. Anyone recording joins afterward. If everyone else online is outside Main, you can still turn on Together. Its tip says that nobody else is in Main. If somebody else has brought you in, a bubble below Together says who turned on Play Together and what Space does now. Its Play Alone button takes you out again.

You can choose Together at the same moment as your collaborator, or one after the other: a click on the half that is lit changes nothing, so you both end up together. Others join automatically only when someone chooses Together. If you choose Alone, you stay out until somebody chooses Together again.

While you record, you always listen on your own. What you choose meanwhile counts after the recording, and choosing Together then brings nobody else in. Ending a recording with R never starts the others. If they play, you join them. If they stand still, you play on alone, and nobody else hears it. Together stays lit meanwhile, and you are back in it as soon as you stop or somebody else in Together plays. If you stop while the others are already playing, you join them at the next start.

If you start recording while following the room, the take starts with the room’s Cycle. Choose Alone to get your own Cycle range and on/off setting back. If you choose Alone during the take, they return when you finish or cancel it. If you change Cycle yourself during the take, Moss keeps your new setting.

While you wait for the next start, a jump moves only your playhead. Once everyone in Together has stopped, a jump moves all their playheads.

If you were alone in Together, your playback goes with you when you return after recording. The next person to join hears it. If another listener drops out, Moss gives them six seconds to return. If you lose your connection while others are in Together or still coming back, you keep listening alone after you reconnect. You return to Together when you stop or someone else plays there.

The faces in Together are the other people who are online. Those who play together are bright, and the others are dimmed. A green ring around some of them means that they play together without you. Three dots mean that nobody else is here yet. In a narrow window, a number can stand for the faces. People has the same two halves.

Click the question mark beside them to see who plays together now and what the two halves mean. Space still plays while this help is open. Press Esc or click anywhere else to close it.

You can edit during playback. Move a region and hear it on the next pass.

## Calls

Calls need a project shared through a server. A project shared with **This Mac only** has no call: neither copy of Moss joins one, and neither shows the microphone button. Put on headphones. Click the microphone to the left of Alone or choose File → Microphone On/Off in Call. A crossed-out gray microphone means off, green means on and yellow means still connecting. Calls have no key command. Moss has no calls yet on [Linux](../guide/linux.md) and [Windows](../guide/windows.md). Use the buttons on the right of the control bar to open Project Audio, People, History or Messages. A dot marks unread messages.

A green ring in People shows who is speaking. Adjust each person’s volume here or turn off Hear the call. Master volume leaves calls alone. Call audio stays out of recordings, meters and bounce files. Uploads and downloads give speech priority.

Choose Call Input in Settings → Audio. Calls and recording usually share an input device and can use different channels. If the device selected through System Setting goes away, the call microphone button can open the current system input while no audio track is armed, monitored or recording. That input is only for the call. An input test can keep waiting for the original device. When listening through Bluetooth headphones, choose a separate microphone to avoid a drop in sound quality and volume.

**Only you can turn on your microphone.** It starts off whenever you open a project. Moss forgets its previous state. If the computer sleeps, the connection drops for more than 10 seconds or you unplug the microphone, Moss turns it off and explains why.

An agent can see who is speaking, adjust other people’s volume on this Mac and turn the microphone off. It cannot turn it on. Arming a track for recording sends no audio to others.

**Who can hear you?** Anyone in the same project with call support and Hear the call enabled. The server owner can listen too. Like the rest of the project, calls lack end-to-end encryption. People supply their own names. Anyone with an invitation can choose any name, so the list cannot verify who is listening.

## Record in a shared project

While B records, others see that B is recording. Moss writes files locally first. Regions and waveforms appear as soon as recording stops. Audio uploads in the background. A colored dot before another person’s take name identifies the person who recorded it.

Everyone in a shared project receives the audio the song plays. Moss also uploads recordings that no region and no Sampler uses, but the others only receive one when they select it in Project Audio. Until then the row says **With** and the name of the person who made it. If the server doesn’t have the file, the row says Missing.

If both people record over the same region at once, both takes go into one folder. You hear the take that finished last. Neither person can undo the folder with ⌘Z. Each can delete their own take.

**[MIDI takes](../guide/key-commands.md#midi-takes) need a Moss newer than 0.2.9 on every Mac.** Moss tells you when somebody in the song has an older version. As soon as anybody records MIDI takes, an older Moss stops syncing this song and asks for an update. It can go on with its own copy until then, and that work is merged after the update. Merge, the default, works with older versions.

If both swipe for the first time together, each gets a comp. You hear the later one and can choose the other from the menu. If a comp already exists, Moss combines the edits. At the same position, the later edit wins.

When B starts recording, B’s Mac stops following shared playback. If A starts playback, changes BPM or switches sounds, B’s current take stays as it was. B rejoins the room after recording. Since B just pressed stop, playback waits until the next play command.

If B sings while recording, A hears the voice a fraction of a second late over the call. The recording that syncs afterward lines up with the song.

If someone deletes a track or takes over its instrument during recording, Moss puts that track’s notes on a new track when you stop. See [Recording and take folders](../guide/key-commands.md#recording-and-take-folders).

## Work offline

You can run the sharing server on [your own Mac](../guide/sharing-server.md). Others can connect only while it stays on, awake and logged in. With an [always-on Linux machine](../guide/sharing-server-linux.md), B can open the project after A finishes syncing and shuts down.

Each computer keeps the full document and the audio it has used. Keep editing offline. Changes queue up and merge automatically on reconnection. A project starts as a local folder and uploads only when you share it.

## Current limitations

Use shared playback to compare the same passage. Call audio arrives too late to keep time while playing together over a network.
