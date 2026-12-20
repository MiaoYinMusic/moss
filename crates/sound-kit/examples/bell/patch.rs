use moss_sound_kit::{Adsr, Mode, Parameter, Patch, Unit::*, choice, range};
use std::collections::BTreeMap;

pub const TABLE: &[Parameter] = &[
    range(1, "Attack", Milliseconds, 0., 10., 500., 1.),
    range(2, "Decay", Milliseconds, 0., 20., 500., 8.),
    range(3, "Sustain", Percent, 0., 50., 100., 25.),
    range(4, "Release", Milliseconds, 0., 10., 500., 5.),
    range(5, "Cutoff", Hertz, 20., 1200., 20000., 2400.),
    range(6, "Resonance", Percent, 0., 50., 100., 10.),
    choice(8, "Filter", &["Low", "Band", "High", "Off"], 0.),
    range(7, "Gain", Factor, 0., 0.5, 1., 0.5),
];

pub fn patch(v: &BTreeMap<u16, f64>) -> Patch {
    let amp = Adsr {
        attack_ms: v[&1],
        decay_ms: v[&2],
        sustain_pct: v[&3],
        release_ms: v[&4],
    };
    Patch {
        amp,
        filter_env: amp,
        mode: [Mode::Low, Mode::Band, Mode::High, Mode::Off][v[&8] as usize],
        cutoff_hz: v[&5],
        resonance: v[&6],
        env_semitones: 12.,
        tracking_pct: 0.,
        velocity_pct: 100.,
        gain: v[&7],
    }
}
