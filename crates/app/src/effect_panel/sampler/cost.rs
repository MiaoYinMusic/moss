//! The samples, notes and gestures used to measure the Sampler window.

use super::cuts::BORDER;
use super::ends::across;
use super::example::{minutes, samples, slices};
use super::heard::playing;
use super::*;
use family::cost::{Case, Heard, Setup};
use family::live::News;
use gpui::{MouseMoveEvent, PlatformInput};
use moss_project_session::sampler::Swing;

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
    Some(sampler(SAMPLE, fill, closer, false))
}

/// The other two pages, with as many zones and notes as there can be.
pub(in crate::effect_panel) fn page(show: &str) -> Case {
    let (page, fill): (_, Fill) = if show == "sampler-mapping" {
        (MAPPING, many)
    } else {
        (MODULATION, routes)
    };
    sampler(page, fill, 1., false)
}

const ROUTES: [(u16, f64); 5] = [
    (7001, 10.),
    (7010, 1.),
    (7012, 6.),
    (7031, 24.),
    (7041, 12.),
];

fn routes(data: &mut PanelData) {
    samples(data);
    data.values.extend(ROUTES);
}

pub(in crate::effect_panel) fn moving() -> impl Iterator<Item = (&'static str, Case)> {
    // A whole file has no room to pan.
    CASES
        .into_iter()
        .map(|(name, fill, closer)| (name, sampler(SAMPLE, fill, closer.max(2.), true)))
}

fn sampler(page: u8, fill: Fill, closer: f64, moves: bool) -> Case {
    Case {
        face: Face::Instrument(Instrument::Sampler),
        open: Open {
            page,
            ..example::open(2)
        },
        sound: Sound::default(),
        setup: Setup::Window {
            family: &SAMPLER,
            fill,
            heard: Box::new(move || {
                Box::new(Played {
                    page,
                    closer,
                    moves,
                    begins: 0.,
                    pulling: None,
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
    page: u8,
    closer: f64,
    moves: bool,
    begins: f64,
    /// Where the hand took the grip, and how far it goes.
    pulling: Option<(Pos, f32)>,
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
        if self.page != SAMPLE {
            return;
        }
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
            let (home, travel) = match self.pulling {
                Some(pulling) => pulling,
                None => *self.pulling.insert(grip_to_pull(panels, w, cx)),
            };
            let event = if n == 2 {
                PlatformInput::MouseDown(MouseDownEvent {
                    position: home,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..MouseDownEvent::default()
                })
            } else {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: home + point(px(travel * way as f32), px(0.)),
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
        // Each picture lights other zones, all among the sixty that one sees.
        let on_the_map = |k: usize| ((3 * k + self.picture) as u128 % 60 + 1, frame, 0.7);
        let on_the_map: [_; 16] = std::array::from_fn(on_the_map);
        let notes = match self.page {
            _ if !self.plays => &[],
            MAPPING => &on_the_map[..],
            _ => &notes[..],
        };
        let mut sounds = playing(notes);
        if self.page == MAPPING {
            for voice in sounds.0.voices.iter_mut().flatten() {
                voice.key = voice.zone.raw() as u8 - 1;
            }
        }
        if self.plays {
            let way = (self.picture as f32 / 60.) % 2.;
            sounds.0.lfos = [Swing {
                level: (way * std::f32::consts::PI).sin(),
                way,
                fade: 1.,
                random: 0.,
            }; 2];
        }
        let heard = match self.page {
            MODULATION => BTreeMap::from(ROUTES),
            _ => BTreeMap::new(),
        };
        hear(&News {
            ask: &sounds,
            ..News::quiet(&heard)
        });
    }
}

fn grip_to_pull(panels: &Entity<Panels>, w: &Window, cx: &App) -> (Pos, f32) {
    let floating = panels.read(cx).get(SLOT).expect("the window");
    let panel = floating.panel.read(cx);
    let (id, travel) = match panel.value(MODE, cx) == SLICE {
        // The second slice is open. Its border stays between its neighbours.
        true => (BORDER, 14.),
        false => (controls::LOOP_END, 90.),
    };
    let view = sample(&panel.data, panel.open).expect("a sample");
    let part = panel.own::<live::Sounding>(cx).zoom.of(view);
    let x = part.along(panel.numbers(cx).value(id) * moss_project_session::SAMPLE_RATE);
    let rows = wave::Rows::of(panel.layout(w).expect("the layout"));
    let origin = floating.origin.expect("the window has been placed");
    (origin + point(across(x), px(rows.top - 7.)), travel)
}
