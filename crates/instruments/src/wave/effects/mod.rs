//! The effects behind all voices, in an order that one can change. One that is off costs
//! nothing and changes nothing. What cannot change without a click changes while nobody hears
//! the effect: it goes away in 10 ms and comes back empty, and the others play on.

mod chorus;
mod drive;
mod mixer;
mod phaser;
mod swing;

use super::{
    parameters::{Values, number},
    step::{FRAMES, Ramp},
};
use chorus::Chorus;
use drive::Drive;
use mixer::Borrowed;
use moss_audio_engine::Transport;
use moss_sound_kit::{log2, octaves};
use phaser::Phaser;

/// The first frame of a step.
struct Moment<'a> {
    /// Those of the whole synth.
    knobs: &'a Values,
    /// The frame of the song, and `None` while it stands still.
    song: Option<i64>,
}

trait Effect: Send {
    /// Whether something has to change that would click. Then it soon is not heard.
    fn waits(&mut self, _: &Moment) -> bool {
        false
    }
    /// Before each step.
    fn next(&mut self, now: &Moment, is_heard: bool);
    /// Makes the next frames of a step, of which `done` are over, into what is heard at a Mix
    /// of 100 %.
    fn run(&mut self, transport: &Transport, done: usize, left: &mut [f32], right: &mut [f32]);
    /// Forgets all that it has heard.
    fn silence(&mut self);
    /// Whether nothing comes out of it any more before something goes in.
    fn is_empty(&self) -> bool {
        false
    }
    /// See [`moss_audio_engine::AudioProcessor::has_pending_echo`].
    fn has_pending_echo(&self) -> bool {
        false
    }
}

/// Where a frequency goes in a step, on its way to where its knob is. It glides as the
/// [`GLIDING`] knobs do, but in octaves. A jump would be loud.
fn closer(hz: f64, knob: f64) -> f64 {
    hz * octaves(0.125 * log2(knob / hz))
}

const COUNT: usize = 7;

/// The knobs whose jump would be heard as a click, louder than one of an oscillator's Level. The
/// effects from the mixer glide by themselves, and a Rate has no jump in it.
const GLIDING: [u16; 10] = [6003, 6004, 6005, 6104, 6105, 6205, 6206, 6309, 6408, 6607];

pub struct Effects {
    /// By their ids.
    links: [Link; COUNT],
    /// Their places in `links`, from the first that the sound goes through to the last.
    order: [usize; COUNT],
    /// What the knobs Place said when this became the order.
    places: [f64; COUNT],
    /// Those of the whole synth, but the [`GLIDING`] ones of an effect that is heard go an eighth
    /// of their way in each step.
    knobs: Values,
    /// So many steps are 10 ms. In 5 ms the switch of an effect was heard 9 dB more.
    fade: u32,
    /// How many frames a second has.
    second: usize,
    /// From the block in which this step began.
    transport: Option<Transport>,
}

struct Link {
    /// Of the switch. Place is behind it.
    id: u16,
    mix: Option<u16>,
    /// What goes in comes out later, so a sudden start would be heard as a click then.
    is_echo: bool,
    effect: Box<dyn Effect>,
    runs: bool,
    /// How far it has come in, in steps, up to `fade`.
    there: u32,
    input: Ramp,
    /// How much of the sound is the effect.
    amount: Ramp,
    /// The loudest that lately came in, and that went out.
    peaks: [f32; 2],
    /// For how many frames nothing has gone in and nothing has come out, at any Mix.
    quiet: usize,
    /// How much softer the effect makes the sound.
    softer: f32,
    /// Makes it as much softer while the effect is away for a new order or type. It stays where
    /// the effect was until that is back, so that nothing on the way hears a jump.
    stand_in: Ramp,
    /// The place in `links` of the one behind it, or `COUNT` for the end.
    behind: usize,
}

impl Effects {
    pub fn new(rate: f64) -> Self {
        let link = |id, mix, is_echo, effect: Box<dyn Effect>| Link {
            id,
            mix,
            is_echo,
            effect,
            runs: false,
            there: 0,
            input: Ramp::default(),
            amount: Ramp::default(),
            peaks: [0.; 2],
            quiet: usize::MAX,
            softer: 1.,
            stand_in: Ramp::still(1.),
            behind: COUNT,
        };
        Self {
            links: [
                // Its Mix is inside, because its filters shift the wave.
                link(6000, None, false, Box::new(Drive::new(rate))),
                link(6100, Some(6105), true, Box::new(Chorus::new(rate))),
                link(6200, Some(6206), true, Box::new(Phaser::new(rate))),
                link(6300, Some(6309), true, Box::new(Borrowed::delay(rate))),
                link(6400, Some(6408), true, Box::new(Borrowed::reverb(rate))),
                link(6500, None, false, Box::new(Borrowed::eq(rate))),
                link(
                    6600,
                    Some(6607),
                    false,
                    Box::new(Borrowed::compressor(rate)),
                ),
            ],
            order: std::array::from_fn(|i| i),
            places: [0.; COUNT],
            knobs: Values([0.; _]),
            fade: (0.01 * rate / FRAMES as f64).ceil() as u32,
            second: rate as usize,
            transport: None,
        }
    }

    /// Before each step, whose first frame is `offset` in the block.
    pub fn next(&mut self, knobs: &Values, transport: &Transport, offset: i64) {
        let song = (transport.playing).then_some(transport.position_samples + offset);
        let here = Transport {
            position_samples: song.unwrap_or(transport.position_samples),
            ..*transport
        };
        // At the very beginning there is nothing that could click.
        let is_new = self.transport.replace(here).is_none();
        let before = std::mem::replace(&mut self.knobs, Values(knobs.0));
        for id in GLIDING {
            if self.links[usize::from(id - 6000) / 100].there > 0 {
                let (knob, before) = (&mut self.knobs.0[number(id)], before.of(id));
                *knob = before + 0.125 * (*knob - before);
            }
        }
        let now = Moment {
            knobs: &self.knobs,
            song,
        };
        let mut order: [usize; COUNT] = std::array::from_fn(|i| i);
        let places = self.links.each_ref().map(|link| knobs.of(link.id + 1));
        order.sort_unstable_by(|a, b| places[*a].total_cmp(&places[*b]).then(a.cmp(b)));
        let moves = self.moves(order, places);
        if moves == 0 {
            (self.order, self.places) = (order, places);
        }
        let moves = |i: usize| moves >> i & 1 == 1;
        // From the last to the first.
        let mut behind = COUNT;
        for i in self.order.into_iter().rev() {
            let link = &mut self.links[i];
            let stays = link.there > 0 && !moves(i);
            link.next(&now, self.fade, is_new, moves(i), behind);
            behind = if stays { i } else { behind };
        }
    }

    /// Those that have to go away, or stay away, until this can be the order, as bits. As few
    /// as possible, and of two that change places the one whose knob was turned. But not the
    /// compressor: echoes from before it would come out behind it, much too loud. So what it
    /// passes goes away, and comes back empty.
    fn moves(&self, order: [usize; COUNT], places: [f64; COUNT]) -> usize {
        if order == self.order {
            return 0;
        }
        let bits = |is: &dyn Fn(usize) -> bool| {
            let bits = (0..COUNT).map(|i| usize::from(is(i)) << i);
            bits.sum::<usize>()
        };
        // One that is not heard changes nothing, wherever it is.
        let heard = bits(&|i| self.links[i].there > 0);
        let still = bits(&|i| places[i] == self.places[i]);
        let stays = |kept: usize| {
            let of = |order: [usize; COUNT]| order.into_iter().filter(move |i| kept >> i & 1 == 1);
            of(self.order).eq(of(order))
        };
        let compressor = |kept: usize| kept >> (COUNT - 1);
        let all = (0..=heard).filter(|kept| kept & !heard == 0 && stays(*kept));
        let kept = all.max_by_key(|kept| {
            let still = (kept & still).count_ones();
            (compressor(*kept), kept.count_ones(), still)
        });
        match kept.unwrap_or(0) {
            kept if kept == heard => 0,
            kept => !kept,
        }
    }

    /// The next frames of a step, of which `done` are over.
    pub fn run(&mut self, done: usize, left: &mut [f32], right: &mut [f32]) {
        let Some(transport) = &self.transport else {
            return;
        };
        for i in self.order.into_iter().chain([COUNT]) {
            for link in self.links.iter().filter(|link| link.behind == i) {
                link.stand_in(done, [&mut *left, &mut *right]);
            }
            if let Some(link) = self.links.get_mut(i).filter(|link| link.runs) {
                link.run(transport, done, [&mut *left, &mut *right]);
            }
        }
    }

    pub fn has_pending_echo(&self) -> bool {
        (self.links.iter()).any(|link| link.runs && link.effect.has_pending_echo())
    }

    /// Whether nothing rings any more, also what nobody hears because the Mix is at 0.
    pub fn is_silent(&self) -> bool {
        let is_over = |link: &Link| link.quiet > self.second && !link.effect.has_pending_echo();
        self.links.iter().all(|link| !link.runs || is_over(link))
    }

    pub fn silence(&mut self) {
        for link in &mut self.links {
            (link.runs, link.there, link.quiet) = (false, 0, usize::MAX);
            (link.softer, link.stand_in) = (1., Ramp::still(1.));
        }
        self.transport = None;
    }
}

impl Link {
    fn next(&mut self, now: &Moment, fade: u32, is_new: bool, moves: bool, behind: usize) {
        let knobs = now.knobs;
        let is_on = knobs.of(self.id) != 0.;
        let is_heard = self.there > 0;
        if is_on && !is_heard {
            // It comes on, or has moved. Echoes from before a compressor would be too loud
            // behind it.
            self.effect.silence();
        }
        if self.there == fade {
            // Nobody hears the stand-in yet. It never makes anything louder, and what is softer
            // by 26 dB is as good as silent.
            let [before, after] = self.peaks;
            self.softer = if after < before {
                (after / before).max(0.05)
            } else {
                1.
            };
            self.behind = behind;
            // They fall by 6 dB in 50 ms, which is longer than the lowest tones take.
            self.peaks = self.peaks.map(|x| if x < 1e-9 { 0. } else { 0.99 * x });
        } else {
            self.peaks = [0.; 2];
            if !is_on {
                self.softer = (self.softer + 1. / fade as f32).min(1.);
            }
        }
        let waits = self.effect.waits(now) && is_heard;
        // The last step of a fade begins where it is still heard.
        self.runs = is_on || is_heard;
        self.there = if !is_on || moves || waits {
            self.there.saturating_sub(1)
        } else if is_new {
            fade
        } else {
            fade.min(self.there + 1)
        };
        let there = f64::from(self.there) / f64::from(fade);
        // Without a corner at its ends, which is 9 dB less of a click.
        let there = there * there * (3. - 2. * there);
        let mix = self.mix.map_or(1., |id| knobs.of(id) * 0.01);
        let input = if self.is_echo { there } else { 1. } as f32;
        let amount = (there * mix) as f32;
        // As far as the effect is there, it does its part itself.
        let softer = f64::from(self.softer);
        let stand_in = (softer / (1. - there + there * softer)) as f32;
        (self.input, self.amount) = if is_new {
            (Ramp::still(input), Ramp::still(amount))
        } else {
            (self.input.to(input), self.amount.to(amount))
        };
        self.stand_in = self.stand_in.to(stand_in);
        if self.runs {
            self.effect.next(now, is_heard);
        }
    }

    fn run(&mut self, transport: &Transport, done: usize, sides: [&mut [f32]; 2]) {
        let n = sides[0].len();
        let mut wet = [[0.; FRAMES]; 2];
        for (wet, side) in wet.iter_mut().zip(&sides) {
            for (i, (wet, x)) in wet.iter_mut().zip(side.iter()).enumerate() {
                *wet = x * self.input.at(2 * (done + i));
            }
        }
        let [left, right] = &mut wet;
        let (left, right) = (&mut left[..n], &mut right[..n]);
        let is_silent = left.iter().chain(&*right).all(|x| *x == 0.);
        if !is_silent || !self.effect.is_empty() {
            self.effect.run(transport, done, left, right);
        }
        self.quiet = self.quiet.saturating_add(n);
        let [before, after] = &mut self.peaks;
        for (wet, side) in wet.iter().zip(sides) {
            for (i, (wet, x)) in wet.iter().zip(side).enumerate() {
                let amount = self.amount.at(2 * (done + i));
                *before = before.max(x.abs());
                if x.abs().max(wet.abs()) > 1e-9 {
                    self.quiet = 0;
                }
                *x = *x * (1. - amount) + wet * amount;
                *after = after.max(x.abs());
            }
        }
    }

    fn stand_in(&self, done: usize, sides: [&mut [f32]; 2]) {
        if self.stand_in == Ramp::still(1.) {
            return;
        }
        for side in sides {
            for (i, x) in side.iter_mut().enumerate() {
                *x *= self.stand_in.at(2 * (done + i));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const TRANSPORT: Transport = Transport {
        playing: true,
        bpm: 120.,
        position_beats: 0.,
        time_signature: (4, 4),
        bar_start_beats: 0.,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    };

    #[test]
    fn silence_ends_the_work() {
        let mut effects = Effects::new(48000.);
        let knobs = [(6104, 100.), (6205, 100.)];
        let now = Moment {
            knobs: &Values::with(&knobs),
            song: None,
        };
        for link in &mut effects.links[..3] {
            for step in 0..12 * 1500 {
                let loud = if step < 100 { 0.5 } else { 0. };
                let mut side: [_; FRAMES] = std::array::from_fn(|i| loud * (i % 9) as f32);
                link.effect.next(&now, step > 0);
                (link.effect).run(&TRANSPORT, 0, &mut side, &mut [0.; FRAMES]);
                assert!(!link.effect.is_empty() || step > 100, "{}", link.id);
            }
            assert!(link.effect.is_empty(), "{}", link.id);
        }
    }

    /// But the compressor stays, and what it passes goes away.
    #[test]
    fn only_the_one_that_moves_goes_away() {
        let on: Vec<_> = (0..COUNT as u16).map(|i| (6000 + 100 * i, 1.)).collect();
        for moved in 0..COUNT - 1 {
            let id = 6001 + 100 * moved as u16;
            // The others are at 10, 20 and so on.
            let own = Values::with(&[]).of(id);
            for place in [0., 15., 25., 35., 45., 55., 65., 75.] {
                let mut effects = Effects::new(48000.);
                effects.next(&Values::with(&on), &TRANSPORT, 0);
                let knobs = [&on[..], &[(id, place)]].concat();
                effects.next(&Values::with(&knobs), &TRANSPORT, 0);
                let goes = |i: &usize| effects.links[*i].there < effects.fade;
                let passes = (place - own).abs() > 10.;
                let away: Vec<_> = (0..COUNT).filter(goes).collect();
                let wanted = if passes { vec![moved] } else { vec![] };
                assert!(away == wanted, "{moved} to {place}: {away:?}");
            }
        }
    }
}
