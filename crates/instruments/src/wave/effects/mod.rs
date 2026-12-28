//! The effects behind all voices, in an order that one can change. One that is off costs
//! nothing and changes nothing. What cannot change without a click changes while nobody hears
//! the effect: it goes away in 5 ms and comes back, and the others play on.

mod mixer;

use super::{
    parameters::Values,
    step::{FRAMES, Ramp},
};
use mixer::Borrowed;
use moss_audio_engine::Transport;

trait Effect: Send {
    /// Before each step, with the knobs of the synth.
    fn next(&mut self, knobs: &Values);
    /// Makes the next frames of a step into what is heard at a Mix of 100 %.
    fn run(&mut self, transport: &Transport, left: &mut [f32], right: &mut [f32]);
    /// Forgets all that it has heard. The next step begins with the knobs as they are then.
    fn silence(&mut self);
    /// See [`moss_audio_engine::AudioProcessor::has_pending_echo`].
    fn has_pending_echo(&self) -> bool;
}

const COUNT: usize = 4;

pub struct Effects {
    /// By their ids.
    links: [Link; COUNT],
    /// Their places in `links`, from the first that the sound goes through to the last.
    order: [usize; COUNT],
    /// So many steps are 5 ms.
    fade: u32,
    /// Where the song was before this step.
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
        let link = |id, mix, is_echo, effect: Borrowed| Link {
            id,
            mix,
            is_echo,
            effect: Box::new(effect),
            runs: false,
            there: 0,
            input: Ramp::default(),
            amount: Ramp::default(),
        };
        Self {
            links: [
                link(6300, Some(6309), true, Borrowed::delay(rate)),
                link(6400, Some(6408), true, Borrowed::reverb(rate)),
                link(6500, None, false, Borrowed::eq(rate)),
                link(6600, Some(6607), false, Borrowed::compressor(rate)),
            ],
            order: std::array::from_fn(|i| i),
            fade: (0.005 * rate / FRAMES as f64).ceil() as u32,
            transport: None,
        }
    }

    /// Before each step, with the place of its first frame.
    pub fn next(&mut self, knobs: &Values, transport: &Transport) {
        // At the very beginning there is nothing that could click.
        let is_new = self.transport.replace(*transport).is_none();
        let mut order: [usize; COUNT] = std::array::from_fn(|i| i);
        let place = |i: usize| knobs.of(self.links[i].id + 1);
        order.sort_unstable_by(|a, b| place(*a).total_cmp(&place(*b)).then(a.cmp(b)));
        // One that is not heard changes nothing, wherever it is.
        let heard = |order: [usize; COUNT]| {
            let links = &self.links;
            order.into_iter().filter(|i| links[*i].there > 0)
        };
        let mut moves = [false; COUNT];
        for (old, new) in heard(self.order).zip(heard(order)) {
            if old != new {
                (moves[old], moves[new]) = (true, true);
            }
        }
        if moves == [false; COUNT] {
            self.order = order;
        }
        for (link, moves) in self.links.iter_mut().zip(moves) {
            link.next(knobs, self.fade, is_new, moves);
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
    fn next(&mut self, knobs: &Values, fade: u32, is_new: bool, moves: bool) {
        let is_on = knobs.of(self.id) != 0.;
        if is_on && !self.runs {
            self.effect.silence();
        }
        // The last step of a fade begins where this one is still heard.
        self.runs = is_on || self.there > 0;
        self.there = if !is_on || moves {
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
            self.effect.next(knobs);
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
        self.effect.run(transport, &mut left[..n], &mut right[..n]);
        for (wet, side) in wet.iter().zip(sides) {
            for (i, (wet, x)) in wet.iter().zip(side).enumerate() {
                let amount = self.amount.at(2 * (done + i));
                *x = *x * (1. - amount) + wet * amount;
            }
        }
    }
}
