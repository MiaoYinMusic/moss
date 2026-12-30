//! What a microphone or a cable hears beside the part that it is for.

use super::*;

pub struct Take {
    pub part: Sound,
    /// What does not belong there.
    pub spill: Sound,
}

impl Take {
    /// The part has its peak at -6 dBFS, and the others that much below it.
    fn new(part: Sound, others: &[(&Sound, f64)]) -> Self {
        let mut spill = silence();
        for (other, below) in others {
            mix(&mut spill, other, 10_f64.powf(-below / 20.));
        }
        Self { part, spill }
    }

    pub fn all(&self) -> Sound {
        let mut all = self.part.clone();
        mix(&mut all, &self.spill, 1.);
        all
    }
}

fn mix(to: &mut Sound, from: &Sound, gain: f64) {
    for (to, from) in to.iter_mut().zip(from) {
        to[0] += gain * from[0];
        to[1] += gain * from[1];
    }
}

/// Noise between two frequencies, all the time.
fn air(low: f64, high: f64) -> Sound {
    let (mut noise, mut cuts) = (Noise(7), [Filter::new(low, 0.7), Filter::new(high, 0.7)]);
    let mut frame = || {
        let x = cuts[0].tick(noise.next())[2];
        [cuts[1].tick(x)[0]; 2]
    };
    even((0..FRAMES).map(|_| frame()).collect())
}

fn toms() -> Sound {
    let mut to = silence();
    for (beat, hz, pan) in [
        (0., 170., -0.4),
        (0.5, 170., -0.4),
        (1., 130., 0.),
        (4., 130., 0.),
        (4.5, 130., 0.),
        (5., 90., 0.4),
        (5.5, 90., 0.4),
    ] {
        let (skin, mut noise) = (drum(1.5 * hz, hz, 0.015, 0.2), Noise(17));
        let mut stick = Filter::new(2500., 1.);
        add(&mut to, beat, 0.9, pan, |t| {
            skin(t) + 0.6 * stick.tick(noise.next())[1] * (-t / 0.006).exp()
        });
    }
    even(to)
}

/// The first and the third line, with a rest of a second between them.
fn lines() -> Sound {
    let mut to = voice();
    to[2 * FRAMES / 8..4 * FRAMES / 8].fill([0.; 2]);
    to
}

pub fn kick_drum() -> Take {
    Take::new(kick(), &[(&snare(), 20.), (&cymbals(), 24.)])
}

pub fn snare_drum() -> Take {
    Take::new(snare(), &[(&kick(), 16.), (&cymbals(), 22.)])
}

pub fn tom_toms() -> Take {
    Take::new(toms(), &[(&snare(), 22.), (&cymbals(), 24.)])
}

pub fn hi_hat() -> Take {
    Take::new(cymbals(), &[(&snare(), 14.), (&kick(), 16.)])
}

/// Drums in a room that rings longer than they do.
pub fn drums_in_a_room() -> Take {
    let drums = together(&[(&kick(), 1.), (&snare(), 0.8)]);
    let (air, mut rings) = (air(200., 5000.), 0_f64);
    let fades = (-1. / (0.15 * RATE)).exp();
    let room = drums.iter().zip(&air).map(|(x, air)| {
        rings = (rings * fades).max(x[0].abs());
        air.map(|air| air * rings)
    });
    let room = even(room.collect());
    Take::new(drums, &[(&room, 24.)])
}

/// The headphones of a singer.
pub fn singer() -> Take {
    Take::new(lines(), &[(&drums(), 42.), (&piano(), 42.)])
}

/// Somebody at a desk, with a fan and steps on the floor above.
pub fn speaker() -> Take {
    let mut part = speech();
    part[2 * FRAMES / 8..4 * FRAMES / 8].fill([0.; 2]);
    Take::new(part, &[(&air(300., 3000.), 48.), (&air(20., 40.), 30.)])
}

/// An amplifier that hums between the phrases.
pub fn amplifier() -> Take {
    let part = lead_guitar();
    let mut noises = silence();
    for (i, frame) in noises.iter_mut().enumerate() {
        let t = i as f64 / RATE;
        let hum = (1..6).map(|k| (TAU * 100. * f64::from(k) * t).sin() / f64::from(k));
        *frame = [hum.sum(); 2];
    }
    Take::new(part, &[(&even(noises), 46.), (&air(1000., 9000.), 50.)])
}

/// A voice that is heard breathing in before each line.
pub fn breather() -> Take {
    let mut breaths = silence();
    for beat in [3.3, 7.3] {
        let mut noise = Noise(3);
        let mut mouth = [Filter::new(1700., 1.5), Filter::new(4200., 1.5)];
        add(&mut breaths, beat, 0.3, 0., |t| {
            let x = noise.next();
            let x = mouth[0].tick(x)[1] + 0.5 * mouth[1].tick(x)[1];
            x * (PI * t / 0.3).sin()
        });
    }
    Take::new(lines(), &[(&even(breaths), 32.)])
}
