//! Talking with the others in a shared project.
//!
//! What they say is added to the output after everything else, so it is in no meter, no
//! recording and no bounce. It comes and goes on a thread of its own: neither the window
//! nor the sound of the project waits for it.
//!
//! Only the person at this Mac switches the microphone on. Nothing saves that it was on,
//! and when it is not certain that they still know it, it goes off.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use moss_audio_engine::{VoiceIn, VoiceOut};
use moss_project_model::{InputChannels, PersonId};
use moss_sharing::{VoiceConnection, VoiceState};
use moss_voice_chat::{Encoder, FRAME, Gate, RemoteVoice};

use crate::recording::Recording;
use crate::sharing::Sharing;
use crate::state::Core;
use crate::{Session, SessionError};

/// After a longer interruption nobody expects to be heard again without a word.
const LINE_GAP: Duration = Duration::from_secs(10);
/// A device that changes its sample rate is away for a moment.
const INPUT_GAP: Duration = Duration::from_secs(2);
/// A clock that has moved this much more than the other: the Mac was asleep.
const SLEPT: Duration = Duration::from_secs(5);
/// How often the thread looks while somebody can be heard, and otherwise.
const BUSY: Duration = Duration::from_millis(5);
const IDLE: Duration = Duration::from_millis(500);
/// What was just before the first loud sound belongs to the word.
const LEAD: usize = 2;
/// So many frames behind the clock, some of the input was lost. Others would take what
/// comes now for late.
const BEHIND: u32 = 2;
/// Five seconds of one voice.
const MOST_AT_ONCE: usize = 256;
const FRAME_TIME: Duration = Duration::from_millis(20);
const HOLD: Duration = Duration::from_millis(300);
/// More than this is not talking any more.
pub const MOST_VOLUME_DB: f32 = 12.0;

const NOT_SHARED: &str = "Share this project first. Then everybody in it can talk.";
const ONLY_HERE: &str = concat!(
    "This project is shared on this ",
    crate::computer!(),
    " only. Calls need a project that is shared through a server."
);
const TOO_OLD: &str =
    "This sharing server is too old for calls. Ask its owner to update it and start it again.";
const FULL: &str = "Too many people are in calls on this sharing server. Try again later.";
const SPEAKERS: &str = "Connect headphones before you talk. Otherwise the others hear themselves \
    and your song.";
const OFF_AFTER_GAP: &str = "Your microphone is off because the connection was interrupted. Click \
    the microphone to talk again.";
const OFF_AFTER_SLEEP: &str = "Your microphone is off because the Mac was asleep. Click the \
    microphone to talk again.";
const OFF_WITHOUT_INPUT: &str = "Your microphone is off because its input has changed or was \
    disconnected. Click the microphone to talk again.";
const CANNOT_SEND: &str =
    "Moss could not send your voice. Switch your microphone off and on to try again.";
const FAILED: &str = "Moss could not start the call. Close the project and open it again.";
const UNAVAILABLE: &str = "Voice calls are not available on Linux yet.";

/// Whether people can talk here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallStatus {
    #[default]
    NotShared,
    /// Shared on this Mac only. Its people sit beside each other, so nobody joins a call.
    OnlyHere,
    Connecting,
    Ready,
    /// This Mac has left the call, see [`Session::set_hears_call`].
    Left,
    ServerTooOld,
    Full,
    /// Linux has no codec for voices yet, so Moss joins no call there. In one, the others would
    /// think that this person hears them.
    Unavailable,
}

impl CallStatus {
    /// Why nobody can talk, as a sentence, unless it only takes a moment.
    pub fn problem(self) -> Option<&'static str> {
        match self {
            Self::NotShared => Some(NOT_SHARED),
            Self::OnlyHere => Some(ONLY_HERE),
            Self::ServerTooOld => Some(TOO_OLD),
            Self::Full => Some(FULL),
            Self::Unavailable => Some(UNAVAILABLE),
            Self::Connecting | Self::Ready | Self::Left => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CallState {
    pub status: CallStatus,
    /// The others can hear this person.
    pub microphone: bool,
    /// The others in the call. Who is missing has left it, or has an older Moss.
    pub callers: Vec<Caller>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caller {
    pub person: PersonId,
    pub microphone: bool,
    /// Only on this Mac. Minus infinity silences them.
    pub volume_db: f32,
}

#[derive(Default)]
pub(crate) struct Call {
    output: Option<Arc<Mutex<VoiceOut>>>,
    line: Option<Line>,
    has_failed: bool,
    find_codec: FindCodec,
    /// What the window knows.
    shown: CallState,
}

/// The first codec of a program waits until macOS has told it which ones there are. That can
/// take most of a minute on a busy Mac.
#[derive(Clone, Copy)]
struct FindCodec(fn());

impl Default for FindCodec {
    fn default() -> Self {
        Self(|| drop(Encoder::new()))
    }
}

/// The call of one client. It ends with that.
struct Line {
    client: u64,
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
}

struct Shared {
    voice: VoiceConnection,
    /// Before that nothing is sent or heard.
    has_codec: AtomicBool,
    stop: AtomicBool,
    microphone: Mutex<Microphone>,
    gains: Mutex<BTreeMap<PersonId, f32>>,
    talking: Mutex<BTreeSet<PersonId>>,
    me: PersonId,
}

/// Nothing here is left half done by a panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Call {
    pub fn tick(&mut self, core: &mut Core, sharing: &Sharing, recording: &mut Recording) {
        self.follow(core, sharing, recording);
        if self.shown.microphone {
            let reason = self.why_off(core, recording);
            if let Some(reason) = reason {
                self.switch_off(core, recording);
                core.notice(reason);
            }
        }
        let state = self.look(core, sharing);
        if state != self.shown {
            self.shown = state;
            core.changed.sharing = true;
        }
    }

    /// Joins and leaves with the client. Another client can have other listeners, so the
    /// microphone does not go with it.
    fn follow(&mut self, core: &mut Core, sharing: &Sharing, recording: &mut Recording) {
        if self
            .line
            .as_ref()
            .is_some_and(|line| line.thread.is_finished())
        {
            self.has_failed = true;
            self.close(core, recording);
            core.notice(FAILED);
        }
        let takes_part = core.preferences.hears_call && !self.has_failed;
        let takes_part = takes_part && !lacks_codec(core);
        let client = sharing.calls_through(core).filter(|_| takes_part);
        let number = client.map(|(number, _)| number);
        if self.line.as_ref().map(|line| line.client) == number {
            return;
        }
        if self.shown.microphone {
            self.switch_off(core, recording);
            // Whoever stops sharing knows it.
            if sharing.is_shared() {
                core.notice(OFF_AFTER_GAP);
            }
        }
        self.line = None;
        let Some((number, client)) = client else {
            return;
        };
        if self.output.is_none() {
            self.output = core
                .engine
                .take_voice_output()
                .map(|out| Arc::new(Mutex::new(out)));
        }
        let Some(output) = self.output.clone() else {
            return;
        };
        let shared = Arc::new(Shared {
            voice: client.join_voice(),
            has_codec: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            microphone: Mutex::default(),
            gains: Mutex::new(gains(&core.preferences.voice_volumes)),
            talking: Mutex::default(),
            me: core.editor.me(),
        });
        let on_thread = shared.clone();
        let FindCodec(find_codec) = self.find_codec;
        let thread = std::thread::Builder::new()
            .name("moss call".into())
            .spawn(move || {
                find_codec();
                on_thread.has_codec.store(true, Release);
                Talk::new(output).run(&on_thread);
            });
        match thread {
            Ok(thread) => {
                self.line = Some(Line {
                    client: number,
                    shared,
                    thread,
                });
            }
            Err(_) => {
                self.has_failed = true;
                core.notice(FAILED);
            }
        }
    }

    /// Why the microphone has to go off now.
    fn why_off(&mut self, core: &mut Core, recording: &mut Recording) -> Option<&'static str> {
        let shared = &self.line.as_ref()?.shared;
        let mut mic = lock(&shared.microphone);
        if let Some(reason) = mic.check(&shared.voice) {
            return Some(reason);
        }
        if std::mem::take(&mut mic.cannot_send) {
            core.notice(CANNOT_SEND);
        }
        drop(mic);
        // Another channel was chosen in the settings.
        let channels = channels(core);
        if recording.talks_on() != Some(channels)
            && recording.set_talking(core, Some(channels)).is_err()
        {
            return Some(OFF_WITHOUT_INPUT);
        }
        if let Some(input) = recording.take_voice() {
            lock(&shared.microphone).replace_input(input);
            shared.voice.wake();
        }
        None
    }

    fn set_microphone(
        &mut self,
        core: &mut Core,
        sharing: &Sharing,
        recording: &mut Recording,
        on: bool,
    ) -> Result<(), SessionError> {
        if !on {
            self.switch_off(core, recording);
            return Ok(());
        }
        if self.shown.microphone {
            return Ok(());
        }
        if !sharing.is_shared() {
            return Err(SessionError::say(NOT_SHARED));
        }
        self.follow(core, sharing, recording);
        if self.has_failed {
            return Err(SessionError::say(FAILED));
        }
        if let Some(problem) = self.status(core, sharing).problem() {
            return Err(SessionError::say(problem));
        }
        let Some(line) = &self.line else {
            return Err(SessionError::say(FAILED));
        };
        // Nobody would hear a real microphone without the codec. A test has none.
        if !cfg!(target_os = "macos") && !core.is_offline {
            Encoder::new().map_err(|error| SessionError::Say(error.to_string()))?;
        }
        let channels = channels(core);
        recording.set_talking(core, Some(channels))?;
        let mut mic = lock(&line.shared.microphone);
        mic.looked = Some((Instant::now(), SystemTime::now()));
        mic.replace_input(recording.take_voice().expect("the input just opened"));
        line.shared.voice.set_microphone(true);
        drop(mic);
        line.shared.voice.wake();
        self.shown.microphone = true;
        core.changed.sharing = true;
        if moss_audio_engine::plays_on_speakers(&core.engine.output().id) {
            core.notice(SPEAKERS);
        }
        Ok(())
    }

    fn switch_off(&mut self, core: &mut Core, recording: &mut Recording) {
        if !std::mem::take(&mut self.shown.microphone) {
            return;
        }
        if let Some(line) = &self.line {
            *lock(&line.shared.microphone) = Microphone::default();
            line.shared.voice.set_microphone(false);
            line.shared.voice.wake();
        }
        // Without an input there is nothing that can fail.
        let _ = recording.set_talking(core, None);
        core.changed.sharing = true;
    }

    /// Before the project closes, or another one takes its place.
    pub fn close(&mut self, core: &mut Core, recording: &mut Recording) {
        self.switch_off(core, recording);
        self.line = None;
        self.shown = CallState::default();
        core.changed.sharing = true;
    }

    fn status(&self, core: &Core, sharing: &Sharing) -> CallStatus {
        let Some(line) = &self.line else {
            return if !sharing.is_shared() || self.has_failed {
                CallStatus::NotShared
            } else if sharing.is_only_here(core) {
                CallStatus::OnlyHere
            } else if lacks_codec(core) {
                CallStatus::Unavailable
            } else if core.preferences.hears_call {
                CallStatus::Connecting
            } else {
                CallStatus::Left
            };
        };
        match line.shared.voice.state() {
            VoiceState::On if line.shared.has_codec.load(Acquire) => CallStatus::Ready,
            VoiceState::On | VoiceState::Connecting => CallStatus::Connecting,
            VoiceState::ServerTooOld => CallStatus::ServerTooOld,
            VoiceState::Full => CallStatus::Full,
        }
    }

    fn look(&self, core: &Core, sharing: &Sharing) -> CallState {
        let mut callers = BTreeMap::new();
        let others = self.line.as_ref().map(|line| line.shared.voice.others());
        for talker in others.into_iter().flatten() {
            let person = PersonId::from_bytes(talker.person);
            // Somebody can have the project open on two Macs.
            *callers.entry(person).or_insert(false) |= talker.microphone;
        }
        CallState {
            status: self.status(core, sharing),
            microphone: self.shown.microphone,
            callers: (callers.into_iter())
                .map(|(person, microphone)| Caller {
                    person,
                    microphone,
                    volume_db: (core.preferences.voice_volumes.get(&person).copied())
                        .unwrap_or(0.0),
                })
                .collect(),
        }
    }

    pub fn preferences_changed(&self, core: &Core) {
        if let Some(line) = &self.line {
            *lock(&line.shared.gains) = gains(&core.preferences.voice_volumes);
        }
    }
}

fn gains(volumes: &BTreeMap<PersonId, f32>) -> BTreeMap<PersonId, f32> {
    let gain = |db: f32| 10f32.powf(db.min(MOST_VOLUME_DB) / 20.0);
    volumes.iter().map(|(id, db)| (*id, gain(*db))).collect()
}

/// Whether nothing that is said can be sent or heard. A test without a sound card needs no codec.
fn lacks_codec(core: &Core) -> bool {
    cfg!(target_os = "linux") && !core.is_offline && Encoder::new().is_err()
}

fn channels(core: &Core) -> InputChannels {
    let preferences = &core.preferences;
    preferences.call_input.unwrap_or(preferences.default_input)
}

#[derive(Default)]
struct Microphone {
    input: Option<VoiceIn>,
    without_input: Option<Instant>,
    /// None when switched off.
    looked: Option<(Instant, SystemTime)>,
    reason: Option<&'static str>,
    cannot_send: bool,
}

impl Microphone {
    fn replace_input(&mut self, input: VoiceIn) {
        self.input = Some(input);
        self.without_input = None;
    }

    fn lost_input(&mut self) {
        if self.input.is_none() && self.looked.is_some() {
            self.without_input = Some(Instant::now());
        }
    }

    // Either thread may wake first. Keep the reason until the window has shown it.
    fn check(&mut self, voice: &VoiceConnection) -> Option<&'static str> {
        if self.reason.is_some() {
            return self.reason;
        }
        let (at, then) = self.looked?;
        let (now, date) = (Instant::now(), SystemTime::now());
        self.looked = Some((now, date));
        let (state, gap) = voice.state_and_gap();
        // Instant stands still while the Mac sleeps.
        self.reason =
            if date.duration_since(then).unwrap_or_default() > now.duration_since(at) + SLEPT {
                Some(OFF_AFTER_SLEEP)
            } else if gap > LINE_GAP {
                Some(OFF_AFTER_GAP)
            } else if self
                .without_input
                .is_some_and(|since| now.duration_since(since) > INPUT_GAP)
            {
                Some(OFF_WITHOUT_INPUT)
            } else {
                match state {
                    VoiceState::On | VoiceState::Connecting => None,
                    VoiceState::ServerTooOld => Some(TOO_OLD),
                    VoiceState::Full => Some(FULL),
                }
            };
        if self.reason.is_some() {
            voice.set_microphone(false);
            self.looked = None;
        }
        self.reason
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.shared.stop.store(true, Release);
        self.shared.voice.wake();
    }
}

/// What the thread has.
struct Talk {
    output: Arc<Mutex<VoiceOut>>,
    speakers: BTreeMap<u32, RemoteVoice>,
    /// `None` after an error. The others are still heard then.
    encoder: Option<Encoder>,
    reported: bool,
    gate: Gate,
    input: Option<VoiceIn>,
    recorded: Vec<f32>,
    /// The last quiet frames.
    lead: Vec<[f32; FRAME]>,
    /// Of the next frame. They go with the clock, also while nothing is sent.
    number: u32,
    begun: Instant,
    i_talk: bool,
    last_frame: Instant,
    next_pull: Instant,
}

impl Talk {
    fn new(output: Arc<Mutex<VoiceOut>>) -> Self {
        Self {
            output,
            speakers: BTreeMap::new(),
            encoder: None,
            reported: false,
            gate: Gate::default(),
            input: None,
            recorded: Vec::new(),
            lead: Vec::new(),
            number: 0,
            begun: Instant::now(),
            i_talk: false,
            last_frame: Instant::now(),
            next_pull: Instant::now(),
        }
    }

    fn run(mut self, shared: &Shared) {
        while !shared.stop.load(Acquire) {
            self.send(shared);
            let is_busy = self.play(shared, Instant::now());
            shared.voice.wait(match is_busy || self.input.is_some() {
                true => BUSY,
                false => IDLE,
            });
        }
    }

    fn send(&mut self, shared: &Shared) {
        let mut mic = lock(&shared.microphone);
        if mic.looked.is_none() || mic.check(&shared.voice).is_some() {
            drop(mic);
            self.input = None;
            self.i_talk = false;
            return;
        }
        let next = mic.input.take();
        drop(mic);
        if let Some(input) = next {
            // The first packet can contain the end of the previous one.
            self.encoder = Encoder::new().ok();
            self.reported = false;
            self.input = Some(input);
            self.i_talk = false;
            self.recorded.clear();
            self.lead.clear();
            self.gate = Gate::default();
            self.last_frame = Instant::now();
        }
        let Some(input) = &mut self.input else { return };
        input.read(&mut self.recorded);
        if !input.is_connected() {
            self.input = None;
            self.i_talk = false;
            lock(&shared.microphone).lost_input();
            return;
        }
        let count = (self.recorded.len() / FRAME) as u32;
        let first = self.due().saturating_sub(count);
        if first > self.number + BEHIND {
            self.number = first;
            self.lead.clear();
        }
        if count > 0 {
            self.last_frame = Instant::now();
        } else if self.last_frame.elapsed() >= HOLD {
            self.i_talk = false;
            self.gate = Gate::default();
            self.lead.clear();
        }
        let (frames, _) = self.recorded.as_chunks::<FRAME>();
        for frame in frames {
            self.i_talk = self.gate.hears_speech(frame);
            if self.i_talk {
                let first = self.number - self.lead.len() as u32;
                for (i, frame) in self.lead.iter().chain([frame]).enumerate() {
                    let mut packet = Vec::new();
                    let encoded = self
                        .encoder
                        .as_mut()
                        .is_some_and(|encoder| encoder.encode(frame, &mut packet).is_ok());
                    // Off and on again may have happened while encoding.
                    let mut mic = lock(&shared.microphone);
                    if mic.input.is_some()
                        || mic.looked.is_none()
                        || mic.check(&shared.voice).is_some()
                    {
                        return;
                    }
                    if encoded {
                        shared.voice.say(first + i as u32, packet);
                    } else if !self.reported {
                        mic.cannot_send = true;
                        self.reported = true;
                    }
                }
                self.lead.clear();
            } else {
                if self.lead.len() == LEAD {
                    self.lead.remove(0);
                }
                self.lead.push(*frame);
            }
            self.number += 1;
        }
        let used = frames.len() * FRAME;
        self.recorded.drain(..used);
    }

    /// The number of a frame that is spoken now.
    fn due(&self) -> u32 {
        (self.begun.elapsed().as_millis() / FRAME_TIME.as_millis()) as u32
    }

    /// Whether there may be more soon.
    fn play(&mut self, shared: &Shared, now: Instant) -> bool {
        let others = shared.voice.others();
        // Also leave in time when more comes than this Mac can take.
        for spoken in std::iter::from_fn(|| shared.voice.hear()).take(MOST_AT_ONCE) {
            // Who has just left can still be on the way.
            if !others.iter().any(|talker| talker.id == spoken.from) {
                continue;
            }
            let speaker = match self.speakers.entry(spoken.from) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => match RemoteVoice::new() {
                    Ok(speaker) => entry.insert(speaker),
                    Err(_) => continue,
                },
            };
            speaker.push(spoken.number, &spoken.packet, spoken.arrived);
        }
        (self.speakers).retain(|id, _| others.iter().any(|talker| talker.id == *id));

        let gains = lock(&shared.gains).clone();
        let mut talking = BTreeSet::new();
        let mut output = lock(&self.output);
        while !self.speakers.is_empty() && !shared.stop.load(Acquire) {
            let wanted = output.wanted() > 0;
            if !time_to_pull(&mut self.next_pull, wanted, now) {
                break;
            }
            let mut mix = [0.0; FRAME];
            for (id, speaker) in &mut self.speakers {
                let mut frame = [0.0; FRAME];
                if !speaker.pull(&mut frame, now) {
                    continue;
                }
                let person = others.iter().find(|talker| talker.id == *id);
                let person = person.map(|talker| PersonId::from_bytes(talker.person));
                let gain = person.and_then(|id| gains.get(&id)).copied().unwrap_or(1.0);
                for (mix, sample) in mix.iter_mut().zip(frame) {
                    *mix += sample * gain;
                }
            }
            if !wanted || output.push(&mix) == 0 {
                break;
            }
        }
        for talker in &others {
            let speaker = self.speakers.get(&talker.id);
            if speaker.is_some_and(|speaker| speaker.is_speaking(now)) {
                talking.insert(PersonId::from_bytes(talker.person));
            }
        }
        if self.i_talk {
            talking.insert(shared.me);
        }
        let is_busy = !talking.is_empty() || others.iter().any(|talker| talker.microphone);
        *lock(&shared.talking) = talking;
        is_busy
    }
}

// Allow for a late callback. With no callbacks, keep decoding for the talking lights.
fn time_to_pull(next: &mut Instant, wanted: bool, now: Instant) -> bool {
    if wanted {
        *next = now + 5 * FRAME_TIME;
    } else if now >= *next {
        *next = (*next + FRAME_TIME).max(now + BUSY);
    } else {
        return false;
    }
    true
}

impl Session {
    /// Whether people can talk, and who is in the call. [`Changed::sharing`] tells when
    /// this is different.
    ///
    /// [`Changed::sharing`]: crate::Changed::sharing
    pub fn call(&self) -> &CallState {
        &self.call.shown
    }

    /// Who is talking right now, also this person. Ask for it in every frame.
    pub fn talking(&self) -> BTreeSet<PersonId> {
        let Some(line) = &self.call.line else {
            return BTreeSet::new();
        };
        let mut talking = lock(&line.shared.talking).clone();
        if !self.call.shown.microphone {
            talking.remove(&line.shared.me);
        }
        talking
    }

    /// Lets the others in the project hear this person. Ask macOS for permission to use
    /// the microphone first. Only a click or a key press of the person may lead here, and
    /// no agent.
    pub fn set_microphone(&mut self, on: bool) -> Result<(), SessionError> {
        let heard = self.core.preferences.hears_call;
        if on && self.sharing.is_shared() {
            self.core.preferences.hears_call = true;
        }
        let result =
            self.call
                .set_microphone(&mut self.core, &self.sharing, &mut self.recording, on);
        if result.is_err() && !heard {
            self.set_hears_call(false);
        }
        self.call.shown.status = self.call.status(&self.core, &self.sharing);
        result
    }

    /// Joins the call, or leaves it and switches the microphone off. Changes
    /// [`Preferences::hears_call`](crate::Preferences::hears_call).
    pub fn set_hears_call(&mut self, on: bool) {
        self.core.preferences.hears_call = on;
        if !on {
            self.call.close(&mut self.core, &mut self.recording);
        }
        self.call.shown.status = self.call.status(&self.core, &self.sharing);
        self.core.changed.sharing = true;
    }

    /// How loud one of the others is, only on this Mac. Minus infinity silences them.
    /// Changes [`Preferences::voice_volumes`](crate::Preferences::voice_volumes).
    pub fn set_voice_volume(&mut self, person: PersonId, db: f32) {
        if db.is_nan() {
            return;
        }
        let volumes = &mut self.core.preferences.voice_volumes;
        match db {
            0.0 => volumes.remove(&person),
            _ => volumes.insert(person, db.min(MOST_VOLUME_DB)),
        };
        self.call.preferences_changed(&self.core);
        self.core.changed.sharing = true;
    }
}

#[cfg(test)]
mod tests;
