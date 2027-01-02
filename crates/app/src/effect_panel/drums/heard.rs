//! What the Drums do just now, as far as their window shows it.

use super::*;
use family::live::News;
use moss_project_session::drums::View;
use parts::light::Light;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Heard {
    hits: Option<[u32; PADS.len()]>,
    /// The next answer is the first one in another song, and then what was hit before that.
    is_other_song: bool,
    before_song: Option<[u32; PADS.len()]>,
    lights: [Light; PADS.len()],
    /// Another pad with the same number of Choke was hit after it.
    is_cut: [bool; PADS.len()],
    /// How hard each pad was hit the last time, as MIDI counts it. 0 before the first time.
    pub velocities: [u8; PADS.len()],
    /// How loud each pad is, in decibels. None before the first news.
    pub levels: Option<[f32; PADS.len()]>,
    /// By how many decibels Glue makes the kit softer.
    pub reduction: f32,
    /// The seconds since the chosen pad was hit, while one hears it.
    pub at: Option<f32>,
}

/// In steps that one can see, so that the end of a sound makes no pictures.
fn rounded(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

impl Heard {
    pub fn forget(&mut self) {
        *self = Self {
            is_other_song: true,
            ..Self::default()
        };
    }

    /// Returns true if the window looks different now. The strike of the chosen pad is over at
    /// `end`, in seconds.
    pub fn hear(&mut self, news: &News, open: Open, end: f64) -> bool {
        let view = news.ask.drums();
        let mut is_new = view.is_some_and(|view| self.look(&view, news, open, end));
        for light in &mut self.lights {
            is_new |= light.hear(news.now);
        }
        is_new
    }

    fn look(&mut self, view: &View, news: &News, open: Open, end: f64) -> bool {
        let before = self.hits.replace(view.hits).unwrap_or(view.hits);
        let is_hit = |pad: &usize| view.hits[*pad] != before[*pad];
        let choke = |pad: usize| {
            let id = knobs_of_pad(pad)[Of::Choke as usize];
            news.heard.get(&id).copied().filter(|number| *number != 0.)
        };
        for pad in (0..PADS.len()).filter(is_hit) {
            let age = Duration::from_secs_f32(view.ages[pad].max(0.));
            let struck = news.now.checked_sub(age).unwrap_or(news.now);
            self.lights[pad].strike(view.velocities[pad], struck);
            self.is_cut[pad] = false;
        }
        for pad in (0..PADS.len()).filter(is_hit) {
            for other in 0..PADS.len() {
                let is_earlier = view.ages[other] > view.ages[pad];
                if is_earlier && choke(pad).is_some() && choke(pad) == choke(other) {
                    self.lights[other].strike(0, news.now);
                    self.is_cut[other] = true;
                }
            }
        }

        if std::mem::take(&mut self.is_other_song) {
            self.before_song = Some(view.hits);
        }
        let mut velocities = view.velocities;
        for (pad, velocity) in velocities.iter_mut().enumerate() {
            if (self.before_song).is_some_and(|hits| hits[pad] == view.hits[pad]) {
                *velocity = 0;
            }
        }
        let now = chosen(open);
        let age = view.ages[now].max(0.);
        let is_heard = velocities[now] > 0 && !self.is_cut[now] && f64::from(age) < end;
        let at = is_heard.then_some(age);
        let reduction = rounded(view.reduction, 0.1);
        let levels = (view.levels).map(|it| rounded(20. * it.max(1e-6).log10(), 0.5));
        let is_new = self.at != at
            || self.reduction != reduction
            || self.velocities[now] != velocities[now]
            || open.page == MIX && self.levels != Some(levels);
        self.at = at;
        self.reduction = reduction;
        self.velocities = velocities;
        self.levels = Some(levels);
        is_new
    }

    /// How bright a pad is, from 0 to 1.
    pub fn light(&self, pad: usize, shown: &Shown) -> f32 {
        let level = self.lights[pad].level();
        match shown.is_on {
            true if shown.is_still && level > 0. => f32::from(self.velocities[pad]) / 127.,
            true => level,
            false => 0.,
        }
    }
}
