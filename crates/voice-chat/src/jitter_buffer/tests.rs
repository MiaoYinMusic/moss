//! Test variable arrival times and recovery.

use std::ops::Range;
use std::time::Duration;

use super::*;
use crate::tests::random;

/// One frame on its way. Times are in milliseconds.
#[derive(Clone, Copy)]
struct Sent {
    number: u32,
    spoken: f64,
    arrives: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Sound {
    Silence,
    /// With the time since it was spoken.
    Frame(f64),
    Concealed,
}

struct Heard {
    at: f64,
    sound: Sound,
    /// Frames that were left out here to catch up.
    skipped: usize,
}

/// Frame `n` is spoken after `n` times 20 ms and arrives so much later.
fn line(frames: u32, mut delay: impl FnMut(u32) -> f64) -> Vec<Sent> {
    (0..frames)
        .map(|number| {
            let spoken = f64::from(number) * FRAME_MS;
            Sent {
                number,
                spoken,
                arrives: spoken + delay(number),
            }
        })
        .collect()
}

fn steady(pull: u32) -> f64 {
    f64::from(pull) * FRAME_MS + 7.
}

/// Somebody listens, and asks for frames at the times of `pulls`. There are
/// three syllables in a second, with a quiet frame after each.
fn listen(sent: Vec<Sent>, pulls: impl Iterator<Item = f64>) -> Vec<Heard> {
    listen_to(sent, pulls, 17)
}

/// Every so many frames, one is quiet.
fn listen_to(mut sent: Vec<Sent>, pulls: impl Iterator<Item = f64>, syllable: usize) -> Vec<Heard> {
    sent.sort_by(|a, b| a.arrives.total_cmp(&b.arrives));
    let start = Instant::now();
    let time = |ms: f64| start + Duration::from_secs_f64(ms / 1000.);
    // Every packet holds its place in `sent`.
    let place = |packet: &[u8]| usize::from_le_bytes(packet.try_into().unwrap());
    let mut jitter = JitterBuffer::default();
    let mut random = random(11);
    let mut arrived = 0;
    let mut all = Vec::new();
    for (n, pull) in pulls.enumerate() {
        // The thread that pulls is up to 5 ms late.
        let at = pull + f64::from(random() % 5000) / 1000.;
        while let Some(frame) = sent.get(arrived).filter(|f| f.arrives <= at) {
            jitter.push(frame.number, &arrived.to_le_bytes(), time(frame.arrives));
            arrived += 1;
            assert!(jitter.frames.len() < 2 * REACH as usize);
            assert!(jitter.arrivals.len() <= MOST);
        }
        let mut skipped = 0;
        let sound = match jitter.pull(time(at), n % syllable == 0) {
            Pull::Silence => Sound::Silence,
            Pull::Frame(packet) => Sound::Frame(at - sent[place(&packet)].spoken),
            Pull::Skip(from, to) => {
                let (from, to) = (sent[place(&from)], sent[place(&to)]);
                skipped = to.number.wrapping_sub(from.number) as usize;
                Sound::Frame(at - to.spoken)
            }
            Pull::Conceal | Pull::FadeOut => Sound::Concealed,
        };
        all.push(Heard { at, sound, skipped });
    }
    all
}

/// What was heard between two times in seconds.
struct Part<'a>(&'a [Heard]);

fn part(heard: &[Heard], seconds: Range<f64>) -> Part<'_> {
    let at = |s: f64| heard.partition_point(|h| h.at < s * 1000.);
    Part(&heard[at(seconds.start)..at(seconds.end)])
}

impl Part<'_> {
    fn count(&self, sound: Sound) -> usize {
        self.0.iter().filter(|h| h.sound == sound).count()
    }

    fn skipped(&self) -> usize {
        self.0.iter().map(|h| h.skipped).sum()
    }

    fn waits(&self) -> impl Iterator<Item = f64> {
        self.0.iter().filter_map(|h| match h.sound {
            Sound::Frame(wait) => Some(wait),
            _ => None,
        })
    }

    #[track_caller]
    fn waits_within(&self, range: Range<f64>) {
        let shortest = self.waits().fold(f64::MAX, f64::min);
        let longest = self.waits().fold(0., f64::max);
        assert!(
            range.start <= shortest && longest < range.end,
            "waits from {shortest} to {longest} ms"
        );
    }

    #[track_caller]
    fn is_whole(&self) {
        let frames = self.waits().count();
        assert_eq!(frames, self.0.len(), "frames are missing");
        assert_eq!(self.skipped(), 0);
    }
}

#[test]
fn a_steady_line_starts_at_60_ms_and_comes_down() {
    let heard = listen(line(1500, |_| 0.), (0..1500).map(steady));
    part(&heard, 0. ..1.).waits_within(60. ..85.);
    let rest = part(&heard, 3. ..30.);
    rest.waits_within(40. ..65.);
    rest.is_whole();
    assert_eq!(part(&heard, 1. ..3.).count(Sound::Concealed), 0);
}

#[test]
fn small_jitter_is_not_heard() {
    let mut random = random(1);
    let delays = line(1500, |_| f64::from(random() % 20_000) / 1000.);
    let heard = listen(delays, (0..1500).map(steady));
    let all = part(&heard, 0.2..30.);
    all.waits_within(40. ..95.);
    assert_eq!(all.waits().count(), all.0.len());
    let rest = part(&heard, 4. ..30.);
    rest.waits_within(40. ..65.);
    rest.is_whole();
}

/// Nothing comes for 200 ms every two seconds, then all of it at once.
#[test]
fn spikes_make_the_wait_longer() {
    let sent = line(3000, |n| match n % 100 {
        n @ 90.. => f64::from(100 - n) * FRAME_MS,
        _ => 0.,
    });
    let heard = listen(sent, (0..3000).map(steady));
    let rest = part(&heard, 5. ..60.);
    rest.waits_within(100. ..230.);
    assert!(rest.count(Sound::Concealed) < rest.0.len() / 25);
    assert_eq!(rest.count(Sound::Silence), 0);
}

/// Nothing comes from frame `at` on, for so many frames. Then one of them comes
/// after every `each` milliseconds, until the line has caught up.
fn stall(at: u32, frames: u32, each: f64) -> impl Fn(u32) -> f64 {
    move |n| {
        let after = f64::from(n) - f64::from(at);
        let late = f64::from(frames) * FRAME_MS - after * (FRAME_MS - each);
        if after < 0. { 0. } else { late.max(0.) }
    }
}

#[test]
fn a_stall_is_not_played_late() {
    // Three seconds, also at the begin, and more than anything is remembered.
    for (at, frames) in [(100, 150), (500, 150), (500, 400)] {
        // All of it at once, and faster and slower over a bad line.
        for each in [0., 5., 12.] {
            let heard = listen(line(3000, stall(at, frames, each)), (0..3000).map(steady));
            let begin = f64::from(at) / 50.;
            let end = begin + f64::from(frames) / 50. * FRAME_MS / (FRAME_MS - each);
            // The sound ends 100 ms after the last frame.
            let during = part(&heard, begin + 0.2..end - 0.2);
            assert_eq!(during.count(Sound::Silence), during.0.len());
            // Then it goes on at once, with what is said now.
            part(&heard, end - 0.2..58.).waits_within(40. ..85.);
            let after = part(&heard, end + 0.1..58.);
            assert_eq!(after.waits().count(), after.0.len());
            assert!(after.skipped() <= 1);
        }
    }
}

#[test]
fn single_late_frames_do_not_change_what_is_known() {
    let mut random = random(4);
    let sent = line(6000, |n| match n % 50 {
        0 => 400.,
        _ => f64::from(random() % 150),
    });
    let heard = listen(sent, (0..6000).map(steady));
    let rest = part(&heard, 5. ..119.);
    rest.waits_within(150. ..200.);
    assert_eq!(
        rest.waits().count() + rest.count(Sound::Concealed),
        rest.0.len()
    );
}

#[test]
fn a_voice_may_begin_long_after_the_listener() {
    let heard = listen(line(500, |_| 60_000.), (0..3500).map(steady));
    let all = part(&heard, 60. ..70.);
    all.waits_within(60_040. ..60_085.);
    assert!(all.waits().count() >= 496);
}

#[test]
fn a_slower_or_faster_way_is_followed() {
    for more in [60., 150., 300.] {
        let slower = line(2000, |n| if n < 500 { 0. } else { more });
        let heard = listen(slower, (0..2000).map(steady));
        let after = part(&heard, 11.5..39.);
        after.waits_within(more + 15. ..more + 85.);
        assert!(after.count(Sound::Concealed) <= 1);
        assert_eq!(after.count(Sound::Silence), 0);

        let faster = line(2000, |n| if n < 500 { more } else { 0. });
        let heard = listen(faster, (0..2000).map(steady));
        part(&heard, 35. ..39.).waits_within(40. ..65.);
        let all = part(&heard, 1. ..39.);
        assert_eq!(all.waits().count(), all.0.len());
    }
}

#[test]
fn frames_out_of_order_are_sorted() {
    let sent = line(1500, |n| if n % 7 == 3 { 30. } else { 0. });
    let heard = listen(sent, (0..1500).map(steady));
    let all = part(&heard, 0.2..29.9);
    all.waits_within(40. ..85.);
    all.is_whole();
}

#[test]
fn a_frame_that_comes_twice_is_heard_once() {
    let mut sent = line(1500, |_| 0.);
    sent.extend(line(1500, |_| 0.));
    sent.extend(line(1500, |_| 150.));
    let heard = listen(sent, (0..1500).map(steady));
    let rest = part(&heard, 3. ..29.9);
    rest.waits_within(40. ..65.);
    rest.is_whole();
}

#[test]
fn lost_frames_are_concealed_and_do_not_make_it_later() {
    let mut random = random(5);
    let mut sent = line(3000, |_| 0.);
    sent.retain(|_| !random().is_multiple_of(20));
    let lost = 3000 - sent.len();
    let heard = listen(sent, (0..3000).map(steady));
    let rest = part(&heard, 3. ..60.);
    rest.waits_within(40. ..65.);
    assert_eq!(rest.count(Sound::Silence), 0);
    let all = part(&heard, 0. ..60.);
    assert!(all.count(Sound::Concealed).abs_diff(lost) <= 3);
}

#[test]
fn an_hour_of_talk_with_another_clock() {
    for (clock, syllable) in [1. - 200e-6, 1. + 200e-6]
        .into_iter()
        // Nothing is quiet in the second case.
        .flat_map(|clock| [(clock, 17), (clock, usize::MAX)])
    {
        let mut sent = line(180_000, |_| 0.);
        for frame in &mut sent {
            frame.spoken *= clock;
            frame.arrives = frame.spoken;
        }
        let heard = listen_to(sent, (0..179_900).map(steady), syllable);
        let all = part(&heard, 3. ..3600.);
        all.waits_within(25. ..75.);
        assert_eq!(all.count(Sound::Silence), 0);
        // 0.72 s in an hour, one frame at a time.
        let (more, less) = (all.count(Sound::Concealed), all.skipped());
        let (corrected, wrong) = if clock < 1. {
            (less, more)
        } else {
            (more, less)
        };
        assert!((34..=38).contains(&corrected), "{corrected} corrections");
        assert_eq!(wrong, 0);
    }
}

#[test]
fn a_pause_takes_the_difference_of_the_clocks_away() {
    // Ten minutes of sentences of four seconds. After a minute, nobody says
    // anything for nine.
    let mut sent = line(60_000, |_| 0.);
    sent.retain(|f| f.number % 300 < 200 && !(3000..30_000).contains(&f.number));
    for frame in &mut sent {
        frame.spoken *= 1. + 200e-6;
        frame.arrives = frame.spoken;
    }
    let sentences = sent.len() / 200;
    let heard = listen(sent, (0..60_000).map(steady));
    let all = part(&heard, 5. ..1200.);
    all.waits_within(30. ..70.);
    assert_eq!(all.skipped(), 0);
    // Only the ends of the sentences, and no sentence loses its begin.
    assert!(all.count(Sound::Concealed) <= 5 * sentences);
    assert!(part(&heard, 0. ..1200.).waits().count() >= 200 * sentences - 2);
}

/// A sender hears that a word began only after its first frames, and sends
/// them late.
#[test]
fn the_begin_of_a_word_is_heard() {
    let mut sent = line(3000, |n| match n % 55 {
        n @ 0..2 => 47. - f64::from(n) * FRAME_MS,
        _ => 7.,
    });
    sent.retain(|f| f.number % 55 < 30);
    let words = sent.len();
    let heard = listen(sent, (0..3100).map(steady));
    let all = part(&heard, 0. ..62.);
    all.waits_within(40. ..95.);
    assert_eq!(all.waits().count() + all.skipped(), words);
}

#[test]
fn the_last_frame_fades_out() {
    let mut jitter = JitterBuffer::default();
    let now = Instant::now();
    jitter.push(5, &[1], now);
    let mut pulls =
        (0..20).map(
            |n| match jitter.pull(now + Duration::from_millis(60 + 20 * n), true) {
                Pull::Silence => '.',
                Pull::Frame(_) => 'f',
                Pull::Skip(..) => 's',
                Pull::Conceal => 'c',
                Pull::FadeOut => 'o',
            },
        );
    assert_eq!(pulls.by_ref().take(8).collect::<String>(), "fcccoo..");
    assert!(pulls.all(|p| p == '.'));
}

#[test]
fn the_numbers_may_wrap_and_begin_again() {
    let mut sent = line(1500, |_| 0.);
    for frame in &mut sent {
        frame.number = frame.number.wrapping_sub(500);
    }
    let heard = listen(sent, (0..1500).map(steady));
    part(&heard, 3. ..29.9).is_whole();

    for jump in [0u32.wrapping_sub(500), 100_000, 1 << 31, 12_345_678] {
        let mut sent = line(1500, |_| 0.);
        for frame in &mut sent[500..] {
            frame.number = frame.number.wrapping_add(jump);
        }
        let heard = listen(sent, (0..1500).map(steady));
        let after = part(&heard, 10.7..29.9);
        after.waits_within(40. ..85.);
        assert_eq!(after.waits().count(), after.0.len());
    }
}

#[test]
fn one_wrong_number_is_soon_forgotten() {
    for wrong in [0, 490, 503, 600, 5000, u32::MAX, 1 << 31] {
        let mut sent = line(1500, |_| 0.);
        sent[500].number = wrong;
        let heard = listen(sent, (0..1500).map(steady));
        let after = part(&heard, 11. ..29.9);
        after.waits_within(25. ..85.);
        assert!(after.waits().count() + 1 >= after.0.len(), "{wrong}");
    }
}

#[test]
fn any_numbers_at_any_time_do_no_harm() {
    let mut random = random(9);
    for spread in [10, 100, 10_000, u32::MAX] {
        let mut sent = line(20_000, |_| f64::from(random() % 1000));
        for frame in &mut sent {
            frame.number = frame.number.wrapping_add(random() % spread);
        }
        // A real voice after them is heard as usual.
        let first = sent.len() as u32;
        let voice = line(first + 1000, |_| 0.).split_off(sent.len() + 100);
        sent.extend(voice);
        let heard = listen(sent, (0..first + 1000).map(steady));
        let after = part(&heard, 405. ..419.);
        part(&heard, 415. ..419.).waits_within(30. ..70.);
        assert_eq!(after.waits().count(), after.0.len(), "{spread}");
    }
}

/// `listen` checks how much is kept.
#[test]
fn a_flood_is_not_kept() {
    let mut sent = line(10_000, |_| 0.);
    for frame in &mut sent {
        frame.arrives /= 1000.;
    }
    listen(sent, (0..100).map(steady));
}

#[test]
fn a_listener_who_stops_catches_up() {
    for seconds in [0.1, 0.3, 0.5, 3.] {
        let pulls = (0..500)
            .map(steady)
            .chain((500..1500).map(|n| steady(n) + seconds * 1000.));
        let heard = listen(line(1700, |_| 0.), pulls);
        let gap = 10. + seconds;
        part(&heard, gap + 4. ..29.).waits_within(40. ..65.);
        let after = part(&heard, gap..29.);
        assert!(after.waits().count() + 6 > after.0.len());
    }
}

/// The output asks for two frames at once and then for none.
#[test]
fn pulls_may_come_in_pairs() {
    let heard = listen(line(1500, |_| 0.), (0..1500).map(|n| steady(n / 2 * 2)));
    let all = part(&heard, 0.2..29.9);
    assert_eq!(all.waits().count(), all.0.len());
    part(&heard, 3. ..29.9).waits_within(20. ..75.);
}
