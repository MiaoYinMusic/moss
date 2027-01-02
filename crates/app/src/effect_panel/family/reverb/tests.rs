//! The window of the Reverb against the sound of the Reverb.

use super::bench::{SONG, TRANSPORT};
use super::room::{EDGE, REST};
use super::*;
use crate::effect_panel::tests::center;
use crate::ui_tests::automation::in_each_language;
use family::{stand::open_window, tests::drag};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::time::Instant;

pub(super) const DEVICE: Face = Face::Fx(Effect::Reverb);

/// A Reverb with these numbers and else as it is when it is new.
pub(super) fn values(own: &[(u16, f64)]) -> BTreeMap<u16, f64> {
    let new = Effect::Reverb.parameters().iter();
    let mut values: BTreeMap<_, _> = new.map(|p| (p.id, p.default)).collect();
    values.extend(own.iter().copied());
    values
}

fn room(own: &[(u16, f64)]) -> Room {
    Room::new(Numbers::of(&values(own), SONG))
}

pub(super) fn open<'a>(
    cx: &'a mut TestAppContext,
    own: &[(u16, f64)],
) -> (Entity<Panels>, Entity<Panel>, &'a mut VisualTestContext) {
    let (panels, cx) = open_window(cx, DEVICE, &REVERB);
    panels.update(cx, |panels, cx| panels.set_values(7, &values(own), cx));
    hear(&panels, SONG, cx);
    let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
    (panels, panel, cx)
}

fn hear(panels: &Entity<Panels>, song: Song, cx: &mut VisualTestContext) {
    let heard = BTreeMap::new();
    let news = News {
        song,
        ..News::quiet(&heard)
    };
    panels.update(cx, |panels, cx| panels.hear(7, &news, cx));
    paint(cx);
}

pub(super) fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn note<T>(
    panel: &Entity<Panel>,
    id: u16,
    cx: &VisualTestContext,
    read: impl Fn(&Note) -> T,
) -> Option<T> {
    cx.read(|cx| panel.read(cx).parameters.read(cx).note(id).map(read))
}

fn looks() -> [homes::Look; 2] {
    [&[][..], &[(SYNC, 1.)]].map(|values| homes::Look {
        values,
        ..homes::Look::default()
    })
}

#[gpui::test]
fn every_number_of_the_reverb_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str =
        "effect_panel::family::reverb::tests::every_number_of_the_reverb_has_one_place";
    homes::every_number_has_one_home(TEST, DEVICE, &REVERB, &looks(), cx);
}

#[gpui::test]
fn nothing_of_the_reverb_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &REVERB, &looks(), cx);
}

/// Two controls that lie on each other cannot both be pressed, and no name leaves its place.
#[gpui::test]
fn no_two_controls_of_the_reverb_overlap(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::family::reverb::tests::no_two_controls_of_the_reverb_overlap";
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let longest = [
        (TYPE, 3.),
        (DECAY, 20.),
        (LOW_DECAY, 400.),
        (LOW_CUT, 440.),
        (HIGH_CUT, 12_000.),
        (LOW_DECAY_HZ, 1000.),
        (DAMPING_HZ, 16_000.),
        (DUCKING, 24.),
        (DUCKING_RELEASE, 2000.),
    ];
    let short = [(DECAY, 0.2), (SYNC, 1.), (NOTE, 0.), (WET, 100.)];
    for own in [&[][..], &longest, &short] {
        let (_, _, cx) = open(cx, own);
        let window = cx.debug_bounds("effect-7").unwrap();
        let fixed = ["effect-power", "effect-close", "preset-name"];
        let fixed = fixed.into_iter().chain(["preset-previous", "preset-next"]);
        let knobs = (0..22).map(|id| format!("knob-{id}"));
        let names: Vec<_> = fixed.map(String::from).chain(knobs).collect();
        let all = names.iter().filter_map(|name| {
            let bounds = cx.debug_bounds(name.clone().leak())?;
            Some((bounds, name))
        });
        let all: Vec<_> = all.collect();
        assert_eq!(all.len(), 26, "one of Pre-Delay and Note is hidden");
        for (n, (one, name)) in all.iter().enumerate() {
            let is_inside = window.contains(&one.origin) && window.contains(&one.bottom_right());
            assert!(is_inside, "{name} leaves the window");
            for (other, other_name) in &all[n + 1..] {
                let both = one.intersect(other).size;
                // A dial keeps room for a long name, and the button beside it lies on that.
                let is_dial = [one, other].iter().any(|it| it.size.height > px(100.));
                let least = px(if is_dial { 12. } else { 0.5 });
                let is_free = both.width < least || both.height < px(0.5);
                assert!(
                    is_free,
                    "{name} {one:?} and {other_name} {other:?} with {own:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn high_decay_up_makes_the_time_longer_and_the_number_smaller(cx: &mut TestAppContext) {
    let (_, panel, cx) = open(cx, &[]);
    let says = |cx: &VisualTestContext| note(&panel, DAMPING, cx, |note| note.says.clone());
    assert_eq!(says(cx).flatten().as_deref(), Some("1.6 s"));
    drag(cx, "knob-4", point(px(0.), px(-30.)));
    paint(cx);
    let damping = cx.read(|cx| panel.read(cx).parameters.read(cx).value(DAMPING));
    assert!(damping < 45., "{damping}");
    let seconds = Numbers::of(&values(&[(DAMPING, damping)]), SONG).seconds(7000.);
    assert_eq!(says(cx).flatten(), Some(self::seconds(seconds)));
    assert!(seconds > 1.7, "{seconds}");
}

#[gpui::test]
fn a_number_without_room_for_all_digits_says_them_in_the_tip(cx: &mut TestAppContext) {
    let values = [
        (LOW_CUT, 888.84),
        (HIGH_CUT, 12_345.),
        (DAMPING_HZ, 999.6),
        (DIFFUSION, 85.3),
        (SHIMMER, 0.),
        (WIDTH, 70.),
    ];
    let (_, panel, cx) = open(cx, &values);
    let texts = |id| {
        let both = |note: &Note| (note.says.clone(), note.tip.clone());
        note(&panel, id, cx, both).unwrap_or_default()
    };
    let some = |says: &str, tip: &str| (Some(says.to_owned()), Some(tip.to_owned()));
    assert_eq!(texts(LOW_CUT), some("889 Hz", "Low Cut 888.8 Hz"));
    assert_eq!(texts(HIGH_CUT), some("12.3 kHz", "High Cut 12.345 kHz"));
    assert_eq!(texts(DIFFUSION), some("85 %", "Diffusion 85.3 %"));
    assert_eq!(texts(SHIMMER), (Some("Off".to_owned()), None));
    assert_eq!(texts(WIDTH), (None, None));
}

#[gpui::test]
fn typed_seconds_become_the_damping_that_sounds_so(cx: &mut TestAppContext) {
    let (_, panel, cx) = open(cx, &[(SHIMMER, 30.), (MODULATION, 60.)]);
    let read = |id, text: &str| {
        let typed = |note: &Note| note.typed.clone().and_then(|typed| typed(text));
        note(&panel, id, cx, typed).flatten()
    };
    let sounds = |id, hertz, value| {
        let own = [(SHIMMER, 30.), (MODULATION, 60.), (id, value)];
        Numbers::of(&values(&own), SONG).seconds(hertz)
    };
    for (text, wanted) in [
        ("1.8 s", 1.8),
        ("1800 ms", 1.8),
        ("0.9", 0.9),
        ("2.1s", 2.1),
    ] {
        let seconds = sounds(DAMPING, 7000., read(DAMPING, text).unwrap());
        assert!(
            (seconds / wanted - 1.).abs() < 0.01,
            "{text} sounds {seconds}"
        );
    }
    let low = sounds(LOW_DECAY, 250., read(LOW_DECAY, "3 s").unwrap());
    assert!((low / 3. - 1.).abs() < 0.01, "{low}");
    // The nearer end of the range for a time that no number gives.
    assert_eq!(read(DAMPING, "19 s"), Some(0.));
    assert_eq!(read(LOW_DECAY, "0.001 s"), Some(25.));
    // Per cent mean the number of the song.
    assert_eq!(read(DAMPING, "50 %"), None);
}

#[gpui::test]
fn a_bus_that_only_gets_sends_says_where_dry_is(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &[(DRY, 0.), (WET, 100.)]);
    let quiet = |cx: &VisualTestContext| note(&panel, DRY, cx, |note| note.quiet).flatten();
    assert_eq!(quiet(cx), None, "a track without its dry sound");
    let mut data = cx.read(|cx| panel.read(cx).data.clone());
    data.fitted = vec![(DRY, Some(0.)), (WET, Some(100.))];
    data.values = values(&[(DRY, 0.), (WET, 100.)]);
    panels.update(cx, |panels, cx| panels.set_data(vec![data], cx));
    hear(&panels, SONG, cx);
    assert_eq!(quiet(cx), Some(space::from_the_track()));
    let aside = cx.read(|cx| (REVERB.aside)(panel.read(cx)));
    assert_eq!(aside, Some(space::from_the_track()));
}

#[test]
fn no_point_of_the_rim_passes_675() {
    let presets = DEVICE.presets();
    assert!(presets.len() > 10);
    let presets = presets
        .iter()
        .map(|preset| preset.to_sound().unwrap().knobs);
    let ends = [
        values(&[(DECAY, 20.), (LOW_DECAY, 400.)]),
        values(&[
            (DECAY, 20.),
            (LOW_DECAY, 400.),
            (PRE_DELAY, 250.),
            (TYPE, BLOOM),
        ]),
        values(&[(DECAY, 0.2), (DAMPING, 100.), (SIZE, 0.)]),
        values(&[(LOW_DECAY_HZ, 1000.), (DAMPING_HZ, 1000.)]),
    ];
    for numbers in presets.chain(ends) {
        let room = Room::new(Numbers::of(&numbers, SONG));
        for edge in [REST, EDGE] {
            let speed = room.speed(edge);
            let right = room.rim.iter().map(|end| room.end(*end, speed).0);
            let right = right.fold(0., f32::max);
            assert!(
                (f64::from(right) - edge).abs() < 0.01,
                "{right} of {edge}: {numbers:?}"
            );
        }
    }
}

/// The time at which the rim stands, read from the marks on the floor.
fn read_rim(room: &Room, hertz: f64, speed: f64) -> f64 {
    let marks: Vec<_> = pictures::ruler(room.start, speed).take(2).collect();
    let [(zero, _), (first, says)] = &marks[..] else {
        panic!("a ruler without marks");
    };
    let number: f64 = says.split(' ').next().unwrap().parse().unwrap();
    let step = if says.ends_with("ms") {
        number / 1000.
    } else {
        number
    };
    let depth = space::depth(hertz);
    let nearest = |a: &&room::End, b: &&room::End| {
        (a.depth - depth).abs().total_cmp(&(b.depth - depth).abs())
    };
    let end = room.rim.iter().min_by(nearest).unwrap();
    let (x, _) = room.end(*end, speed);
    let lean = 31. * end.depth as f32;
    f64::from((x - lean - zero) / (first - zero)) * step
}

/// What the device makes of one sample.
fn impulse(own: &[(u16, f64)], seconds: f64) -> Vec<f64> {
    let (mut device, _) = moss_effects::create(Effect::Reverb, SONG.rate, own);
    let mut left = vec![0.; (seconds * SONG.rate) as usize];
    left[0] = 1.;
    let mut right = left.clone();
    for (left, right) in left.chunks_mut(512).zip(right.chunks_mut(512)) {
        device.process(&TRANSPORT, &[], Instant::now(), left, right);
    }
    left.into_iter().map(f64::from).collect()
}

/// Only the sound around this frequency, a third of an octave wide and more.
fn around(sound: &[f64], hertz: f64) -> Vec<f64> {
    let w = std::f64::consts::TAU * hertz / SONG.rate;
    let alpha = w.sin() / (2. * 4.);
    let [a1, a2] = [-2. * w.cos(), 1. - alpha].map(|it| it / (1. + alpha));
    let b = alpha / (1. + alpha);
    (0..2).fold(sound.to_vec(), |sound, _| {
        let (mut x, mut y) = ([0.; 2], [0.; 2]);
        let step = |now: f64| {
            let out = b * (now - x[1]) - a1 * y[0] - a2 * y[1];
            (x, y) = ([now, x[0]], [out, y[0]]);
            out
        };
        sound.into_iter().map(step).collect()
    })
}

/// Twice the time from 5 to 35 dB below the whole of it.
fn decay(sound: &[f64]) -> f64 {
    let whole: f64 = sound.iter().map(|x| x * x).sum();
    let mut rest = whole;
    let left = sound.iter().map(|x| {
        rest -= x * x;
        10. * (rest / whole).max(1e-30).log10()
    });
    let left: Vec<_> = left.collect();
    let [from, to] = [-5., -35.].map(|db| left.iter().position(|left| *left < db).unwrap());
    2. * (to - from) as f64 / SONG.rate
}

#[test]
fn the_rim_is_the_decay_of_the_engine() {
    for own in [
        vec![(TYPE, 1.), (DECAY, 2.6), (LOW_DECAY, 70.), (DAMPING, 60.)],
        vec![
            (TYPE, 2.),
            (DECAY, 1.8),
            (DAMPING, 20.),
            (DAMPING_HZ, 3000.),
        ],
        vec![
            (TYPE, 3.),
            (DECAY, 2.),
            (LOW_DECAY, 200.),
            (LOW_DECAY_HZ, 500.),
        ],
    ] {
        let own = [
            own,
            vec![(DRY, 0.), (WET, 100.), (DISTANCE, 100.), (MODULATION, 0.)],
        ]
        .concat();
        let sound = impulse(&own, 6.);
        let room = room(&own);
        for hertz in [300., 800., 2000., 6000.] {
            let measured = decay(&around(&sound, hertz));
            let drawn = read_rim(&room, hertz, room.speed(REST));
            let error = drawn / measured - 1.;
            assert!(
                error.abs() < 0.12,
                "{hertz} Hz rings {measured:.2} s, and the rim says {drawn:.2} s: {own:?}"
            );
        }
    }
}

/// The small picture of Texture against what the device makes of one sample, in five parts of 40 ms.
#[test]
fn texture_shows_how_much_sound_comes_when() {
    for (space, distance) in (0..6).flat_map(|space| [(space, 30.), (space, 90.)]) {
        let own = [
            (TYPE, f64::from(space)),
            (DISTANCE, distance),
            (DECAY, 3.),
            (PRE_DELAY, 0.),
            (LOW_CUT, 20.),
            (HIGH_CUT, 20_000.),
            (MODULATION, 0.),
            (DRY, 0.),
            (WET, 100.),
        ];
        let sound = impulse(&own, 0.3);
        let (dense, [single, _]) = pictures::first_200_ms(&room(&own));
        let level = |energy: f64| 10. * energy.max(1e-9).log10();
        for part in 0..5 {
            let heard = &sound[1920 * part..1920 * (part + 1)];
            let heard = level(heard.iter().map(|x| x * x).sum());
            let is_there = |(ms, _): &&(f64, f64)| (*ms / 40.) as usize == part;
            let single = single.iter().filter(is_there).map(|(_, gain)| gain);
            let all = dense[4 * part..4 * part + 4].iter().chain(single);
            let drawn = level(all.map(|gain| gain * gain).sum());
            let error = drawn - heard;
            assert!(
                error.abs() < 6.,
                "space {space} at {distance} %, part {part}: {heard:.1} dB, drawn {drawn:.1} dB"
            );
        }
    }
}

#[test]
fn wet_0_lays_the_ridges_on_the_floor() {
    let quiet = room(&[(WET, 0.)]);
    assert!(!quiet.has_front());
    assert!(quiet.ridges.iter().all(|ridge| room::lift(ridge.db) == 0.));
    // Its end still says how long it would ring.
    assert_eq!(quiet.rim, room(&[]).rim);
    assert!(
        room(&[])
            .ridges
            .iter()
            .any(|ridge| room::lift(ridge.db) > 20.)
    );
}

#[test]
fn bloom_rises_and_the_others_are_there_at_once() {
    let rises = |space: f64, decay| {
        let room = room(&[(TYPE, space), (DECAY, decay), (SIZE, 200.)]);
        (room.rises(room.corners[1]), room.has_front())
    };
    assert_eq!(rises(1., 2.4), (None, true));
    let (Some(rise), false) = rises(BLOOM, 6.) else {
        panic!("Bloom begins with a front");
    };
    assert!((0.1..2.).contains(&rise), "{rise}");
}

/// The window counts how often it has made each of its pictures.
pub(super) fn made(panel: &Entity<Panel>, cx: &mut VisualTestContext) -> [usize; 10] {
    paint(cx);
    cx.read(|cx| {
        let (_, live) = panel.read(cx).family.as_ref().unwrap();
        std::array::from_fn(|n| live.read(cx).kept.times_made(n))
    })
}

#[gpui::test]
fn a_level_redraws_no_landscape(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &[]);
    let heard = BTreeMap::new();
    let first = made(&panel, cx);
    assert!(first.iter().all(|times| *times > 0), "{first:?}");
    for n in 0..10 {
        let news = News {
            meters: Meters {
                output: [0.1 * n as f32; 2],
                ..Meters::default()
            },
            song: Song {
                beat: f64::from(n),
                is_playing: true,
                bpm: 90. + f64::from(n),
                ..SONG
            },
            ..News::quiet(&heard)
        };
        panels.update(cx, |panels, cx| panels.hear(7, &news, cx));
        assert_eq!(made(&panel, cx), first);
    }
    // Width is no part of any picture, and the cuts are none of the length of the tail.
    let wide = values(&[(WIDTH, 60.)]);
    panels.update(cx, |panels, cx| panels.set_values(7, &wide, cx));
    assert_eq!(made(&panel, cx), first);
    let longer = values(&[(WIDTH, 60.), (DECAY, 3.)]);
    panels.update(cx, |panels, cx| panels.set_values(7, &longer, cx));
    let after = made(&panel, cx);
    assert_eq!(after[3], first[3] + 1, "the tail is made again");
    assert_eq!(made(&panel, cx), after);
}

/// A picture is made again only when its numbers change, so they have to have all that is in it.
#[gpui::test]
fn what_one_turns_is_drawn_again(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &[(SYNC, 1.)]);
    let mut draw = |own: &[(u16, f64)], bpm| {
        panels.update(cx, |panels, cx| panels.set_values(7, &values(own), cx));
        hear(&panels, Song { bpm, ..SONG }, cx);
        let pictures = cx.read(|cx| {
            let (_, live) = panel.read(cx).family.as_ref().unwrap();
            Reverb::default().pictures(&live.read(cx).shown(), LAYOUT)
        });
        let drawn = pictures.into_iter().map(|picture| {
            let shapes = (picture.draw)(live::bounds(picture.at));
            (picture.of, format!("{shapes:?}"))
        });
        drawn.collect::<Vec<_>>()
    };
    let start = [(SYNC, 1.), (DUCKING, 6.), (SHIMMER, 20.)];
    let before = draw(&start, SONG.bpm);
    let compare = |now: Vec<(Vec<f64>, String)>, what: &str| {
        for (n, (old, new)) in before.iter().zip(now).enumerate() {
            let is_same = old.1 == new.1;
            assert!(is_same || old.0 != new.0, "{what} and picture {n}");
        }
    };
    for p in Effect::Reverb.parameters() {
        let now = values(&start)[&p.id];
        let far = if now < p.from_unit(0.6) { 0.9 } else { 0.2 };
        let turned = [&start[..], &[(p.id, p.from_unit(far))]].concat();
        compare(draw(&turned, SONG.bpm), p.name);
    }
    let slower = draw(&start, 60.);
    assert!((0..before.len()).any(|n| before[n].1 != slower[n].1));
    compare(slower, "the tempo");
}

/// The grips at the end of the tail: what each turns, and which corner it stands at.
const RIM: [(u16, usize, Option<u16>); 3] = [
    (LOW_DECAY, 0, Some(LOW_DECAY_HZ)),
    (DECAY, 1, None),
    (DAMPING, 2, Some(DAMPING_HZ)),
];

/// A pull at one of them: the room and the scale that one sees with the hand there.
fn pulled(own: &Rc<Room>, (id, corner, moves): (u16, usize, Option<u16>), to: Pos) -> (Room, f64) {
    let speed = own.speed(REST);
    let turn = grips::end_of_tail(own.clone(), speed, id, own.corners[corner], moves);
    let mut numbers = own.numbers.clone();
    for (id, value) in turn(to) {
        let p = &Effect::Reverb.parameters()[usize::from(id)];
        numbers.values.insert(id, p.clamp(value));
    }
    let now = Room::new(numbers);
    let speed = speed.min(now.speed(EDGE));
    (now, speed)
}

fn is_at_an_end(id: u16, room: &Room) -> bool {
    let p = &Effect::Reverb.parameters()[usize::from(id)];
    let unit = p.to_unit(room.numbers.values[&id]);
    !(0.0005..0.9995).contains(&unit)
}

#[test]
fn beyond_the_edge_the_grip_waits_and_the_time_doubles_after_90_points() {
    let own = Rc::new(room(&[(DECAY, 1.), (LOW_DECAY, 100.), (DAMPING, 20.)]));
    let (_, y) = own.end(own.corners[1], own.speed(REST));
    let pull = |x: f32| {
        let (now, speed) = pulled(&own, RIM[1], point(px(x), px(y)));
        let (x, _) = now.end(now.corners[1], speed);
        (now.corners[1].seconds, x)
    };
    let (seconds, x) = pull(EDGE as f32);
    let (twice, still) = pull(EDGE as f32 + 90.);
    assert!((twice / seconds - 2.).abs() < 0.05, "{seconds} and {twice}");
    assert!((x - still).abs() < 3., "the grip went from {x} to {still}");
}

/// What the window asks the song for, and whether that is final.
fn turns(events: impl Iterator<Item = PanelEvent>) -> Vec<(Vec<u16>, bool)> {
    let turn = |event| match event {
        PanelEvent::Turn {
            knobs, finished, ..
        } => Some((knobs.into_iter().map(|(id, _)| id).collect(), finished)),
        _ => None,
    };
    events.filter_map(turn).collect()
}

#[gpui::test]
fn a_pull_is_one_step(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx, &[]);
    let mut events = cx.events(&panels);
    drag(cx, "low-decay", point(px(-40.), px(-10.)));
    paint(cx);
    let turns = turns(std::iter::from_fn(|| events.try_recv().ok()));
    let last: Vec<_> = turns.iter().filter(|(_, is_final)| *is_final).collect();
    assert_eq!(last, [&(vec![LOW_DECAY, LOW_DECAY_HZ], true)], "{turns:?}");
}

#[gpui::test]
fn escape_gives_back_both_numbers_without_a_step(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &[]);
    let now =
        |cx: &VisualTestContext| cx.read(|cx| panel.read(cx).parameters.read(cx).values().clone());
    let before = now(cx);
    let mut events = cx.events(&panels);
    let at = center(cx, "high-decay");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    let to = at + point(px(30.), px(20.));
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    let changed = now(cx);
    assert!(
        [DAMPING, DAMPING_HZ]
            .iter()
            .all(|id| changed[id] != before[id])
    );
    panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert_eq!(now(cx), before);
    let turns = turns(std::iter::from_fn(|| events.try_recv().ok()));
    assert!(turns.iter().all(|(_, is_final)| !is_final), "{turns:?}");
}

/// While a hand pulls, the grip and with it the picture are below it, with each of our presets.
#[gpui::test]
fn each_grip_stays_under_the_hand(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &[]);
    // The scale of the next preset is there at once.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let rim = [(-60., -12.), (-25., 0.), (25., 9.), (0., -20.)];
    let across = [(-20., 0.), (-7., 0.), (7., 0.), (30., 0.)];
    let up = [(0., -25.), (0., -8.), (0., 8.), (0., 25.)];
    let grips = [
        ("low-decay", vec![LOW_DECAY, LOW_DECAY_HZ], rim),
        ("decay", vec![DECAY], across),
        ("high-decay", vec![DAMPING, DAMPING_HZ], rim),
        ("cut-5", vec![LOW_CUT], up),
        ("cut-6", vec![HIGH_CUT], up),
        ("pre-delay", vec![PRE_DELAY], across),
        ("pre-delay", vec![NOTE], across),
    ];
    let mut there = [0; 7];
    for (count, preset) in DEVICE.presets().iter().enumerate() {
        for (n, (grip, ids, ways)) in grips.iter().enumerate() {
            let mut own = values(&[]);
            own.extend(preset.to_sound().unwrap().knobs);
            own.insert(SYNC, f64::from(u8::from(ids[0] == NOTE)));
            panels.update(cx, |panels, cx| panels.set_values(7, &own, cx));
            hear(&panels, SONG, cx);
            paint(cx);
            let at = center(cx, grip);
            for by in &ways[count % 2 * 2..][..2] {
                let to = at + point(px(by.0), px(by.1));
                cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
                cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
                paint(cx);
                let beside = center(cx, grip) - to;
                let off = f32::from(beside.x).hypot(f32::from(beside.y));
                there[n] += usize::from(off < 0.5);
                let (room, speed) = cx.read(|cx| {
                    let panel = panel.read(cx);
                    let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
                    let values = panel.parameters.read(cx).values();
                    let speed = f64::from(shown.scale(ROOM));
                    (Room::new(Numbers::of(values, SONG)), speed)
                });
                // Allowed: a number has no more to give, or the picture is full.
                let is_done = match ids[0] {
                    NOTE => {
                        let x = |note: usize| {
                            let mut numbers = room.numbers.clone();
                            numbers.values.insert(NOTE, note as f64);
                            room::early_x(numbers.echoes().pre_ms) as f32
                        };
                        let own = x(room.numbers.values[&NOTE] as usize);
                        let away = |x: f32| (x - own + f32::from(beside.x)).abs();
                        let items = Effect::Reverb.parameters()[usize::from(NOTE)].items();
                        // No other note is nearer.
                        (0..items.unwrap().len()).all(|note| away(x(note)) >= off - 0.01)
                    }
                    _ => ids.iter().any(|&id| is_at_an_end(id, &room)),
                };
                let is_full = ids[0] != NOTE && room.speed(EDGE) <= speed * 1.001;
                assert!(
                    off < 0.5 || is_done || is_full,
                    "{}: {grip} is {beside:?} beside the hand after {by:?}",
                    preset.name
                );
                panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
                cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
                paint(cx);
                let now = cx.read(|cx| panel.read(cx).parameters.read(cx).values().clone());
                assert_eq!(now, own, "{}: Escape after {grip}", preset.name);
            }
        }
    }
    // And that is not the rule. A note has no place for each hand.
    let enough = there[..6]
        .iter()
        .all(|there| *there > DEVICE.presets().len());
    assert!(enough, "{there:?} of {}", 2 * DEVICE.presets().len());
}

/// A pretended hand on every number at once.
static OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for p in Effect::Reverb.parameters() {
            notes.entry(p.id).or_default().hand = Some("Anna".into());
        }
        notes
    },
    ..REVERB
};

#[gpui::test]
fn the_hand_of_somebody_else_is_at_every_number(cx: &mut TestAppContext) {
    let (panels, cx) = open_window(cx, DEVICE, &OTHERS);
    let mut seen = std::collections::BTreeSet::new();
    for synced in [0., 1.] {
        panels.update(cx, |panels, cx| {
            panels.set_values(7, &values(&[(SYNC, synced)]), cx)
        });
        hear(&panels, SONG, cx);
        paint(cx);
        for p in Effect::Reverb.parameters() {
            let tag: &'static str = format!("hand-{}", p.id).leak();
            if let Some(tag) = cx.debug_bounds(tag) {
                assert!(tag.size.width > px(20.), "{}", p.name);
                seen.insert(p.id);
            }
        }
    }
    let all: Vec<_> = Effect::Reverb.parameters().iter().map(|p| p.id).collect();
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), all);
}
