//! Check decoding and playback per participant.

use super::*;
use crate::tests::*;
use crate::{Encoder, RATE};

const LENGTH: Duration = Duration::from_millis(20);

/// One frame on its way: its number, its packet and when it arrives after the
/// begin, in frames.
type Sent = (u32, Vec<u8>, f32);

fn send(voice: &[[f32; FRAME]]) -> Vec<Sent> {
    let mut encoder = Encoder::new().unwrap();
    (0..)
        .zip(voice)
        .map(|(number, frame)| {
            let mut packet = Vec::new();
            encoder.encode(frame, &mut packet).unwrap();
            (number, packet, number as f32)
        })
        .collect()
}

struct Listener {
    speaker: RemoteVoice,
    begin: Instant,
    pulls: u32,
    /// What `pull` returned.
    sounds: Vec<bool>,
    out: Vec<f32>,
}

impl Listener {
    fn new() -> Self {
        Self {
            speaker: RemoteVoice::new().unwrap(),
            begin: Instant::now(),
            pulls: 0,
            sounds: Vec::new(),
            out: Vec::new(),
        }
    }

    fn now(&self) -> Instant {
        self.begin + LENGTH * self.pulls
    }

    fn pull(&mut self) {
        let mut out = [f32::NAN; FRAME];
        let sounds = self.speaker.pull(&mut out, self.now());
        assert!(sounds || out == [0.; FRAME]);
        self.sounds.push(sounds);
        self.out.extend(out);
        self.pulls += 1;
    }

    fn listen(mut self, mut sent: Vec<Sent>, pulls: usize) -> Self {
        sent.sort_by(|a, b| a.2.total_cmp(&b.2));
        let mut sent = sent.into_iter().peekable();
        for _ in 0..pulls {
            while let Some((number, packet, at)) = sent.next_if(|s| s.2 <= self.pulls as f32) {
                let now = self.begin + LENGTH.mul_f32(at);
                self.speaker.push(number, &packet, now);
            }
            self.pull();
        }
        self
    }

    fn frames(&self) -> &[[f32; FRAME]] {
        self.out.as_chunks().0
    }
}

#[test]
fn a_voice_is_heard_as_it_is() {
    let voice = voice(200);
    let all = Listener::new().listen(send(&voice), 200);
    assert_eq!(all.sounds.iter().position(|&s| s), Some(3));
    assert!(all.sounds[3..].iter().all(|&s| s));
    let (a, b) = (
        rms(voice[50..150].as_flattened()),
        rms(all.frames()[50..150].as_flattened()),
    );
    assert!((b / a - 1.).abs() < 0.1, "{a} {b}");
    assert!(step(&all.out) < 1.2 * step(voice.as_flattened()));
}

#[test]
fn a_long_loss_fades_to_silence_and_back() {
    let voice = voice(200);
    let mut sent = send(&voice);
    sent.retain(|s| !(60..100).contains(&s.0));
    let all = Listener::new().listen(sent, 190);
    // The frame with number 60 would be heard here.
    let lost = all.sounds[3..].iter().position(|&s| !s).unwrap() + 3 - 5;
    assert!((61..=63).contains(&lost), "{lost}");
    let level = |frame: usize| rms(&all.frames()[frame]);
    assert!(level(lost) > 0.3 * level(lost - 1));
    assert!(level(lost + 4) < 0.5 * level(lost + 2));
    assert!(all.out[(lost + 5) * FRAME - 1].abs() < 1e-3);
    let again = all.sounds.iter().rposition(|&s| !s).unwrap() + 1;
    assert!((101..=104).contains(&again), "{again}");
    assert!(all.sounds[lost + 5..again].iter().all(|&s| !s));
    assert!(level(again + 3) > 0.5 * level(again + 20).min(rms(&voice[103])));
    // Nowhere a click, also where it ends and begins.
    assert!(step(&all.out) < 1.2 * step(voice.as_flattened()));
}

#[test]
fn an_unsteady_line_makes_no_clicks() {
    let voice = voice(1500);
    let mut random = random(5);
    let mut sent = send(&voice);
    for (number, _, at) in &mut sent {
        // Jitter, spikes of 200 ms, and a clock that runs 1 % fast, so that
        // frames have to be left out.
        let spike = number.checked_rem(100).filter(|n| *n >= 90);
        *at =
            *at * 0.99 + (random() % 1000) as f32 / 1000. + spike.map_or(0., |n| (100 - n) as f32);
    }
    sent.retain(|_| !random().is_multiple_of(20));
    let all = Listener::new().listen(sent, 1480);
    assert_eq!(all.out.len(), 1480 * FRAME);
    let (a, b) = (rms(voice.as_flattened()), rms(&all.out));
    assert!((b / a - 1.).abs() < 0.15, "{a} {b}");
    let (a, b) = (step(voice.as_flattened()), step(&all.out));
    assert!(b < 1.2 * a, "{a} {b}");
}

/// Also without a quiet place. The clocks differ by 1 %, so a frame is too much
/// or too little every two seconds.
#[test]
fn nobody_hears_a_correction() {
    let tone = sine(1500, 200., 0.2);
    for clock in [0.99, 1.01] {
        let mut sent = send(&tone);
        for frame in &mut sent {
            frame.2 *= clock;
        }
        let all = Listener::new().listen(sent, 1600);
        let begin = all.sounds.iter().position(|&s| s).unwrap();
        let end = all.sounds.iter().rposition(|&s| s).unwrap();
        assert!(all.sounds[begin..end].iter().all(|&s| s));
        let late = end as f32 - 1500. * clock;
        assert!((4. ..12.).contains(&late), "it ends {late} frames late");
        let out = &all.out[(begin + 2) * FRAME..(end - 5) * FRAME];
        assert!(step(out) < 1.2 * step(tone.as_flattened()));
        let waves = out.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
        let hz = (waves * RATE as usize) as f32 / out.len() as f32;
        assert!((hz - 200.).abs() < 1., "{hz} Hz");
        for frame in out.as_chunks::<FRAME>().0 {
            let db = 20. * (rms(frame) / rms(&tone[0])).log10();
            assert!((-6. ..1.).contains(&db), "{db} dB");
        }
    }
}

#[test]
fn damaged_packets_are_never_loud() {
    let voice = voice(400);
    let mut sent = send(&voice);
    let mut random = random(2);
    for (number, packet, _) in &mut sent[50..300] {
        // Keep the first byte of most of them, so that they are decoded.
        for byte in &mut packet[usize::from(*number % 4 != 0)..] {
            *byte = random() as u8;
        }
        // At the end, also wrong numbers.
        if *number >= 200 && random().is_multiple_of(10) {
            *number = random();
        }
    }
    let all = Listener::new().listen(sent, 390);
    for (i, frame) in all.frames().iter().enumerate() {
        assert!(frame.iter().all(|x| x.abs() <= 1.));
        // As a loud voice, also while it is being turned down.
        let db = 20. * rms(frame).log10();
        assert!(db < LOUDEST + 3., "{db} dB in frame {i}");
    }
    let after = 335..385;
    assert!(all.sounds[after.clone()].iter().all(|&s| s));
    let level = rms(all.frames()[after.clone()].as_flattened());
    assert!((level / rms(voice[after].as_flattened()) - 1.).abs() < 0.2);
}

#[test]
fn what_cannot_be_a_packet_is_not_kept() {
    let sent = vec![(0, Vec::new(), 0.), (1, vec![0x78; 1 << 20], 1.)];
    let all = Listener::new().listen(sent, 20);
    assert_eq!(all.sounds, [false; 20]);
}

#[test]
fn a_very_loud_voice_is_turned_down() {
    let all = Listener::new().listen(send(&sine(100, 300., 1.)), 90);
    let level = 20. * rms(all.frames()[50..].as_flattened()).log10();
    assert!((level - LOUDEST).abs() < 1., "{level} dB");
}

#[test]
fn speaking_is_shown_for_300_ms_after_the_last_sound() {
    let mut sound = voice(50);
    sound.extend([[0.; FRAME]; 50]);
    let mut listener = Listener::new();
    assert!(!listener.speaker.is_speaking(listener.now()));
    let mut shown = Vec::new();
    for (number, packet, _) in send(&sound) {
        let now = listener.now();
        listener.speaker.push(number, &packet, now);
        listener.pull();
        shown.push(listener.speaker.is_speaking(now));
    }
    let from = shown.iter().position(|&s| s).unwrap();
    let until = shown.iter().rposition(|&s| s).unwrap();
    assert!((3..8).contains(&from), "{from}");
    assert!((50 + 14..50 + 20).contains(&until), "{until}");
    assert!(shown[from..until].iter().all(|&s| s));
}

#[test]
fn a_decoder_that_conceals_nothing_still_fades_out() {
    let voice = voice(60);
    let mut listener = Listener::new().listen(send(&voice), 40);
    listener.speaker.decoder = Decoder::broken();
    for _ in 0..40 {
        listener.pull();
    }
    assert_eq!(listener.out.len(), 80 * FRAME);
    assert!(listener.sounds[3..45].iter().all(|&s| s));
    assert!(!listener.sounds[79]);
    assert!(step(&listener.out) < 1.2 * step(voice.as_flattened()));
}

#[test]
fn all_of_it_can_live_on_a_voice_thread() {
    fn is_send<T: Send>() {}
    is_send::<Encoder>();
    is_send::<RemoteVoice>();
}
