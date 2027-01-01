//! What one sees of a sample, and how one looks closer.

use super::controls::START;
use super::example::sound;
use super::tests::{Stand, let_go, numbers, paint, place, played_as, pull};
use super::wave::{Fade, LEFT, Outline, WIDE};
use super::zoom::Zoom;
use super::*;
use crate::commands::ZoomToFit;
use crate::effect_panel::tests::{center, click};
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use instrument::waveform::View;
use moss_project_model::{FileHash, Sound as Recording, Zone};

/// A Sampler with the samples of the example.
fn choir() -> PanelData {
    let face = Face::Instrument(Instrument::Sampler);
    let mut all = family::preview::data(face, 7, crate::effect_panel::Sound::default());
    example::samples(&mut all);
    all
}

/// How often the window has made its picture `n`.
pub(super) fn made(stand: &Stand, n: usize, cx: &VisualTestContext) -> usize {
    stand.read(cx, |panel, cx| {
        let live = panel.family.as_ref().unwrap().1.read(cx);
        live.kept.times_made(n)
    })
}

pub(super) fn part(stand: &Stand, cx: &VisualTestContext) -> View {
    stand.read(cx, |panel, cx| {
        let view = sample(&panel.data, panel.open).unwrap();
        panel.own::<live::Sounding>(cx).zoom.of(view)
    })
}

fn wheel(cx: &mut VisualTestContext, at: Pos, delta: Pos, modifiers: Modifiers) {
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(delta),
        modifiers,
        ..Default::default()
    });
    paint(cx);
}

const ZOOMS: Modifiers = Modifiers {
    alt: true,
    control: true,
    shift: false,
    platform: false,
    function: false,
};

#[gpui::test]
fn a_resting_wave_is_made_once(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let first = [0, 1, 2].map(|n| made(&stand, n, cx));
    assert!(first.iter().all(|times| *times > 0), "{first:?}");
    for _ in 0..5 {
        paint(cx);
    }
    // Nothing of these numbers is in the picture.
    stand.set(cx, &[(CUTOFF, 900.), (LEVEL, -3.)]);
    assert_eq!([0, 1, 2].map(|n| made(&stand, n, cx)), first);
    // The loop is another picture than the wave.
    stand.change(cx, |data| data.zones[1].zone.crossfade = 480);
    let next = [first[0], first[1] + 1, first[2]];
    assert_eq!([0, 1, 2].map(|n| made(&stand, n, cx)), next);
    stand.set(cx, &[(VELOCITY, 20.)]);
    assert_eq!(made(&stand, 0, cx), first[0] + 1);
}

#[gpui::test]
fn a_border_in_another_set_redraws_the_lines_without_grips(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        example::slices(data);
        data.zones.remove(8);
    });
    stand.show(cx, example::open(1));
    // The sixth picture holds the lines of the slices.
    let before = made(&stand, 5, cx);
    assert!(before > 0);
    assert!(place(cx, "border-7").is_some());
    assert!(place(cx, "border-8").is_none());
    stand.change(cx, |data| data.zones[8].zone.start += 400);
    assert_eq!(made(&stand, 5, cx), before + 1);
    assert!(place(cx, "border-8").is_none());
}

#[gpui::test]
fn one_sample_can_be_seen_when_zoomed_in(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let (samples, peaks) = sound(4.2, |t, _| {
        f64::from(u8::from((t * 48_000.).round() == 100_000.))
    });
    stand.change(cx, |data| {
        data.zones[1].samples = Some(samples);
        data.zones[1].peaks = Some(peaks);
    });
    // Right over it.
    let view = stand.data.zones[1].clone();
    let x = View::whole(view.frames()).along(100_000.);
    let wave = place(cx, "wave").unwrap();
    assert_eq!(wave.size.width, px(WIDE));
    let at = point(wave.left() + px(x), wave.center().y);
    for _ in 0..40 {
        wheel(cx, at, point(px(0.), px(60.)), ZOOMS);
    }
    let part = part(&stand, cx);
    assert_eq!(part.span, 100.);
    assert!(
        (part.along(100_000.) - x).abs() < 9.,
        "it stays below the hand"
    );
    let seen = Outline::of(&view, part, 238., 50., true);
    assert!(seen.back.is_none(), "a line");
    let top = (0..seen.front.len()).min_by(|a, b| seen.front[*a].total_cmp(&seen.front[*b]));
    let top = top.unwrap() as f32;
    assert!((top - part.along(100_000.)).abs() <= 0.5);
    // Its neighbours are silent, 8.38 points further.
    for frame in [99_999., 100_001.] {
        let y = seen.front[part.along(frame).round() as usize];
        assert!((y - seen.mid).abs() < 8., "{y}");
    }
}

#[gpui::test]
fn z_goes_there_and_back(cx: &mut TestAppContext) {
    for layout in [LARGE, LOW] {
        let (mut stand, cx) = Stand::new(cx, layout);
        assert!(place(cx, "wave-bar").is_none() && place(cx, "whole-sample").is_none());
        let panel = stand.panel(cx);
        cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, START, w, cx)));
        paint(cx);
        let z = |cx: &mut VisualTestContext| {
            cx.dispatch_action(ZoomToFit);
            paint(cx);
        };
        z(cx);
        // Around the end of the loop, which is at 3.6 of 4.2 s.
        let near = part(&stand, cx);
        assert_eq!(near.span, 201_600. / 6.);
        assert!((near.along(172_800.) - WIDE * 0.5).abs() < 1.);
        assert!(place(cx, "wave-bar").is_some());
        // The one with the keys is at the edge now, and Z would not come here without it.
        assert!(place(cx, "grip-60105").is_some());
        // Another part is where the next ones go back to.
        let wave = center(cx, "wave");
        wheel(cx, wave, point(px(30.), px(0.)), Modifiers::none());
        let other = part(&stand, cx);
        assert!(other.first < near.first && other.span == near.span);
        z(cx);
        assert!(part(&stand, cx).is_whole());
        z(cx);
        assert_eq!(part(&stand, cx), other);
        click(cx, "whole-sample");
        assert!(part(&stand, cx).is_whole());
        assert!(place(cx, "whole-sample").is_none());
        // Another file is whole.
        z(cx);
        stand.change(cx, |data| data.zones[1].zone.file = FileHash([77; 32]));
        assert!(part(&stand, cx).is_whole());
    }
}

#[gpui::test]
fn the_bar_moves_what_one_sees_and_escape_moves_it_back(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    let wave = place(cx, "wave").unwrap();
    for _ in 0..4 {
        wheel(cx, wave.center(), point(px(0.), px(50.)), ZOOMS);
    }
    let before = part(&stand, cx);
    let thumb = place(cx, "wave-thumb").unwrap();
    let shown = (WIDE as f64 * before.span / before.frames as f64) as f32;
    assert!((f32::from(thumb.size.width) - shown).abs() < 1.);
    let to = pull(cx, thumb.center(), (100., 0.));
    let moved = part(&stand, cx);
    assert!(moved.first > before.first);
    let now = place(cx, "wave-thumb").unwrap();
    assert!((now.left() - thumb.left() - px(100.)).abs() < px(1.));
    assert!((stand.panels).update(cx, |panels, cx| panels.escape(cx)));
    paint(cx);
    assert_eq!(part(&stand, cx), before);
    let_go(cx, to);
    // A press beside the bright part brings it there.
    let end = point(wave.right() - px(1.), thumb.center().y);
    pull(cx, end, (0., 0.));
    let_go(cx, end);
    let last = part(&stand, cx);
    assert_eq!(last.first + last.span, last.frames as f64);
}

/// The old picture had it as well, and both read the same columns.
#[test]
fn neighbouring_frames_are_apart_inside_one_block_of_peaks() {
    let (mut data, mut all) = (vec![0.; 96_000], choir());
    data[24_000 * 2] = 0.25;
    data[24_001 * 2 + 1] = -0.75;
    let mut peaks = moss_project_session::Peaks::new();
    peaks.append(&data).unwrap();
    let mut view = all.zones.remove(0);
    view.zone.end = 48_000;
    view.samples = Some(data.into());
    view.peaks = Some(peaks.into());
    // Four samples on a point, so there is a surface.
    let mut part = View::whole(48_000);
    part.zoom(0.5, 48_000. / (4. * f64::from(WIDE)));
    let seen = Outline::of(&view, part, 238., 0., false);
    let x = part.along(24_000.).round() as usize;
    let back = seen.back.unwrap();
    assert!(seen.front[x] < seen.mid && back[x] > seen.mid);
    assert!(seen.front[x - 2] == seen.mid && back[x + 2] == seen.mid);
    // The softer one is higher than its share, because one sees the root of it.
    let share = (seen.mid - seen.front[x]) / (back[x] - seen.mid);
    assert!((share - (0.25_f32 / 0.75).sqrt()).abs() < 0.01, "{share}");
}

/// Each frame of this file says where it is, so one hears where the loop goes.
#[test]
fn a_fade_is_where_one_hears_it() {
    const ALL: usize = 120_000;
    const FADE: u64 = 9_600;
    let knobs = numbers(&[
        (FILTER, FILTER_OFF),
        (VELOCITY, 0.),
        (AMP_ENV[0], 0.),
        (AMP_ENV[2], 100.),
    ]);
    let ramp = (0..ALL).flat_map(|n| [0.1 + 0.8 * n as f32 / ALL as f32; 2]);
    let ramp: Vec<f32> = ramp.collect();
    // In front of the second loop there is too little for its fade.
    for (before, release) in [(30_000, None), (30_000, Some(true)), (4_000, Some(true))] {
        for reverse in [false, true] {
            let mut view = choir().zones.remove(1);
            let sustain = match reverse {
                true => (40_000, ALL as u64 - before),
                false => (before, 80_000),
            };
            view.zone = Zone {
                reverse,
                start: 0,
                end: ALL as u64,
                sustain: Some(sustain),
                crossfade: FADE,
                ..view.zone
            };
            view.release = release;
            view.samples = Some(ramp.clone().into());
            let mut peaks = moss_project_session::Peaks::new();
            peaks.append(&ramp).unwrap();
            view.peaks = Some(peaks.into());
            let play = |data| {
                let sound = Recording::new(view.id, view.zone);
                played_as(Recording { release, ..sound }, data, &knobs)
            };
            let (sound, even) = (play(ramp.clone()), play(vec![0.5; 2 * ALL]));
            let heard = |at: f64| {
                let at = at as usize;
                f64::from((sound[at] / (even[at] / 0.5) - 0.1) / 0.8) * ALL as f64
            };
            let fade = Fade::of(&view).unwrap();
            let way = if reverse { -1. } else { 1. };
            let time = |frame: f64| if reverse { ALL as f64 - frame } else { frame };
            let case = format!("{before} {release:?} {reverse}");
            let near = |at: f64, frame: f64| {
                let heard = heard(at);
                assert!((heard - frame).abs() < 120., "{case}: {heard}, not {frame}");
            };
            let (from, seam) = (time(fade.from), time(fade.seam));
            assert_eq!(seam - from, FADE as f64, "{case}");
            near(from - 300., fade.from - 300. * way);
            let middle = heard((from + seam) * 0.5) - (fade.from + fade.seam) * 0.5;
            assert!(middle.abs() > 10_000., "{case}: {middle}");
            near(seam + 300., fade.enters + (FADE as f64 + 300.) * way);
        }
    }
}

#[test]
fn the_zoom_keeps_what_is_below_the_hand() {
    let all = choir();
    let view = &all.zones[1];
    let zoom = Zoom::default();
    zoom.change(view, |part| part.zoom(0.25, 400.));
    let part = zoom.of(view);
    assert_eq!(part.span, 504.);
    assert!((part.frame_at(WIDE * 0.25) - 50_400.).abs() < 1.);
    assert_eq!(LEFT, 31.);
}
