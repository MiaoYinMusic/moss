//! The effects behind all voices, in an order that one can change. One that is off costs
//! nothing and changes nothing. What cannot change without a click changes while nobody hears
//! the effect: it goes away in 10 ms and comes back empty, and the others play on.

mod chorus;
mod drive;
mod mixer;
mod phaser;
mod swing;

use super::{
    parameters::Values,
    step::{FRAMES, Ramp},
};
use chorus::Chorus;
use drive::Drive;
use mixer::Borrowed;
use moss_audio_engine::Transport;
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
    /// See [`moss_audio_engine::AudioProcessor::has_pending_echo`].
    fn has_pending_echo(&self) -> bool {
        false
    }
}

const COUNT: usize = 7;

pub struct Effects {
    /// By their ids.
    links: [Link; COUNT],
    /// Their places in `links`, from the first that the sound goes through to the last.
    order: [usize; COUNT],
    /// What the knobs Place said when this became the order.
    places: [f64; COUNT],
    /// So many steps are 10 ms. In 5 ms the switch of an effect was heard 9 dB more.
    fade: u32,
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
            fade: (0.01 * rate / FRAMES as f64).ceil() as u32,
            transport: None,
        }
    }

    /// Before each step, whose first frame is `offset` in the block.
    pub fn next(&mut self, knobs: &Values, transport: &Transport, offset: i64) {
        // At the very beginning there is nothing that could click.
        let is_new = self.transport.replace(*transport).is_none();
        let song = (transport.playing).then_some(transport.position_samples + offset);
        let now = Moment { knobs, song };
        let mut order: [usize; COUNT] = std::array::from_fn(|i| i);
        let places = self.links.each_ref().map(|link| knobs.of(link.id + 1));
        order.sort_unstable_by(|a, b| places[*a].total_cmp(&places[*b]).then(a.cmp(b)));
        let moves = self.moves(order, places);
        if moves == 0 {
            (self.order, self.places) = (order, places);
        }
        for (i, link) in self.links.iter_mut().enumerate() {
            link.next(&now, self.fade, is_new, moves >> i & 1 == 1);
        }
    }

    /// Those that have to go away, or stay away, until this can be the order, as bits. As few
    /// as possible, and of two that change places the one whose knob was turned. But not the
    /// compressor: the sound could be much louder without it.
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
        for i in self.order {
            let link = &mut self.links[i];
            if link.runs {
                link.run(transport, done, [&mut *left, &mut *right]);
            }
        }
    }

    pub fn has_pending_echo(&self) -> bool {
        (self.links.iter()).any(|link| link.runs && link.effect.has_pending_echo())
    }

    pub fn silence(&mut self) {
        for link in &mut self.links {
            (link.runs, link.there) = (false, 0);
        }
        self.transport = None;
    }
}

impl Link {
    fn next(&mut self, now: &Moment, fade: u32, is_new: bool, moves: bool) {
        let knobs = now.knobs;
        let is_on = knobs.of(self.id) != 0.;
        let is_heard = self.there > 0;
        if is_on && !is_heard {
            // It comes on, or has moved. Echoes from before a compressor would be too loud
            // behind it.
            self.effect.silence();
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
        (self.input, self.amount) = if is_new {
            (Ramp::still(input), Ramp::still(amount))
        } else {
            (self.input.to(input), self.amount.to(amount))
        };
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
        (self.effect).run(transport, done, &mut left[..n], &mut right[..n]);
        for (wet, side) in wet.iter().zip(sides) {
            for (i, (wet, x)) in wet.iter().zip(side).enumerate() {
                let amount = self.amount.at(2 * (done + i));
                *x = *x * (1. - amount) + wet * amount;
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
