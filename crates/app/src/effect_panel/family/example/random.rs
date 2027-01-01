//! A small Randomizer example with pages, a die, a time that follows the tempo and a range of
//! keys.

use super::super::*;
use live::{Picture, Wants};
use moss_project_model::{MidiChain, PlayNote, TICKS_PER_QUARTER, TICKS_PER_WHOLE};
use parts::look::{Ring::*, datum, die, knob_row, lit_card};
use parts::notes::{Keys, Look, Marks, range_card, range_picture, ticks_note};
use parts::pages::{Pages, pages};
use parts::strikes::{State, Strikes};
use parts::{Frame, placed};
use sketch::Sketch;

const PITCH: u16 = 3050;
const VELOCITY: u16 = 3051;
const DELAY: u16 = 3052;
const SEED: u16 = 3053;
const LIMITS: [u16; 2] = [4388, 4389];
/// Everything that can be seen at once.
#[cfg(feature = "capture")]
const KNOBS: [(u16, Option<f64>); 5] = [
    (PITCH, Some(7.)),
    (VELOCITY, Some(40.)),
    (DELAY, Some(120.)),
    (LIMITS[0], Some(40.)),
    (LIMITS[1], Some(76.)),
];
const KEYBOARD: Keys = Keys {
    from: 36,
    count: 49,
};

pub(in crate::effect_panel) const RANDOM: Family = Family {
    sizes: |_| &[Layout::NARROW],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes: |shown| {
        let delay = ticks_note(shown.values[&DELAY], shown.song.bpm);
        [(DELAY, delay)].into()
    },
    live: || Box::new(Row::new()),
    sketch: |_, _| Sketch::default(),
    own: None,
};

struct Row {
    /// Which number the stage shows. One sees it only here, so it does not stand in the song.
    page: usize,
    strikes: Strikes,
    /// The effect as the example was made with it.
    chain: Option<MidiChain>,
    /// What it makes of [`EXAMPLE`].
    example: Vec<PlayNote>,
}

const EXAMPLE: [u8; 3] = [60, 64, 67];

impl Row {
    fn new() -> Self {
        Self {
            page: 0,
            strikes: Strikes::new(TICKS_PER_WHOLE),
            chain: None,
            example: Vec::new(),
        }
    }

    /// The keys that are down, and those that sound.
    fn keys(&self) -> [Vec<u8>; 2] {
        if self.strikes.state() == State::Example {
            [
                EXAMPLE.to_vec(),
                self.example.iter().map(|n| n.key).collect(),
            ]
        } else {
            [&self.strikes.held, &self.strikes.sounds]
                .map(|notes| notes.iter().map(|note| note.key).collect())
        }
    }
}

impl Alive for Row {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let mut is_new = self.strikes.hear(news);
        let chain = news.ask.chain();
        if chain != self.chain {
            let notes = EXAMPLE.map(|key| PlayNote {
                start: 0,
                end: TICKS_PER_QUARTER,
                key,
                velocity: 100,
                hold: Default::default(),
            });
            let example = chain
                .clone()
                .map(|chain| chain.plays(&notes, TICKS_PER_WHOLE));
            self.example = example.unwrap_or_default();
            self.chain = chain;
            is_new = true;
        }
        Wants::pictures(is_new)
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        let [range, _] = card_frames(layout);
        vec![range]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let [range, _] = card_frames(layout);
        let on = shown.is_on;
        let [low, high] = LIMITS.map(|id| shown.heard[&id].round() as u8);
        let [held, sounds] = self.keys();
        let of = [low, high].into_iter().chain(held.iter().copied());
        let of = of.chain([0]).chain(sounds.iter().copied());
        let of = of.map(f64::from).collect();
        let looks = [
            (Look::Pressed, held),
            (Look::Sounds, sounds.clone()),
            // The other looks, always on the same keys.
            (Look::Tone, vec![48, 50]),
            (Look::Asleep, vec![49, 52, 53]),
        ];
        let lit = looks
            .into_iter()
            .flat_map(|(look, keys)| keys.into_iter().map(move |key| (key, look)));
        let marks = Marks {
            range: Some((low, high)),
            lit: lit.collect(),
            edges: vec![55, 78, 79],
            dots: vec![48, 60, 72],
        };
        vec![
            range_picture(shown, range, LIMITS, sounds),
            Picture {
                at: keyboard(layout),
                of,
                draw: Box::new(move |b| KEYBOARD.draw(b, &marks, on)),
            },
        ]
    }

    fn words(&self, _: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let (x, y, w, _) = layout.stage_end();
        let word = look::word(self.strikes.state().word());
        vec![((x + w - 80., y + 6., 80., 20.), word)]
    }
}

fn card_frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.cards(), Some([318., 210.]))
}

fn keyboard(layout: Layout) -> Frame {
    let (x, y, w, _) = layout.stage();
    (x + 16., y + 64., w - 32., 88.)
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (x, y, w, h) = layout.stage();
    let row = Pages {
        name: n!("Page"),
        names: [PITCH, VELOCITY, DELAY]
            .map(|id| panel.parameters.read(cx).parameter(id))
            .map(|p| crate::widgets::parameters::name_of(p).into())
            .to_vec(),
        chosen: panel.own::<Row>(cx).page,
        signs: &[],
        dots: &[1],
        hands: &[],
    };
    let choose = |panel: &mut Panel, page, cx: &mut Context<Panel>| {
        panel.tell(cx, |own: &mut Row| own.page = page);
    };
    let row = pages(panel, (x + 12., y + h - 34., w - 24., 24.), row, choose, cx);
    div().child(row)
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let [range, seed] = card_frames(layout);
    let field = div().flex_1().min_w_0().child(datum(params, SEED));
    let line = placed((8., 24., seed.2 - 16., 24.)).flex().gap(px(4.));
    div()
        .child(knob_row(
            layout.knobs(),
            n!("Randomizer"),
            params,
            on,
            [(PITCH, Large), (VELOCITY, Middle), (DELAY, Middle)],
        ))
        .child(range_card(params, range, LIMITS, &[]))
        .child(lit_card(seed, n!("Seed")).child(line.child(field).child(die(panel, SEED, cx))))
}

/// The picture of `--capture`.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::FamilyCapture;

    const RANDOMIZER: Face = Face::Midi(MidiEffect::Randomizer);

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[(
        "effect-family-random",
        FamilyCapture {
            knobs: &KNOBS,
            ..FamilyCapture::new(RANDOMIZER, Layout::NARROW, &RANDOM)
        },
    )];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::example::tests::open_example;
    use crate::effect_panel::family::tests::{key, page_key};
    use crate::effect_panel::tests::{click, name_in_focus};
    use gpui::{TestAppContext, VisualTestContext};
    use std::time::Duration;

    fn open(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Randomizer), &RANDOM);
        cx.update(|w, _| w.activate_window());
        cx.run_until_parked();
        (panels, cx)
    }

    /// Where the light is, after so many milliseconds, and how often a next picture was wanted.
    fn later(cx: &mut VisualTestContext, millis: u64) -> (Rect, usize) {
        cx.executor().advance_clock(Duration::from_millis(millis));
        let wanted = cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.run_until_parked();
        (cx.debug_bounds("page-light").unwrap(), wanted)
    }

    #[gpui::test]
    fn the_light_behind_a_page_slides_once_and_then_rests(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        let [first, last] = ["Page-0", "Page-2"].map(|id| cx.debug_bounds(id).unwrap());
        assert_eq!(
            later(cx, 100),
            (first, 0),
            "it does not move when it appears"
        );
        click(cx, "Page-2");
        let mut places = vec![first.left()];
        while let (light, 1..) = later(cx, 16) {
            places.push(light.left());
        }
        assert!(places.is_sorted() && (15..30).contains(&places.len()));
        assert!(places[5] > first.left() && places[5] < last.left());
        assert_eq!(later(cx, 1000), (last, 0));
    }

    #[gpui::test]
    fn with_reduce_motion_the_light_comes_and_goes_where_it_is(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        let pages = ["Page-0", "Page-1"].map(|id| cx.debug_bounds(id).unwrap());
        let mut way_to = |page: &'static str| {
            click(cx, page);
            let mut places = Vec::new();
            loop {
                let (light, wanted) = later(cx, 16);
                places.push(pages.iter().position(|page| *page == light).unwrap());
                if wanted == 0 {
                    return places;
                }
            }
        };
        // Of two, the one of the last page is drawn above the other.
        assert!(way_to("Page-1").iter().all(|&page| page == 1));
        let back = way_to("Page-0");
        assert!(back.starts_with(&[1]) && back.ends_with(&[0]), "{back:?}");
    }

    #[gpui::test]
    fn left_and_right_go_round_the_pages_from_one_stop(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx);
        for _ in 0..20 {
            assert!(page_key(cx, &panels, &key("tab")));
            if name_in_focus(cx) == name_of(PITCH) {
                break;
            }
        }
        for (press, page) in [
            ("right", VELOCITY),
            ("left", PITCH),
            ("left", DELAY),
            ("right", PITCH),
        ] {
            cx.simulate_keystrokes(press);
            assert_eq!(name_in_focus(cx), name_of(page), "{press}");
        }
        // These are commands of the app.
        for press in ["alt-right", "shift-right"] {
            cx.simulate_keystrokes(press);
            assert_eq!(name_in_focus(cx), name_of(PITCH), "{press}");
        }
        assert!(page_key(cx, &panels, &key("tab")));
        assert_ne!(name_in_focus(cx), name_of(VELOCITY), "the row is one stop");
    }

    fn name_of(id: u16) -> &'static str {
        let all = Face::Midi(MidiEffect::Randomizer).parameters();
        crate::widgets::parameters::name_of(all.iter().find(|p| p.id == id).unwrap())
    }

    #[gpui::test]
    fn the_die_is_one_step_and_another_number(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx);
        let mut events = cx.events(&panels);
        let mut seed = 1.;
        for _ in 0..3 {
            click(cx, "die-3053");
            let PanelEvent::Turn {
                slot: 7,
                knobs,
                finished: true,
            } = events.try_recv().unwrap()
            else {
                panic!("one finished turn");
            };
            let [(SEED, thrown)] = knobs[..] else {
                panic!("the seed alone: {knobs:?}");
            };
            assert_ne!(thrown, seed);
            assert!((0. ..=65535.).contains(&thrown) && thrown.fract() == 0.);
            assert!(events.try_recv().is_err());
            seed = thrown;
        }
    }

    #[gpui::test]
    fn a_time_of_the_song_is_typed_as_it_is_said(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx);
        let heard = BTreeMap::new();
        let song = Song {
            bpm: 60.,
            ..Song::default()
        };
        let news = News {
            song,
            ..News::quiet(&heard)
        };
        panels.update(cx, |p, cx| p.hear(7, &news, cx));
        let mut events = cx.events(&panels);
        for (text, ticks) in [("500", 480.), ("250 ms", 240.), ("960 ticks", 960.)] {
            crate::effect_panel::tests::double(cx, "knob-3052");
            cx.simulate_input(text);
            cx.simulate_keystrokes("enter");
            let PanelEvent::Turn { knobs, .. } = events.try_recv().unwrap() else {
                panic!("a turn");
            };
            assert_eq!(knobs, [(DELAY, ticks)], "{text}");
        }
    }
}
