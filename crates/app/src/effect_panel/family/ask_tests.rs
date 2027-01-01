//! What a window hears of its device: through the presenter, from a session whose song plays.

use super::*;
use crate::presenters::effects::{self, Effects};
use crate::presenters::support::Rig;
use gpui::TestAppContext;
use live::{Picture, Wants};
use moss_project_model::{
    FileHash, MidiChain, NewNote, Slot, SlotId, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks,
    TimeSignature, TrackId, TrackKind, UndoScope, Zone, ZoneId, chord_start,
};
use moss_project_session::{EffectSlice, EqBand, FileState, LiveEvent, Session, SlotStatus};
use std::time::{Duration, Instant};

const NARROW: Family = preview::NARROW;

/// A song with windows whose devices are heard.
pub(in crate::effect_panel) struct Desk {
    pub rig: Rig,
    pub effects: Effects,
    pub track: TrackId,
}

impl Desk {
    /// An instrument that plays a chord on each beat of two bars.
    pub fn with(instrument: Instrument, cx: &mut TestAppContext) -> (Self, SlotId) {
        let mut rig = Rig::new("Anna");
        let track = rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Chord", None)?;
            let clip = e.add_midi_clip(track, 0, 2 * TICKS_PER_WHOLE, "Chord")?;
            let source = e.project().clip(clip).unwrap().source;
            let note = |n: Ticks| NewNote {
                start: n / 3 * TICKS_PER_QUARTER,
                length: TICKS_PER_QUARTER,
                key: [36, 60, 64][n as usize % 3],
                velocity: 100,
                hold: Default::default(),
            };
            e.add_notes(source, &(0..24).map(note).collect::<Vec<_>>())?;
            Ok(track)
        });
        let track = track.unwrap();
        let slot = rig.insert_instrument(track, instrument).unwrap();
        let effects = cx.update(Effects::new);
        (
            Self {
                rig,
                effects,
                track,
            },
            slot,
        )
    }

    pub fn insert(&mut self, effect: Effect) -> SlotId {
        self.rig.insert_effect(self.track, effect, None).unwrap()
    }

    pub fn open(&self, slot: SlotId, family: &'static Family, cx: &mut TestAppContext) {
        let data = effects::panel(&self.rig, slot).unwrap();
        cx.update(|cx| {
            let panels = &self.effects.panels;
            panels.update(cx, |panels, cx| panels.open_as(data, Some(family), cx));
        });
    }

    /// Waits for the devices.
    pub fn run(&mut self) {
        let is_ready = |s: &Session, slot: &Slot| s.slot_state(slot.id).status == SlotStatus::Ready;
        let track = self.track;
        self.rig.until("the devices run", |s| {
            s.project()
                .slots(track)
                .iter()
                .all(|slot| is_ready(s, slot))
        });
    }

    pub fn play(&mut self) {
        self.run();
        self.rig.play_from(0);
    }

    /// Takes the device away while the song plays, and brings it back.
    pub fn make_anew(&mut self, slot: SlotId) {
        self.rig.remove_plugin(slot).unwrap();
        self.rig.play_for(Duration::from_millis(50));
        self.rig.undo(UndoScope::Everything).unwrap();
        self.run();
    }

    /// The song goes on for so many milliseconds, and then the windows get a picture.
    pub fn frame(&mut self, time: u64, cx: &mut TestAppContext) {
        self.rig.play_for(Duration::from_millis(time));
        cx.update(|cx| self.effects.frame(&self.rig, cx));
    }

    /// Reads what the window of this slot keeps.
    pub fn own<T: Alive, R>(&self, slot: SlotId, cx: &TestAppContext, read: fn(&T) -> R) -> R {
        cx.read(|cx| {
            let panels = self.effects.panels.read(cx);
            let panel = panels.get(slot.raw()).unwrap().panel.read(cx);
            read(panel.own(cx))
        })
    }
}

/// Writes down all that its device does.
#[derive(Default)]
struct Log {
    seen: u64,
    slices: Vec<(Option<f64>, EffectSlice)>,
}

impl Alive for Log {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        self.slices.extend(news.ask.slices(&mut self.seen));
        Wants::default()
    }

    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

static LOG: Family = Family {
    live: || Box::new(Log::default()),
    ..NARROW
};

#[gpui::test]
fn a_window_hears_every_slice_once(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let compressor = desk.insert(Effect::Compressor);
    let others = [Effect::Limiter, Effect::Gain].map(|effect| desk.insert(effect));
    desk.open(compressor, &LOG, cx);
    desk.play();
    let slices =
        |desk: &Desk, cx: &TestAppContext| desk.own(compressor, cx, |log: &Log| log.slices.clone());
    let ends = |desk: &Desk, cx: &TestAppContext| slices(desk, cx).last().and_then(|it| it.0);
    for (n, time) in [10, 40, 20, 250, 30, 10, 90].iter().cycle().enumerate() {
        // Two windows in front of it, and it gets every second picture.
        if n == 8 {
            for slot in others {
                desk.open(slot, &LOG, cx);
            }
        }
        desk.frame(*time, cx);
        if ends(&desk, cx) >= Some(8.) {
            break;
        }
        assert!(n < 200, "the song does not get there");
    }
    let heard = slices(&desk, cx);
    let played = heard.iter().filter(|(at, _)| at.is_some());
    for (n, (at, slice)) in played.enumerate() {
        let frames = (EffectSlice::FRAMES * n) as i64;
        assert_eq!(slice.at, Some(frames));
        // At 120 BPM.
        assert!((at.unwrap() - frames as f64 / 24_000.).abs() < 1e-6);
    }
    let loudest = heard
        .iter()
        .map(|(_, slice)| slice.input)
        .fold(0., f32::max);
    assert!(loudest > 0.001);
}

/// The moment of now in a window rests on this, and so does a window that is still in silence.
#[gpui::test]
fn what_one_plays_while_the_song_stands_has_no_place_and_silence_comes_too(
    cx: &mut TestAppContext,
) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = desk.insert(Effect::Compressor);
    desk.rig.arm_track(desk.track, true);
    desk.run();
    desk.open(slot, &LOG, cx);
    desk.frame(200, cx);
    let heard = |desk: &Desk, cx: &TestAppContext| desk.own(slot, cx, |log: &Log| log.slices.len());
    let before = heard(&desk, cx);
    let (key, velocity) = (60, 100);
    desk.rig.play_live(LiveEvent::NoteOn { key, velocity });
    desk.frame(300, cx);
    let while_it_sounds = heard(&desk, cx);
    desk.rig.play_live(LiveEvent::NoteOff { key });
    desk.frame(5_000, cx);
    let after = heard(&desk, cx);
    desk.frame(300, cx);
    let slices = desk.own(slot, cx, |log: &Log| log.slices.clone());
    assert!(slices.iter().all(|(at, _)| at.is_none()));
    let loudest = |slices: &[(_, EffectSlice)]| {
        let levels = slices
            .iter()
            .map(|(_, slice)| slice.input.max(slice.output));
        levels.fold(0., f32::max)
    };
    assert!(loudest(&slices[before..while_it_sounds]) > 0.01);
    let silence = &slices[after..];
    // 256 frames each.
    assert!((50..=62).contains(&silence.len()), "{}", silence.len());
    assert_eq!(loudest(silence), 0.);
}

#[gpui::test]
fn a_device_that_was_made_anew_is_heard_from_its_beginning(cx: &mut TestAppContext) {
    // Also if it has done more than the old one before the window asks again.
    for (old, new) in [(1000, 200), (200, 1000)] {
        let (mut desk, _) = Desk::with(Instrument::Synth, cx);
        let slot = desk.insert(Effect::Compressor);
        desk.open(slot, &LOG, cx);
        desk.play();
        desk.frame(old, cx);
        let before = desk.own(slot, cx, |log: &Log| log.slices.len());
        desk.make_anew(slot);
        desk.frame(new, cx);
        let heard = desk.own(slot, cx, |log: &Log| log.slices.len()) - before;
        // 256 frames each, and it sounds already while the others are made.
        let least = new as usize * 48 / 256;
        assert!(
            (least - 12..=least + 12).contains(&heard),
            "{heard} in {new} ms"
        );
    }
}

/// Asks everything, and writes down what was answered.
#[derive(Default)]
struct Curious {
    seen: u64,
    answered: Vec<&'static str>,
    chain: Option<MidiChain>,
    bars: Vec<TimeSignature>,
    time: Option<Instant>,
}

impl Alive for Curious {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let ask = news.ask;
        let (mut left, mut right) = (vec![0.; 2048], vec![0.; 2048]);
        self.chain = ask.chain();
        self.bars = [0, TICKS_PER_WHOLE]
            .map(|at| ask.bars().at(at).signature)
            .into();
        self.time = Some(news.now);
        self.answered = [
            ("output", ask.output(&mut left) > 0),
            ("input", ask.input(&mut left) > 0),
            ("pair", ask.pair(&mut left, &mut right) > 0),
            ("slices", !ask.slices(&mut self.seen).is_empty()),
            ("bands", ask.bands().is_some_and(|bands| bands[3].0 > -100.)),
            ("loudness", ask.loudness().is_some()),
            ("latency", ask.latency() > 0),
            ("drums", ask.drums().is_some()),
            ("sampler", ask.sampler().is_some()),
            ("chain", self.chain.is_some()),
            ("lights", ask.lights().is_some()),
            ("place", ask.place().is_some()),
        ]
        .into_iter()
        .filter_map(|(name, is_there)| is_there.then_some(name))
        .collect();
        Wants::default()
    }

    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

static CURIOUS: Family = Family {
    live: || Box::new(Curious::default()),
    ..NARROW
};

#[gpui::test]
fn each_device_answers_what_its_window_asks(cx: &mut TestAppContext) {
    let begin = Instant::now();
    let (mut desk, drums) = Desk::with(Instrument::Drums, cx);
    let arpeggiator = MidiEffect::Arpeggiator;
    let arpeggiator = (desk.rig).insert_midi_effect(desk.track, arpeggiator, None);
    let arpeggiator = arpeggiator.unwrap();
    let [four, seven] = [(4, 4), (7, 8)].map(|(n, unit)| TimeSignature::new(n, unit).unwrap());
    let signature = desk
        .rig
        .edit(|e| e.set_signature(TICKS_PER_WHOLE, Some(seven)));
    signature.unwrap();
    let mut expected = vec![(drums, vec!["drums", "lights"])];
    expected.push((arpeggiator, vec!["chain", "lights", "place"]));
    for (effect, answers) in [
        (Effect::Eq, vec!["output", "input", "bands", "lights"]),
        (Effect::Compressor, vec!["output", "slices", "lights"]),
        (Effect::Gate, vec!["output", "slices", "lights"]),
        (
            Effect::Limiter,
            vec!["output", "slices", "loudness", "latency", "lights"],
        ),
        (Effect::Gain, vec!["output", "pair", "slices", "lights"]),
        (Effect::Delay, vec!["output", "pair", "slices", "lights"]),
        (Effect::Reverb, vec!["output", "pair", "lights"]),
    ] {
        expected.push((desk.insert(effect), answers));
    }
    // One band listens.
    let range = (EqBand::of(4).range, Some(-9.));
    desk.rig.turn_knobs(expected[2].0, &[range]).unwrap();
    desk.play();
    for (slot, answers) in expected {
        desk.open(slot, &CURIOUS, cx);
        // Some of it begins only when somebody asks.
        desk.frame(100, cx);
        desk.frame(100, cx);
        let answered = desk.own(slot, cx, |own: &Curious| own.answered.clone());
        assert_eq!(answered, answers);
        let chain = desk.own(slot, cx, |own: &Curious| own.chain.clone());
        assert_eq!(chain, desk.rig.midi_chain_of(slot));
        let bars = desk.own(slot, cx, |own: &Curious| own.bars.clone());
        assert_eq!(bars, [four, seven]);
        assert!(desk.own(slot, cx, |own: &Curious| own.time) > Some(begin));
    }
    let (mut desk, sampler) = Desk::with(Instrument::Sampler, cx);
    desk.open(sampler, &CURIOUS, cx);
    desk.play();
    desk.frame(100, cx);
    desk.frame(100, cx);
    let answered = desk.own(sampler, cx, |own: &Curious| own.answered.clone());
    assert_eq!(answered, ["sampler", "lights"]);
}

/// The devices keep their sound only for somebody who has asked, so the first answer tells
/// whether somebody did.
#[gpui::test]
fn nobody_works_out_what_no_window_asks(cx: &mut TestAppContext) {
    let (mut desk, drums) = Desk::with(Instrument::Drums, cx);
    let [reverb, gain] = [Effect::Reverb, Effect::Gain].map(|effect| desk.insert(effect));
    for slot in [drums, reverb, gain] {
        desk.open(slot, &NARROW_AND_STILL, cx);
    }
    desk.play();
    for _ in 0..10 {
        desk.frame(20, cx);
    }
    let asked = |desk: &Desk| {
        let (mut left, mut right) = ([0.; 64], [0.; 64]);
        [
            desk.rig.effect_output(reverb, &mut left) > 0,
            desk.rig.effect_output_pair(gain, &mut left, &mut right) > 0,
            desk.rig.drums_shown(drums).is_some(),
        ]
    };
    assert_eq!(asked(&desk), [false; 3]);
    desk.frame(100, cx);
    assert_eq!(
        asked(&desk),
        [true; 3],
        "and somebody who has asked is answered"
    );
}

static NARROW_AND_STILL: Family = Family {
    live: || Box::new(preview::Still),
    ..NARROW
};

#[gpui::test]
fn a_side_chain_a_zone_and_a_chord_that_change_are_seen(cx: &mut TestAppContext) {
    let panels = cx.update(|cx| cx.new(|_| Panels::default()));
    let device = Face::Midi(MidiEffect::Chord);
    let mut data = preview::data(device, 7, Sound::default());
    panels.update(cx, |panels, cx| {
        panels.open_as(data.clone(), Some(&NARROW_AND_STILL), cx);
    });
    let live = cx.read(|cx| {
        let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
        panel.family.as_ref().unwrap().1.clone()
    });
    let pictures = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = pictures.clone();
    let _count = cx.update(|cx| cx.observe(&live, move |_, _| counted.set(counted.get() + 1)));
    let zone = ZoneView {
        analysis: None,
        tempo: (120., false),
        id: ZoneId::from_raw(1),
        zone: Zone::new(FileHash([1; 32]), 48_000),
        bounce: false,
        release: Some(true),
        turn_of: None,
        name: "Kick".into(),
        samples: None,
        peaks: None,
        state: FileState::Ready,
    };
    let changes: [&dyn Fn(&mut PanelData); 4] = [
        &|data| data.side_chain = Some("Kick".into()),
        &|data| data.zones.push(zone.clone()),
        &|data| data.zones[0].zone.gain_db = -3.,
        &|data| data.values.extend([(chord_start(60), 64.)]),
    ];
    for (n, change) in changes.into_iter().enumerate() {
        change(&mut data);
        for _ in 0..2 {
            panels.update(cx, |panels, cx| panels.set_data(vec![data.clone()], cx));
        }
        assert_eq!(pictures.get(), n + 1, "one picture for each change");
        live.read_with(cx, |live, _| {
            let shown = live.shown();
            assert_eq!(shown.data.side_chain, data.side_chain);
            assert_eq!(shown.data.zones, data.zones);
            let chord = chord_start(60);
            assert_eq!(shown.data.values.get(&chord), data.values.get(&chord));
        });
    }
}

#[gpui::test]
fn who_measures_the_loudness_anew_edits_nothing_and_goes_on_trying(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = desk.insert(Effect::Limiter);
    desk.play();
    desk.rig.play_for(Duration::from_secs(1));
    let preset = &Face::Fx(Effect::Limiter).presets()[1];
    desk.rig.try_preset(slot, Some(preset)).unwrap();
    let history = desk.rig.editor().history_len();
    let loudness = |rig: &Rig| rig.effect_loudness(slot).unwrap().integrated;
    assert!(loudness(&desk.rig) > -60.);
    let event = PanelEvent::RestartLoudness { slot: slot.raw() };
    Effects::event(&mut desk.rig, &event).unwrap();
    desk.rig.play_for(Duration::from_millis(50));
    assert_eq!(loudness(&desk.rig), f64::NEG_INFINITY);
    assert_eq!(desk.rig.slot_tried(), Some(slot));
    assert_eq!(desk.rig.editor().history_len(), history);
}
