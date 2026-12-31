//! The hand of somebody else on the numbers of the Wave Synth.

use super::*;
use crate::effect_panel::family::homes::said;
use moss_project_session::wave_synth::{Part, pair};

fn hold(panels: &Entity<Panels>, ids: &[u16], cx: &mut VisualTestContext) {
    let hands = ids.iter().map(|&id| ((SLOT, id), "Anna".into()));
    panels.update(cx, |panels, cx| panels.set_hands(hands.collect(), cx));
    cx.run_until_parked();
}

fn is_said(cx: &mut VisualTestContext) -> bool {
    said(cx).contains(t!("Somebody else is in there"))
}

fn has_dot(cx: &mut VisualTestContext) -> bool {
    find(cx, "hand-dot").is_some()
}

/// A drawn LFO, so that its points can be held too, and the amount of a pair.
fn with_points_and_a_pair() -> PanelData {
    let mut data = data();
    data.values.extend([(4400, 6.), (4410, 1.)]);
    data.wave.modulations = vec![Modulation {
        source: 3,
        target: 0,
        amount: 40.,
        both: false,
        via: None,
    }];
    data
}

#[gpui::test]
fn each_knob_says_whose_hand_it_is_in(cx: &mut TestAppContext) {
    let (panels, cx) = setup(cx);
    let all: Vec<_> = Instrument::WaveSynth
        .parameters()
        .iter()
        .map(|p| p.id)
        .collect();
    for page in PAGES {
        hold(&panels, &[], cx);
        open(cx, page);
        let shown = knobs(cx);
        for (id, _) in &shown {
            assert!(find(cx, format!("hand-{id}")).is_none(), "{page}: {id}");
        }
        assert!(!has_dot(cx), "{page}");
        hold(&panels, &all, cx);
        for (id, _) in shown {
            assert!(find(cx, format!("hand-{id}")).is_some(), "{page}: {id}");
        }
    }
}

/// From each page, a number that is not on it is behind a dot or two, and one that is on it has none.
#[gpui::test]
fn a_closed_page_says_that_somebody_is_in_it(cx: &mut TestAppContext) {
    let (panels, cx) = setup_with(with_points_and_a_pair(), cx);
    let amount = pair(3, 0, Part::Amount);
    let is_there = |knob: &&Parameter| match knob.id {
        // Without Sync an LFO has no Division, and only LFO 1 is drawn, with one point.
        4400..4800 => (4411..4413).contains(&knob.id) || !matches!(knob.id % 100, 3 | 10..),
        // An effect has its place by its tile, which nobody holds as a number.
        _ => knob.name != "Place",
    };
    let ids = Instrument::WaveSynth.parameters().iter().filter(is_there);
    let ids: Vec<_> = ids.map(|knob| knob.id).chain([amount]).collect();
    for page in PAGES {
        hold(&panels, &[], cx);
        open(cx, page);
        assert!(!is_said(cx), "{page}");
        let mut doors = 0;
        for &id in &ids {
            hold(&panels, &[id], cx);
            let tag = find(cx, format!("hand-{id}"));
            // All four letters, even at a point that is smaller than them.
            assert!(
                tag.is_none_or(|tag| tag.size.width > px(30.)),
                "{page}: {id} {tag:?}"
            );
            let (is_here, has_dot) = (tag.is_some(), has_dot(cx));
            assert!(
                is_here != has_dot,
                "{page}: {id} here {is_here}, dot {has_dot}"
            );
            // Each door says it in the same way, so one number of a group is enough.
            if has_dot && (id % 100 == 0 || id == amount) {
                assert!(is_said(cx), "{page}: {id}");
                doors += 1;
            }
        }
        assert!(doors > 0, "{page}");
    }
}
