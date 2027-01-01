//! A small Drums example with four tiles, a card over the stage, pads that light up and a keyboard
//! over the full width.

use super::super::*;
use crate::effect_panel::instrument::named;
use crate::widgets::parameters::{Press, centered};
use crate::widgets::words::Text;
use drawing::{Shape, below, straight};
use gpui::rgb;
use live::{Job, Made, Picture, Wants};
use moss_project_session::PADS;
use moss_project_session::drums::{NAMES, Of, PadWave, knobs_of_pad, pad_wave};
use parts::Frame;
use parts::light::Light;
use parts::look::{GREEN, HELD, Ring::*, Slot, signal};
use parts::notes::{Keys, Touch, pad, sounding};
use parts::over::{Card, Command, Line, on_menu_key};
use parts::tiles::{Row, Tile, controls, knobs};
use sketch::Sketch;
use std::rc::Rc;

const VARY: u16 = 2180;
const ROOM: [u16; 3] = [2181, 2182, 2183];
const COLUMNS: usize = 200;
const KEYS: Keys = Keys {
    from: 36,
    count: 61,
};

pub(in crate::effect_panel) const TILES: Family = Family {
    sizes: |_| &[Layout::LARGE, Layout::LOW],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes: |_| BTreeMap::new(),
    live: || Box::new(Kit::default()),
    sketch: |_, _| Sketch::default(),
    own: None,
};

/// What it keeps for itself. Nothing of it is in the song.
#[derive(Default)]
struct Kit {
    /// The sound that somebody tries, and its knob.
    tried: Option<(u16, f64)>,
    hits: Option<[u32; PADS.len()]>,
    lights: [Light; PADS.len()],
    wave: Option<PadWave>,
}

fn chosen(open: Open) -> usize {
    open.chosen.map_or(0, |pad| pad as usize)
}

fn grid(layout: Layout, pad: usize) -> Frame {
    let (x, y, _, h) = layout.stage();
    let high = (h - 62. - 3. * 8.) * 0.25;
    let (column, row) = ((pad % 4) as f32, (3 - pad / 4) as f32);
    (
        x + 12. + 104.5 * column,
        y + 50. + (high + 8.) * row,
        96.5,
        high,
    )
}

fn wave(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    (x + 454., y + 50., w - 466., h - 62.)
}

fn keyboard(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    let high = if layout == Layout::LARGE { 57. } else { 41. };
    (x + 30., y + h - high - 8., w - 36., high)
}

/// Beside the preset. The first one is left of the card that it opens.
fn buttons(layout: Layout) -> [Frame; 3] {
    let (x, y, w, h) = layout.stage_end();
    let (y, h) = (y + (h - 24.) * 0.5, 24.);
    let end = x + w;
    [
        (x + 8., y, 84., h),
        (end - 132., y, 62., h),
        (end - 62., y, 62., h),
    ]
}

static SOUNDS: Card = Card {
    // Not in the language files, because no released Moss has this window.
    name: |_| Text("Sounds"),
    columns: |_| {
        let mut columns = Vec::new();
        for (column, items) in NAMES.chunks(11).enumerate() {
            let first = column * 11;
            let items = items.iter().enumerate();
            let items = items.map(|(n, name)| Line::Item(first + n, (*name).into()));
            let title = format!("Kit {}", column + 1);
            columns.push(
                [Line::Title(title.into())]
                    .into_iter()
                    .chain(items)
                    .collect(),
            );
        }
        columns
    },
    height: 26.,
    chosen: |panel, cx| {
        let id = knob(panel.open, Of::Sound);
        let params = panel.parameters.read(cx);
        let tried = panel.own::<Kit>(cx).tried.map(|(_, sound)| sound);
        Some(params.parameter(id).item(tried.unwrap_or(params.value(id))))
    },
    draw: |_, item, _| div().truncate().child(NAMES[item]),
    choose: |panel, item, cx| {
        let id = knob(panel.open, Of::Sound);
        let sound = panel.parameters.read(cx).parameter(id).value_of(item);
        panel.tell(cx, |own: &mut Kit| own.tried = Some((id, sound)));
        cx.emit(PanelEvent::Turn {
            slot: panel.data.slot,
            knobs: vec![(id, sound)],
            finished: false,
        });
    },
    end: |panel, keep, cx| {
        let slot = panel.data.slot;
        let Some(tried) = panel.tell(cx, |own: &mut Kit| own.tried.take()) else {
            return;
        };
        cx.emit(match keep {
            true => PanelEvent::Turn {
                slot,
                knobs: vec![tried],
                finished: true,
            },
            false => PanelEvent::LetGo {
                slot,
                knobs: vec![tried.0],
            },
        });
    },
    head: |_, _| div(),
    foot: None,
    free: |layout| vec![buttons(layout)[0]],
};

fn choose(panel: &mut Panel, pad: usize, cx: &mut Context<Panel>) {
    panel.show(
        Open {
            chosen: Some(pad as u128),
            ..panel.open
        },
        cx,
    );
}

fn name_of_pad(pad: usize) -> String {
    format!("pad-{pad}")
}

/// What one can do with a pad from its menu.
fn commands(pad: usize) -> Vec<Command> {
    let open = move |part: Option<u8>| {
        Rc::new(move |panel: &mut Panel, cx: &mut Context<Panel>| {
            panel.show(
                Open {
                    chosen: Some(pad as u128),
                    part,
                    ..panel.open
                },
                cx,
            );
        })
    };
    // Not in the language files, because no released Moss has this window.
    vec![
        Command {
            name: "Choose".into(),
            run: open(None),
        },
        Command {
            name: "Show Shape".into(),
            run: open(Some(0)),
        },
    ]
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let page = panel.open.page;
    let [sounds, pages @ ..] = buttons(layout);
    let button = |name: &'static str, is_on: bool| {
        let face = centered()
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(px(11.))
            .bg(rgb(if is_on { 0x3c5130 } else { 0x363a3c }))
            .child(name);
        named(face, format!("example-{name}"), name)
    };
    let sounds = parts::placed(sounds).child(panel.pressed(
        button("Sounds", panel.has_card(&SOUNDS)),
        "sounds",
        cx,
        |panel, _, w, cx| panel.toggle_card(&SOUNDS, w, cx),
    ));
    let pages = pages
        .into_iter()
        .zip(["Pads", "Keys"])
        .enumerate()
        .map(|(n, (at, name))| {
            let n = n as u8;
            let face = button(name, page == n);
            let face = panel.pressed(face, name, cx, move |panel, _, _, cx| {
                panel.show(
                    Open {
                        page: n,
                        ..panel.open
                    },
                    cx,
                );
            });
            parts::placed(at).child(face)
        });
    let stage = div().size_full().child(sounds).children(pages);
    if page == 1 {
        let touch = Touch {
            id: "example-keyboard",
            keys: KEYS,
            cursor: None,
            menu: None,
            play: sounding(cx),
        };
        return stage.child(parts::placed(keyboard(layout)).child(touch));
    }
    let now = chosen(panel.open);
    let pads = PADS.into_iter().enumerate().map(|(n, (key, name))| {
        let face = div()
            .rounded(px(7.))
            .p(px(6.))
            .text_size(px(11.))
            .when(n == now, |face| face.text_color(rgb(0xc3f69c)))
            .child(name);
        let face = named(face, name_of_pad(n), name);
        let face = panel.with_menu(face, name_of_pad(n), move |_, _| commands(n), cx);
        let face = pad(face, key, move |panel, _, cx| choose(panel, n, cx), cx);
        parts::placed(grid(layout, n)).child(face)
    });
    // One stop for all of them.
    let keys = cx.listener(move |panel, event: &KeyDownEvent, _, cx| {
        if let Some(Press::Step { across, up, .. }) = Press::of(event, cx) {
            cx.stop_propagation();
            let to = now as i32 + i32::from(across) + 4 * i32::from(up);
            choose(panel, to.clamp(0, 15) as usize, cx);
        }
    });
    let grid = div().id("example-pads").role(gpui::Role::Group);
    // Not in the language files, because no released Moss has this window.
    let grid = params.stop(grid.aria_label("Kit"), "pads", cx);
    let grid = on_menu_key(grid, cx, move |panel, cx| {
        panel.open_menu_of(&name_of_pad(now), cx);
    });
    stage.child(grid.size_full().children(pads).on_key_down(keys))
}

/// A knob of the chosen pad.
fn knob(open: Open, of: Of) -> u16 {
    knobs_of_pad(chosen(open))[of as usize]
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let id = |of| knob(panel.open, of);
    let row = parts::look::knob_row(
        layout.knobs(),
        // Not in the language files, because no released Moss has this window.
        Text("Pad"),
        params,
        on,
        [
            Slot::new(id(Of::Tune), Small),
            Slot::new(id(Of::Decay), Small),
            Slot::new(id(Of::Tone), Small),
            Slot::new(id(Of::Level), Small).level(),
            Slot::new(id(Of::Pan), Small),
        ],
    );
    let beside = |Row { part, rest, .. }: Row| {
        let all = match part {
            0 => vec![Of::Sweep, Of::SweepTime, Of::Attack, Of::Hold],
            1 => vec![Of::Drive, Of::Filter, Of::Strike, Of::Noise],
            2 => vec![Of::Room],
            _ => vec![Of::Velocity, Of::VelTone],
        };
        let mut ids: Vec<_> = all.into_iter().map(id).collect();
        if part == 2 {
            ids.extend(ROOM);
        }
        if part == 3 {
            ids.push(VARY);
        }
        let slots = ids.into_iter().map(|id| match id == ROOM[1] {
            true => Slot::new(id, Small).level(),
            false => Slot::new(id, Small),
        });
        knobs(params, rest, on, slots)
    };
    div().child(row).child(controls(panel, layout, beside, cx))
}

/// How the picture of a part goes on from left to right, from 0 to 1.
fn way(part: u8, values: [f32; 2], t: f32) -> f32 {
    let [one, other] = values;
    match part {
        // How the pitch falls.
        0 => 0.5 + one / 96. * (-t * 800. / other.max(12.5)).exp(),
        // Out against in.
        1 => ((t * 2. - 1.) * (1. + one / 6.)).tanh() * 0.45 + 0.5,
        2 => 0.9 * (-t * 3. / other.max(0.1)).exp(),
        _ => (t * (0.4 + one / 60.)).min(1.),
    }
}

impl Alive for Kit {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let mut is_new = false;
        if let Some(view) = news.ask.drums() {
            let before = self.hits.replace(view.hits).unwrap_or(view.hits);
            for (n, light) in self.lights.iter_mut().enumerate() {
                if view.hits[n] != before[n] {
                    let age = std::time::Duration::from_secs_f32(view.ages[n].max(0.));
                    let struck = news.now.checked_sub(age).unwrap_or(news.now);
                    light.strike(view.velocities[n], struck);
                }
            }
        }
        for light in &mut self.lights {
            is_new |= light.hear(news.now);
        }
        Wants::pictures(is_new)
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let on = shown.is_on;
        if shown.open.page == 1 {
            let lit = [(PADS[chosen(shown.open)].0, GREEN)];
            return vec![Picture {
                at: keyboard(layout),
                of: vec![chosen(shown.open) as f64],
                draw: Box::new(move |b| KEYS.wide(b, &lit, &[48, 55, 61], on)),
            }];
        }
        let now = chosen(shown.open);
        let pads = self.lights.iter().enumerate().map(|(n, light)| {
            let level = light.level();
            Picture {
                at: grid(layout, n),
                of: vec![f64::from(level), f64::from(u8::from(n == now))],
                draw: Box::new(move |b| {
                    let ground = rgb(if n == now { 0x2b3a24 } else { 0x26292a });
                    let glow = signal(on, HELD).opacity(0.6 * level);
                    let lit = (level > 0.).then(|| field(b, glow));
                    [Some(field(b, ground.into())), lit]
                        .into_iter()
                        .flatten()
                        .flatten()
                        .collect()
                }),
            }
        });
        let wave_of = match &self.wave {
            Some(wave) => wave.columns.iter().flatten().map(|&y| y.into()).collect(),
            None => Vec::new(),
        };
        let columns = self.wave.as_ref().map(|wave| wave.columns.clone());
        let wave = Picture {
            at: wave(layout),
            of: wave_of,
            draw: Box::new(move |b| match &columns {
                Some(columns) => outline(columns, b, on),
                None => Vec::new(),
            }),
        };
        pads.chain([wave]).collect()
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        match shown.open.page {
            1 => KEYS.names(keyboard(layout)),
            _ => Vec::new(),
        }
    }

    fn tiles(&self, shown: &Shown) -> Option<[Tile; 4]> {
        let id = |of| knob(shown.open, of);
        Some([
            Tile::new(n!("Shape"), [id(Of::Sweep), id(Of::Attack)]),
            Tile::new(n!("Character"), [id(Of::Drive), id(Of::Filter)]),
            Tile::new(n!("Room"), [id(Of::Room), ROOM[0]]).wide([156., 66.]),
            Tile::new(n!("Play"), [id(Of::Velocity), id(Of::VelTone)]),
        ])
    }

    fn part(&self, shown: &Shown, part: u8, at: Frame, _: bool) -> Picture {
        let id = |of| knob(shown.open, of);
        let ids = match part {
            0 => [id(Of::Sweep), id(Of::SweepTime)],
            1 => [id(Of::Drive), id(Of::Filter)],
            2 => [id(Of::Room), ROOM[0]],
            _ => [id(Of::Velocity), id(Of::VelTone)],
        };
        let values = ids.map(|id| shown.heard[&id]);
        let on = shown.is_on;
        Picture {
            at,
            of: values.to_vec(),
            draw: Box::new(move |b| {
                let values = values.map(|value| value as f32);
                let points: Vec<_> = (0..=32)
                    .map(|n| {
                        let t = n as f32 / 32.;
                        let y = 1. - way(part, values, t).clamp(0., 1.);
                        let inside = b.size - size(px(12.), px(12.));
                        let at = point(inside.width * t, inside.height * y);
                        b.origin + point(px(6.), px(6.)) + at
                    })
                    .collect();
                straight(&points, 1.6, signal(on, GREEN))
                    .into_iter()
                    .collect()
            }),
        }
    }

    fn ahead(&self, shown: &Shown) -> Option<Job> {
        let pad = chosen(shown.open);
        let ids = knobs_of_pad(pad);
        let values: Vec<_> = ids.iter().map(|&id| (id, shown.values[&id])).collect();
        Some(Job {
            about: pad as u128,
            of: values.iter().map(|&(_, value)| value).collect(),
            make: Box::new(move || Box::new(pad_wave(&values, pad, 1., None, COLUMNS))),
        })
    }

    fn arrive(&mut self, made: Made) {
        self.wave = made.downcast().ok().map(|wave| *wave);
    }
}

fn field(b: Rect, color: gpui::Hsla) -> Option<Shape> {
    let top = [b.origin, point(b.right(), b.top())];
    below(&top, b.bottom(), color)
}

fn outline(columns: &[[f32; 2]], b: Rect, on: bool) -> Vec<Shape> {
    let last = columns.len().saturating_sub(1).max(1) as f32;
    let place = |(n, y): (usize, f32)| {
        let y = 0.5 - 0.48 * y.clamp(-1., 1.);
        b.origin + point(b.size.width * (n as f32 / last), b.size.height * y)
    };
    let top = columns.iter().map(|column| column[1]).enumerate();
    let foot = columns.iter().map(|column| column[0]).enumerate().rev();
    let around: Vec<_> = top.chain(foot).map(place).collect();
    let middle = b.center().y;
    below(&around, middle, signal(on, GREEN))
        .into_iter()
        .collect()
}

/// The pictures of `--capture`.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::FamilyCapture;
    use moss_project_session::{Instrument, drums::View};

    const PLAIN: FamilyCapture = FamilyCapture {
        prepare: Some(strike),
        ..FamilyCapture::new(Face::Instrument(Instrument::Drums), Layout::LARGE, &TILES)
    };
    const LOW: FamilyCapture = FamilyCapture {
        layout: Layout::LOW,
        ..PLAIN
    };

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        ("effect-family-tiles", PLAIN),
        ("effect-family-tiles-low", LOW),
        (
            "effect-family-tile",
            FamilyCapture {
                prepare: Some(|panels, _, cx| open_tile(panels, 0, cx)),
                ..PLAIN
            },
        ),
        (
            "effect-family-tile-low",
            FamilyCapture {
                prepare: Some(|panels, _, cx| open_tile(panels, 0, cx)),
                ..LOW
            },
        ),
        (
            "effect-family-tile-room-low",
            FamilyCapture {
                prepare: Some(|panels, _, cx| open_tile(panels, 2, cx)),
                ..LOW
            },
        ),
        (
            "effect-family-card",
            FamilyCapture {
                input: Some(open_card),
                ..PLAIN
            },
        ),
        (
            "effect-family-card-low",
            FamilyCapture {
                input: Some(open_card),
                ..LOW
            },
        ),
        (
            "effect-family-thing",
            FamilyCapture {
                input: Some(open_menu),
                ..PLAIN
            },
        ),
        (
            "effect-family-keyboard",
            FamilyCapture {
                prepare: Some(open_keyboard),
                ..PLAIN
            },
        ),
        (
            "effect-family-keyboard-low",
            FamilyCapture {
                prepare: Some(open_keyboard),
                ..LOW
            },
        ),
    ];

    /// Three pads light up, each struck a little later than the one before.
    fn strike(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
        struct Struck(u32);
        impl live::Ask for Struck {
            fn drums(&self) -> Option<View> {
                let mut view = View::default();
                for (pad, age) in [(1, 0.2), (4, 0.1), (13, 0.)] {
                    view.hits[pad] = self.0;
                    view.velocities[pad] = 127;
                    view.ages[pad] = age;
                }
                Some(view)
            }
        }
        let heard = BTreeMap::new();
        for hits in 0..2 {
            let news = News {
                ask: &Struck(hits),
                ..News::quiet(&heard)
            };
            panels.hear(data.slot, &news, cx);
        }
    }

    fn show(panels: &mut Panels, open: Open, cx: &mut Context<Panels>) {
        let panel = panels.get(1).expect("the window").panel.clone();
        panel.update(cx, |panel, cx| panel.show(open, cx));
    }

    fn open_tile(panels: &mut Panels, part: u8, cx: &mut Context<Panels>) {
        let open = Open {
            part: Some(part),
            ..Open::default()
        };
        show(panels, open, cx);
    }

    fn open_keyboard(panels: &mut Panels, _: PanelData, cx: &mut Context<Panels>) {
        let open = Open {
            page: 1,
            ..Open::default()
        };
        show(panels, open, cx);
    }

    fn open_card(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let panel = panels.read(cx).get(1).expect("the window").panel.clone();
        panel.update(cx, |panel, cx| panel.toggle_card(&SOUNDS, w, cx));
    }

    fn open_menu(panels: &Entity<Panels>, _: &mut Window, cx: &mut App) {
        let panel = panels.read(cx).get(1).expect("the window").panel.clone();
        panel.update(cx, |panel, cx| panel.open_menu_of(&name_of_pad(5), cx));
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::ask_tests::Desk;
    use super::super::tests::open_example;
    use super::*;
    use crate::effect_panel::tests::{center, click, line_in_focus, name_in_focus};
    use crate::presenters::effects::Effects;
    use gpui::{Bounds, Modifiers, MouseUpEvent, TestAppContext, VisualTestContext};
    use moss_project_session::Instrument;
    use std::time::{Duration, Instant};

    const DRUMS: Face = Face::Instrument(Instrument::Drums);
    const NONE: Modifiers = Modifiers {
        control: false,
        alt: false,
        shift: false,
        platform: false,
        function: false,
    };

    fn open(cx: &mut TestAppContext, layout: Layout) -> (Entity<Panels>, &mut VisualTestContext) {
        let (panels, cx) = open_example(cx, DRUMS, &TILES);
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
        paint(cx);
        (panels, cx)
    }

    fn panel(cx: &VisualTestContext, panels: &Entity<Panels>) -> Entity<Panel> {
        cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone())
    }

    fn paint(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    /// As it is so many milliseconds later. Says how often it has asked for a frame.
    fn later(cx: &mut VisualTestContext, millis: u64) -> usize {
        cx.executor().advance_clock(Duration::from_millis(millis));
        let asked = cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.run_until_parked();
        asked
    }

    fn settle(cx: &mut VisualTestContext) {
        while later(cx, 16) > 0 {}
        paint(cx);
    }

    fn opened(cx: &VisualTestContext, panels: &Entity<Panels>) -> Open {
        let panel = panel(cx, panels);
        cx.read(|cx| panel.read(cx).open)
    }

    /// The tiles that are drawn, and whether the row is.
    fn drawn(cx: &mut VisualTestContext) -> (usize, bool) {
        let wide = |b: Bounds<Pixels>| b.size.width > px(150.);
        let tiles = ["part-0", "part-1", "part-2", "part-3"];
        let tiles = tiles.map(|it| cx.debug_bounds(it).is_some_and(wide));
        let tiles = tiles.into_iter().filter(|it| *it).count();
        (tiles, cx.debug_bounds("part-close").is_some())
    }

    #[gpui::test]
    fn a_tile_opens_its_row_and_escape_brings_the_tiles_back(cx: &mut TestAppContext) {
        for layout in [Layout::LARGE, Layout::LOW] {
            let (panels, cx) = open(cx, layout);
            assert_eq!(drawn(cx), (4, false));
            click(cx, "part-1");
            settle(cx);
            assert_eq!(opened(cx, &panels).part, Some(1));
            assert_eq!(drawn(cx), (0, true));
            let shown = |cx: &mut VisualTestContext, of: Of| {
                let id = knobs_of_pad(0)[of as usize];
                cx.debug_bounds(format!("knob-{id}").leak()).is_some()
            };
            assert!(shown(cx, Of::Drive) && !shown(cx, Of::Sweep));
            // Another part from the row, without the tiles in between.
            click(cx, "part-0");
            paint(cx);
            assert_eq!(drawn(cx), (0, true));
            assert!(shown(cx, Of::Sweep) && !shown(cx, Of::Drive));
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            settle(cx);
            assert_eq!(opened(cx, &panels).part, None);
            assert_eq!(drawn(cx), (4, false));
            // The cross does the same.
            click(cx, "part-3");
            settle(cx);
            click(cx, "part-close");
            settle(cx);
            assert_eq!(drawn(cx), (4, false));
        }
    }

    fn tab(cx: &mut VisualTestContext, panels: &Entity<Panels>, back: bool) {
        let params = panel(cx, panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        cx.update(|w, cx| {
            assert!(crate::widgets::parameters::Parameters::tab(
                &[&params],
                back,
                w,
                cx
            ));
        });
        paint(cx);
    }

    #[gpui::test]
    fn tab_goes_from_tile_to_tile_and_return_opens_one(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        while name_in_focus(cx) != "Shape" {
            tab(cx, &panels, false);
        }
        for name in ["Character", "Room", "Play"] {
            tab(cx, &panels, false);
            assert_eq!(name_in_focus(cx), name);
        }
        tab(cx, &panels, true);
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(opened(cx, &panels).part, Some(2));
        assert_eq!(name_in_focus(cx), "Room", "the keys stay with the part");
        tab(cx, &panels, false);
        assert_eq!(name_in_focus(cx), "Play");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(opened(cx, &panels).part, Some(3));
        // From a knob of the row, the tile of the part gets the keys.
        for _ in 0..2 {
            tab(cx, &panels, false);
        }
        panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        settle(cx);
        assert_eq!(name_in_focus(cx), "Play");
    }

    #[gpui::test]
    fn tiles_and_row_are_never_seen_together(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        assert_eq!(later(cx, 16), 0, "at rest it asks for no frame");
        let live = panel(cx, &panels);
        let live = cx.read(|cx| live.read(cx).family.as_ref().unwrap().1.clone());
        for is_open in [true, false] {
            if is_open {
                click(cx, "part-0");
            } else {
                panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            }
            paint(cx);
            let mut last = None;
            let mut turned = 0;
            for _ in 0..60 {
                let seen = drawn(cx);
                assert!(matches!(seen, (4, false) | (0, true)), "{seen:?}");
                turned += usize::from(last.is_some_and(|last| last != seen));
                if last.is_some_and(|last| last != seen) {
                    let way = cx.read(|cx| live.read(cx).change.seen().1);
                    assert!(way < 0.5, "{way}: it comes in from nothing");
                }
                last = Some(seen);
                later(cx, 10);
                paint(cx);
            }
            assert_eq!(turned, 1);
            assert_eq!(last, Some(if is_open { (0, true) } else { (4, false) }));
            assert_eq!(cx.read(|cx| live.read(cx).change.seen().1), 1.);
            assert_eq!(later(cx, 16), 0, "at rest it asks for no frame");
        }
        // With Reduce Motion the row is there at once.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        click(cx, "part-0");
        paint(cx);
        assert_eq!(drawn(cx), (0, true));
        assert_eq!(cx.read(|cx| live.read(cx).change.seen().1), 1.);
    }

    /// What goes away takes no press, and what comes does.
    #[gpui::test]
    fn a_press_during_the_change_goes_to_what_comes(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        let [first, second] = ["part-0", "part-1"].map(|it| center(cx, it));
        cx.simulate_click(first, NONE);
        paint(cx);
        assert_eq!(drawn(cx), (4, false));
        cx.simulate_click(second, NONE);
        paint(cx);
        assert_eq!(opened(cx, &panels).part, Some(0));
    }

    #[gpui::test]
    fn a_press_leaves_the_keys_with_the_tracks(cx: &mut TestAppContext) {
        let (_panels, cx) = open(cx, Layout::LARGE);
        let tracks = cx.update(|w, cx| {
            let tracks = cx.focus_handle();
            tracks.focus(w, cx);
            tracks
        });
        let press = |cx: &mut VisualTestContext, at| {
            cx.simulate_click(at, NONE);
            paint(cx);
            assert!(cx.update(|w, _| tracks.is_focused(w)));
        };
        click(cx, "part-0");
        settle(cx);
        // Between the last knob and the cross, and beside the pads.
        let cross = cx.debug_bounds("part-close").unwrap();
        press(cx, cross.origin - point(px(3.), px(0.)));
        let pad = cx.debug_bounds("pad-0").unwrap();
        press(cx, pad.origin - point(px(3.), px(0.)));
        click(cx, "example-Sounds");
        paint(cx);
        let card = cx.debug_bounds("card-over-the-stage").unwrap();
        press(cx, card.origin + point(px(4.), px(4.)));
        assert!(cx.debug_bounds("card-over-the-stage").is_some());
    }

    #[gpui::test]
    fn a_card_over_the_stage_takes_the_keys_and_gives_them_back(cx: &mut TestAppContext) {
        for layout in [Layout::LARGE, Layout::LOW] {
            let (panels, cx) = open(cx, layout);
            let view = panel(cx, &panels);
            let sound = |cx: &mut VisualTestContext| {
                cx.read(|cx| (SOUNDS.chosen)(view.read(cx), cx).unwrap())
            };
            let key = |cx: &mut VisualTestContext, name: &'static str| {
                let event = super::super::super::tests::key(name);
                let is_taken = super::super::super::tests::page_key(cx, &panels, &event);
                paint(cx);
                is_taken
            };
            while name_in_focus(cx) != "Sounds" {
                tab(cx, &panels, false);
            }
            cx.simulate_keystrokes("enter");
            paint(cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_some());
            assert_eq!(name_in_focus(cx), "Sounds", "the lines");
            let card = cx.debug_bounds("card-over-the-stage").unwrap();
            let lines = cx.debug_bounds("card-lines").unwrap();
            assert!(card.contains(&lines.origin) && card.contains(&lines.bottom_right()));
            assert_eq!(line_in_focus(cx), NAMES[0]);
            // The arrows try sounds, and the line is seen and said.
            for _ in 0..9 {
                assert!(key(cx, "down"));
            }
            assert_eq!(sound(cx), 9);
            assert_eq!(line_in_focus(cx), NAMES[9]);
            let line = cx.debug_bounds("card-item-9").unwrap();
            assert!(line.top() >= lines.top() && line.bottom() <= lines.bottom());
            assert!(key(cx, "right"));
            assert_eq!(sound(cx), 20);
            assert!(!key(cx, "space"), "that is for the song");
            // Tab stays in the card.
            assert!(key(cx, "tab"));
            assert_eq!(name_in_focus(cx), "Close");
            assert!(key(cx, "shift-tab"));
            assert_eq!(line_in_focus(cx), NAMES[20], "back again");
            assert!(key(cx, "shift-tab"));
            assert_eq!(name_in_focus(cx), "Close");
            assert!(key(cx, "tab"));
            assert_eq!(line_in_focus(cx), NAMES[20], "and not the button");
            assert!(cx.read(|cx| panels.read(cx).takes_keys(cx)));
            // Return closes it, and the button has the keys again.
            assert!(key(cx, "enter"));
            assert!(cx.debug_bounds("card-over-the-stage").is_none());
            assert_eq!(name_in_focus(cx), "Sounds");
            assert!(!cx.read(|cx| panels.read(cx).takes_keys(cx)));
            assert!(!key(cx, "down"));

            // The mouse alone.
            click(cx, "example-Sounds");
            paint(cx);
            click(cx, "card-item-3");
            paint(cx);
            assert_eq!(sound(cx), 3);
            assert!(cx.debug_bounds("card-over-the-stage").is_some());
            // Who starts the song in the bars above goes on trying.
            cx.simulate_click(point(px(300.), px(20.)), NONE);
            paint(cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_some());
            click(cx, "example-Sounds");
            paint(cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_none());
            click(cx, "example-Sounds");
            paint(cx);
            click(cx, "pad-0");
            paint(cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_none());
            // The presets lie at the same place, so one of the two goes.
            cx.update(|w, cx| panels.update(cx, |panels, cx| panels.search(w, cx)));
            paint(cx);
            cx.update(|w, cx| view.update(cx, |p, cx| p.toggle_card(&SOUNDS, w, cx)));
            paint(cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_some());
            assert!(!cx.read(|cx| view.read(cx).is_browsing()));
            click(cx, "example-Sounds");
            paint(cx);
            // And Escape gives up only the card.
            click(cx, "example-Sounds");
            paint(cx);
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            paint(cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_none());
            assert!(cx.read(|cx| panels.read(cx).get(7).is_some()));
        }
    }

    struct Root(Entity<Panels>);

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.clone()
        }
    }

    /// All ways in which a card goes.
    #[gpui::test]
    fn trying_ten_sounds_is_one_step_and_escape_none(cx: &mut TestAppContext) {
        type Leave = fn(&mut VisualTestContext, &Entity<Panels>, u128);
        fn press(cx: &mut VisualTestContext, panels: &Entity<Panels>, name: &'static str) {
            let event = super::super::super::tests::key(name);
            super::super::super::tests::page_key(cx, panels, &event);
        }
        const OTHER_PAD: Leave = |cx, panels, slot| {
            let panel = cx.read(|cx| panels.read(cx).get(slot).unwrap().panel.clone());
            panel.update(cx, |panel, cx| choose(panel, 3, cx));
        };
        const OTHER_PAGE: Leave = |cx, panels, slot| {
            let panel = cx.read(|cx| panels.read(cx).get(slot).unwrap().panel.clone());
            let open = Open {
                page: 1,
                ..Open::default()
            };
            panel.update(cx, |panel, cx| panel.show(open, cx));
        };
        const PRESETS: Leave =
            |cx, panels, _| cx.update(|w, cx| panels.update(cx, |p, cx| p.search(w, cx)));
        let ways: [(Leave, bool); 11] = [
            (|cx, panels, _| press(cx, panels, "enter"), true),
            (|cx, _, _| click(cx, "card-close"), true),
            (|cx, _, _| click(cx, "example-Sounds"), true),
            (|cx, _, _| click(cx, "pad-2"), true),
            (OTHER_PAD, true),
            (OTHER_PAGE, true),
            (PRESETS, true),
            (|cx, p, slot| p.update(cx, |p, cx| p.close(slot, cx)), true),
            (
                |cx, p, _| p.update(cx, |p, cx| assert!(p.escape(cx))),
                false,
            ),
            (|cx, p, _| p.update(cx, |p, cx| p.song_changed(cx)), false),
            (
                |cx, p, _| p.update(cx, |p, cx| p.set_data(Vec::new(), cx)),
                false,
            ),
        ];
        let id = knobs_of_pad(0)[Of::Sound as usize];
        for (n, (leave, is_kept)) in ways.into_iter().enumerate() {
            let (mut desk, slot) = Desk::with(Instrument::Drums, cx);
            desk.run();
            desk.open(slot, &TILES, cx);
            let panels = desk.effects.panels.clone();
            let (_, cx) = cx.add_window_view(|_, _| Root(panels.clone()));
            cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 700.)));
            paint(cx);
            let mut events = cx.events(&panels);
            let mut settle = |desk: &mut Desk, cx: &mut VisualTestContext| {
                paint(cx);
                while let Ok(event) = events.try_recv() {
                    Effects::event(&mut desk.rig, &event).unwrap();
                }
                cx.update(|_, cx| desk.effects.frame(&desk.rig, cx));
                paint(cx);
            };
            let steps = desk.rig.editor().history_len();
            click(cx, "example-Sounds");
            settle(&mut desk, cx);
            for sound in 1..=10_u8 {
                press(cx, &panels, "down");
                settle(&mut desk, cx);
                assert_eq!(desk.rig.knob(slot, id), Some(f64::from(sound)));
            }
            assert_eq!(desk.rig.editor().history_len(), steps);
            leave(cx, &panels, slot.raw());
            settle(&mut desk, cx);
            assert!(cx.debug_bounds("card-over-the-stage").is_none(), "way {n}");
            let (sound, more) = if is_kept { (10_u8, 1) } else { (0, 0) };
            assert_eq!(desk.rig.knob(slot, id), Some(f64::from(sound)), "way {n}");
            assert_eq!(desk.rig.editor().history_len(), steps + more, "way {n}");
            let other = knobs_of_pad(3)[Of::Sound as usize];
            assert_eq!(desk.rig.knob(slot, other), Some(12.));
        }
    }

    fn lines_of_menu(cx: &VisualTestContext, panel: &Entity<Panel>) -> bool {
        cx.read(|cx| panel.read(cx).parameters.read(cx).has_menu())
    }

    #[gpui::test]
    fn a_menu_opens_at_its_thing_and_closes_when_the_thing_goes(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        let view = panel(cx, &panels);
        let press = |cx: &mut VisualTestContext, key: &'static str| {
            let event = super::super::super::tests::key(key);
            cx.update(|w, cx| panels.update(cx, |p, cx| assert!(p.menu_key(&event, w, cx))));
            cx.run_until_parked();
            paint(cx);
        };
        // Neither the right button nor Control-click on a Mac strikes the pad.
        let mut events = cx.events(&panels);
        let at = center(cx, "pad-5");
        let control =
            cfg!(target_os = "macos").then_some((MouseButton::Left, Modifiers::control()));
        for (button, held) in control.into_iter().chain([(MouseButton::Right, NONE)]) {
            cx.simulate_mouse_down(at, button, held);
            cx.simulate_mouse_up(at, button, held);
            paint(cx);
            assert!(events.try_recv().is_err());
            assert!(lines_of_menu(cx, &view));
        }
        for key in ["down", "enter"] {
            press(cx, key);
        }
        settle(cx);
        assert_eq!(
            opened(cx, &panels),
            Open {
                page: 0,
                part: Some(0),
                chosen: Some(5)
            }
        );

        // With the keys alone, at the pad that is chosen.
        while name_in_focus(cx) != "Kit" {
            tab(cx, &panels, false);
        }
        cx.simulate_keystrokes("right");
        #[cfg(target_os = "macos")]
        cx.simulate_keystrokes("ctrl-enter");
        #[cfg(not(target_os = "macos"))]
        cx.dispatch_action(crate::commands::OpenContextMenu);
        paint(cx);
        assert_eq!(opened(cx, &panels).chosen, Some(6));
        assert!(lines_of_menu(cx, &view));
        assert_eq!(name_in_focus(cx), "Kit");

        // The pads go, and nobody closes the menu of one.
        view.update(cx, |panel, cx| {
            panel.show(
                Open {
                    page: 1,
                    ..panel.open
                },
                cx,
            )
        });
        paint(cx);
        paint(cx);
        assert!(!lines_of_menu(cx, &view));
        // Another list is not its business.
        view.update(cx, |panel, cx| {
            let at = panel.parameters.clone();
            at.update(cx, |params, cx| {
                let list = crate::widgets::parameters::List {
                    items: vec!["One".into()],
                    chosen: None,
                    lines: crate::widgets::parameters::Lines::Names,
                    choose: Rc::new(|_, _| ()),
                };
                params.open_list(Rect::default(), list, cx);
            });
        });
        paint(cx);
        paint(cx);
        assert!(lines_of_menu(cx, &view));
    }

    #[gpui::test]
    fn a_pad_has_the_velocity_of_its_place(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        let mut events = cx.events(&panels);
        let pad = cx.debug_bounds("pad-1").unwrap();
        for (y, velocity) in [
            (pad.top() + px(0.1), 127),
            (pad.center().y, 64),
            (pad.bottom() - px(0.1), 1),
        ] {
            let at = point(pad.center().x, y);
            cx.simulate_mouse_down(at, MouseButton::Left, NONE);
            paint(cx);
            let event = events.try_recv().unwrap();
            assert_eq!(event, PanelEvent::Play(7, 38, Some(velocity)));
            assert!(events.try_recv().is_err());
            // The hand can let go anywhere.
            cx.simulate_event(MouseUpEvent {
                position: at + point(px(300.), px(0.)),
                button: MouseButton::Left,
                modifiers: NONE,
                click_count: 1,
            });
            paint(cx);
            assert_eq!(events.try_recv().unwrap(), PanelEvent::Release(7, 38));
        }
    }

    struct Struck(u32, f32);

    impl live::Ask for Struck {
        fn drums(&self) -> Option<moss_project_session::drums::View> {
            let mut view = moss_project_session::drums::View::default();
            view.hits[2] = self.0;
            view.velocities[2] = 127;
            view.ages[2] = self.1;
            Some(view)
        }
    }

    #[gpui::test]
    fn at_rest_nothing_is_drawn_and_no_job_runs(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        let live = panel(cx, &panels);
        let live = cx.read(|cx| live.read(cx).family.as_ref().unwrap().1.clone());
        let start = Instant::now();
        let heard = BTreeMap::new();
        let hear = |cx: &mut VisualTestContext, hits: u32, age: f32, now: f32| {
            let news = News {
                now: start + Duration::from_secs_f32(now),
                ask: &Struck(hits, age),
                ..News::quiet(&heard)
            };
            panels.update(cx, |p, cx| p.hear(7, &news, cx));
            paint(cx);
            cx.read(|cx| {
                let live = live.read(cx);
                (live.kept.times_made(2), live.job.is_some())
            })
        };
        let first = hear(cx, 0, 0., 0.);
        assert!(!first.1);
        assert_eq!(hear(cx, 0, 0., 0.1), first);
        // A strike makes pictures until its light is out.
        assert_eq!(hear(cx, 1, 0., 0.2).0, first.0 + 1);
        assert_eq!(hear(cx, 1, 0.1, 0.3).0, first.0 + 2);
        assert_eq!(hear(cx, 1, 0.4, 0.6).0, first.0 + 3);
        for now in [0.7, 0.8, 9.] {
            assert_eq!(hear(cx, 1, now - 0.2, now), (first.0 + 3, false));
        }
    }

    /// Two controls of the window that lie on each other cannot both be pressed.
    #[gpui::test]
    fn no_two_controls_overlap(cx: &mut TestAppContext) {
        const TEST: &str = "effect_panel::family::example::tiles::tests::no_two_controls_overlap";
        // The process that it starts for Chinese goes on below, and so does this one in English.
        crate::ui_tests::automation::in_each_language(TEST, &["zh-Hans"]);
        for layout in [Layout::LARGE, Layout::LOW] {
            for part in [None, Some(0), Some(1), Some(2), Some(3)] {
                let (panels, cx) = open(cx, layout);
                panel(cx, &panels).update(cx, |panel, cx| {
                    panel.show(
                        Open {
                            part,
                            ..Open::default()
                        },
                        cx,
                    );
                });
                settle(cx);
                let window = cx.debug_bounds("effect-7").unwrap();
                let mut names: Vec<String> = [
                    "effect-power",
                    "effect-close",
                    "preset-name",
                    "preset-previous",
                    "preset-next",
                    "example-Sounds",
                    "example-Pads",
                    "example-Keys",
                    "part-close",
                ]
                .map(String::from)
                .into();
                names.extend((0..4).map(|n| format!("part-{n}")));
                names.extend((0..16).map(|n| format!("pad-{n}")));
                let knobs = knobs_of_pad(0).into_iter().chain([VARY]).chain(ROOM);
                names.extend(knobs.map(|id| format!("knob-{id}")));
                let all: Vec<_> = names
                    .into_iter()
                    .filter_map(|name| Some((cx.debug_bounds(name.clone().leak())?, name)))
                    .collect();
                assert!(all.len() > 30, "{}", all.len());
                for (n, (one, name)) in all.iter().enumerate() {
                    assert!(
                        window.contains(&one.origin) && window.contains(&one.bottom_right()),
                        "{name} leaves the window"
                    );
                    for (other, other_name) in &all[n + 1..] {
                        let both = one.intersect(other).size;
                        assert!(
                            both.width < px(0.5) || both.height < px(0.5),
                            "{name} and {other_name} at {layout:?} with {part:?}"
                        );
                    }
                }
            }
        }
    }
}
