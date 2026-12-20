use moss_sound_kit::{Adsr, Frame, Mode, Patch, Voice, octaves, sine};

#[derive(Default)]
struct Bell {
    voice: Voice,
    phase: f64,
    key: u8,
    velocity: f64,
    released: bool,
}

impl Bell {
    fn on(&mut self, key: u8, velocity: f64) {
        *self = Self::default();
        self.key = key;
        self.velocity = velocity;
    }
    fn off(&mut self, key: u8) {
        self.released |= key == self.key;
    }
    fn tick(&mut self, p: &Patch, rate: f64) -> Frame {
        if self.velocity == 0. || self.voice.finished() {
            return [0.; 2];
        }
        let pitch = f64::from(self.key);
        let dt = 440. * octaves((pitch - 69.) / 12.) / rate;
        let x = 0.6 * sine(self.phase) + 0.2 * sine(2. * self.phase);
        self.phase = (self.phase + dt).fract();
        self.voice
            .tick([x; 2], p, rate, pitch, self.velocity, 0., self.released)
    }
}

fn render(block: usize) -> [Frame; 1024] {
    let amp = Adsr {
        attack_ms: 1.,
        decay_ms: 8.,
        sustain_pct: 25.,
        release_ms: 5.,
    };
    let patch = Patch {
        amp,
        filter_env: amp,
        mode: Mode::Low,
        cutoff_hz: 2400.,
        resonance: 10.,
        env_semitones: 12.,
        tracking_pct: 0.,
        velocity_pct: 100.,
        gain: 0.5,
    };
    let mut bell = Bell::default();
    bell.on(69, 0.8);
    let mut out = [[0.; 2]; 1024];
    for (i, frames) in out.chunks_mut(block).enumerate() {
        for (j, frame) in frames.iter_mut().enumerate() {
            if i * block + j == 501 {
                bell.off(69);
            }
            *frame = bell.tick(&patch, 48000.);
        }
    }
    assert!(bell.voice.finished());
    out
}

fn main() {
    let out = render(1);
    assert!(out[501..700].iter().any(|x| x[0].abs() > 0.001));
    assert!(out[742..].iter().all(|x| *x == [0.; 2]));
    for block in 2..=out.len() {
        assert_eq!(render(block), out);
    }
}

#[test]
fn bell_rings_then_stops_at_every_block_size() {
    main();
}
