//! Local listening choices. No editor operations, including when following
//! another person's transport.

use super::*;
use crate::{InputMonitoring, Notice, Offer, Session};

const SPEAKERS: &str = "Monitoring is muted because the Mac’s microphone can feed back through its speakers. Connect headphones or use an audio interface.";

#[derive(Default)]
pub(super) struct Monitoring {
    explicit: BTreeSet<TrackId>,
    routed: BTreeMap<TrackId, (InputChannels, bool)>,
    risk: bool,
    checked: Option<Instant>,
    /// The user was told that it is too loud.
    tripped: bool,
    /// What the user knows to be missing on a track that is heard live.
    told: BTreeMap<TrackId, Vec<String>>,
}

const TOO_LOUD: &str = "Input monitoring was muted after a second at full level. Turn down the gain, then switch I or R of the track off and on again.";

impl Session {
    /// The I button. It works independently of record enable.
    pub fn set_monitoring(&mut self, track: TrackId, on: bool) -> Result<(), SessionError> {
        if self.core.track_kind(track) != Some(TrackKind::Audio) {
            return Err(SessionError::say(
                "Select an audio track to monitor its input.",
            ));
        }
        if on {
            self.core.editor.check_not_frozen([track])?;
        }
        // An agent can ask for what is so already. That lets no input through again that was
        // too loud.
        if self.recording.explicit(track) != on {
            self.recording.listen_again();
            if on {
                self.recording.remind_of_lost(&mut self.core);
                self.recording.monitor.explicit.insert(track);
            } else {
                self.recording.monitor.explicit.remove(&track);
            }
        }
        self.core.changed.tracks = true;
        self.recording.track_changed(&mut self.core);
        Ok(())
    }

    pub fn set_software_monitoring(&mut self, on: bool) {
        self.core.preferences.software_monitoring = on;
        self.recording.route(&mut self.core);
        self.core.changed.tracks = true;
    }

    pub fn set_auto_input_monitoring(&mut self, on: bool) {
        self.core.preferences.auto_input_monitoring = on;
        self.recording.route(&mut self.core);
        self.core.changed.tracks = true;
    }

    pub fn monitor_anyway(&mut self) {
        if self.recording.monitor.risk {
            self.core.profile.monitor_anyway.set(true);
            self.recording.route(&mut self.core);
        }
    }

    pub fn monitoring_blocked(&self) -> bool {
        self.recording.monitor.risk && !self.core.profile.monitor_anyway.get()
    }

    /// Includes the device buffers and the listening queue. Before the
    /// first callback, estimate using the chosen buffer size.
    pub fn roundtrip_latency(&self) -> Duration {
        let p = self.preferences();
        let frames = p.buffer_frames;
        let measured = self
            .recording
            .input
            .as_ref()
            .and_then(AudioInput::monitoring_delay);
        let input = measured.unwrap_or_else(|| {
            let buffer = Duration::from_secs_f64(f64::from(frames) / SAMPLE_RATE);
            let capture = if self.core.is_offline || self.recording.input_is_fed {
                buffer
            } else {
                moss_audio_engine::input_delay(p.input.as_deref(), frames).unwrap_or(buffer)
            };
            capture + buffer + Duration::from_micros(1500)
        });
        self.output().latency + input
    }
}

impl Recording {
    pub fn tidy_monitors(&mut self, core: &Core) -> bool {
        let old = self.monitor.explicit.len();
        self.monitor
            .explicit
            .retain(|&t| core.track_kind(t) == Some(TrackKind::Audio));
        self.monitor.explicit.len() != old
    }

    pub(super) fn has_input_tracks(&self, core: &Core) -> bool {
        // A received edit can remove a track before the tick clears its local controls.
        self.monitor
            .explicit
            .iter()
            .chain(&core.mix.armed)
            .any(|&track| core.track_kind(track) == Some(TrackKind::Audio))
    }

    pub(super) fn missing_monitored(&self, core: &Core) -> Option<SessionError> {
        self.missing_channel(core, &self.monitor.explicit)
    }

    /// Somebody has done something about the level, also during a recording. If it was
    /// not enough, it takes another second.
    pub(super) fn listen_again(&mut self) {
        if let Some(input) = &self.input {
            input.reset_monitoring_guard();
        }
    }

    /// Whoever starts a recording should know why nothing is heard.
    pub(super) fn remind_of_overload(&mut self) {
        self.monitor.tripped = false;
    }

    /// Effects of somebody else are on their computer. One has to be told once, when
    /// one begins to hear oneself without them.
    pub(super) fn tell_what_is_missing(&mut self, core: &mut Core) {
        let routed = &self.monitor.routed;
        self.monitor
            .told
            .retain(|track, _| routed.contains_key(track));
        let heard = (self.monitor.routed.keys().copied())
            .filter(|track| self.monitoring(core, *track) == InputMonitoring::Input);
        for track in heard.collect::<Vec<_>>() {
            let me = core.editor.me();
            let names: Vec<_> = (core.editor.project().slots(track).iter())
                .filter(|slot| !slot.bypassed && slot.owner.is_some_and(|owner| owner != me))
                .map(|slot| slot.device.name().to_owned())
                .collect();
            let told = self.monitor.told.entry(track).or_default();
            if names == *told {
                continue;
            }
            if !names.is_empty() {
                core.notice(format!(
                    "You monitor this input without {}. Only recorded regions can use another person’s plug-ins.",
                    names.join(", ")
                ));
            }
            *told = names;
        }
    }

    pub(super) fn forget_routes(&mut self) {
        self.monitor.routed.clear();
    }

    pub fn explicit(&self, track: TrackId) -> bool {
        self.monitor.explicit.contains(&track)
    }

    /// Whether the input is heard instead of the regions, also during playback.
    pub fn replaces_regions(&self, track: TrackId) -> bool {
        let route = self.monitor.routed.get(&track);
        route.is_some_and(|(_, automatic)| !automatic)
    }

    fn wanted(&self, core: &Core, track: TrackId) -> bool {
        self.explicit(track)
            || (core.preferences.software_monitoring
                && (core.mix.armed.contains(&track) || core.mix.recorded.contains(&track)))
    }

    fn automatic(&self, core: &Core, track: TrackId) -> bool {
        core.preferences.auto_input_monitoring
            && !self.explicit(track)
            && (core.mix.punch.is_some() || !core.mix.recorded.contains(&track))
    }

    pub fn monitoring(&self, core: &Core, track: TrackId) -> InputMonitoring {
        if !self.wanted(core, track) {
            return if core.mix.armed.contains(&track) {
                InputMonitoring::SoftwareOff
            } else {
                InputMonitoring::Off
            };
        }
        let is_playing = core.transport.playing || core.playing_from_rest();
        if self.automatic(core, track) && is_playing && !core.mix.recorded.contains(&track) {
            return InputMonitoring::Playback;
        }
        let Some(input) = self.input.as_ref().filter(|i| i.is_connected()) else {
            return InputMonitoring::Disconnected;
        };
        if !valid(core.input_of(track), input) {
            return InputMonitoring::MissingChannel;
        }
        if input.monitoring_tripped() {
            return InputMonitoring::Overload;
        }
        if self.monitor.risk && !core.profile.monitor_anyway.get() {
            return InputMonitoring::Speakers;
        }
        InputMonitoring::Input
    }

    pub(super) fn check_monitor(&mut self, core: &mut Core) {
        let Some(input) = &self.input else { return };
        if input.monitoring_tripped() != self.monitor.tripped
            || input.output_changed()
            || (self.monitor.risk && core.profile.monitor_anyway.get())
            || (!self.input_is_fed
                && self
                    .monitor
                    .checked
                    .is_none_or(|last| last.elapsed() >= Duration::from_millis(100)))
        {
            self.route(core);
        }
    }

    pub(super) fn route(&mut self, core: &mut Core) {
        let risk = self
            .input
            .as_ref()
            .is_some_and(|input| input.is_connected() && core.engine.feedback_risk(input));
        self.route_with_risk(core, risk);
    }

    fn route_with_risk(&mut self, core: &mut Core, risk: bool) {
        let wanted: BTreeSet<_> = self
            .monitor
            .explicit
            .iter()
            .chain(&core.mix.armed)
            .chain(&core.mix.recorded)
            .copied()
            .filter(|&t| self.wanted(core, t))
            .collect();
        let input = self.input.as_ref().filter(|i| i.is_connected());
        let risk = !wanted.is_empty() && !core.profile.monitor_anyway.get() && risk;
        self.monitor.checked = Some(Instant::now());
        if risk && !self.monitor.risk {
            core.notice(Notice::offering(SPEAKERS, Offer::MonitorAnyway));
        }
        self.monitor.risk = risk;
        if wanted.is_empty()
            && let Some(input) = input
        {
            input.reset_monitoring_guard();
        }
        let tripped = input.is_some_and(AudioInput::monitoring_tripped);
        if tripped && !self.monitor.tripped {
            core.notice(TOO_LOUD);
        }
        self.monitor.tripped = tripped;
        let mut routes = BTreeMap::new();
        if let Some(input) = input.filter(|_| !risk && !tripped) {
            for track in wanted {
                let channels = core.input_of(track);
                if valid(channels, input) {
                    routes.insert(track, (channels, self.automatic(core, track)));
                }
            }
        }
        for &track in self.monitor.routed.keys() {
            if !routes.contains_key(&track) {
                core.engine.monitor(key_of(track), None, false);
            }
        }
        for (&track, &(channels, auto)) in &routes {
            if self.monitor.routed.get(&track) != Some(&(channels, auto)) {
                core.engine
                    .monitor(key_of(track), input.map(|i| (i, channels)), auto);
            }
        }
        if routes != self.monitor.routed || core.mix.listening.len() != routes.len() {
            core.changed.tracks = true;
            core.mix.is_new |= !core.mix.recorded.is_empty();
            core.mix.listening = routes.keys().copied().collect();
            self.monitor.routed = routes;
        }
        if let Some(input) = input {
            input.output_checked();
        }
    }
}

fn valid(channels: InputChannels, input: &AudioInput) -> bool {
    u32::from(channels.first) + u32::from(channels.count()) <= u32::from(input.info().channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::{Rig, peak};
    use InputMonitoring::*;

    fn voice_track() -> (Rig, TrackId) {
        let mut rig = Rig::new("Ana");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        (rig, track)
    }

    fn setup() -> (Rig, TrackId, OfflineInput) {
        let (mut rig, track) = voice_track();
        let mic = rig.use_offline_input(1);
        rig.tick();
        (rig, track, mic)
    }

    fn listen(rig: &mut Rig, mic: &mut OfflineInput, value: f32, blocks: usize) -> f32 {
        let mut last = 0.;
        for _ in 0..blocks {
            rig.tick();
            mic.feed(&[value; 256], rig.host_time());
            last = peak(&rig.advance(Duration::from_millis(5)));
        }
        last
    }

    #[test]
    fn automatic_input_follows_transport_and_i_overrides_it() {
        let (mut rig, track, mut mic) = setup();
        let mode = |s: &Session| s.track_state(track).input_monitoring;
        assert_eq!(mode(&rig), Off);
        assert!(rig.set_monitoring(TrackId::OUTPUT, true).is_err());
        let edits = rig.history().len();
        rig.arm_track(track, true);
        assert_eq!(mode(&rig), Input);
        assert!(listen(&mut rig, &mut mic, 0.3, 8) > 0.1);
        rig.play();
        assert_eq!(mode(&rig), Playback);
        assert_eq!(listen(&mut rig, &mut mic, 0.3, 8), 0.);
        rig.set_auto_input_monitoring(false);
        assert!(listen(&mut rig, &mut mic, 0.3, 8) > 0.1);
        rig.set_software_monitoring(false);
        assert_eq!(mode(&rig), SoftwareOff);
        assert_eq!(listen(&mut rig, &mut mic, 0.3, 8), 0.);
        rig.set_monitoring(track, true).unwrap();
        rig.disarm_tracks();
        assert_eq!(mode(&rig), Input);
        assert!(listen(&mut rig, &mut mic, 0.3, 8) > 0.1);
        assert_eq!(rig.history().len(), edits);
        rig.arm_track(track, true);
        rig.set_auto_input_monitoring(true);
        rig.set_software_monitoring(true);
        rig.set_monitoring(track, false).unwrap();
        rig.record().unwrap();
        assert_eq!(mode(&rig), Input);
        assert!(listen(&mut rig, &mut mic, 0.3, 10) > 0.1);
        rig.record().unwrap();
        assert_eq!(mode(&rig), Playback);
        rig.stop();
        assert_eq!(mode(&rig), Input);
        mic.disconnect();
        assert_eq!(mode(&rig), Disconnected);
        assert_eq!(listen(&mut rig, &mut mic, 0.3, 10), 0.);
    }

    /// The lost input comes back with this rate and so many channels, or it is still away.
    fn come_back(rig: &mut Rig, id: &str, back: Option<(f64, u16)>) -> Option<OfflineInput> {
        let mut new = None;
        let session = &mut **rig;
        let came = session
            .recording
            .bring_back(&mut session.core, |core, wanted| {
                assert_eq!(wanted, id);
                let (rate, channels) = back?;
                let (input, feed) = core
                    .engine
                    .open_offline_input(rate, channels, Duration::ZERO);
                new = Some(feed);
                Some(input)
            });
        assert_eq!(came, back.is_some());
        new
    }

    #[test]
    fn an_input_that_comes_back_is_heard_again_and_no_other_takes_its_place() {
        let (mut rig, track, mut mic) = setup();
        rig.set_monitoring(track, true).unwrap();
        assert!(listen(&mut rig, &mut mic, 0.3, 8) > 0.1);
        let id = rig.recording.input.as_ref().unwrap().info().id.clone();
        mic.disconnect();
        rig.tick();
        let told = |rig: &Rig| {
            let is_it = |text: &&String| text.contains("was disconnected");
            rig.notices().iter().filter(is_it).count()
        };
        assert_eq!(told(&rig), 1);
        assert_eq!(rig.track_state(track).input_monitoring, Disconnected);
        // An agent asks for what is so already.
        rig.set_monitoring(track, true).unwrap();
        assert!(come_back(&mut rig, &id, None).is_none());
        assert_eq!(rig.track_state(track).input_monitoring, Disconnected);
        let mut mic = come_back(&mut rig, &id, Some((44_100., 1))).unwrap();
        assert_eq!(rig.track_state(track).input_monitoring, Input);
        assert!(listen(&mut rig, &mut mic, 0.3, 12) > 0.1);
        assert_eq!(told(&rig), 1);
    }

    /// The settings go on showing Stop Test. A device can also be lost for a moment only, each
    /// time that its sample rate changes. At a high one, an interface can have fewer inputs.
    #[test]
    fn an_input_test_goes_on_each_time_that_the_input_comes_back() {
        let (mut rig, _, mut mic) = setup();
        assert_eq!(rig.tested_input(), None);
        rig.test_input(true).unwrap();
        let id = rig.recording.input.as_ref().unwrap().info().id.clone();
        let mut before = rig.tested_input().unwrap().stream;
        for (rate, channels, level) in [(44_100., 2, 0.3), (96_000., 1, 0.6)] {
            mic.disconnect();
            rig.tick();
            assert_eq!(rig.tested_input(), Some(TestedInput::default()));
            // So the next ticks look for it.
            assert!(rig.recording.needs_input(&rig.core));
            mic = come_back(&mut rig, &id, Some((rate, channels))).unwrap();
            mic.feed(&[level; 256], rig.host_time());
            rig.tick();
            assert_eq!(rig.input_levels(), vec![level; channels.into()]);
            let tested = rig.tested_input().unwrap();
            assert_eq!(tested.buffers, 1);
            assert_ne!(tested.stream, before);
            before = tested.stream;
        }
        rig.test_input(false).unwrap();
        assert_eq!(rig.tested_input(), None);
        assert!(!rig.recording.needs_input(&rig.core));
    }

    /// By the next look, the input can have delivered as much as before it was closed.
    #[test]
    fn another_buffer_size_begins_another_stream_of_a_tested_input() {
        let (mut rig, _, mut mic) = setup();
        rig.test_input(true).unwrap();
        mic.feed(&[0.3; 256], rig.host_time());
        let before = rig.tested_input().unwrap();
        // From here on as with a device.
        rig.core.is_offline = false;
        rig.recording.input_is_fed = false;
        let session = &mut *rig;
        let closed = (session.recording).close_for_new_size(&mut session.core);
        let id = closed.unwrap();
        assert_eq!(rig.tested_input(), Some(TestedInput::default()));
        let mut mic = come_back(&mut rig, &id, Some((48_000., 1))).unwrap();
        mic.feed(&[0.3; 256], rig.host_time());
        let after = rig.tested_input().unwrap();
        assert_eq!(after.buffers, before.buffers);
        assert_ne!(after.stream, before.stream);
    }

    #[test]
    fn a_track_keeps_its_input_while_the_device_has_fewer() {
        let (mut rig, track, _) = setup();
        let mut mic = rig.use_offline_input(4);
        let third = InputChannels {
            first: 2,
            stereo: false,
        };
        rig.set_track_input(track, third).unwrap();
        rig.arm_track(track, true);
        let id = rig.recording.input.as_ref().unwrap().info().id.clone();
        for (channels, state) in [(2, MissingChannel), (4, Input)] {
            mic.disconnect();
            rig.tick();
            mic = come_back(&mut rig, &id, Some((96_000., channels))).unwrap();
            assert_eq!(rig.track_input(track), third);
            assert_eq!(rig.track_state(track).input_monitoring, state);
            let said = rig.record().err().map(|error| error.to_string());
            let missing = "“Voice” records from input 3, and the device has only 2 inputs. Choose \
                           another input in its channel strip.";
            assert_eq!(said.as_deref(), (channels == 2).then_some(missing));
        }
        assert!(rig.transport().recording);
    }

    fn first_input_open_fails(
        id: Option<&str>,
        explicit: bool,
        error: EngineError,
    ) -> (Rig, TrackId) {
        let (mut rig, track) = voice_track();
        let preferences = Preferences {
            input: id.map(str::to_owned),
            ..rig.preferences().clone()
        };
        rig.set_preferences(preferences).unwrap();
        if explicit {
            rig.set_monitoring(track, true).unwrap();
        } else {
            rig.arm_track(track, true);
        }
        let session = &mut *rig;
        let error = SessionError::from(error);
        let said = error.to_string();
        let result = session
            .recording
            .fit_input_with(&mut session.core, |_| Err(error));
        assert_eq!(result.unwrap_err().to_string(), said);
        assert_eq!(rig.track_state(track).input_monitoring, Disconnected);
        (rig, track)
    }

    fn poll_input(rig: &mut Rig, find: impl FnOnce(&Core, &str) -> Option<AudioInput>) {
        let session = &mut **rig;
        if let Some(lost) = &mut session.recording.lost {
            lost.looked = Instant::now() - LOOK_AGAIN;
        }
        session.recording.look_at_input(&mut session.core, find);
    }

    #[test]
    fn an_input_missing_at_first_is_heard_when_it_arrives() {
        for explicit in [true, false] {
            let (mut rig, track) =
                first_input_open_fails(Some("Interface"), explicit, EngineError::NotConnected);
            poll_input(&mut rig, |_, id| {
                assert_eq!(id, "Interface");
                None
            });
            assert_eq!(rig.track_state(track).input_monitoring, Disconnected);

            let mut mic = None;
            poll_input(&mut rig, |core, id| {
                assert_eq!(id, "Interface");
                let (input, feed) = core
                    .engine
                    .open_offline_input(SAMPLE_RATE, 1, Duration::ZERO);
                mic = Some(feed);
                Some(input)
            });
            assert_eq!(rig.track_state(track).input_monitoring, Input);
            assert!(listen(&mut rig, &mut mic.unwrap(), 0.3, 12) > 0.1);
        }
    }

    #[test]
    fn an_input_missing_at_first_waits_without_a_monitoring_track() {
        let (mut rig, track) =
            first_input_open_fails(Some("Interface"), true, EngineError::NotConnected);
        rig.set_monitoring(track, false).unwrap();
        poll_input(&mut rig, |_, _| panic!("nothing needs the input"));
        assert_eq!(rig.track_state(track).input_monitoring, Off);
        assert_eq!(rig.recording.lost.as_ref().unwrap().id, "Interface");
    }

    #[test]
    fn a_deleted_track_cannot_reopen_a_missing_input() {
        for explicit in [true, false] {
            let (mut rig, track) =
                first_input_open_fails(Some("Interface"), explicit, EngineError::NotConnected);
            rig.edit(|e| e.delete_tracks(&[track])).unwrap();
            // The retry runs before the next tick clears the local track controls.
            assert_eq!(rig.recording.explicit(track), explicit);
            assert_eq!(rig.core.mix.armed.contains(&track), !explicit);
            poll_input(&mut rig, |_, _| {
                panic!("the track that needed the input is gone")
            });
            assert_eq!(rig.recording.lost.as_ref().unwrap().id, "Interface");
        }
    }

    #[test]
    fn other_input_open_errors_do_not_start_a_retry() {
        for (id, error) in [
            (Some("Interface"), EngineError::Unresponsive),
            (None, EngineError::NoInputDevice),
            (None, EngineError::NotConnected),
        ] {
            let (mut rig, _) = first_input_open_fails(id, true, error);
            poll_input(&mut rig, |_, _| {
                panic!("there is no chosen input to reopen")
            });
            assert!(rig.recording.lost.is_none());
        }
    }

    /// Nobody may be recorded from a microphone that they did not choose. This engine opens
    /// none. A real one would open what the system uses now that the interface is gone.
    #[test]
    fn record_opens_no_other_input_for_a_lost_one() {
        let (mut rig, track, mut mic) = setup();
        rig.arm_track(track, true);
        mic.disconnect();
        rig.tick();
        assert!(rig.recording.lost.is_some());
        let record = rig.record();
        let test = rig.test_input(true);
        let session = &mut *rig;
        let call =
            (session.recording).set_talking(&mut session.core, Some(InputChannels::default()));
        for (what, result) in [("R", record), ("Test Input", test), ("a call", call)] {
            let said = result.unwrap_err().to_string();
            assert!(said.contains("disconnected"), "{what}: {said}");
        }
        assert!(!rig.transport().recording);
        assert!(rig.recording.lost.is_some());
    }

    fn open_call_input(rig: &mut Rig, channels: u16) -> (OfflineInput, VoiceIn) {
        let session = &mut **rig;
        let (input, feed) =
            session
                .core
                .engine
                .open_offline_input(SAMPLE_RATE, channels, Duration::ZERO);
        session
            .recording
            .set_talking_with(&mut session.core, Some(InputChannels::default()), |_| {
                Ok(input)
            })
            .unwrap();
        let voice = session.recording.take_voice().unwrap();
        (feed, voice)
    }

    fn a_call_with_another_microphone() -> (Rig, TrackId, OfflineInput, VoiceIn) {
        let (mut rig, track, mut mic) = setup();
        mic.disconnect();
        rig.tick();
        // The two simulated devices would otherwise both report the empty offline ID.
        rig.recording.lost.as_mut().unwrap().id = "Interface".into();
        let (feed, voice) = open_call_input(&mut rig, 2);
        (rig, track, feed, voice)
    }

    #[test]
    fn tracks_cannot_use_the_calls_replacement_microphone() {
        let (mut rig, track, mut mic, mut voice) = a_call_with_another_microphone();
        rig.arm_track(track, true);
        rig.tick();
        assert_eq!(rig.record().unwrap_err().to_string(), DISCONNECTED);
        assert!(!rig.transport().recording);
        assert!(rig.notices().iter().any(|text| text == DISCONNECTED));
        assert_eq!(rig.track_state(track).input_monitoring, Disconnected);
        rig.disarm_tracks();
        rig.set_monitoring(track, true).unwrap();
        assert_eq!(rig.track_state(track).input_monitoring, Disconnected);
        assert_eq!(rig.test_input(true).unwrap_err().to_string(), DISCONNECTED);
        assert_eq!(rig.input_channels(), 0);

        let mut sent = Vec::new();
        for _ in 0..8 {
            mic.feed(&[0.3; 512], rig.host_time());
            assert_eq!(peak(&rig.advance(Duration::from_millis(5))), 0.);
            voice.read(&mut sent);
        }
        assert!(peak(&sent) > 0.1);
        rig.tick();
        assert!(rig.input_levels().is_empty());
    }

    #[test]
    fn the_chosen_input_can_return_while_the_call_uses_another() {
        let (mut rig, track, _mic, voice) = a_call_with_another_microphone();
        rig.set_monitoring(track, true).unwrap();
        let mut returned = come_back(&mut rig, "Interface", Some((SAMPLE_RATE, 1))).unwrap();
        let session = &mut *rig;
        assert!(voice.is_connected());
        assert!(session.recording.take_voice().is_none());
        assert_eq!(session.track_state(track).input_monitoring, Input);
        let second = InputChannels {
            first: 1,
            stereo: false,
        };
        session
            .recording
            .set_talking(&mut session.core, Some(second))
            .unwrap();
        let second = session.recording.take_voice().unwrap();
        session
            .recording
            .set_talking(&mut session.core, None)
            .unwrap();
        assert!(!voice.is_connected());
        assert!(!second.is_connected());
        assert!(listen(&mut rig, &mut returned, 0.3, 8) > 0.1);
    }

    #[test]
    fn losing_the_call_microphone_does_not_replace_the_chosen_input_id() {
        let (mut rig, track, mut mic, voice) = a_call_with_another_microphone();
        mic.disconnect();
        rig.tick();
        assert!(!voice.is_connected());
        let session = &mut *rig;
        session
            .recording
            .set_talking(&mut session.core, None)
            .unwrap();
        assert_eq!(session.recording.lost.as_ref().unwrap().id, "Interface");
        rig.arm_track(track, true);
        assert_eq!(rig.record().unwrap_err().to_string(), DISCONNECTED);
    }

    #[test]
    fn another_buffer_size_closes_the_calls_separate_input_before_the_output_opens() {
        let (mut rig, _, _mic, voice) = a_call_with_another_microphone();
        // Follow the device settings path with the offline engine.
        rig.core.is_offline = false;
        rig.recording.input_is_fed = false;
        let new = Preferences {
            buffer_frames: 32,
            ..rig.preferences().clone()
        };
        let mut opened = false;
        rig.change_preferences(new, |_, _, restoring| {
            assert!(!restoring);
            assert!(!voice.is_connected());
            opened = true;
            Ok(())
        })
        .unwrap();
        assert!(opened);
        assert!(rig.recording.input.is_none());
        assert_eq!(rig.recording.lost.as_ref().unwrap().id, "Interface");
    }

    #[test]
    fn an_input_lost_just_before_fitting_is_still_remembered() {
        let (mut rig, track, mut mic) = setup();
        rig.arm_track(track, true);
        mic.disconnect();
        let session = &mut *rig;
        let result = session.recording.fit_input(&mut session.core);
        assert_eq!(result.unwrap_err().to_string(), DISCONNECTED);
        assert!(session.recording.lost.is_some());
    }

    #[test]
    fn two_inputs_without_ids_are_treated_as_different_devices() {
        let (mut rig, track, mut mic) = setup();
        mic.disconnect();
        rig.tick();
        let (_replacement, voice) = open_call_input(&mut rig, 1);
        rig.arm_track(track, true);
        assert_eq!(rig.record().unwrap_err().to_string(), DISCONNECTED);
        assert!(voice.is_connected());
    }

    #[test]
    fn closing_an_input_before_the_next_tick_remembers_its_loss() {
        for what in ["Input Test", "a call"] {
            let (mut rig, track, mut mic) = setup();
            let session = &mut *rig;
            if what == "a call" {
                session
                    .recording
                    .set_talking(&mut session.core, Some(InputChannels::default()))
                    .unwrap();
            } else {
                session.test_input(true).unwrap();
            }
            // Close unused inputs as on a sound card. The engine itself is still offline.
            session.core.is_offline = false;
            session.recording.input_is_fed = false;
            mic.disconnect();
            if what == "a call" {
                session
                    .recording
                    .set_talking(&mut session.core, None)
                    .unwrap();
            } else {
                session.test_input(false).unwrap();
            }
            session.core.is_offline = true;
            session.recording.input_is_fed = true;
            rig.arm_track(track, true);
            assert_eq!(
                rig.record().unwrap_err().to_string(),
                DISCONNECTED,
                "{what}"
            );
        }
    }

    /// Whoever presses R on another track that is selected arms that one, too.
    #[test]
    fn only_the_settings_take_another_input_for_a_lost_one() {
        let (mut rig, track, mut mic) = setup();
        let other = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Guitar", None))
            .unwrap();
        rig.arm_track(track, true);
        mic.disconnect();
        rig.tick();
        let mut told = 1;
        let mut check = |rig: &mut Rig, what: &str| {
            rig.tick();
            told += 1;
            let notices = rig.notices();
            let count = notices.iter().filter(|text| **text == DISCONNECTED);
            assert_eq!(count.count(), told, "{what}: {notices:?}");
            assert!(rig.recording.lost.is_some(), "{what}");
        };
        rig.arm_track(other, true);
        check(&mut rig, "a second track");
        rig.disarm_tracks();
        rig.arm_track(other, true);
        check(&mut rig, "R off and on");
        assert_eq!(rig.record().unwrap_err().to_string(), DISCONNECTED);
        rig.disarm_tracks();
        rig.set_monitoring(track, true).unwrap();
        check(&mut rig, "I");
        let chosen = Preferences {
            input: Some("Moss: the built-in one".into()),
            ..rig.preferences().clone()
        };
        // As with a device. It cannot be opened, so the old choice stays.
        rig.core.is_offline = false;
        rig.recording.input_is_fed = false;
        if HAS_INPUTS {
            assert!(rig.set_preferences(chosen.clone()).is_err());
            assert!(rig.recording.lost.is_some());
        }
        // Nothing needs an input any more, so none is opened yet.
        rig.set_monitoring(track, false).unwrap();
        rig.set_preferences(chosen).unwrap();
        assert!(rig.recording.lost.is_none());
    }

    /// Settings shows "System Setting" as chosen, and that can be another input by now.
    #[test]
    fn the_same_choice_in_the_settings_ends_the_wait_for_a_lost_input() {
        let (mut rig, track, mut mic) = setup();
        rig.arm_track(track, true);
        mic.disconnect();
        rig.tick();
        // As with a device. If none can be opened, the lost one is still the only one.
        rig.core.is_offline = false;
        rig.recording.input_is_fed = false;
        if HAS_INPUTS {
            assert!(rig.choose_input_again().is_err());
            assert!(rig.recording.lost.is_some());
        }
        rig.disarm_tracks();
        rig.choose_input_again().unwrap();
        assert!(rig.recording.lost.is_none());
    }

    /// What it shows must be what the next recording uses.
    #[test]
    fn an_input_test_opens_no_other_input_for_a_lost_one() {
        let (mut rig, track, mut mic) = setup();
        rig.arm_track(track, true);
        mic.disconnect();
        rig.tick();
        rig.disarm_tracks();
        let said = rig.test_input(true).unwrap_err().to_string();
        assert_eq!(said, DISCONNECTED);
        assert!(rig.recording.lost.is_some());
    }

    /// The click comes before the tick that would find out.
    #[test]
    fn an_input_that_has_just_gone_is_not_replaced_either() {
        for what in ["Test Input", "a call"] {
            let (mut rig, track, mut mic) = setup();
            rig.arm_track(track, true);
            mic.disconnect();
            let session = &mut *rig;
            let result = match what {
                "a call" => (session.recording)
                    .set_talking(&mut session.core, Some(InputChannels::default())),
                _ => session.test_input(true),
            };
            assert_eq!(result.unwrap_err().to_string(), DISCONNECTED, "{what}");
            assert!(rig.recording.lost.is_some(), "{what}");
        }
    }

    /// The call can open a microphone while the test keeps waiting for its device.
    #[test]
    fn an_input_test_that_waits_does_not_keep_a_call_from_another_input() {
        let (mut rig, _, mut mic) = setup();
        rig.test_input(true).unwrap();
        mic.disconnect();
        rig.tick();
        rig.core.preferences.input = Some("Moss: the built-in one".into());
        let session = &mut *rig;
        let call =
            (session.recording).set_talking(&mut session.core, Some(InputChannels::default()));
        assert_ne!(call.unwrap_err().to_string(), DISCONNECTED);
        assert_eq!(rig.tested_input(), Some(TestedInput::default()));

        rig.core.preferences.input = None;
        let (mut replacement, voice) = open_call_input(&mut rig, 1);
        replacement.feed(&[0.5; 256], rig.host_time());
        rig.tick();
        assert!(voice.is_connected());
        assert_eq!(rig.tested_input(), Some(TestedInput::default()));
        assert!(rig.input_levels().is_empty());
        assert!(rig.recording.needs_input(&rig.core));
    }

    /// An armed track has heard something before.
    #[test]
    fn an_input_test_begins_with_flat_meters() {
        let (mut rig, track, mut mic) = setup();
        rig.arm_track(track, true);
        mic.feed(&[0.5; 256], rig.host_time());
        rig.tick();
        rig.test_input(true).unwrap();
        assert_eq!(rig.input_levels(), [0.]);
    }

    /// Settings goes on showing Stop Test after the input has gone.
    #[test]
    fn the_end_of_an_input_test_opens_no_input() {
        let (mut rig, track, mut mic) = setup();
        rig.arm_track(track, true);
        rig.test_input(true).unwrap();
        mic.disconnect();
        rig.tick();
        let ended = rig.test_input(false).map_err(|error| error.to_string());
        assert_eq!(ended, Ok(()));
        assert!(rig.recording.lost.is_some());
    }

    #[test]
    fn speakers_need_permission_and_full_level_still_trips() {
        let (mut rig, track, mut mic) = setup();
        rig.set_monitoring(track, true).unwrap();
        let session = &mut *rig;
        session.recording.route_with_risk(&mut session.core, true);
        assert!(rig.monitoring_blocked());
        assert_eq!(rig.track_state(track).input_monitoring, Speakers);
        assert_eq!(listen(&mut rig, &mut mic, 0.3, 10), 0.);
        assert!(rig.notices().iter().any(|text| text == SPEAKERS));
        rig.monitor_anyway();
        assert!(listen(&mut rig, &mut mic, 0.3, 10) > 0.1);
        assert_eq!(listen(&mut rig, &mut mic, 2., 220), 0.);
        assert_eq!(rig.track_state(track).input_monitoring, Overload);
        assert!(rig.notices().iter().any(|text| text.contains("full level")));
        // Nothing has changed on this track, so the other one stays muted.
        let other = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Other", None))
            .unwrap();
        rig.set_monitoring(other, false).unwrap();
        assert_eq!(rig.track_state(track).input_monitoring, Overload);
        assert_eq!(listen(&mut rig, &mut mic, 0.3, 10), 0.);
        rig.set_monitoring(track, false).unwrap();
        rig.set_monitoring(track, true).unwrap();
        assert!(listen(&mut rig, &mut mic, 0.3, 10) > 0.1);
        // During a take the way back is the same.
        rig.arm_track(track, true);
        rig.set_monitoring(track, false).unwrap();
        rig.record().unwrap();
        assert_eq!(listen(&mut rig, &mut mic, 2., 220), 0.);
        rig.arm_track(track, false);
        assert!(listen(&mut rig, &mut mic, 0.3, 10) > 0.1);
        // Nobody does anything about it, so the next take says it again.
        rig.stop();
        listen(&mut rig, &mut mic, 0., 40);
        rig.until("it is complete", |session| session.recording().is_empty());
        rig.arm_track(track, true);
        assert_eq!(listen(&mut rig, &mut mic, 2., 220), 0.);
        let told = |rig: &Rig| rig.notices().iter().filter(|t| **t == TOO_LOUD).count();
        let before = told(&rig);
        rig.record().unwrap();
        rig.tick();
        assert_eq!(told(&rig), before + 1);
        assert_eq!(listen(&mut rig, &mut mic, 0.3, 10), 0.);
        rig.stop();
        rig.open();
        assert!(!rig.track_state(track).monitoring);
        assert!(rig.profile.monitor_anyway.get());
    }
}
