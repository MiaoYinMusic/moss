//! Solo and Set from Sound in the window of a song that plays.

use super::*;
use crate::effect_panel::{Face, PanelEvent};
use crate::presenters::effects;
use moss_effects::{EqBand, EqChannels, EqType};
use moss_project_model::{Automated, Editor, NewNote, SlotId, UndoScope};
use moss_project_session::{Effect, Instrument, SessionError, SlotStatus};

const FIFTH: EqBand = EqBand::of(5);
const FOURTH: EqBand = EqBand::of(4);

struct Song<'a> {
    rig: Rig<'a>,
    eq: SlotId,
}

impl<'a> Song<'a> {
    fn new(range: f64, cx: &'a mut TestAppContext) -> Self {
        let parts = support::Rig::without_project("Anna");
        let editor = Editor::in_memory(parts.profile.me().clone());
        let mut session = Session::with_editor(editor, parts.setup()).unwrap();
        let track = session
            .edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Tone", None)?;
                let clip = e.add_midi_clip(track, 0, 16 * BAR, "Tone")?;
                let source = e.project().clip(clip).unwrap().source;
                let note = NewNote {
                    start: 0,
                    length: 16 * BAR,
                    key: 60,
                    velocity: 100,
                    hold: Default::default(),
                };
                e.add_notes(source, &[note])?;
                Ok(track)
            })
            .unwrap();
        let instrument = session.insert_instrument(track, Instrument::Synth).unwrap();
        let eq = session.insert_effect(track, Effect::Eq, None).unwrap();
        let knobs = [
            (FIFTH.frequency, 262.),
            (FIFTH.channels, EqChannels::Left as u8 as f64),
            (FIFTH.range, range),
            (FIFTH.threshold, -60.),
            (FOURTH.frequency, 262.),
            (FOURTH.channels, EqChannels::Right as u8 as f64),
            (FOURTH.range, range),
            (FOURTH.threshold, -60.),
        ];
        session
            .edit(|e| e.turn_knobs(eq, &knobs.map(|(id, value)| (id, Some(value)))))
            .unwrap();
        let rig = Rig::with(session, parts, cx);
        let mut song = Self { rig, eq };
        song.open();
        let started = std::time::Instant::now();
        while !song.rig.cx.read(|cx| {
            let session = song.rig.document.read(cx).session();
            [instrument, eq]
                .into_iter()
                .all(|slot| session.slot_state(slot).status == SlotStatus::Ready)
        }) {
            assert!(started.elapsed() < support::LIMIT);
            song.rig.tick();
        }
        song.rig
            .document
            .update(song.rig.cx, |w, _| w.session_mut().play_from(0));
        song.rig.advance(150);
        song.rig.frames();
        song
    }

    fn open(&mut self) {
        let slot = self.eq;
        let data = self
            .rig
            .cx
            .read(|cx| effects::panel(self.rig.document.read(cx).session(), slot).unwrap());
        let panels = self.rig.shell(|shell| shell.effects.panels.clone());
        panels.update(self.rig.cx, |panels, cx| panels.open(data, cx));
        self.rig.frames();
    }

    fn frame(&mut self) {
        let document = self.rig.document.clone();
        self.rig.shell.update(self.rig.cx, |shell, cx| {
            document.update(cx, |w, cx| shell.effects.frame(w.session(), cx));
        });
        self.rig.frames();
    }

    fn peaks(&mut self, millis: u64) -> [f32; 2] {
        let samples = self.rig.advance(millis);
        // Only the part after the engine's crossfade counts.
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .skip(samples.len() / 4)
            .fold([0.; 2], |[a, b], [left, right]| {
                [a.max(left.abs()), b.max(right.abs())]
            })
    }

    fn hear(&mut self, tenths: usize) {
        for _ in 0..tenths {
            self.rig.advance(100);
        }
        self.rig.frames();
    }

    fn turn(&mut self, id: u16, value: f64) {
        let slot = self.eq;
        self.rig.document.update(self.rig.cx, |w, cx| {
            w.change(cx, |session| {
                session.edit(|e| e.turn_knobs(slot, &[(id, Some(value))]))
            })
            .unwrap();
        });
        self.rig.tick();
        self.frame();
    }

    fn thresholds(&mut self) -> [Option<f64>; 2] {
        let slot = self.eq;
        self.rig.project(|project| {
            let knobs = &project.slot(slot).unwrap().knobs;
            [FIFTH, FOURTH].map(|band| knobs.get(&band.threshold).copied())
        })
    }

    fn history(&self) -> usize {
        self.rig
            .cx
            .read(|cx| self.rig.document.read(cx).session().editor().history_len())
    }

    fn said(&mut self) -> String {
        super::wave_synth::said(&mut self.rig)
    }

    fn solo(&mut self) {
        self.rig.click_and_draw("solo");
        self.frame();
        assert!(self.rig.is_shown("solo-notice"));
    }

    fn starts_listening(&mut self) {
        self.rig.click_and_draw("set-from-sound");
        assert!(self.said().contains("0 / 3 s"));
    }

    fn is_idle(&mut self) {
        assert!(!self.rig.is_shown("listening"));
        let said = self.said();
        for n in 0..=3 {
            assert!(!said.contains(&format!("{n} / 3 s")));
        }
    }
}

fn both(peaks: [f32; 2]) {
    assert!(peaks[0].min(peaks[1]) > 0.001, "{peaks:?}");
}

fn only(peaks: [f32; 2], channel: usize) {
    assert!(
        peaks[channel] > 0.001 && peaks[1 - channel] < 0.0001,
        "{peaks:?}"
    );
}

#[gpui::test]
fn solo_ends_with_its_window(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    both(song.peaks(120));
    song.solo();
    only(song.peaks(120), 0);
    song.rig.click_and_draw("effect-close");
    song.frame();
    both(song.peaks(120));
    song.open();
    assert!(!song.rig.is_shown("solo-notice"));
    song.frame();
    both(song.peaks(120));
}

#[gpui::test]
fn solo_follows_the_chosen_band(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    only(song.peaks(120), 0);
    song.rig.click_and_draw("band-4");
    song.frame();
    assert!(song.said().contains(&t!("Solo {n}", n = 4)));
    only(song.peaks(120), 1);
    song.rig.click_and_draw("solo-notice");
    song.frame();
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));

    song.solo();
    song.rig.click_and_draw("solo");
    song.frame();
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));
}

#[gpui::test]
fn solo_ends_with_the_bypass(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    only(song.peaks(120), 0);
    for bypassed in [true, false] {
        song.rig.click_and_draw("effect-power");
        song.rig.tick();
        song.frame();
        let eq = song.eq;
        assert_eq!(song.rig.project(|p| p.slot(eq).unwrap().bypassed), bypassed);
        assert!(!song.rig.is_shown("solo-notice"));
        both(song.peaks(120));
    }
}

#[gpui::test]
fn solo_ends_when_the_song_changes(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    only(song.peaks(120), 0);
    let panels = song.rig.shell(|shell| shell.effects.panels.clone());
    panels.update(song.rig.cx, |panels, cx| panels.song_changed(cx));
    song.frame();
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));
}

#[gpui::test]
fn a_tilt_is_not_called_alone(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    only(song.peaks(120), 0);
    song.turn(FIFTH.kind, f64::from(EqType::Tilt as u8));
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));
    song.rig.click_and_draw("set-from-sound");
    assert!(song.said().contains(t!(
        "This band does not follow the sound. Choose a bell or a shelf."
    )));
    song.rig.click_and_draw("listening");
    // Nobody has pressed it again.
    song.turn(FIFTH.kind, f64::from(EqType::Bell as u8));
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));
}

#[gpui::test]
fn an_off_band_is_not_called_alone(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    only(song.peaks(120), 0);
    song.turn(FIFTH.on, 0.);
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));
    song.turn(FIFTH.on, 1.);
    assert!(!song.rig.is_shown("solo-notice"));
    both(song.peaks(120));
}

#[gpui::test]
fn solo_goes_on_behind_another_window(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    only(song.peaks(120), 0);
    let gains = song.rig.document.update(song.rig.cx, |w, cx| {
        w.change(cx, |s| {
            let track = s.edit(|e| e.add_track(TrackKind::Audio, "Other", None))?;
            Ok::<_, SessionError>([
                s.insert_effect(track, Effect::Gain, None)?,
                s.insert_effect(track, Effect::Gain, None)?,
            ])
        })
        .unwrap()
    });
    song.rig.shell.update(song.rig.cx, |shell, cx| {
        for slot in gains {
            shell.open_plugin(slot, cx);
        }
    });
    assert_eq!(
        song.rig
            .cx
            .read(|cx| song.rig.shell.read(cx).effects.slots(cx).len()),
        3
    );
    for _ in 0..4 {
        song.frame();
        only(song.peaks(650), 0);
    }
}

#[gpui::test]
fn a_second_press_or_closing_the_window_gives_up_the_measurement(cx: &mut TestAppContext) {
    let mut song = Song::new(-6., cx);
    let (before, history) = (song.thresholds(), song.history());
    song.starts_listening();
    song.hear(5);
    song.rig.click_and_draw("set-from-sound");
    song.is_idle();
    song.hear(32);
    assert_eq!((song.thresholds(), song.history()), (before, history));

    song.starts_listening();
    song.hear(5);
    song.rig.click_and_draw("effect-close");
    song.rig.tick();
    song.open();
    song.is_idle();
    song.hear(32);
    assert_eq!((song.thresholds(), song.history()), (before, history));
}

#[gpui::test]
fn three_seconds_set_the_threshold_in_one_step(cx: &mut TestAppContext) {
    let mut song = Song::new(-6., cx);
    let (before, history) = (song.thresholds(), song.history());
    song.starts_listening();
    song.hear(28);
    assert!(song.said().contains("2 / 3 s"));
    assert_eq!((song.thresholds(), song.history()), (before, history));
    song.hear(3);
    song.is_idle();
    let after = song.thresholds();
    assert!(after[0].unwrap() > before[0].unwrap(), "{after:?}");
    assert_eq!(after[1], before[1]);
    assert_eq!(song.history(), history + 1);
    song.rig.document.update(song.rig.cx, |w, _| {
        w.session_mut().undo(UndoScope::Edits).unwrap()
    });
    assert_eq!(song.thresholds(), before);
}

#[gpui::test]
fn without_a_range_it_says_so_and_starts_nothing(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.rig.click_and_draw("set-from-sound");
    assert!(song.rig.is_shown("listening"));
    assert!(song.said().contains(t!("Give the band a Range first.")));
    song.turn(FIFTH.range, -6.);
    let (before, history) = (song.thresholds(), song.history());
    song.hear(32);
    assert_eq!((song.thresholds(), song.history()), (before, history));
    assert!(song.said().contains(t!("Give the band a Range first.")));
    song.rig.click_and_draw("listening");
    song.is_idle();
}

/// The button is dim exactly when the song would refuse.
#[gpui::test]
fn set_from_sound_is_dim_while_it_can_only_explain(cx: &mut TestAppContext) {
    let mut song = Song::new(-6., cx);
    let works = |song: &mut Song| {
        song.frame();
        let (panels, slot) = (song.rig.shell(|s| s.effects.panels.clone()), song.eq.raw());
        let is_bright = (song.rig.cx).read(|cx| panels.read(cx).is_threshold_ready(slot, cx));
        song.rig.click_and_draw("set-from-sound");
        let starts = !song.rig.is_shown("listening");
        // Ends the job or takes the reason away.
        let end = if starts {
            "set-from-sound"
        } else {
            "listening"
        };
        song.rig.click_and_draw(end);
        assert_eq!(is_bright, starts);
        starts
    };
    assert!(works(&mut song));
    for (id, value, back) in [
        (FIFTH.range, 0., -6.),
        (FIFTH.on, 0., 1.),
        (
            FIFTH.kind,
            f64::from(EqType::Notch as u8),
            f64::from(EqType::Bell as u8),
        ),
        // Amount.
        (2, 0., 100.),
    ] {
        song.turn(id, value);
        assert!(!works(&mut song), "{id}");
        song.turn(id, back);
        assert!(works(&mut song), "{id}");
    }
    for bypassed in [true, false] {
        song.rig.click_and_draw("effect-power");
        song.rig.tick();
        assert_eq!(works(&mut song), !bypassed);
    }
    for playing in [false, true] {
        song.rig.document.update(song.rig.cx, |w, _| match playing {
            true => w.session_mut().play_from(0),
            false => w.session_mut().stop(),
        });
        song.hear(2);
        assert_eq!(works(&mut song), playing);
    }
    let slot = song.eq;
    let preset = Face::Fx(Effect::Eq).presets()[1].clone();
    for tried in [Some(&preset), None] {
        song.rig.document.update(song.rig.cx, |w, cx| {
            w.change(cx, |s| s.try_preset(slot, tried)).unwrap();
        });
        song.rig.tick();
        assert_eq!(works(&mut song), tried.is_none());
    }
    let threshold = Automated::Knob(slot, FIFTH.threshold);
    song.rig.add_points(threshold, &[(0, 0.5)]);
    song.rig.tick();
    assert!(!works(&mut song));
}

#[gpui::test]
fn a_preset_ends_the_listening(cx: &mut TestAppContext) {
    for tries in [false, true] {
        let mut song = Song::new(-6., cx);
        song.starts_listening();
        song.hear(5);
        let slot = song.eq.raw();
        let preset = Box::new(Face::Fx(Effect::Eq).presets()[1].clone());
        let event = if tries {
            PanelEvent::TryPreset {
                slot,
                preset: Some(preset),
            }
        } else {
            PanelEvent::LoadPreset { slot, preset }
        };
        let panels = song.rig.shell(|s| s.effects.panels.clone());
        panels.update(song.rig.cx, |_, cx| cx.emit(event));
        song.rig.tick();
        song.is_idle();
        let (after, history) = (song.thresholds(), song.history());
        song.hear(32);
        song.is_idle();
        assert_eq!((song.thresholds(), song.history()), (after, history));
    }
}

#[gpui::test]
fn a_band_that_hears_something_else_is_to_listen_again(cx: &mut TestAppContext) {
    let mut song = Song::new(-6., cx);
    for (id, value) in [
        (FIFTH.kind, f64::from(EqType::LowShelf as u8)),
        (FIFTH.frequency, 3000.),
        (FIFTH.threshold, -11.),
    ] {
        song.starts_listening();
        song.hear(5);
        song.turn(id, value);
        let now = (song.thresholds(), song.history());
        let why = t!("Somebody changed the band while it listened. Set the Threshold again.");
        assert!(song.said().contains(why), "{id}");
        song.hear(32);
        assert_eq!((song.thresholds(), song.history()), now, "{id}");
        song.rig.click_and_draw("listening");
    }
}

#[gpui::test]
fn what_a_seek_leaves_out_has_not_been_heard(cx: &mut TestAppContext) {
    let mut song = Song::new(-6., cx);
    let before = song.thresholds();
    song.starts_listening();
    song.hear(5);
    song.rig
        .document
        .update(song.rig.cx, |w, _| w.session_mut().seek(8 * BAR));
    song.hear(5);
    assert!(song.said().contains("/ 3 s"));
    assert_eq!(song.thresholds(), before);
    song.hear(28);
    song.is_idle();
    assert_ne!(song.thresholds(), before);
}

#[gpui::test]
fn a_solo_ends_that_of_another_eq(cx: &mut TestAppContext) {
    let mut song = Song::new(0., cx);
    song.solo();
    let first = song.eq;
    song.eq = song.rig.document.update(song.rig.cx, |w, cx| {
        w.change(cx, |s| {
            let track = s.project().slot(first).unwrap().track;
            s.insert_effect(track, Effect::Eq, None)
        })
        .unwrap()
    });
    song.open();
    song.rig.click_and_draw("band-7");
    song.rig.click_and_draw("solo");
    song.frame();
    let alone = song.rig.shell(|shell| shell.effects.panels.clone());
    let alone = alone.update(song.rig.cx, |panels, cx| panels.solo_bands(cx));
    assert_eq!(alone, [(song.eq.raw(), 7)].into());
}

#[gpui::test]
fn another_band_ends_the_listening_without_a_word(cx: &mut TestAppContext) {
    let mut song = Song::new(-6., cx);
    let before = song.thresholds();
    song.starts_listening();
    song.hear(5);
    song.rig.click_and_draw("band-4");
    song.is_idle();
    song.hear(32);
    assert_eq!(song.thresholds(), before);

    song.turn(FOURTH.range, 0.);
    song.rig.click_and_draw("set-from-sound");
    assert!(song.rig.is_shown("listening"));
    song.rig.click_and_draw("band-5");
    song.is_idle();
}
