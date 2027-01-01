//! What a Compressor, Gate or Limiter does to a sound, for the example in its window.

use super::{Compressor, Gate, Limiter, latency};
use crate::{Dsp, Effect, Frame, Parameter, Settings, Slice, db};
use std::f64::consts::TAU;
use std::sync::Arc;

/// Detector Low Cut, Filter, Listen and Delta.
const OFF: [u16; 4] = [12, 21, 23, 28];

/// Lets a device of its own hear a tone and gives what it does at some times, in seconds from
/// its start on, the earliest first. `input` is the level of the tone at a time, in dB, and `key`
/// that of the side chain, if it has one. The tone has no pitch that a filter could know, so
/// those of the detector are off, and so are Listen and Delta. Devices other than a Compressor,
/// Gate or Limiter give nothing.
///
/// Each slice has the values of that moment and not the highest since the last one, and its output
/// stands beside the input that it comes from, whatever Lookahead is. It works through the whole
/// time up to the last one, and 3 seconds at 48000 Hz take 10 ms. So keep what it gives until a
/// knob is turned, and never call it on the audio thread. A lower `rate` costs less.
pub fn answer(
    effect: Effect,
    value: &dyn Fn(u16) -> f64,
    rate: f64,
    times: &[f64],
    input: &dyn Fn(f64) -> f64,
    key: Option<&dyn Fn(f64) -> f64>,
) -> Vec<Slice> {
    let set = |knob: &Parameter| match OFF.contains(&knob.id) {
        true => 0.,
        false => knob.clamp(value(knob.id)),
    };
    let values: Vec<_> = effect.parameters().iter().map(set).collect();
    let settings = Settings {
        rate,
        bpm: 120.,
        playing: true,
        glide: 0,
        is_other: false,
    };
    let example = Example {
        rate,
        late: latency(effect, |id| effect.parameter(id).map_or(0., set), rate),
        times,
        input,
        key,
    };
    match effect {
        Effect::Compressor => {
            example.hear(Compressor::new(rate, Arc::default()), &values, settings)
        }
        Effect::Gate => example.hear(Gate::new(rate), &values, settings),
        Effect::Limiter => example.hear(Limiter::new(rate, Arc::default()), &values, settings),
        _ => Vec::new(),
    }
}

struct Example<'a> {
    rate: f64,
    late: usize,
    times: &'a [f64],
    input: &'a dyn Fn(f64) -> f64,
    key: Option<&'a dyn Fn(f64) -> f64>,
}

impl Example<'_> {
    fn hear<D: Dsp>(&self, mut dsp: D, values: &[f64], settings: Settings) -> Vec<Slice> {
        // 1 kHz. The sides are a quarter of it apart, so both together are always as loud.
        let period = (self.rate / 1000.).round().max(4.) as usize;
        let phases = (0..period).map(|i| TAU * i as f64 / period as f64);
        let tone: Vec<Frame> = phases.map(|x| [x.sin(), x.cos()]).collect();
        let tick = |dsp: &mut D, frame: usize| {
            let sound = |level: &dyn Fn(f64) -> f64| {
                let gain = db(level(frame as f64 / self.rate));
                tone[frame % period].map(|x| x * gain)
            };
            let x = sound(self.input);
            dsp.keyed(x, self.key.map_or(x, sound))
        };
        dsp.configure(values, settings);
        let (mut done, mut slice) = (0, Slice::default());
        let slices = self.times.iter().map(|time| {
            let at = (time * self.rate).round() as usize;
            let last = at + self.late;
            if done <= last {
                for frame in done..last {
                    tick(&mut dsp, frame);
                }
                // What was highest until now.
                dsp.seen();
                let [l, r] = tick(&mut dsp, last);
                slice = Slice {
                    at: None,
                    input: db((self.input)(at as f64 / self.rate)) as f32,
                    output: l.hypot(r) as f32,
                    level: dsp.seen().level,
                    // The call before still knew that of the frame before.
                    reduction: dsp.seen().reduction,
                };
                done = last + 1;
            }
            slice
        });
        slices.collect()
    }
}
