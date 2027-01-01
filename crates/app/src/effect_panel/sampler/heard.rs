//! What sounds just now: where each note is in its sample, which slices play, and where the
//! envelopes and LFOs of the newest note are.

use super::wave::{Outline, Scene, bright, place_of, seen};
use super::*;
use drawing::straight;
use family::live::{News, Picture};
use gpui::white;
use moss_project_session::sampler::View;
use std::rc::Rc;

/// The surface of a slice that sounds, and its edge.
const SOUNDS: [u32; 2] = [0x69984e, 0x396632];
const EDGE: u32 = 0xe4ffc9;

/// What a window of the Sampler shows of that.
pub(super) struct Heard(pub View, pub modulation::Motion);

impl Default for Heard {
    fn default() -> Self {
        Self(View::SILENT, modulation::Motion::default())
    }
}

impl Heard {
    /// Returns whether a picture is different now.
    pub fn hear(&mut self, news: &News, open: Open) -> bool {
        let now = news.ask.sampler().unwrap_or(View::SILENT);
        let old = std::mem::replace(&mut self.0, now);
        match open.page {
            SAMPLE => {
                let notes = |view: View| {
                    view.voices
                        .map(|voice| voice.map(|it| (it.zone, it.frame, it.level)))
                };
                (notes(old), old.envelopes) != (notes(now), now.envelopes)
            }
            MAPPING => mapping::is_new(&old, &now),
            _ => self.1.hear(news, &old, &now),
        }
    }

    /// The frame and the level of each note that plays this sample or one of its slices.
    fn notes<'a>(&'a self, scene: &'a Scene) -> impl Iterator<Item = (ZoneId, f64, f32)> + 'a {
        let voices = self.0.voices.iter().flatten();
        let is_here = |id: ZoneId| match scene.slices {
            Some(slices) => slices.all.iter().any(|piece| piece.0 == id),
            None => scene.view.id == id,
        };
        let here = voices.filter(move |voice| is_here(voice.zone));
        here.map(|voice| (voice.zone, f64::from(voice.frame), voice.level))
    }

    /// A line for each note, as bright as it is loud.
    pub fn lines(&self, scene: &Scene) -> Picture {
        let (part, high) = (scene.part, scene.rows.high());
        let notes = self.notes(scene);
        let lines = notes.filter_map(|(_, frame, level)| Some((place_of(part, frame)?, level)));
        let lines: Vec<_> = lines.filter(|(_, level)| *level > 0.).collect();
        let of = lines.iter().flat_map(|(x, level)| [*x, *level]);
        let of = of.map(f64::from).chain([high.into()]).collect();
        let draw = move |b: Rect| {
            let line = |&(x, level): &(f32, f32)| {
                let line = [0., high].map(|y| b.origin + point(px(x), px(y)));
                straight(&line, 1.2, white().opacity(level.min(1.)))
            };
            lines.iter().filter_map(line).collect()
        };
        Picture {
            at: scene.rows.frame(),
            of,
            draw: Box::new(draw),
        }
    }

    /// The slices that play. This is made again only when another one does.
    pub fn slices(&self, scene: &Scene, mut of: Vec<f64>, outline: Rc<Outline>) -> Picture {
        let (on, part) = (scene.is_on, scene.part);
        let plays = |id: ZoneId| self.notes(scene).any(|note| note.0 == id && note.2 > 0.);
        let all = scene.slices.iter().flat_map(|slices| &slices.all);
        let all = all.filter(|piece| plays(piece.0));
        let ends = all.filter_map(|(_, zone)| seen(part, zone.start, zone.end));
        let ends: Vec<_> = ends.collect();
        of.extend(
            ends.iter()
                .flat_map(|(from, to)| [*from, *to])
                .map(f64::from),
        );
        let draw = move |b: Rect| {
            let color = [SOUNDS, [EDGE, wave::PALE]];
            let slice = |ends: &(f32, f32)| bright(&outline, *ends, color, b, on);
            ends.iter().flat_map(slice).collect()
        };
        Picture {
            at: scene.rows.frame(),
            of,
            draw: Box::new(draw),
        }
    }
}

/// A Sampler that plays what a test or a picture invents.
#[cfg(any(test, feature = "capture"))]
pub(super) struct Plays(pub View);

#[cfg(any(test, feature = "capture"))]
impl family::live::Ask for Plays {
    fn sampler(&self) -> Option<View> {
        Some(self.0)
    }
}

/// These notes, each with its sample, its frame and its level. The newest one is held.
#[cfg(any(test, feature = "capture"))]
pub(super) fn notes(all: &[(u128, u32, f32)]) -> View {
    use moss_project_session::sampler::Seen;
    use moss_project_session::wave_synth::{Passing, Stage};
    let mut view = View::SILENT;
    for (voice, (zone, frame, level)) in view.voices.iter_mut().zip(all) {
        *voice = Some(Seen {
            zone: ZoneId::from_raw(*zone),
            key: 60,
            frame: *frame,
            level: *level,
        });
    }
    view.count = all.len();
    if let Some((_, _, level)) = all.first() {
        let passing = Passing {
            stage: Stage::Sustain,
            way: 0.,
            level: *level,
        };
        view.envelopes = [passing; 3];
    }
    view
}

#[cfg(feature = "capture")]
pub(super) fn playing(all: &[(u128, u32, f32)]) -> Plays {
    Plays(notes(all))
}
