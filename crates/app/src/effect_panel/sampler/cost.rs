//! The samples, notes and gestures used to measure the Sampler window.

use super::ends::across;
use super::example::{minutes, samples, slices};
use super::heard::playing;
use super::*;
use family::cost::{Case, Heard, Setup};
use family::live::News;
use gpui::{MouseMoveEvent, PlatformInput};

const SLOT: u128 = 0;
type Fill = fn(&mut PanelData);

const CASES: [(&str, Fill, f64); 6] = [
    ("sampler", samples, 1.),
    ("sampler-slices", slices, 1.),
    ("sampler-many", many, 1.),
    ("sampler-long", minutes, 1.),
    ("sampler-close", minutes, 40.),
    ("sampler-closest", minutes, 30_000.),
];

pub(in crate::effect_panel) fn case(show: &str) -> Option<Case> {
    let (_, fill, closer) = CASES.into_iter().find(|(name, ..)| *name == show)?;
    Some(sampler(fill, closer, false))
}

pub(in crate::effect_panel) fn moving() -> impl Iterator<Item = (&'static str, Case)> {
    // A whole file has no room to pan.
    CASES
        .into_iter()
        .map(|(name, fill, closer)| (name, sampler(fill, closer.max(2.), true)))
}

fn sampler(fill: Fill, closer: f64, moves: bool) -> Case {
    Case {
        face: Face::Instrument(Instrument::Sampler),
        open: example::open(2),
        sound: Sound::default(),
        setup: Setup::Window {
            family: &SAMPLER,
            fill,
            heard: Box::new(move || {
                Box::new(Played {
                    closer,
                    moves,
                    begins: 0.,
                    picture: 0,
                    plays: false,
                })
            }),
        },
    }
}

/// The most that one Sampler can have here, all of one file.
fn many(data: &mut PanelData) {
    samples(data);
    let first = data.zones[1].clone();
    let zone = |n: u128| {
        let mut zone = first.clone();
        zone.id = ZoneId::from_raw(n + 1);
        (zone.zone.root, zone.zone.keys) = (n as u8, (n as u8, n as u8));
        zone
    };
    data.zones = (0..128).map(zone).collect();
    data.turns = Vec::new();
}

struct Played {
    closer: f64,
    moves: bool,
    begins: f64,
    picture: usize,
    plays: bool,
}

impl Heard for Played {
    fn play(&mut self) {
        self.plays = true;
    }

    fn in_window(
        &mut self,
        n: usize,
        way: f64,
        is_pulled: bool,
        panels: &Entity<Panels>,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.picture = n;
        let zooms = n == 1;
        if zooms || (n > 2 && is_pulled && self.moves) {
            let panel = panels.read(cx).get(SLOT).expect("a window").panel.clone();
            panel.update(cx, |panel, cx| {
                let view = sample(&panel.data, panel.open).expect("a sample").clone();
                if zooms {
                    // Keep the grip in view when the file is zoomed in.
                    let end = view.zone.sustain.map_or(view.zone.end / 2, |it| it.1);
                    panel.tell(cx, |own: &mut live::Sounding| {
                        own.zoom.look_at(&view, end as f64, self.closer);
                        self.begins = own.zoom.of(&view).first;
                    });
                    panel.follow_notes(cx);
                } else {
                    panel.tell(cx, |own: &mut live::Sounding| {
                        own.zoom.change(&view, |part| {
                            part.pan(self.begins + part.span * 0.2 * way);
                        });
                    });
                }
            });
        }
        if n >= 2 && is_pulled && !self.moves {
            let home = end_of_loop(panels, w, cx);
            let event = if n == 2 {
                PlatformInput::MouseDown(MouseDownEvent {
                    position: home,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..MouseDownEvent::default()
                })
            } else {
                let middle = point(across(wave::WIDE * 0.5), home.y);
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: middle + point(px(90. * way as f32), px(0.)),
                    pressed_button: Some(MouseButton::Left),
                    ..MouseMoveEvent::default()
                })
            };
            w.dispatch_event(event, cx);
        }
    }

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        let frame = (self.begins as usize + 40 * self.picture) as u32;
        let notes = [0, 300, 700, 900, 1_500, 2_000, 4_000, 9_000];
        let notes = notes.map(|late| (2, frame + late, 0.7));
        let notes = if self.plays { &notes[..] } else { &[] };
        hear(&News {
            ask: &playing(notes),
            ..News::quiet(&BTreeMap::new())
        });
    }
}

fn end_of_loop(panels: &Entity<Panels>, w: &Window, cx: &App) -> Pos {
    let floating = panels.read(cx).get(SLOT).expect("the window");
    let panel = floating.panel.read(cx);
    let id = if panel.value(MODE, cx) == SLICE {
        controls::END
    } else {
        controls::LOOP_END
    };
    let view = sample(&panel.data, panel.open).expect("a sample");
    let part = panel.own::<live::Sounding>(cx).zoom.of(view);
    let x = part.along(panel.numbers(cx).value(id) * moss_project_session::SAMPLE_RATE);
    let rows = wave::Rows::of(panel.layout(w).expect("the layout"));
    let y = if id == controls::END {
        rows.axis
    } else {
        rows.top - 7.
    };
    floating.origin.expect("the window has been placed") + point(across(x), px(y))
}
