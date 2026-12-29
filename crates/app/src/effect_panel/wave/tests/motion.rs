//! What moves by itself: the light behind the tabs, and a page that opens. The clock is a hand here.

use super::*;
use std::time::Duration;

/// Draws the window as it is so many milliseconds later. Says how often it has asked for that.
fn later(cx: &mut VisualTestContext, millis: u64) -> usize {
    cx.executor().advance_clock(Duration::from_millis(millis));
    let asked = cx.update(|w, cx| w.simulate_next_frame(cx));
    cx.run_until_parked();
    asked
}

fn moving(cx: &mut TestAppContext) -> (Entity<Panel>, &mut VisualTestContext) {
    let (layer, cx) = setup(cx);
    cx.update(|_, cx| cx.remove_global::<widgets::Still>());
    let panel = layer.read_with(cx, |layer, _| layer.get(SLOT).unwrap().panel.clone());
    (panel, cx)
}

/// Where the Stage was drawn, in the window of the synth.
fn stage(panel: &Entity<Panel>, cx: &mut VisualTestContext) -> [f32; 4] {
    let corner = find(cx, format!("effect-{SLOT}")).unwrap().origin;
    let live = panel.read_with(cx, |p, _| p.live.clone().unwrap());
    let b = live.read_with(cx, |live, _| live.bounds(Picture::Stage).unwrap());
    let at = b.origin - corner;
    [at.x, at.y, b.size.width, b.size.height].map(f32::from)
}

fn is_near(one: [f32; 4], (x, y, w, h): Frame) -> bool {
    let near = |(one, other): (f32, f32)| (one - other).abs() < 1.5;
    one.into_iter().zip([x, y, w, h]).all(near)
}

/// Which knobs the hand and the rings can reach.
fn reach(panel: &Entity<Panel>, cx: &mut VisualTestContext) -> usize {
    let rings = panel.read_with(cx, |p, _| p.rings.clone().unwrap());
    rings.read_with(cx, |rings, _| rings.places.borrow().len())
}

#[gpui::test]
fn a_page_opens_from_what_was_pressed(cx: &mut TestAppContext) {
    let (panel, cx) = moving(cx);
    assert!(is_near(stage(&panel, cx), STAGE));
    assert_eq!(later(cx, 16), 0, "at rest it asks for no frame");

    click(cx, "wave-Osc-B");
    assert!(is_near(stage(&panel, cx), STAGE), "it begins where it was");
    let knobs = reach(&panel, cx);
    let mut asked = 0;
    for (millis, part) in [(50, 0.225), (50, 0.536), (50, 0.750), (50, 0.873)] {
        asked += later(cx, millis);
        let frame = between(STAGE, SMALL_STAGE, part);
        let now = stage(&panel, cx);
        assert!(is_near(now, frame), "{part}: {now:?}, not {frame:?}");
        // The page is uncovered from its tile, as far as the Stage has gone.
        let open = panel.read_with(cx, |p, _| p.wave.uncovered(p.motion.way));
        let page = between(tile(1), PAGE, part);
        let open = open.map(|(x, y, w, h)| [x, y, w, h]).unwrap();
        assert!(is_near(open, page), "{part}: {open:?}, not {page:?}");
    }
    // The first page stays behind it.
    let live = panel.read_with(cx, |p, _| p.live.clone().unwrap());
    assert!(live.read_with(cx, |live, _| live.bounds(Picture::Tile(0)).is_some()));
    assert!(asked > 0);
    while later(cx, 16) > 0 {}
    assert!(is_near(stage(&panel, cx), SMALL_STAGE));
    assert!(panel.read_with(cx, |p, _| p.wave.uncovered(p.motion.way).is_none()));
    assert!(
        reach(&panel, cx) > knobs,
        "a knob counts once it is uncovered"
    );

    // Another part is in its place at once, and back the Stage turns round where it is.
    click(cx, "wave-Filter");
    assert!(is_near(stage(&panel, cx), SMALL_STAGE));
    click(cx, "wave-back");
    later(cx, 100);
    let middle = stage(&panel, cx);
    assert!(
        is_near(middle, between(SMALL_STAGE, STAGE, 0.536)),
        "{middle:?}"
    );
    click(cx, "wave-Osc-A");
    assert!(
        stage(&panel, cx)
            .iter()
            .zip(middle)
            .all(|(a, b)| (a - b).abs() < 1.5)
    );
    while later(cx, 16) > 0 {}
    assert!(is_near(stage(&panel, cx), SMALL_STAGE));

    // The Matrix has no Stage, so a page after it has nothing to come from.
    click(cx, "wave-Matrix");
    while later(cx, 16) > 0 {}
    click(cx, "wave-Effects");
    assert!(is_near(stage(&panel, cx), SMALL_STAGE));

    // The name of the sound is on the Stage, and its page comes from below that.
    click(cx, "wave-Sound");
    while later(cx, 16) > 0 {}
    click(cx, "preset-name");
    for _ in 0..4 {
        later(cx, 50);
        let [_, top, _, high] = stage(&panel, cx);
        let open = panel.read_with(cx, |p, _| p.wave.uncovered(p.motion.way));
        let (_, y, ..) = open.unwrap();
        assert!(y >= top + high, "{y} is on the Stage");
    }
}

#[gpui::test]
fn the_light_goes_to_the_tab_that_is_open(cx: &mut TestAppContext) {
    let (panel, cx) = moving(cx);
    let light = |cx: &mut VisualTestContext| {
        panel.read_with(cx, |p, _| p.motion.tabs.as_ref().unwrap().at())
    };
    let tabs = ["wave-Sound", "wave-Effects", "wave-Matrix"];
    let [sound, effects, matrix] = tabs.map(|id| find(cx, id).unwrap());
    let part = |cx: &mut VisualTestContext, from: Rect, to: Rect| {
        let now = light(cx);
        assert_eq!((now.top(), now.bottom()), (from.top(), from.bottom()));
        let [left, right] = [
            (now.left() - from.left()) / (to.left() - from.left()),
            (now.right() - from.right()) / (to.right() - from.right()),
        ];
        assert!((left - right).abs() < 0.01, "both sides go together");
        left
    };
    assert_eq!(light(cx), sound);
    click(cx, tabs[2]);
    assert_eq!(light(cx), sound, "it begins where it was");
    later(cx, 50);
    assert!((part(cx, sound, matrix) - 0.358).abs() < 0.01);
    // It turns round to a third one, from where it is.
    let middle = light(cx);
    click(cx, tabs[1]);
    assert!((light(cx).left() - middle.left()).abs() < px(0.5));
    while later(cx, 16) > 0 {}
    assert_eq!(light(cx), effects);

    // With Reduce Motion, nothing travels.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    click(cx, tabs[0]);
    later(cx, 50);
    assert!(is_near(stage(&panel, cx), STAGE));
}
