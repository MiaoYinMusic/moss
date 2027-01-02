//! Settings stay open when a project closes. Never keep a project alive for them.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Entity, WeakEntity};
use moss_project_model::InputChannels;
use moss_project_session::{InputId, InputInfo, Keyboards, Preferences, Profile, TestedInput};

use crate::macos::{self, MicrophoneAccess};
use crate::project_window::workspace::Workspace;
pub use crate::settings::{AudioSettings, Settings};
use crate::settings_window::{DeviceInfo, Devices};
use crate::widgets::theme;

impl Settings {
    pub fn preferences(&self) -> Preferences {
        let mut preferences = Preferences {
            software_monitoring: self.software_monitoring,
            auto_input_monitoring: self.auto_input_monitoring,
            count_in_bars: self.count_in_bars.into(),
            metronome_while_recording: self.metronome_while_recording,
            recording_delay: self.recording_delay,
            input_quantize: self.input_quantize,
            overlapping_audio: self.overlapping_audio,
            overlapping_midi: self.overlapping_midi,
            keyboard_transpose: self.keyboard_transpose,
            hears_call: self.hears_call,
            call_input: self.call_input,
            voice_volumes: self.voice_volumes.clone(),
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
            input_channel: preferences.default_input.first,
            input_is_stereo: preferences.default_input.stereo,
        };
        self.software_monitoring = preferences.software_monitoring;
        self.auto_input_monitoring = preferences.auto_input_monitoring;
        self.count_in_bars = preferences.count_in_bars.min(2) as u8;
        self.metronome_while_recording = preferences.metronome_while_recording;
        self.recording_delay = preferences.recording_delay;
        self.input_quantize = preferences.input_quantize;
        self.call_input = preferences.call_input;
        self.set_live(preferences);
    }

    /// What the project's window and agents change in the session itself.
    pub fn set_live(&mut self, preferences: &Preferences) {
        self.overlapping_audio = preferences.overlapping_audio;
        self.overlapping_midi = preferences.overlapping_midi;
        self.keyboard_transpose = preferences.keyboard_transpose;
        self.hears_call = preferences.hears_call;
        self.voice_volumes.clone_from(&preferences.voice_volumes);
    }
}

impl AudioSettings {
    /// Of the tracks that have not chosen one.
    pub fn default_input(&self) -> InputChannels {
        InputChannels {
            first: self.input_channel,
            stereo: self.input_is_stereo,
        }
    }

    fn apply_to(&self, p: &mut Preferences) {
        p.output.clone_from(&self.output);
        p.input.clone_from(&self.input);
        p.buffer_frames = self.buffer_frames;
        p.default_input = self.default_input();
    }
}

pub struct SessionDevices {
    profile: Rc<Profile>,
    keyboards: Rc<Keyboards>,
    project: RefCell<Option<WeakEntity<Workspace>>>,
}

impl SessionDevices {
    pub fn new(profile: Rc<Profile>, keyboards: Rc<Keyboards>) -> Self {
        Self {
            profile,
            keyboards,
            project: RefCell::default(),
        }
    }

    /// The project that the settings apply to, as long as it is open.
    pub fn attach(&self, project: &Entity<Workspace>) {
        self.project.replace(Some(project.downgrade()));
    }

    fn project(&self, cx: &App) -> Option<Entity<Workspace>> {
        let project = self.project.borrow().as_ref()?.upgrade()?;
        (!project.read(cx).is_closed()).then_some(project)
    }
}

fn device(info: moss_project_session::DeviceInfo) -> DeviceInfo {
    DeviceInfo {
        id: info.id,
        name: info.name,
        channels: info.channels.into(),
        sample_rate: info.sample_rate,
        is_default: info.is_default,
    }
}

impl Devices for SessionDevices {
    fn profile(&self) -> Option<&Profile> {
        Some(&self.profile)
    }

    fn outputs(&self) -> Vec<DeviceInfo> {
        moss_project_session::output_devices()
            .into_iter()
            .map(device)
            .collect()
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        moss_project_session::input_devices()
            .into_iter()
            .map(device)
            .collect()
    }

    fn output_latency_ms(&self, cx: &App) -> Option<f64> {
        let project = self.project(cx)?;
        let latency = project.read(cx).session().output().latency;
        Some(latency.as_secs_f64() * 1000.)
    }

    fn roundtrip_ms(&self, cx: &App) -> Option<f64> {
        let project = self.project(cx)?;
        Some(project.read(cx).session().roundtrip_latency().as_secs_f64() * 1000.)
    }

    fn output_problem(&self, cx: &App) -> Option<String> {
        let project = self.project(cx)?;
        let problem = project.read(cx).session().output_problem();
        problem.map(str::to_owned)
    }

    fn realtime_denied(&self, cx: &App) -> bool {
        self.project(cx)
            .is_some_and(|project| project.read(cx).session().realtime_denied())
    }

    fn apply_audio(&self, audio: &AudioSettings, cx: &mut App) -> Result<(), String> {
        let Some(project) = self.project(cx) else {
            return Ok(());
        };
        project
            .update(cx, |w, cx| {
                let mut preferences = w.session().preferences().clone();
                audio.apply_to(&mut preferences);
                w.with_session(cx, |session| session.set_preferences(preferences))
            })
            .map_err(|e| e.to_string())
    }

    fn choose_again(&self, output: bool, cx: &mut App) -> Result<(), String> {
        let Some(project) = self.project(cx) else {
            return Ok(());
        };
        project
            .update(cx, |w, cx| {
                w.with_session(cx, |session| match output {
                    true => session.choose_output_again(),
                    false => session.choose_input_again(),
                })
            })
            .map_err(|e| e.to_string())
    }

    fn read_live(&self, settings: &mut Settings, cx: &App) {
        if let Some(project) = self.project(cx) {
            settings.set_live(project.read(cx).session().preferences());
        }
    }

    fn apply_settings(&self, settings: &Settings, cx: &mut App) -> Result<(), String> {
        let colour = settings.color.map(theme::person);
        let identity_changed = {
            let me = self.profile.me();
            me.name != settings.name || me.colour != colour
        };
        if let Some(project) = self.project(cx) {
            project
                .update(cx, |w, cx| {
                    w.with_session(cx, |session| {
                        if identity_changed {
                            session.set_me(&settings.name, colour)?;
                        }
                        let preferences = settings.preferences();
                        if session.preferences() != &preferences {
                            session.set_preferences(preferences)?;
                        }
                        Ok::<_, moss_project_session::SessionError>(())
                    })
                })
                .map_err(|e| e.to_string())?;
        } else if identity_changed {
            self.profile
                .set_me(&settings.name, colour)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn test_input(&self, on: bool, cx: &mut App) -> Result<(), String> {
        match self.project(cx) {
            Some(project) => project
                .update(cx, |w, _| w.session_mut().test_input(on))
                .map_err(|e| e.to_string()),
            None if on => Err(t!("Open a project to test the microphone.").into()),
            None => Ok(()),
        }
    }

    fn input_levels(&self, cx: &App) -> Vec<f32> {
        let project = self.project(cx);
        project.map_or_else(Vec::new, |project| {
            project.read(cx).session().input_levels()
        })
    }

    fn tested_input(&self, cx: &App) -> Option<TestedInput> {
        self.project(cx)?.read(cx).session().tested_input()
    }

    fn microphone(&self) -> MicrophoneAccess {
        macos::microphone()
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
    use crate::presenters::support::Rig;
    use crate::settings_window;
    use gpui::{Modifiers, TestAppContext, prelude::*, px, size};
    use moss_project_session::Session;

    #[test]
    fn recording_preferences_survive_a_round_trip_without_losing_midi_exclusions() {
        let rig = Rig::without_project("Sam");
        let mut settings = Settings::default();
        settings.disabled_midi.insert(-7, "Keyboard".into());
        let preferences = Preferences {
            input: Some("Interface".into()),
            default_input: InputChannels {
                first: 2,
                stereo: true,
            },
            output: Some("Headphones".into()),
            buffer_frames: 64,
            software_monitoring: false,
            auto_input_monitoring: false,
            recording_delay: -120,
            count_in_bars: 2,
            metronome_while_recording: false,
            input_quantize: Some(moss_project_model::TICKS_PER_QUARTER / 4),
            overlapping_audio: moss_project_model::OverlappingAudio::NewRegion,
            overlapping_midi: moss_project_model::OverlappingMidi::TakeFolder,
            keyboard_transpose: 7,
            call_input: Some(InputChannels {
                first: 3,
                stereo: false,
            }),
            hears_call: false,
            voice_volumes: [
                (moss_project_model::PersonId::generate(), -7.5),
                (moss_project_model::PersonId::generate(), f32::NEG_INFINITY),
            ]
            .into(),
        };
        settings.set_preferences(&preferences);
        settings.save(rig.folder()).unwrap();
        let (loaded, warning) = Settings::load(rig.folder()).unwrap();
        assert_eq!(warning, None);
        assert_eq!(loaded.disabled_midi, settings.disabled_midi);
        assert_eq!(loaded.preferences(), preferences);
    }

    fn project(rig: &Rig, cx: &mut App) -> Entity<Workspace> {
        let session = Session::create(&rig.song(), rig.setup()).unwrap();
        cx.new(|_| Workspace::new(session))
    }

    #[gpui::test]
    fn closing_the_session_keeps_settings_and_releases_the_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Sam");
        let devices = SessionDevices::new(rig.profile.clone(), rig.keyboards.clone());
        let mut settings = Settings::default();
        settings.name = "Mira".into();
        cx.update(|cx| {
            devices.apply_settings(&settings, cx).unwrap();
            assert_eq!(rig.profile.me().name, "Mira");
            let project = project(&rig, cx);
            devices.attach(&project);
            settings.recording_delay = 75;
            devices.apply_settings(&settings, cx).unwrap();
            settings.audio.buffer_frames = 32;
            devices.apply_audio(&settings.audio, cx).unwrap();
            assert_eq!(
                *project.read(cx).session().preferences(),
                settings.preferences()
            );
            assert!(devices.output_latency_ms(cx).is_some());
            project.update(cx, |w, _| w.close()).unwrap();
            assert_eq!(devices.output_latency_ms(cx), None);
            assert!(devices.input_levels(cx).is_empty());
            assert_eq!(devices.tested_input(cx), None);
            assert!(
                devices
                    .test_input(true, cx)
                    .unwrap_err()
                    .contains("Open a project")
            );
            devices.test_input(false, cx).unwrap();
        });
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
        let project = cx.update(|cx| {
            crate::commands::bind_keys(cx);
            settings_window::install(rig.folder().to_owned(), devices.clone(), cx);
            project(&rig, cx)
        });
        devices.attach(&project);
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
        let known = cx.read(|cx| project.read(cx).project().person(me.id).cloned());
        assert_eq!(known.as_ref(), Some(&*me));
    }
}
