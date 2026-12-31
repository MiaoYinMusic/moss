//! What the window of the Reverb shows while it sounds, against a Reverb that sounds.

use super::sounding::Sounding;
use super::tests::{DEVICE, SONG, TRANSPORT, made, open, paint, values};
use super::*;
use gpui::{TestAppContext, VisualTestContext};
use moss_audio_engine::AudioProcessor;
use moss_effects::Controls;
use std::cell::Cell;
use std::time::{Duration, Instant};

const RATE: f32 = 48_000.;
/// For one picture of thirty in a second.
const FRAMES: usize = 1600;

/// A Reverb that plays for a window.
struct Bench {
    device: Box<dyn AudioProcessor>,
    controls: Controls,
    values: BTreeMap<u16, f64>,
    now: Instant,
}

impl Ask for Bench {
    fn pair(&self, left: &mut [f32], right: &mut [f32]) -> usize {
        self.controls.recent_pair(left, right)
    }
}

impl Bench {
    /// Only the space, with open cuts.
    fn new(own: &[(u16, f64)]) -> Self {
        let all = [(DRY, 0.), (WET, 100.), (LOW_CUT, 20.), (HIGH_CUT, 20_000.)];
        let own = [&all[..], own].concat();
        let (device, controls) = moss_effects::create(Effect::Reverb, SONG.rate, &own);
        Self {
            device,
            controls,
            values: values(&own),
            now: Instant::now(),
        }
    }

    fn set(&mut self, id: u16, value: f64) {
        self.controls.set(id, value);
        self.values.insert(id, value);
    }

    /// Plays this on both sides for one picture and gives what comes out.
    fn play(&mut self, sound: impl Fn(usize) -> f32) -> [Vec<f32>; 2] {
        let sound: Vec<_> = (0..FRAMES).map(sound).collect();
        let [mut left, mut right] = [sound.clone(), sound];
        for (left, right) in left.chunks_mut(512).zip(right.chunks_mut(512)) {
            let now = Instant::now();
            self.device.process(&TRANSPORT, &[], now, left, right);
        }
        self.now += Duration::from_secs(1) / 30;
        [left, right]
    }

    fn news(&self) -> News<'_> {
        News {
            heard: &self.values,
            meters: self.controls.meters(),
            song: SONG,
            now: self.now,
            ask: self,
        }
    }

    fn room(&self) -> Room {
        Room::new(Numbers::of(&self.values, SONG))
    }

    /// The window hears the next picture.
    fn hear(&mut self, sounding: &mut Sounding, sound: impl Fn(usize) -> f32) -> Wants {
        self.play(sound);
        sounding.hear(&self.news(), &self.room())
    }

    /// The device keeps its sound only for somebody who has asked for a while.
    fn begin(&mut self) -> Sounding {
        let mut sounding = Sounding::default();
        for _ in 0..5 {
            self.hear(&mut sounding, silence);
        }
        sounding
    }
}

fn silence(_: usize) -> f32 {
    0.
}

fn noise(n: usize) -> f32 {
    let mut x = (n as u32).wrapping_mul(2_654_435_769) ^ 0x9e37_79b9;
    x = (x ^ (x >> 15)).wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 13)).wrapping_mul(0xc2b2_ae35);
    (x ^ (x >> 16)) as f32 / u32::MAX as f32 * 2. - 1.
}

/// 30 ms that begin and end softly.
fn hit(hertz: f32) -> impl Fn(usize) -> f32 {
    move |n| {
        let way = (n as f32 / (0.03 * RATE)).min(1.);
        let tone = (std::f32::consts::TAU * hertz * n as f32 / RATE).sin();
        0.8 * tone * (std::f32::consts::PI * way).sin().powi(2)
    }
}

/// Those that one sees.
fn seen(sounding: &Sounding) -> Vec<Crest> {
    let all = sounding.crests().into_iter();
    all.filter(|crest| crest.db > -65.).collect()
}

#[test]
fn a_hit_makes_one_crest_in_its_bands_that_runs_and_dies() {
    for space in [0., 1., 2., 3., 5.] {
        let mut bench = Bench::new(&[(TYPE, space), (DECAY, 2.)]);
        let mut sounding = bench.begin();
        assert!(seen(&sounding).is_empty());
        bench.hear(&mut sounding, hit(1000.));
        let middle = (space::depth(1000.) * 23.).round() as usize;
        let mut ages = Vec::new();
        for n in 1..90 {
            assert!(bench.hear(&mut sounding, silence).pictures || n > 60);
            let all = seen(&sounding);
            let far = all.iter().filter(|crest| crest.ridge.abs_diff(middle) > 3);
            assert_eq!(far.count(), 0, "space {space}, picture {n}: {all:?}");
            let own: Vec<_> = all.iter().filter(|it| it.ridge == middle).collect();
            assert!(own.len() < 2, "space {space}, picture {n}: {own:?}");
            ages.extend(own.first().map(|crest| crest.age));
        }
        // It is there for the two seconds in which the tail loses 60 dB, and goes on evenly.
        assert!((50..=62).contains(&ages.len()), "{ages:?}");
        let steps = ages[5..].windows(2).map(|two| two[1] - two[0]);
        assert!(steps.into_iter().all(|step| (step - 1. / 30.).abs() < 1e-6));
    }
}

/// The tail of each space goes up and down while it dies away, and that is nothing new.
#[test]
fn a_tail_brings_no_crests_of_its_own() {
    for preset in DEVICE.presets() {
        let knobs: Vec<_> = preset.to_sound().unwrap().knobs.into_iter().collect();
        let mut bench = Bench::new(&knobs);
        bench.set(WET, 100.);
        let mut sounding = bench.begin();
        for n in 0..3 {
            bench.hear(&mut sounding, |i| 0.5 * noise(n * FRAMES + i));
        }
        let [mut most, mut late] = [0; 2];
        for n in 0..90 {
            bench.hear(&mut sounding, silence);
            let all = seen(&sounding);
            most = most.max(all.len());
            // The space has taken in all of the noise by then.
            let is_new = |crest: &&Crest| crest.age < 0.001 && n > 14;
            late += all.iter().filter(is_new).count();
        }
        assert!(most <= 3 * RIDGES, "{}: {most}", preset.name);
        assert!(late <= 1, "{}: {late}", preset.name);
    }
}

#[test]
fn each_hit_of_four_has_a_crest_of_its_own() {
    let mut bench = Bench::new(&[(DECAY, 2.5)]);
    let mut sounding = bench.begin();
    for _ in 0..4 {
        bench.hear(&mut sounding, |n| 0.5 * noise(n));
        for _ in 0..11 {
            bench.hear(&mut sounding, silence);
        }
    }
    let count = |n: usize| seen(&sounding).iter().filter(|it| it.ridge == n).count();
    let counts: Vec<_> = (4..20).map(count).collect();
    println!("{counts:?}");
    assert!(
        counts.iter().filter(|count| **count == 4).count() > 11,
        "{counts:?}"
    );
}

#[test]
fn the_level_is_what_the_reverb_adds() {
    for wet in [100., 50., 20.] {
        for width in [0., 100.] {
            let mut bench = Bench::new(&[(WET, wet), (WIDTH, width), (DECAY, 1.)]);
            let mut sounding = bench.begin();
            let mut adds = f32::NEG_INFINITY;
            for n in 0..45 {
                let sides = bench.play(|i| 0.3 * noise(n * FRAMES + i));
                sounding.hear(&bench.news(), &bench.room());
                let peak = sides
                    .iter()
                    .flatten()
                    .fold(0_f32, |most, x| most.max(x.abs()));
                // It falls 24 dB in a second.
                adds = (adds - 0.8).max(20. * peak.log10());
            }
            let level = sounding.level.db().unwrap();
            // The peak of the last 85 ms, so it can fall two pictures later.
            assert!(
                (-0.1..1.7).contains(&(level - adds)),
                "Wet {wet}: {level} for {adds}"
            );
        }
    }
    let mut bench = Bench::new(&[(WET, 0.), (DRY, 100.)]);
    let mut sounding = bench.begin();
    for n in 0..10 {
        bench.hear(&mut sounding, |i| noise(n * FRAMES + i));
    }
    assert_eq!(sounding.level.db(), None, "the dry sound is no space");
}

#[test]
fn the_same_samples_again_are_no_sound() {
    let mut bench = Bench::new(&[]);
    let mut sounding = bench.begin();
    for n in 0..10 {
        bench.hear(&mut sounding, |i| 0.5 * noise(n * FRAMES + i));
    }
    let level = sounding.level.db().unwrap();
    let crests = sounding.crests().len();
    // The device does not run any more, and its last samples stay there.
    let mut wants = Wants::default();
    for n in 1..=120 {
        bench.now += Duration::from_secs(1) / 30;
        wants = sounding.hear(&bench.news(), &bench.room());
        if n == 30 {
            let fallen = level - sounding.level.db().unwrap();
            assert!((fallen - 24.).abs() < 0.1, "{fallen}");
        }
        assert!(sounding.crests().len() <= crests);
    }
    assert_eq!((sounding.level.db(), wants), (None, Wants::default()));
}

/// The space of a tone, over the picture of Tone.
#[test]
fn the_line_in_tone_is_highest_where_the_space_sounds() {
    for hertz in [200., 1000., 5000.] {
        let mut bench = Bench::new(&[]);
        let mut sounding = bench.begin();
        bench.hear(&mut sounding, hit(hertz));
        for _ in 0..3 {
            bench.hear(&mut sounding, silence);
        }
        let db = sounding.spectrum.db().iter().enumerate();
        let (loudest, _) = db.max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        let depth = loudest as f64 / 23.;
        assert!(
            (depth - space::depth(hertz.into())).abs() < 0.04,
            "{hertz} Hz is at {depth}"
        );
    }
}

#[test]
fn at_most_3300_points_move() {
    let bench = Bench::new(&[(DECAY, 20.)]);
    // Five in each frequency are the most that are kept.
    let five = |ridge| (0..5).map(move |n| (ridge, f64::from(n) * 0.3));
    let crests = (0..RIDGES).flat_map(five);
    let crests = crests.map(|(ridge, age)| Crest {
        ridge,
        age,
        db: -20.,
    });
    let crests: Vec<_> = crests.collect();
    assert!(crests.len() > 116);
    let with = With {
        other: None,
        speed: 40.,
        dry: 0.,
        is_ducking: true,
        on: true,
        is_still: false,
        held: None,
        crests,
        spectrum: Vec::new(),
        ducked: Vec::new(),
    };
    let b = live::bounds(Layout::EFFECT.stage());
    assert_eq!(pictures::crests(b, &bench.room(), &with).len(), 116);
    // And 26 points for each: 24 more in Tone, and 4 seconds of Ducking.
    assert!(116 * 26 + 24 + 122 <= 3300);
}

/// The window of this Reverb.
fn window<'a>(
    bench: &Bench,
    cx: &'a mut TestAppContext,
) -> (Entity<Panels>, Entity<Panel>, &'a mut VisualTestContext) {
    let own: Vec<_> = bench
        .values
        .iter()
        .map(|(id, value)| (*id, *value))
        .collect();
    open(cx, &own)
}

fn tell(panels: &Entity<Panels>, bench: &Bench, cx: &mut VisualTestContext) {
    panels.update(cx, |panels, cx| panels.hear(7, &bench.news(), cx));
    paint(cx);
}

#[gpui::test]
fn after_the_tail_nothing_asks_for_a_picture(cx: &mut TestAppContext) {
    let mut bench = Bench::new(&[(DECAY, 0.4), (DUCKING, 9.), (DUCKING_RELEASE, 100.)]);
    let (panels, panel, cx) = window(&bench, cx);
    let notices = Rc::new(Cell::new(0));
    let count = notices.clone();
    cx.update(|_, cx| {
        let (_, live) = panel.read(cx).family.as_ref().unwrap();
        let live = live.clone();
        cx.observe(&live, move |_, _| count.set(count.get() + 1))
            .detach();
    });
    let mut step = |sound: f32, cx: &mut VisualTestContext| {
        bench.play(|n| sound * noise(n));
        tell(&panels, &bench, cx);
        notices.replace(0)
    };
    for _ in 0..6 {
        step(0., cx);
    }
    let rest = made(&panel, cx);
    // A sound moves the crests, the line in Tone and the strip, and nothing else.
    let mut moved = 0;
    for n in 0..20 {
        moved += step(if n < 5 { 0.5 } else { 0. }, cx);
    }
    assert!(moved >= 20, "{moved}");
    let played = made(&panel, cx);
    let new = rest.iter().zip(&played).map(|(rest, played)| played > rest);
    let new: Vec<_> = new.collect();
    let [t, f] = [true, false];
    assert_eq!(new, [f, f, f, f, t, f, f, t, f, t]);
    // Four seconds until the strip has forgotten it, and the tail and the level are over sooner.
    for _ in 0..150 {
        step(0., cx);
    }
    let over = made(&panel, cx);
    for _ in 0..10 {
        assert_eq!(step(0., cx), 0);
    }
    assert_eq!(made(&panel, cx), over);
}

#[gpui::test]
fn freeze_without_a_sound_to_hold_changes_no_picture(cx: &mut TestAppContext) {
    let mut bench = Bench::new(&[]);
    let (panels, panel, cx) = window(&bench, cx);
    for _ in 0..6 {
        bench.play(silence);
        tell(&panels, &bench, cx);
    }
    let before = made(&panel, cx);
    bench.set(FREEZE, 1.);
    panels.update(cx, |panels, cx| panels.set_values(7, &bench.values, cx));
    for _ in 0..6 {
        bench.play(silence);
        tell(&panels, &bench, cx);
    }
    assert_eq!(made(&panel, cx), before);
    let is_quiet = |id| {
        cx.read(|cx| {
            panel
                .read(cx)
                .parameters
                .read(cx)
                .note(id)
                .is_some_and(|note| note.quiet.is_some())
        })
    };
    assert!(!is_quiet(DECAY));
}

#[gpui::test]
fn a_held_sound_is_level_and_the_landscape_comes_back(cx: &mut TestAppContext) {
    let mut bench = Bench::new(&[(DECAY, 3.), (WET, 50.)]);
    let (panels, panel, cx) = window(&bench, cx);
    for _ in 0..6 {
        bench.play(silence);
        tell(&panels, &bench, cx);
    }
    for n in 0..10 {
        bench.play(|i| 0.5 * noise(n * FRAMES + i));
        tell(&panels, &bench, cx);
    }
    assert!(cx.debug_bounds("high-decay").is_some());
    let quiet = |cx: &VisualTestContext| -> Vec<u16> {
        cx.read(|cx| {
            let params = panel.read(cx).parameters.read(cx);
            let is_quiet = |id: &u16| params.note(*id).is_some_and(|note| note.quiet.is_some());
            (0..22).filter(is_quiet).collect()
        })
    };
    let picture = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let panel = panel.read(cx);
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let own: &Reverb = panel.own(cx);
            let of = own
                .pictures(&shown, Layout::EFFECT)
                .into_iter()
                .map(|it| it.of);
            of.collect::<Vec<_>>()
        })
    };
    let before = picture(cx);
    let before_quiet = quiet(cx);
    bench.set(FREEZE, 1.);
    panels.update(cx, |panels, cx| panels.set_values(7, &bench.values, cx));
    for _ in 0..30 {
        bench.play(silence);
        tell(&panels, &bench, cx);
    }
    assert!(bench.controls.meters().held);
    let held = QUIET_WHILE_HELD.iter().chain(&before_quiet).copied();
    assert_eq!(
        quiet(cx),
        held.collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
    for grip in ["low-decay", "decay", "high-decay"] {
        assert!(
            cx.debug_bounds(grip).is_none(),
            "{grip} is at the end of nothing"
        );
    }
    assert!(cx.debug_bounds("pre-delay").is_some());

    // The ridges are as high as the space is loud, also after Wet, Distance or a cut has moved.
    // What the held sound has no use for moves nothing.
    for (id, value) in [
        (WET, 100.),
        (DISTANCE, 100.),
        (HIGH_CUT, 2000.),
        (DECAY, 0.5),
        (SIZE, 30.),
    ] {
        let last = picture(cx);
        bench.set(id, value);
        panels.update(cx, |panels, cx| panels.set_values(7, &bench.values, cx));
        for _ in 0..6 {
            bench.play(silence);
            tell(&panels, &bench, cx);
        }
        let is_moved = picture(cx)[3] != last[3];
        assert_eq!(is_moved, !QUIET_WHILE_HELD.contains(&id), "{id}");
        // The whole of them, because each has some of its neighbors.
        let [mut loud, mut drawn] = [0.; 2];
        cx.read(|cx| {
            let own: &Reverb = panel.read(cx).own(cx);
            let room = own.room(&bench.values, SONG);
            let levels = own.sounding.held.as_ref().unwrap().levels(&room);
            let power = |db: f64| 10_f64.powf(db / 10.);
            let now = own.sounding.spectrum.now().iter();
            loud = now.map(|db| power(f64::from(*db))).sum();
            drawn = levels.iter().map(|db| power(db - room.wet_db)).sum();
        });
        let more = 10. * (drawn / loud).log10();
        println!("{id}: {more}");
        assert!(more.abs() < 2., "{id}: {more} dB");
    }

    bench.set(FREEZE, 0.);
    for (id, value) in [
        (WET, 50.),
        (DISTANCE, 40.),
        (HIGH_CUT, 20_000.),
        (DECAY, 3.),
        (SIZE, 100.),
    ] {
        bench.set(id, value);
    }
    bench.set(DISTANCE, values(&[])[&DISTANCE]);
    panels.update(cx, |panels, cx| panels.set_values(7, &bench.values, cx));
    bench.play(silence);
    tell(&panels, &bench, cx);
    let after = picture(cx);
    assert_eq!((&after[3], &after[5]), (&before[3], &before[5]), "at once");
    assert!(cx.debug_bounds("high-decay").is_some());
    assert_eq!(quiet(cx), before_quiet);
}

/// Nothing travels, but a crest still fades.
#[gpui::test]
fn with_reduce_motion_the_crests_stand_still(cx: &mut TestAppContext) {
    let mut bench = Bench::new(&[]);
    let (panels, panel, cx) = window(&bench, cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    panel.update(cx, |_, cx| cx.notify());
    for n in 0..8 {
        bench.play(|i| if n == 6 { 0.5 * noise(i) } else { 0. });
        tell(&panels, &bench, cx);
    }
    let crests = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let shown = panel.read(cx).family.as_ref().unwrap().1.read(cx).shown();
            assert!(shown.is_still);
            let own: &Reverb = panel.read(cx).own(cx);
            let picture = own.pictures(&shown, Layout::EFFECT).remove(4);
            let shapes = (picture.draw)(live::bounds(picture.at)).into_iter();
            shapes
                .map(|(path, color)| (format!("{path:?}"), format!("{color:?}")))
                .collect::<Vec<_>>()
        })
    };
    for _ in 0..12 {
        bench.play(silence);
        tell(&panels, &bench, cx);
    }
    let first = crests(cx);
    bench.play(silence);
    tell(&panels, &bench, cx);
    let next = crests(cx);
    // The highest frequencies can be over by now.
    assert!(
        first.len() >= next.len() && next.len() > 10,
        "{} {}",
        first.len(),
        next.len()
    );
    for (place, color) in &next {
        assert!(first.iter().any(|before| before.0 == *place));
        assert!(!first.contains(&(place.clone(), color.clone())));
    }
}
