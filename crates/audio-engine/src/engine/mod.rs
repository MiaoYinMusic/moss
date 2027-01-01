//! Control the audio engine and its driver.

pub(super) mod playback_plan;
pub(super) mod playhead;
pub(super) mod realtime;

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
use cpal::traits::StreamTrait;
use moss_project_model::{Bars, Curve, MAX_TIME, SAMPLE_RATE, Ticks};
use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::devices::EngineError;
use crate::devices::host_clock::{host_time_from_nanos, nanos_from_host, now_nanos};
use crate::devices::input::{self, AudioInput, OfflineInput};
use crate::devices::output::{self, RendererCell, Shared};
use crate::engine::playback_plan::{Compiled, MAX_SENDS, Plan, PlanClip, PlanPrints, TrackKey};
use crate::engine::playback_plan::{same_clips, same_curve};
use crate::engine::playhead::Heard;
use crate::processor::AudioProcessor;
use crate::renderer::live_input::{Destinations, LiveInput, LiveReader};
use crate::renderer::mixer::DelayLine;
use crate::renderer::track::{PeakMeter, Track};
use crate::renderer::{Garbage, Message, Renderer, count_in_start};
use crate::voice_chat::{self, VoiceOut};

const QUEUE_CAPACITY: usize = 1024;

/// Frames per block of an engine without a sound card.
const OFFLINE_FRAMES: usize = 256;

/// How often to look for an output while there is none.
const RETRY: Duration = Duration::from_secs(1);

/// The main thread's handle to the audio thread.
///
/// Requests are queued and status is read from atomics, so almost nothing here
/// waits. The exceptions are opening and closing an output, some 10 to 100 ms: in
/// [`start`](Self::start), [`set_output`](Self::set_output), when dropped, and in
/// [`poll`](Self::poll) after a device was lost. Call `poll` regularly.
///
/// Dropping the engine stops the sound and drops the processors on the calling
/// thread. So drop it on the main thread.
pub struct Engine {
    driver: Driver,
    to_audio: Producer<Message>,
    /// Requests that did not fit in the ring yet.
    outbox: VecDeque<Message>,
    garbage: Consumer<Garbage>,
    shared: Arc<Shared>,
    output: OutputInfo,
    /// The output that the app wants, or the default.
    wanted: Option<String>,
    wanted_frames: u32,
    problem: Option<String>,
    retry_at: Instant,
    /// While the default output plays instead of the wanted one: whether that one was tried
    /// again since it is connected.
    stand_in: Option<bool>,
    destinations: Destinations,
    /// While nobody has it.
    voice: Option<VoiceOut>,
    /// The tracks that the audio thread knows.
    tracks: HashMap<TrackKey, KnownTrack>,
    bars: Bars,
    last_playhead: Cell<f64>,
    /// The number of seeks requested so far, and where the last one goes.
    seeks: u64,
    sought: Ticks,
    /// What belongs to an earlier seek than this was heard before the last stop.
    stopped_before: u64,
}

struct KnownTrack {
    meter: Arc<PeakMeter>,
    midi_lights: Arc<moss_project_model::MidiLights>,
    is_in_plan: bool,
    has_detector_history: bool,
    /// Those of the last plan.
    clips: Arc<[PlanClip]>,
    midi_fx: Option<Arc<moss_project_model::MidiScore>>,
    controls: Arc<[crate::engine::playback_plan::PlanControl]>,
    prints: Vec<PlanPrints>,
    curves: [Option<Curve>; 3 + MAX_SENDS],
}

fn share_curve(old: &mut Option<Curve>, curve: &mut Option<Curve>) {
    if same_curve(old.as_ref(), curve.as_ref()) {
        return;
    }
    if old == curve {
        *curve = old.clone();
    } else {
        *old = curve.clone();
    }
}

/// What asks for audio.
enum Driver {
    Device {
        stream: output::OutputStream,
        renderer: Arc<RendererCell>,
    },
    /// Nothing does, because there is no device.
    None(Box<Renderer>),
    /// [`Engine::advance`] does.
    Offline {
        renderer: Box<Renderer>,
        frames: u64,
    },
    /// Between streams, or if the renderer could not be taken back.
    Changing,
}

/// How to start the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineOptions {
    /// The rate at which everything is rendered, for as long as the engine lives:
    /// that of the project. A device with another rate gets converted audio.
    pub sample_rate: f64,
    /// The buffer size of the device, from 32 to 1024 frames.
    pub buffer_frames: u32,
    /// The [`id`](crate::DeviceInfo::id) of the output. `None` follows the one
    /// that is chosen in the system settings.
    pub output: Option<String>,
    /// See [`Engine::set_muted`].
    pub muted: bool,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            buffer_frames: 256,
            output: None,
            muted: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub device: String,
    pub id: String,
    /// The rate at which everything is rendered. It never changes.
    pub sample_rate: f64,
    /// The rate at which the device runs.
    pub device_rate: f64,
    pub buffer_frames: u32,
    /// From the moment a block is rendered until it is heard. Plugins can add to
    /// that, see [`Engine::plugin_latency`].
    pub latency: Duration,
}

impl fmt::Display for OutputInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, {:.1} kHz, {} frames, {:.0} ms latency",
            self.device,
            self.device_rate / 1e3,
            self.buffer_frames,
            self.latency.as_secs_f64() * 1e3,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meters {
    /// Highest level of each channel of the mix since the last call. It is
    /// measured before the limiter, so more than 1.0 means that it is at work.
    pub levels: [f32; 2],
    /// Highest share of the available time used since the last call. Audio
    /// drops out near 1.0.
    pub load: f32,
    /// Dropouts since the engine started.
    pub underruns: u64,
}

impl Engine {
    /// Opens an output and starts rendering, with the transport stopped.
    ///
    /// Without an output the engine runs all the same, silently, and
    /// [`problem`](Self::problem) tells why. It starts to play once there is one.
    pub fn start(plan: Plan, options: EngineOptions) -> Self {
        let shared = Arc::new(Shared::default());
        shared.muted.store(options.muted, Relaxed);
        let mut engine = Self::new(plan, options.sample_rate, shared, Driver::None);
        (engine.wanted, engine.wanted_frames) = (options.output, options.buffer_frames);
        engine.open_output();
        engine
    }

    /// An engine without a sound card, for tests of what is built on top. Time
    /// stands still except in [`advance`](Self::advance).
    pub fn offline(plan: Plan, sample_rate: f64) -> Self {
        let mut engine = Self::new(plan, sample_rate, Arc::default(), |renderer| {
            Driver::Offline {
                renderer,
                frames: 0,
            }
        });
        engine.output.device = "Offline".to_owned();
        engine
    }

    fn new(
        plan: Plan,
        sample_rate: f64,
        shared: Arc<Shared>,
        driver: impl FnOnce(Box<Renderer>) -> Driver,
    ) -> Self {
        let (to_audio, inbox) = RingBuffer::new(QUEUE_CAPACITY);
        let (garbage_in, garbage) = RingBuffer::new(QUEUE_CAPACITY);
        let live = LiveReader::new(shared.live.clone());
        let nothing = Compiled::new(
            Plan {
                tempo: plan.tempo.clone(),
                bars: plan.bars.clone(),
                master_gain: plan.master_gain,
                tracks: Vec::new(),
            },
            sample_rate,
        );
        let (voice, voice_reader) = voice_chat::connect();
        let renderer =
            Renderer::new(sample_rate, nothing, inbox, garbage_in, live).with_voice(voice_reader);
        let mut engine = Self {
            driver: driver(Box::new(renderer)),
            to_audio,
            outbox: VecDeque::new(),
            garbage,
            shared,
            output: OutputInfo {
                device: "No output device".to_owned(),
                id: String::new(),
                sample_rate,
                device_rate: sample_rate,
                buffer_frames: OFFLINE_FRAMES as u32,
                latency: Duration::ZERO,
            },
            wanted: None,
            wanted_frames: OFFLINE_FRAMES as u32,
            problem: None,
            retry_at: Instant::now(),
            stand_in: None,
            destinations: Destinations::default(),
            // Nothing converts it to the rate of another project.
            voice: (sample_rate == SAMPLE_RATE).then_some(voice),
            tracks: HashMap::new(),
            bars: plan.bars.clone(),
            last_playhead: Cell::new(0.0),
            seeks: 0,
            sought: 0,
            stopped_before: 0,
        };
        engine.set_plan(plan);
        engine
    }

    /// Renders at least this much audio, in stereo, if there is no sound card.
    /// Otherwise does nothing.
    pub fn advance(&mut self, time: Duration) -> Vec<f32> {
        let mut audio = Vec::new();
        self.flush();
        let Driver::Offline { renderer, frames } = &mut self.driver else {
            return audio;
        };
        let rate = self.output.sample_rate;
        let blocks = (time.as_secs_f64() * rate / OFFLINE_FRAMES as f64).ceil() as usize;
        audio.resize(blocks * OFFLINE_FRAMES * 2, 0.0);
        for block in audio.chunks_mut(OFFLINE_FRAMES * 2) {
            let now = nanos_of(*frames, rate);
            let _guard = crate::AudioThreadGuard::enter();
            (self.shared).callback(renderer, block, 2, rate, now, now);
            *frames += OFFLINE_FRAMES as u64;
        }
        audio
    }

    // ---- output -----------------------------------------------------------

    pub fn output(&self) -> &OutputInfo {
        &self.output
    }

    /// Why nothing can be heard, in words for the user. `None` if all is well.
    /// The engine keeps looking for an output by itself.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// True once the system has refused real-time priority to an output or input
    /// of this engine. The sound goes on at a lower priority, with more dropouts.
    pub fn realtime_denied(&self) -> bool {
        self.shared.realtime_denied.load(Relaxed)
    }

    /// True while there is no output. The same as [`problem`](Self::problem).
    pub fn has_failed(&self) -> bool {
        self.problem.is_some()
    }

    /// Moves to another output or buffer size, with everything that is loaded and
    /// playing. There is a short gap in the sound.
    ///
    /// `device` is a [`DeviceInfo::id`](crate::DeviceInfo::id), or `None` for the
    /// one that is chosen in the system settings. If it cannot be opened, the
    /// error says why and the engine tries the previous choice.
    pub fn set_output(
        &mut self,
        device: Option<String>,
        buffer_frames: u32,
    ) -> Result<(), EngineError> {
        if let Driver::Offline { .. } = self.driver {
            return Ok(());
        }
        self.send(Message::ResetInput);
        self.close_output();
        let old_frames = std::mem::replace(&mut self.wanted_frames, buffer_frames);
        let result = self.try_output(device.as_deref());
        match result {
            Ok(()) => {
                self.wanted = device;
                self.stand_in = None;
            }
            Err(_) => {
                self.wanted_frames = old_frames;
                self.open_output();
            }
        }
        result
    }

    /// Restores an earlier choice after the input rejected a change. Any fallback
    /// output must also use the restored buffer size.
    pub fn restore_output(&mut self, device: Option<String>, buffer_frames: u32) {
        if let Driver::Offline { .. } = self.driver {
            return;
        }
        self.send(Message::ResetInput);
        self.close_output();
        self.wanted = device;
        self.wanted_frames = buffer_frames;
        self.open_output();
    }

    /// Tries the wanted output, and then the default one.
    fn open_output(&mut self) {
        self.stand_in = None;
        if let Some(wanted) = self.wanted.clone() {
            if self.try_output(Some(&wanted)).is_ok() {
                return;
            }
            self.stand_in = Some(false);
        }
        // An error is kept in `problem`.
        let _ = self.try_output(None);
    }

    /// Moves back to the wanted output once it is connected again, and returns whether it has
    /// tried. There is a short gap in the sound, so do not call this during a recording.
    ///
    /// Looks once a second. An output that is connected and cannot be opened is tried only
    /// once, because each time is such a gap.
    pub fn look_for_output(&mut self) -> bool {
        let (Driver::Device { .. }, Some(was_tried), Some(wanted)) =
            (&self.driver, self.stand_in, &self.wanted)
        else {
            return false;
        };
        if Instant::now() < self.retry_at {
            return false;
        }
        self.retry_at = Instant::now() + RETRY;
        let is_there = crate::devices::latency::has_output(wanted);
        self.stand_in = Some(is_there);
        if was_tried || !is_there {
            return false;
        }
        self.send(Message::ResetInput);
        self.close_output();
        self.open_output();
        self.stand_in = self.stand_in.map(|_| true);
        true
    }

    /// Lets the next tick check for a returning output without waiting for the retry timer.
    #[cfg(all(target_os = "linux", feature = "test-host"))]
    #[doc(hidden)]
    pub fn make_output_retry_due(&mut self) {
        self.retry_at = Instant::now();
    }

    /// For somebody who chooses the same output once more. Nothing happens if it plays, because
    /// that would only be a gap in the sound.
    pub fn choose_output_again(&mut self) -> Result<(), EngineError> {
        match self.stand_in {
            Some(_) => self.set_output(self.wanted.clone(), self.wanted_frames),
            None => Ok(()),
        }
    }

    /// Opens an output if there is none now.
    fn try_output(&mut self, id: Option<&str>) -> Result<(), EngineError> {
        let renderer = match std::mem::replace(&mut self.driver, Driver::Changing) {
            Driver::None(renderer) => RendererCell::new(renderer),
            Driver::Changing => return Err(EngineError::Unresponsive),
            other => {
                self.driver = other;
                return Ok(());
            }
        };
        let rate = self.output.sample_rate;
        match output::open(id, self.wanted_frames, rate, &renderer, &self.shared) {
            Ok((stream, info)) => {
                self.output = info;
                self.problem = None;
                self.driver = Driver::Device { stream, renderer };
                Ok(())
            }
            Err(error) => {
                self.problem = Some(error.to_string());
                self.output.device = "No output device".to_owned();
                self.output.id = String::new();
                self.retry_at = Instant::now() + RETRY;
                // The stream is gone, and with it every callback.
                if let Some(renderer) = renderer.take() {
                    self.driver = Driver::None(renderer);
                }
                Err(error)
            }
        }
    }

    /// Ends the stream and takes the renderer back from it.
    fn close_output(&mut self) {
        match std::mem::replace(&mut self.driver, Driver::Changing) {
            Driver::Device { stream, renderer } => {
                // Dropping the stream is not enough. While the default output
                // changes, a thread of cpal's shares it, and would then be the one
                // to stop the audio at some later time. This returns once the
                // callback has ended. An error means that the stream is dead.
                let _ = stream.pause();
                match renderer.take() {
                    Some(renderer) => self.driver = Driver::None(renderer),
                    // A plugin never returned, so there is no way to go on.
                    None => self.problem = Some(EngineError::Unresponsive.to_string()),
                }
            }
            other => self.driver = other,
        }
    }

    /// Silences the speakers only: processing and metering continue.
    pub fn set_muted(&mut self, muted: bool) {
        self.shared.muted.store(muted, Relaxed);
    }

    // ---- transport --------------------------------------------------------

    pub fn play(&mut self) {
        self.send(Message::Play);
    }

    /// Stops where it is, and lets go of all keys, also of those played live.
    pub fn stop(&mut self) {
        self.stopped_before = self.seeks + 1;
        self.send(Message::Stop(self.shared.live.next()));
    }

    pub fn seek(&mut self, tick: Ticks) {
        self.sought = tick.clamp(0, MAX_TIME);
        self.seeks += 1;
        self.send(Message::Seek(self.sought));
    }

    /// The number of seeks requested so far. See [`Heard::seeks`].
    pub fn seeks(&self) -> u64 {
        self.seeks
    }

    /// Plays from `from`, after `count_in` bars in which only the metronome is
    /// heard. The playhead starts that many bars earlier, below zero if needed.
    ///
    /// This only moves the transport. Notes are recorded with
    /// [`LiveInput::tick_at`], and audio with a [`Take`](crate::Take).
    pub fn record(&mut self, from: Ticks, count_in: u32) {
        let from = from.clamp(0, MAX_TIME);
        // Logic Pro offers up to six bars.
        let count_in = count_in.min(16);
        self.sought = count_in_start(&self.bars, from, count_in);
        self.seeks += 1;
        self.send(Message::Record(from, count_in));
    }

    /// Repeats `start..end`, or plays straight through if `None`.
    pub fn set_loop(&mut self, range: Option<(Ticks, Ticks)>) {
        let limited = range.map(|(start, end)| (start.max(0), end.min(MAX_TIME)));
        self.send(Message::Loop(limited.filter(|(start, end)| start < end)));
    }

    /// Whether to click on every beat during playback. The count-in clicks anyway.
    pub fn set_metronome(&mut self, on: bool) {
        self.send(Message::Metronome(on));
    }

    // ---- what is played ---------------------------------------------------

    /// Makes the audio thread play this from now on. Sounding notes and clips that
    /// are the same in both plans go on.
    ///
    /// A track that is no longer in the plan is forgotten, and
    /// [`poll`](Self::poll) returns its processors.
    pub fn set_plan(&mut self, plan: Plan) {
        let mut plan = Compiled::new(plan, self.output.sample_rate);
        for track in &mut plan.plan.tracks {
            let known = self.know_track(track.key);
            known.is_in_plan = true;
            let a = &mut track.automation;
            let [volume, pan, mute, sends @ ..] = &mut known.curves;
            share_curve(volume, &mut a.volume);
            share_curve(pan, &mut a.pan);
            share_curve(mute, &mut a.mute);
            for (i, old) in sends.iter_mut().enumerate() {
                let Some(send) = track.sends.get(i) else {
                    *old = None;
                    continue;
                };
                if !same_curve(old.as_ref(), send.curve.as_ref()) {
                    share_curve(old, &mut Arc::make_mut(&mut track.sends)[i].curve);
                }
            }
            // A fader edit may rebuild the entire score. Compare it here so
            // the audio thread only needs to check the shared pointer.
            if let (Some(old), Some(score)) = (&known.midi_fx, &mut track.midi_fx)
                && !Arc::ptr_eq(old, score)
                && old == score
            {
                *score = old.clone();
            }
            known.midi_fx.clone_from(&track.midi_fx);
            if track.midi_fx.is_some() {
                if !Arc::ptr_eq(&known.controls, &track.controls)
                    && known.controls == track.controls
                {
                    track.controls = known.controls.clone();
                } else {
                    known.controls.clone_from(&track.controls);
                }
            }
            if same_clips(&known.clips, &track.clips) {
                // The audio thread sees this at a glance, however many there are.
                track.clips = known.clips.clone();
            } else {
                known.clips = track.clips.clone();
            }
            for group in &mut track.prints {
                if let Some(old) = known.prints.iter().find(|p| p.before == group.before)
                    && same_clips(&old.clips, &group.clips)
                {
                    group.clips = old.clips.clone();
                }
            }
            known.prints.clone_from(&track.prints);
        }
        self.bars = plan.plan.bars.clone();
        let gone: Vec<_> = (self.tracks.iter())
            .filter(|(key, track)| track.is_in_plan && plan.place_of(**key).is_none())
            .map(|(key, _)| *key)
            .collect();
        // The outbox only fills when audio has stopped taking messages. Then only
        // the newest plan matters.
        if let Some(Message::Plan(waiting)) = self.outbox.back_mut() {
            *waiting = plan;
        } else {
            self.send(Message::Plan(plan));
        }
        for key in gone {
            self.tracks.remove(&key);
            self.send(Message::RemoveTrack(key));
        }
    }

    /// Creates a track on the audio thread if it does not know it.
    fn know_track(&mut self, key: TrackKey) -> &mut KnownTrack {
        if !self.tracks.contains_key(&key) {
            let meter = Arc::new(PeakMeter::default());
            let track = Track::new(key, self.output.sample_rate, meter.clone());
            let midi_lights = track.midi_lights.clone();
            self.send(Message::AddTrack(track));
            self.tracks.insert(
                key,
                KnownTrack {
                    meter,
                    midi_lights,
                    is_in_plan: false,
                    has_detector_history: false,
                    clips: [].into(),
                    midi_fx: None,
                    controls: [].into(),
                    prints: Vec::new(),
                    curves: Default::default(),
                },
            );
        }
        // Inserted above, if it was not there.
        self.tracks.get_mut(&key).expect("the track is known")
    }

    /// Replaces the processor in a slot of a track: 0 for the instrument, 1 to 8
    /// for the effects behind it. `None` empties the slot. An instrument track
    /// without an instrument is silent; put a [`TestSynth`](crate::TestSynth) there
    /// if you want to hear it.
    ///
    /// The track need not be in the plan yet. The old processor is returned by a
    /// later [`poll`](Self::poll), and so is the new one if there is no such slot.
    pub fn set_processor(
        &mut self,
        track: TrackKey,
        slot: usize,
        processor: Option<Box<dyn AudioProcessor>>,
    ) {
        self.know_track(track);
        if slot == 0 {
            self.send(Message::Instrument(
                track,
                self.shared.live.next(),
                processor,
            ));
        } else {
            self.send(Message::Insert(track, slot, processor));
        }
    }

    /// Passes the sound by an effect, or silences an instrument. It stays loaded.
    /// This belongs to the slot, so a processor that is put there later is bypassed
    /// too.
    pub fn set_bypass(&mut self, track: TrackKey, slot: usize, bypassed: bool) {
        self.know_track(track);
        self.send(Message::Bypass(track, slot, bypassed));
    }

    /// The processor in a slot has got other settings, so what its curves say has to be sent
    /// again, also where they are flat.
    pub fn send_curves_again(&mut self, track: TrackKey, slot: usize) {
        self.know_track(track);
        self.send(Message::Curves(track, slot));
    }

    // ---- playing live -----------------------------------------------------

    /// Routes new strikes to every listed instrument. Releases follow the
    /// original strikes even if selection changes before the next callback.
    pub fn set_live_tracks(&mut self, tracks: &[TrackKey]) {
        self.destinations.change(&self.shared.live, tracks);
        self.send(Message::LiveTracks(self.destinations.clone()));
    }

    pub fn set_live_track(&mut self, track: Option<TrackKey>) {
        self.set_live_tracks(track.as_slice());
    }

    /// A handle for the thread that receives MIDI.
    pub fn live_input(&self) -> LiveInput {
        LiveInput::new(self.shared.live.clone(), self.shared.playhead.clone())
    }

    /// From pressing a key until it is heard, including processors on the
    /// track and buses and the delay that aligns the mix. Zero before audio runs.
    pub fn live_latency(&self) -> Duration {
        Duration::from_nanos(self.shared.live_delay.load(Relaxed))
    }

    /// Only for a real input. No device is opened by these property reads.
    pub fn feedback_risk(&self, input: &AudioInput) -> bool {
        input.reader_is_real()
            && crate::devices::latency::feedback_risk(&input.info().id, &self.output.id)
    }

    /// Connect this input to the mixer once. A replacement retires on the
    /// main thread, like a processor. Dropping the input also stops listening.
    pub fn listen_to(&mut self, input: &mut AudioInput) {
        if let Some(reader) = input.reader.take() {
            self.send(Message::Input(reader));
        }
    }

    /// Select the source before the strip's inserts. `stopped_only` implements
    /// auto input monitoring during ordinary playback.
    pub fn monitor(
        &mut self,
        track: TrackKey,
        source: Option<(&AudioInput, moss_project_model::InputChannels)>,
        stopped_only: bool,
    ) {
        let known = self.know_track(track);
        let history = if source.is_some() && !known.has_detector_history {
            known.has_detector_history = true;
            Some(DelayLine::new())
        } else {
            None
        };
        let selection = source.map(|(input, channels)| crate::devices::monitor::Selection {
            channels,
            stopped_only,
            since: input.monitor.written.load(Relaxed),
        });
        self.send(Message::Monitor(track, selection, history));
    }

    // ---- recording --------------------------------------------------------

    /// Opens an audio input, some 10 to 100 ms, and starts to measure its
    /// levels.
    ///
    /// `device` is a [`DeviceInfo::id`](crate::DeviceInfo::id), or `None` for the
    /// one that is chosen in the system settings. Ask macOS for permission to use
    /// the microphone first: without it, the input is silent.
    pub fn open_input(&self, device: Option<&str>) -> Result<AudioInput, EngineError> {
        if let Driver::Offline { .. } = self.driver {
            // So that no test can record anybody.
            return Err(EngineError::NoInputDevice);
        }
        let (frames, playhead) = (self.wanted_frames, self.shared.playhead.clone());
        input::open(
            device,
            frames,
            playhead,
            self.shared.realtime_denied.clone(),
        )
    }

    /// An input without a device, for tests. The sound comes from
    /// [`OfflineInput::feed`].
    pub fn open_offline_input(
        &self,
        sample_rate: f64,
        channels: u16,
        latency: Duration,
    ) -> (AudioInput, OfflineInput) {
        input::open_offline(sample_rate, channels, latency, self.shared.playhead.clone())
    }

    // ---- the call ---------------------------------------------------------

    /// Where to play what others say in a call, from any thread. It is heard in both
    /// channels of whatever output there is, also while the transport is stopped. It
    /// is in no meter, no recording and no file, and [`set_muted`](Self::set_muted)
    /// silences it too.
    ///
    /// `None` while somebody has it, or if the engine does not run at 48 kHz. Give it
    /// back with [`return_voice_output`](Self::return_voice_output).
    pub fn take_voice_output(&mut self) -> Option<VoiceOut> {
        self.voice.take()
    }

    /// For the next call.
    pub fn return_voice_output(&mut self, voice: VoiceOut) {
        self.voice = Some(voice);
    }

    // ---- status -----------------------------------------------------------

    /// Replace the local monitor sound. Offline renders never receive it.
    pub fn preview(&mut self, player: Option<Box<dyn AudioProcessor>>) {
        self.send(Message::Preview(player));
    }

    fn send(&mut self, message: Message) {
        self.outbox.push_back(message);
        self.flush();
    }

    fn flush(&mut self) {
        while let Some(message) = self.outbox.pop_front() {
            if let Err(PushError::Full(message)) = self.to_audio.push(message) {
                self.outbox.push_front(message);
                break;
            }
        }
    }

    /// Sends what is still queued, moves to another output if the old one is gone,
    /// and returns processors that were replaced. Call it some 10 to 100 times a
    /// second.
    ///
    /// The engine does not know what dropping the processors does, so that is up
    /// to the caller.
    #[must_use = "the processors are dropped otherwise"]
    pub fn poll(&mut self) -> Vec<Box<dyn AudioProcessor>> {
        self.flush();
        // Elsewhere, cpal moves the stream itself.
        let has_moved = cfg!(target_os = "macos")
            && self.shared.device_changed.swap(false, Relaxed)
            && output::default_id().as_deref() != Some(&self.output.id);
        if self.shared.failed.swap(false, Relaxed) || has_moved {
            self.send(Message::ResetInput);
            self.close_output();
            self.open_output();
        }
        if let Driver::None(renderer) = &mut self.driver {
            // Nobody else does, and plugins have to come back all the same.
            renderer.receive();
            renderer.dismiss_tracks(true);
            if Instant::now() >= self.retry_at {
                self.open_output();
            }
        }
        // On a Mac, this is a change since the stream was opened, and the next call sees to it.
        if !cfg!(target_os = "macos")
            && self.shared.device_changed.swap(false, Relaxed)
            && let Driver::Device { stream, .. } = &self.driver
        {
            output::follow_default(stream, &mut self.output, &self.shared);
            self.send(Message::ResetInput);
        }
        // It is never quite the same twice, and nobody needs to know that.
        if let Some(after) = self.shared.heard_after()
            && after.abs_diff(self.output.latency) > Duration::from_millis(1)
        {
            self.output.latency = after;
        }
        let mut retired = Vec::new();
        while let Ok(garbage) = self.garbage.pop() {
            retired.extend(garbage.into_processors());
        }
        retired
    }

    /// Nanoseconds on the clock of the audio thread.
    fn now(&self) -> u64 {
        match &self.driver {
            Driver::Offline { frames, .. } => nanos_of(*frames, self.output.sample_rate),
            _ => now_nanos(),
        }
    }

    /// The time now, on the clock of [`LiveInput::push`]. For an offline engine it
    /// is the time that it has rendered, otherwise use
    /// [`host_time`](crate::host_time).
    pub fn host_time(&self) -> u64 {
        host_time_from_nanos(self.now())
    }

    /// The position being heard right now, in ticks. After a seek it is the
    /// destination, until that is heard, so that two quick steps add up. Negative
    /// during a count-in before the first bar.
    pub fn playhead(&self) -> f64 {
        self.playhead_and_pass().0
    }

    /// The playhead and its cycle pass, read together even at a jump.
    pub fn playhead_and_pass(&self) -> (f64, u32) {
        let now = self.now();
        let mut pass = 0;
        if let Some(anchor) = self.shared.playhead.anchor_at(now) {
            let heard = anchor.heard_at(now);
            let is_here = heard.seeks == self.seeks;
            // A seek goes on in the same pass. A new start counts from 0, also while what
            // was played before the stop is still heard.
            if heard.playing && (is_here || heard.seeks >= self.stopped_before) {
                pass = heard.pass;
            }
            if is_here {
                self.last_playhead.set(heard.tick);
                return (heard.tick, pass);
            }
        }
        if self.seeks > 0 {
            self.last_playhead.set(self.sought as f64);
        }
        (self.last_playhead.get(), pass)
    }

    /// What was heard at a moment in the past few seconds, see
    /// [`LiveInput::heard_at`].
    pub fn heard_at(&self, host_time: u64) -> Option<Heard> {
        self.shared.playhead.at(nanos_from_host(host_time))
    }

    pub fn take_meters(&self) -> Meters {
        let take = |bits: &AtomicU32| f32::from_bits(bits.swap(0, Relaxed));
        Meters {
            levels: self.shared.meter.take(),
            load: take(&self.shared.load),
            underruns: self.shared.underruns.load(Relaxed),
        }
    }

    /// Highest level of each channel of a track since the last call, after its
    /// fader.
    pub fn take_track_levels(&self, track: TrackKey) -> [f32; 2] {
        (self.tracks.get(&track)).map_or([0.0; 2], |track| track.meter.take())
    }

    /// What the MIDI effects of a track do just now.
    pub fn midi_lights(&self, track: TrackKey) -> Option<&moss_project_model::MidiLights> {
        Some(&*self.tracks.get(&track)?.midi_lights)
    }

    /// By how many samples everything is heard later because of the plugins.
    /// Already in all positions that the engine reports.
    pub fn plugin_latency(&self) -> u32 {
        self.shared.plugin_latency.load(Relaxed)
    }
}

fn nanos_of(frames: u64, sample_rate: f64) -> u64 {
    (frames as f64 / sample_rate * 1e9) as u64
}

impl Drop for Engine {
    /// Takes the renderer back from the audio thread, so that the processors in it
    /// are dropped here.
    fn drop(&mut self) {
        self.close_output();
    }
}

#[cfg(test)]
impl Engine {
    /// Invents a latency of the output for an engine without one.
    pub(crate) fn set_output_latency(&self, nanos: u64) {
        (self.shared.latency_after_timestamp).store(nanos, Relaxed);
    }
}

#[cfg(test)]
mod tests;
