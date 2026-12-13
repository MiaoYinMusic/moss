//! Settings stay open when a project closes. Never keep a project alive for them.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use moss_session::{InputId, InputInfo, Keyboards, Preferences, Profile, Session};

pub use crate::settings::{AudioSettings, Settings};
use crate::settings_window::{DeviceInfo, Devices, MicrophoneAccess, SystemDevices};
use crate::theme;

impl Settings {
    pub fn preferences(&self) -> Preferences {
        let mut preferences = Preferences {
            count_in_bars: self.count_in_bars.into(),
            metronome_while_recording: self.metronome_while_recording,
            recording_delay: self.recording_delay,
            input_quantize: self.input_quantize,
            ..Preferences::default()
        };
        self.audio.apply_to(&mut preferences);
        preferences
    }

    /// Keep MIDI exclusions, profile and keys saved by newer versions.
    pub fn set_preferences(&mut self, preferences: &Preferences) {
        self.audio = AudioSettings {
            output: preferences.output.clone(),
            input: preferences.input.clone(),
            buffer_frames: preferences.buffer_frames,
            input_channel: preferences.input_channel,
            input_is_stereo: preferences.input_is_stereo,
        };
        self.count_in_bars = preferences.count_in_bars.min(2) as u8;
        self.metronome_while_recording = preferences.metronome_while_recording;
        self.recording_delay = preferences.recording_delay;
        self.input_quantize = preferences.input_quantize;
    }
}

impl AudioSettings {
    fn apply_to(&self, p: &mut Preferences) {
        p.output.clone_from(&self.output);
        p.input.clone_from(&self.input);
        p.buffer_frames = self.buffer_frames;
        p.input_channel = self.input_channel;
        p.input_is_stereo = self.input_is_stereo;
    }
}

pub struct SessionDevices {
    profile: Rc<Profile>,
    keyboards: Rc<Keyboards>,
    session: RefCell<Weak<RefCell<Session>>>,
}

impl SessionDevices {
    pub fn new(profile: Rc<Profile>, keyboards: Rc<Keyboards>) -> Self {
        Self {
            profile,
            keyboards,
            session: RefCell::default(),
        }
    }

    /// Pass the same session the window ticks. Dropping it also detaches it.
    pub fn attach(&self, session: Option<&Rc<RefCell<Session>>>) {
        self.session
            .replace(session.map(Rc::downgrade).unwrap_or_default());
    }

    fn project(&self) -> Option<Rc<RefCell<Session>>> {
        self.session.borrow().upgrade()
    }
}

fn device(info: moss_session::DeviceInfo) -> DeviceInfo {
    DeviceInfo {
        id: info.id,
        name: info.name,
        channels: info.channels.into(),
        sample_rate: info.sample_rate,
        is_default: info.is_default,
    }
}

impl Devices for SessionDevices {
    fn outputs(&self) -> Vec<DeviceInfo> {
        moss_session::output_devices()
            .into_iter()
            .map(device)
            .collect()
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        moss_session::input_devices()
            .into_iter()
            .map(device)
            .collect()
    }

    fn output_latency_ms(&self) -> Option<f64> {
        Some(self.project()?.borrow().output().latency.as_secs_f64() * 1000.)
    }

    fn output_problem(&self) -> Option<String> {
        self.project()?.borrow().output_problem().map(str::to_owned)
    }

    fn apply_audio(&self, audio: &AudioSettings) -> Result<(), String> {
        if let Some(session) = self.project() {
            let mut session = session.borrow_mut();
            let mut preferences = session.preferences().clone();
            audio.apply_to(&mut preferences);
            session
                .set_preferences(preferences)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn apply_settings(&self, settings: &Settings) -> Result<(), String> {
        let colour = Some(u32::from(theme::track(settings.color).wave.to_rgb()) >> 8);
        let identity_changed = {
            let me = self.profile.me();
            me.name != settings.name || me.colour != colour
        };
        if let Some(session) = self.project() {
            let mut session = session.borrow_mut();
            if identity_changed {
                session
                    .set_me(&settings.name, colour)
                    .map_err(|e| e.to_string())?;
            }
            let preferences = settings.preferences();
            if session.preferences() != &preferences {
                session
                    .set_preferences(preferences)
                    .map_err(|e| e.to_string())?;
            }
        } else if identity_changed {
            self.profile
                .set_me(&settings.name, colour)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn test_input(&self, on: bool) -> Result<(), String> {
        match self.project() {
            Some(session) => session
                .borrow_mut()
                .test_input(on)
                .map_err(|e| e.to_string()),
            None if on => Err("Open a project to test the microphone.".into()),
            None => Ok(()),
        }
    }

    fn input_level(&self) -> f32 {
        self.project().map_or(0., |s| {
            let [left, right] = s.borrow().input_level();
            left.max(right)
        })
    }

    fn microphone(&self) -> MicrophoneAccess {
        SystemDevices { midi: None }.microphone()
    }

    fn midi_inputs(&self) -> Vec<InputInfo> {
        self.keyboards.inputs()
    }

    fn set_midi_disabled(&self, ids: &[InputId]) {
        self.keyboards.set_disabled(ids);
    }

    fn midi_problem(&self) -> Option<&str> {
        self.keyboards.problem()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::support::Rig;
    use crate::settings_window;
    use gpui::{Modifiers, TestAppContext, px, size};

    #[test]
    fn recording_preferences_survive_a_round_trip_without_losing_midi_exclusions() {
        let rig = Rig::without_project("Sam");
        let mut settings = Settings::default();
        settings.disabled_midi.insert(-7, "Keyboard".into());
        let preferences = Preferences {
            input: Some("Interface".into()),
            input_channel: 2,
            input_is_stereo: true,
            output: Some("Headphones".into()),
            buffer_frames: 64,
            recording_delay: -120,
            count_in_bars: 2,
            metronome_while_recording: false,
            input_quantize: Some(moss_model::TICKS_PER_QUARTER / 4),
        };
        settings.set_preferences(&preferences);
        settings.save(rig.folder()).unwrap();
        let (loaded, warning) = Settings::load(rig.folder()).unwrap();
        assert_eq!(warning, None);
        assert_eq!(loaded.disabled_midi, settings.disabled_midi);
        assert_eq!(loaded.preferences(), preferences);
    }

    #[test]
    fn closing_the_session_keeps_settings_and_releases_the_project() {
        let rig = Rig::without_project("Sam");
        let devices = SessionDevices::new(rig.profile.clone(), rig.keyboards.clone());
        let mut settings = Settings::default();
        settings.name = "Mira".into();
        devices.apply_settings(&settings).unwrap();
        assert_eq!(rig.profile.me().name, "Mira");
        let session = Rc::new(RefCell::new(
            Session::create(&rig.song(), rig.setup()).unwrap(),
        ));
        devices.attach(Some(&session));
        settings.recording_delay = 75;
        devices.apply_settings(&settings).unwrap();
        settings.audio.buffer_frames = 32;
        devices.apply_audio(&settings.audio).unwrap();
        assert_eq!(*session.borrow().preferences(), settings.preferences());
        assert!(devices.output_latency_ms().is_some());
        drop(session);
        assert_eq!(devices.output_latency_ms(), None);
        assert_eq!(devices.input_level(), 0.);
        assert!(
            devices
                .test_input(true)
                .unwrap_err()
                .contains("Open a project")
        );
        devices.test_input(false).unwrap();
    }

    #[gpui::test]
    fn editing_my_info_updates_the_open_project_and_profile(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Sam");
        let devices = Rc::new(SessionDevices::new(
            rig.profile.clone(),
            rig.keyboards.clone(),
        ));
        let mut settings = Settings::default();
        settings.name = "A".into();
        settings.save(rig.folder()).unwrap();
        cx.update(|cx| {
            crate::commands::bind_keys(cx);
            settings_window::install(rig.folder().to_owned(), devices.clone(), cx);
        });
        let session = Rc::new(RefCell::new(
            Session::create(&rig.song(), rig.setup()).unwrap(),
        ));
        devices.attach(Some(&session));
        let (_, cx) = cx.add_window_view(settings_window::SettingsWindow::new);
        cx.simulate_resize(size(px(640.), px(256.)));
        let field = cx.debug_bounds("text-field").unwrap().center();
        cx.simulate_click(field, Modifiers::default());
        cx.simulate_input("lex");
        let colour = cx.debug_bounds("color-6").unwrap().center();
        cx.simulate_click(colour, Modifiers::default());
        let me = rig.profile.me();
        assert_eq!(me.name, "Alex");
        assert_eq!(
            me.colour,
            Some(u32::from(theme::track(6).wave.to_rgb()) >> 8)
        );
        assert_eq!(session.borrow().project().person(me.id), Some(&*me));
    }
}
