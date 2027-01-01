# Sharing

[中文](../../zh/development/sharing.md)

[Measured] marks results from an M1 Max. [Source] marks information from documentation or source code.

The small server in `crates/sharing` is `moss-server`. You can run it on [your Mac](../guide/sharing-server.md). Others can connect only while the Mac is on, awake and logged in. On an [always-on Linux machine](../guide/sharing-server-linux.md), once the project syncs, A can turn off their computer and B can still open the project. For tests on one Mac you can also use the server inside Moss.

## Entry point, rendezvous and direct connections

Each person connects to the server. Clients never connect to one another. With `--direct` the server uses three layers.

| Layer | Responsible party | Role |
| --- | --- | --- |
| Entry point | Server operator | Routes public HTTPS to the server. Tailscale Funnel, a domain with dynamic DNS or another tunnel all work the same way for Moss |
| Rendezvous | Network process of `moss-server` (`crates/sharing-network`) | Checks the invitation or server key, tells both ends how to connect directly and relays traffic if they cannot |
| Project and audio | Project process of `moss-server` (`crates/sharing`) | Stores changes and audio and forwards them to people online |

1. Moss sends `GET /.well-known/moss` through the entry point with the invitation or server key. A valid key gets the server’s public key and a relay token.
2. The two ends use [iroh](https://github.com/n0-computer/iroh) to establish an encrypted QUIC connection. They start on the server’s own relay and try hole punching in parallel. Once they switch to a direct connection, changes and audio bypass the entry point and can keep flowing if it goes down.
3. If iroh cannot connect, Moss falls back to the 0.2.2 method. Everything goes through the entry point. Older clients always connect this way.

By default both ends use UDP to ask iroh’s public servers for their own public addresses. The server starts these lookups at launch. The Mac starts them when it first receives direct connection details. Each end keeps at most one IPv4 and one IPv6 lookup connection. It repeats the lookup and replaces connections about every five minutes or after a significant network change.

These connections can stay open while the server is idle or after the Mac closes the project. They can last until the service stops or Moss quits. The lookup service can see the public IP, port, connection time and QUIC connection ID. Queries omit the server’s and Mac’s Moss public keys, invitations, server keys and relay tokens.

Projects and audio never travel through iroh’s public relays. `--direct-lookup none` disables lookup only on the server side.

The network process sees plaintext and invitations on the connection. On Linux, isolation rules restrict its direct access to project files. The project process can read and write projects. On Linux it cannot initiate connections to other services.

The public server option in Settings shows **Coming soon**. Choose your own server or this Mac when sharing.

## Server links and listings

A `moss+server://` link includes the server key. People who join the server can see listed projects and online members and open projects directly. New shares appear in the list by default. You can switch to invitation only. **A pending request to list a project expires on disconnect. Moss does not retry it. A listing the server has saved persists. Moss retries removal until the server confirms it.** When in doubt, Moss leaves the project off the list. While the start window is in front, it asks for this list every ten seconds. On **Join** it asks all saved servers. Otherwise it asks only those of recent projects that connect when they open (`StartWindow::asks`). The request names neither a person nor a project.

Projects on the server’s disk are unencrypted. See [Host a sharing server](../guide/sharing-server-linux.md) for deployment and permissions.

## What the server does

The server has six jobs.

1. Store groups of changes in order and send new ones to people online. On reconnect, send only missing changes.
2. Store audio files and plug-in settings.
3. Check the server key when someone creates a project or opens the session list. Check the project key in the invitation when someone joins an existing project. On a standalone server, anyone with the invitation can edit that project.
4. Forward room state and temporary information such as cursor positions and recording status.
5. Synchronize clocks.
6. Relay call audio without storing it.

Each Mac merges documents and renders audio locally.

The server inside Moss admits guests only while an owner session hosts the project. When the last owner session stops sharing or closes, the server disconnects that project's clients. Its history and files stay on disk, even if the owner's project folder goes to the Trash. Sharing here again reuses the invitation if the port is still available.

**A change gets a number only if everybody can read it.** The server cannot take a change out of a history again, and whoever cannot read one stops there, because leaving it out would make another song of it. So `Log::append` reads each new change as far as `Change::from_bytes` does and refuses one that is damaged. [change_check.rs](../../../crates/sharing/src/change_check.rs) does it on its own, because the server knows nothing of the project model. A test in `project-session` shares songs of all released versions through it, and another one compares both readers with many damaged changes. What somebody has done in an alternative stands behind a change that does nothing. The server reads that, too, or nobody could go on in that alternative. Only whoever shares a song may bring one that has such an alternative already. A format that is newer than the server passes unread. If nobody can read a change all the same, `moss-server --history` finds it and [ends the history before it](../guide/sharing-server-linux.md#if-nobody-can-read-a-change).

**A change leaves time for all later ones.** The later change wins, so there must always be a later time. No clock shows one after the year 3084, and nobody makes four billion changes before the others have them. The server refuses a change from far behind that. This also keeps songs editable for people with an older Moss, while a newer one [sees to it itself](project-model.md#when-two-people-edit-at-once). Whoever shares a song brings all that is in it, so a song that has such a change already can be shared again.

**Files leave the last part of every limit to edits.** That is a twentieth of the limit, but at most 200 MB per project and 1 GB for the whole server. Nothing takes a finished file away, so otherwise a few long recordings would also stop the edits of everybody until the server has more space.

**A place is free as soon as the line is gone,** also while the server still checks a large file from it. Up to eight such checks go on without a place. Whoever only waits for the check of another connection stops waiting.

**At the entry point, nobody waits for a place either.** When more than 128 connections have not said yet what they want, the one goes that has been silent for longest. At most 12 invitations and keys are looked up on the disk at once, and none of somebody who has gone meanwhile. Those that the network process passes on have places of their own: 96 through the relay and 128 of the older kind.

On macOS, the server uses ordinary sync for invitations, its log and files when its disk cannot do a full flush. Data can still be in the disk’s cache when the server confirms a write.

If opening a project starts the local server, a move gives collaborators up to 6 seconds to reconnect. Opening a project on a server that is already running adds no reconnect wait. If a failed move reopens the local share, Moss gives collaborators the same time to reconnect. At the move deadline Moss applies collected edits and settles crossed edits before checking whether the copy has caught up. If it is still behind, Moss checks once more before refusing the move.

## Who is where

Each Moss tells the others what its person is doing: the selected track, up to two tracks that are recorded, the playhead, Play Together, and which changes it can read. `Status` in [presence.rs](../../../crates/project-session/src/sharing/presence.rs) is their format. The server reads the start of the status to see whether someone plays on Together.

- **Outside Main, `elsewhere` says it.** It holds the ID of the alternative and what the person does there. All fields in front of it are empty then, because an older Moss takes them for Main, where the same tracks have the same IDs. Only `formats` stays: with 0, versions 0.2.7 to 0.2.13 would say that somebody is using an older Moss.
- **Whoever sends a status without that field knows only Main.** Versions up to 0.2.14 end in front of it, and skip it when they receive it. `PersonState::knows_only_main` says so.
- **One person has one place.** The server passes on one status for each person, the newest. Whoever opens copies of the same song on two computers is one person, so their place changes with each status if the two are in different alternatives.
- **`hand` says which number of a device somebody holds.** `Hand` has the ID of the device, which is the same for everybody, and room for two numbers, because a grip can turn two. It takes at most 32 bytes. `Panels::take_held` fills it for every window from what is pulled, typed or chosen there, so a window needs no line for it. An agent that turns a knob holds nothing.
- **A hand ends by itself.** Nobody sends that they let go. Each Moss drops a hand that no window has renewed for half a second, so a closed window, a deleted device, a closed song or a computer that sleeps leaves none behind. A list that stays open while its person is in another app is no hand either. A touch shorter than a frame is told for the same half second, or else it would be lost between two statuses. The name therefore stands up to half a second longer than the hand.
- **At one's own hand no other name stands, and two people have one name.** `Session::hands` gives the hands of the others in the open alternative. For two on one number it takes the person who comes first by ID, so that it does not flicker and is the same for everybody else.
- A new field has to come behind the last one, and `Status::read` has to supply it where it is missing. Versions up to 0.2.14 skip `hand`.

Two questions about the others look alike:

| Question | Who counts | What asks it |
| --- | --- | --- |
| `People::online` | Everybody who is connected, in any alternative | What all alternatives share: audio files, and edits that somebody has to settle |
| `People::here` | Only those in the alternative that is open here | What belongs to one song: who renders, and for whom a bounce waits |

The playheads in the tracks area, the panel People and Take Over look at the alternative in the same way. People names tracks only for those who are here, and says where somebody is only while somebody who is online is outside Main. `Place` in [people_panel.rs](../../../crates/app/src/project_window/people_panel.rs) holds the cases and the way there. Take Over refuses only while the owner records on that track in the same alternative.

In Main, People also uses `knows_only_main` to identify the releases that play the old built-in sounds. `Session::playback_differences` names the devices in use with a different [recipe algorithm](rendering.md#what-collaborators-hear-rendered-audio). An effect on a deleted strip counts if it is part of the instrument sound borrowed by a region that follows the current sound. The notice about whether an older Moss can read an edit still uses `formats`.

**Play Together knows only Main.** Outside it, the status does not say that somebody plays together, and nobody there is brought in by somebody in Main. The command of [the room](#listening-together) names no alternative. So Moss switches Play Together off before it opens another one, and nobody can switch it on there. `Together::only_in_main` says why, to the person and to an agent. Otherwise Play and Stop would move the others in Main. Coming back does not switch it on again. Whoever does that then hears what the others play. If somebody has changed the tempo without a connection and then opens another alternative, the tempo holds all the same when they come back.

## Changes and files

**Offline editing works.** Each computer has the full document and the audio it has used. Edits queue while offline and merge automatically on reconnect. A project starts as a local folder. Uploads start only when you share it.

**An edit waits for the local disk to confirm it.** On an SSD, the first edit after a pause waits a few milliseconds, and those right after it up to a quarter of a second. If the disk has not answered after two seconds, the edit goes out all the same. If someone on Together needs a local tempo edit to start, Moss sends the waiting edits through that tempo edit. A power cut can still take the edit here if it went out before sync or if the disk only did ordinary sync and still had it in its cache. See [Until the disk has the take](recording.md#until-the-disk-has-the-take).

**Offline edits keep the server’s time.** Edits carry timestamps corrected to the server’s clock, because the later one wins. Each computer keeps the last correction for each server in its settings folder. The project never contains it. Moss applies it from the first edit after opening a project offline and measures again on reconnect. The server’s time goes on while its computer sleeps. If someone sets the clock of that computer, the server follows only after a restart.

A saved correction only fits the clock it was measured with. If someone puts a fast clock right, the old correction would make it slow. So it counts until someone sets the clock or restarts the computer, both of which change the start time the system reports. After that, Moss uses the computer’s own time until the server answers, as if nothing had been saved.

If Moss has measured the server’s time since it opened, it knows how far the clock moved. It adjusts the correction by the same amount in the opposite direction.

### File transfers

- A file’s SHA-256 content hash is its name. Moss uploads small chunks and resumes with only the missing chunks after a disconnect.
- One file sends chunks at a time. If another waits to go the other way, the first makes way after 2 seconds. In the same direction, a new file can pass after the current chunks finish if it is smaller than what is left. A file that does not fit keeps its place in the queue, so Moss can consider the next one. Moss learns a download’s size from its first chunk, so it asks for a second one only while more than 16 MiB of the first are left. An upload asks the server where to resume, and a download keeps its partial file open.
- Uploads and downloads remember their own pace when they take turns. Moss measures again after reconnecting or when speech or Play Together takes priority.
- After a download fails, Moss tries that file again after 20 seconds. The wait doubles after each failure, up to five minutes. A new connection or **Try Again** in **Share** clears the wait.
- Moss asks for plug-in settings and samples first, then works in region start order. It keeps playing an older local version until the new download finishes. Only regions with no local version fall silent. They show progress without holding up others.
- After everything that the open alternative needs comes a file that somebody asks for: one opened in the file editor or selected in Project Audio, or one whose length an agent needs for an edit. Then come the files of the other alternatives, Main first: recordings, samples, plug-in settings, rendered sounds and what the effects of others make of the regions. So going to another alternative sounds at once, also without a connection.
- A background thread finds out what the others need, because that takes reading all changes. It does so when none has arrived for 2 seconds, or 30 seconds after the first one. For 100,000 changes and ten alternatives it took 0.2 seconds and 70 MB of memory, longer if many regions had been rendered with older settings of an effect. Until then, the Share window says “Checking files…”. Save As reads the alternatives itself, which can stop the window for half a second in a large song. Moving to another server waits for the answer for up to 10 seconds, and then does the same. See [Opening, copying and sharing](project-model.md#opening-copying-and-sharing).
- Save As waits for the missing files. While sharing, Moss says that nobody has one only if the server does not have it either and nobody else is connected. Whoever is there may still be sending it, because everybody uploads what they have, small files first. So Moss waits then, and asks again when nothing has come for half a minute. A second computer of the same person counts as nobody.
- Before copying, Moss settles crossed edits in the original and checks the files again. If a file is missing that you have not agreed to leave out, the original stays open and you can try Save As again. After Stop Sharing, Moss can still ask about missing files, but they no longer arrive from the others.
- Deleted alternatives count, too, because Restore must have sound. So their files stay on every computer, and Moss downloads more than the open alternative plays. If a newer version of Moss has edited an alternative, an older one can’t tell what that needs. Its files come after an update.
- The server keeps completed files so you can return to earlier sounds in History. Disk usage for those files only grows. See [Build and install](../guide/sharing-server-linux.md#build-and-install) for storage limits.

## Listening together

The server forwards room state outside the document. The last command wins.

While playing on Together, Moss sends its status every quarter second, even at the same playhead position. After two seconds without a report, the server leaves the person in People with no current status. A join or a ping can prompt this update. Moss keeps the last known place of a listener through the gap. The room keeps its last command, so listeners already playing go on. Someone who joins during the gap waits for a fresh playing report or a new Play. They can keep playing Alone at their own place meanwhile. A seek from rest stays local while a listener with no current status may still be playing.

If the server restarts with an empty room, someone who is still following the last Play offers it again. The server accepts only the first offer while the room is empty. It keeps the whole command, including its number, so people who already heard it treat it as a repeat.

```text
{ controller, play or stop, start beat, server time, BPM, cycle range, sequence number }
```

- A local server allows 300 ms of lead time. A remote server allows twice the round-trip time plus 100 ms, with a minimum of 400 ms and a maximum of 2 seconds. Until a ping has come back alone, Moss uses the time that an answer took while connecting. Each computer derives the playback position from server time and its own output latency.
- On a new connection to a remote server, an answer that takes about as long as the first round trip of the greeting lets a listener start right away. If the first answer is slow, Moss sends a fresh probe and waits for the greeting’s first round trip plus 100 ms, up to 2 seconds. If all the answers are slow, it uses the fastest one when the wait ends. A returning listener who is still playing also waits for the clock before jumping to a new Play from the room.
- Audio device clocks drift apart. If the error stays above 10 ms for more than 200 ms, Moss seeks immediately for errors over 250 ms. Otherwise it schedules the correction for the point where the cycle jumps back, or for the next bar line if there is none. If the error grows above 250 ms during that wait and stays there for 200 ms, Moss seeks at once. After Stop, it corrects nothing until the room has answered the last command, also if you press Play again meanwhile.
- If Stop cancels a local Play that the room has yet to echo, a late echo of that Play cannot start playback here.

`PlaybackCommand` carries a start beat, server time and BPM. Recipients advance from that beat using **their own tempo map**. `bpm` gives the tempo at that beat. A first join needs the numbered introduction and all earlier history before Moss can send a tempo correction to the room. This also applies when a copy is closed and reopened during its first join. After that, a listener can send a new command for a tempo edit made outside the room. An edit of the tempo can still wait for the disk of whoever makes it, and then the room hears of the new tempo only together with the edit. If Play or a jump starts the room while another person is on Together, Moss can send the waiting edits through the local tempo edit needed for that start once they are in the log. If a refused write holds back a local tempo change and keeps this copy from starting with the room, Moss tells the listener why playback is waiting. Cycle playback wraps using the received range and locally elapsed seconds.

Whoever changes the tempo or the cycle without a connection plays on where they are. When the connection is back, they go where the room is if somebody still plays there, and the room’s cycle counts. If the others have pressed Stop meanwhile, they stop, too. If nobody else plays, the room goes on from their place.

Someone playing Alone who chooses Together joins the room’s playback, or brings in their own if nobody else plays. If the tempo at the room command’s start beat differs, they keep playing at their own place and wait for a matching command or tempo. While catching up, they leave tempo corrections to the people already playing in the room.

## Voice calls

```text
AudioInput ─► VoiceIn ─► Gate ─► Encoder ─► VoiceConnection::say ═══► Server Hub ═══► VoiceConnection::hear
  (usually shared with recording)                                                                │
  End of output callback ◄─ VoiceOut ◄─ Mix ◄─ RemoteVoice (jitter buffer and decoder per link) ◄─┘
```

- `Call` in `Session` tracks the `Sharing` client on each tick. A client change ends the call and rejoins with the microphone off. The `moss call` thread keeps sending and receiving even if the window stalls. On sleep, prolonged disconnection or input removal, the thread stops sending first. The window explains why later.
- A project shared on this Mac only has no call. There `Sharing::calls_through` gives `Call` no client, on either side, and the status is `CallStatus::OnlyHere`. A `moss://` invitation counts as this Mac only, unless its address is a server in Settings → Sharing, like the loopback server of the stories. For the copy of Moss that runs the server, it always counts.
- Voice uses its own connection. It requests one with the reserved `wire::VOICE` value in `Hello.seen`. Older servers reject this under their existing rules. Only that exact reply means the server is too old.
- Packet numbers advance with the speaker’s clock even during silence. The listener uses them to estimate each packet’s delay and decide how long to wait.
- `VoiceOut` enters the output after metering and limiting. It stays out of mixes, renders and measurements. `VoiceIn` has its own recording input slot, leaving all 64 recording slots available.
- Only `Session::set_microphone(true)` can turn on the microphone. Only the button and menu command reach it. `moss-actions` has no such action. The MCP `call` tool can only turn the microphone off.

**Talking.** Join the project and turn on the microphone. Calls run through the project’s sharing server with no extra installation. We evaluated LiveKit and ruled it out. Its server required open UDP ports and a trusted certificate. It could not use an entry point with only one TCP port [Source]. The build downloaded 272 MB without verification [Source]. Feeding it samples ourselves also left us without echo cancellation [Source].

- **Use a separate connection.** Voice travels on a separate stream from edits and audio files. On a shared stream, talking during uploads added 1–11 seconds of delay [Measured]. A reserved value in `Hello` requests the new connection. Old servers reject it normally without affecting the project.
- **Poor connections can make conversation impossible.** Voice uses a reliable TCP or QUIC stream. If one packet goes missing, later packets wait for retransmission. On a typical home connection (50 ms latency and 2% loss), the slowest 1% arrived about 350 ms late [Measured].

  On an international route with 16% loss and a 192 ms round trip, speech arrived 0.9 seconds late on average. The slowest 5% arrived 2.5 seconds late. Conversation was impossible [Measured].
- **Drop old audio to keep delay down.** For each listener the server queues up to 100 ms per speaker. When full it drops the oldest packet. This neither disconnects the listener nor slows anyone else down.
- **The system Opus codec** handles one packet every 20 ms at 48 kHz mono. It targets 32 kbit/s. Measurements showed about 36 kbit/s and less than 0.3 ms per packet to encode and decode combined [Measured]. The decoder conceals lost packets and fades out after several consecutive losses. Only macOS has this codec so far, so there are no calls on Linux.
- **Uploads and downloads yield to speech.** They slow down to one chunk at a time and return to full speed 2 seconds after speech ends. Otherwise data queued in routers adds 200–500 ms of voice delay [Measured].
- **Wear headphones.** Otherwise collaborators hear their own echo and the song from your speakers. Moss avoids system echo cancellation because it ducks other sounds and can lower normal recordings on the same microphone by more than 25 dB [Source].
- When listening on Bluetooth headphones, avoid their microphone. Opening it lowers music quality and volume [Source]. Choose another input in Settings. Moss does not switch automatically.

**Outside the scope of calls.** Playing together live over the network becomes unstable above about 25–30 ms of one-way latency [Source]. Ordinary home networks rarely sustain that.

## What remains unverified

- Test Funnel with two Macs and a separate Linux computer. Check the certificate and machine name, rejection of invalid creation keys and invitations, and whether someone outside the tailnet can join by invitation.
- Once audio transfers finish, quit Moss on the owner’s Mac. Check that the other person can open, play and edit. Test resumed transfers and merges after SSH logout, server restart and alternating disconnections.
- Test direct connectivity, throughput, edit latency and playback skew between two Macs on different networks, such as a phone hotspot. Tests on one LAN are complete.
- Check connection stability and call clarity with a collaborator in mainland China on the chosen server.
- Test calls with Bluetooth headphones.

## Work still to do

- Try QUIC datagrams for direct calls to reduce retransmission delays. Try AEC3 for echo cancellation on the call signal alone. Other options to assess include video, read-only members, end-to-end encryption and object storage.
- Evaluate Loro separately if several people need to edit long text at once.
