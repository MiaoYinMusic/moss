//! Our own devices on several threads. That the real ones sound the same on any number of them is
//! tested in `instruments/tests/bounce_threads.rs`, where all are at hand.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::thread::{self, ThreadId};

use super::*;
use crate::engine::playback_plan::{PlanAutomation, PlanParameter, PlanSend, Tap};
use crate::engine::realtime::{AudioThreadGuard, violations_on_this_thread};
use crate::renderer::track::cost_for_renderer;

/// What the devices of a song have seen of its threads.
#[derive(Default)]
struct Seen {
    /// A bit for each track of which a helper has played a block.
    helped: AtomicU64,
    /// The most allocations of one helper.
    violations: AtomicU64,
}

/// Leaves the sound alone, and waits before some of its blocks. So the tracks are done in
/// another order each time.
struct Pause {
    track: TrackKey,
    /// At most, in microseconds.
    longest: u64,
    random: u64,
    renderer: ThreadId,
    seen: Arc<Seen>,
}

impl AudioProcessor for Pause {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        if thread::current().id() != self.renderer {
            self.seen.helped.fetch_or(1 << (self.track % 64), Relaxed);
            let violations = violations_on_this_thread();
            self.seen.violations.fetch_max(violations, Relaxed);
        }
        self.random = self.random.wrapping_mul(0x5851_F42D_4C95_7F2D) + 1;
        let random = self.random >> 32;
        if self.longest > 0 && random.is_multiple_of(4) {
            thread::sleep(Duration::from_micros(random / 4 % self.longest));
        }
    }
}

/// Like a plug-in in another process: it is done after it was asked a few times. The sound
/// depends on everything that it has ever heard, and on the curve of its knob.
struct Elsewhere {
    asked: usize,
    level: f32,
    knob: f32,
    heard: [Vec<f32>; 2],
}

/// One of our own effects. It does the same at once.
struct Here(Elsewhere);

impl Elsewhere {
    fn new() -> Self {
        Self {
            asked: 0,
            level: 0.0,
            knob: 0.5,
            heard: [(); 2].map(|()| Vec::with_capacity(MAX_BLOCK)),
        }
    }

    fn hear(&mut self, notes: &[NoteEvent], sound: [&[f32]; 2]) {
        for (heard, sound) in self.heard.iter_mut().zip(sound) {
            heard.clear();
            heard.extend_from_slice(sound);
        }
        for note in notes {
            if let NoteKind::Parameter { value, .. } = note.kind {
                self.knob = value;
            }
        }
    }

    fn say(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (heard, sound) in self.heard.iter().zip([left, right]) {
            for (sample, heard) in sound.iter_mut().zip(heard) {
                self.level += (heard - self.level) * (0.05 + 0.9 * self.knob);
                *sample = heard - self.knob * self.level;
            }
        }
    }
}

impl AudioProcessor for Elsewhere {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        unreachable!("the engine uses begin and finish");
    }

    fn begin(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &[f32],
        right: &[f32],
    ) -> bool {
        self.hear(notes, [left, right]);
        self.asked = 0;
        true
    }

    fn finish(&mut self, _: Instant, left: &mut [f32], right: &mut [f32]) -> bool {
        self.asked += 1;
        if self.asked < 3 {
            return false;
        }
        self.say(left, right);
        true
    }
}

impl AudioProcessor for Here {
    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.0.hear(notes, [left, right]);
        self.0.say(left, right);
    }
}

/// Plug-ins in front of, between and behind our own devices, buses in two levels, sends and
/// curves. Returns what is heard, the bits of the tracks that helpers have played and how often
/// one has allocated.
fn mixture(helpers: usize, longest_pause: u64) -> (Vec<f32>, u64, u64) {
    const TRACKS: u8 = 9;
    let (first, second, room) = (90, 91, 92);
    let curve = |a: f64, b: f64| {
        let points = [(0, a), (BEAT / 3, b), (2 * BEAT, a)];
        moss_project_model::Curve::new(moss_project_model::Motion::Straight, points)
    };
    let tracks = (0..TRACKS).map(|n| PlanTrack {
        key: n.into(),
        pan: f32::from(n) / 10.0 - 0.4,
        output: Some(if n % 2 == 0 { first } else { second }),
        sends: [PlanSend {
            to: room,
            gain: 0.3,
            curve: None,
            tap: Tap::PreFader,
            is_off: false,
        }]
        .into(),
        automation: PlanAutomation {
            volume: curve(-6.0, 0.0 - f64::from(n)),
            parameters: [PlanParameter {
                slot: 1,
                parameter: 7,
                curve: curve(0.1, 0.9).unwrap(),
            }]
            .into(),
            ..PlanAutomation::default()
        },
        ..instrument(&[
            (0, BEAT / 2, 48 + n),
            (BEAT / 4, BEAT, 60 + n),
            (BEAT, 3 * BEAT, 55 + n),
        ])
    });
    let buses = [(first, Some(second)), (second, None), (room, Some(second))];
    let buses = buses.map(|(key, output)| PlanTrack {
        key,
        output,
        ..PlanTrack::default()
    });
    let seen = Arc::new(Seen::default());
    let mut rig = Rig::new(plan(125.0, tracks.chain(buses).collect()));
    rig.renderer = rig.renderer.with_helpers(helpers);
    let here = || -> Box<dyn AudioProcessor> { Box::new(Here(Elsewhere::new())) };
    let pause = |track| {
        Box::new(Pause {
            track,
            longest: longest_pause,
            random: track as u64,
            renderer: thread::current().id(),
            seen: seen.clone(),
        })
    };
    for track in 0..TrackKey::from(TRACKS) {
        let synth = Box::new(TestSynth::new(RATE));
        rig.send(Message::Insert(track, 0, Some(synth)));
        for slot in 1..4 {
            // All ways to mix the two kinds.
            let effect = match track & (1 << (slot - 1)) {
                0 => here(),
                _ => Box::new(Elsewhere::new()),
            };
            rig.send(Message::Insert(track, slot, Some(effect)));
        }
        rig.send(Message::Insert(track, 4, Some(pause(track))));
    }
    for track in [first, second, room] {
        for slot in 1..3 {
            rig.send(Message::Insert(track, slot, Some(here())));
        }
        rig.send(Message::Insert(track, 3, Some(pause(track))));
    }
    rig.send(Message::Play);
    let mut heard = vec![0.0; 100 * 2 * 480];
    let before = violations_on_this_thread();
    for out in heard.chunks_mut(2 * 480) {
        let _guard = AudioThreadGuard::enter();
        rig.render(out, 2);
    }
    assert_eq!(violations_on_this_thread(), before);
    let [helped, violations] = [&seen.helped, &seen.violations].map(|it| it.load(Relaxed));
    (heard, helped, violations)
}

#[test]
fn the_order_in_which_threads_are_done_changes_no_sample() {
    let (expected, helped, _) = mixture(0, 0);
    assert!(expected.iter().any(|sample| sample.abs() > 0.01));
    assert_eq!(helped, 0);
    for helpers in [1, 3, 7] {
        for longest in [0, 50, 400] {
            let (heard, helped, _) = mixture(helpers, longest);
            // The last effect of these is a plug-in, and the pause is behind it. Without pauses
            // a helper can come too late for all of them.
            assert!(
                longest == 0 || helped & 0b1111_0000 != 0,
                "{helpers} helpers: {helped:b}"
            );
            let mut pairs = expected.iter().zip(&heard);
            let is_same = pairs.all(|(a, b)| a.to_bits() == b.to_bits());
            assert!(is_same, "{helpers} helpers with pauses of {longest} µs");
        }
    }
}

#[test]
fn helpers_do_not_allocate() {
    let (_, helped, violations) = mixture(3, 50);
    assert!(helped > 0);
    assert_eq!(violations, 0);
}

/// Else a dear instrument would wake helpers for the small effects behind a plug-in.
#[test]
fn a_track_knows_how_long_it_takes_up_to_each_plugin() {
    struct Dear;
    impl AudioProcessor for Dear {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            thread::sleep(Duration::from_micros(200));
        }
    }

    let mut rig = Rig::new(notes_plan(&[]));
    rig.renderer = rig.renderer.with_helpers(1);
    rig.send(Message::Insert(TRACK, 0, Some(Box::new(Dear))));
    rig.send(Message::Insert(TRACK, 1, Some(Box::new(Elsewhere::new()))));
    let small = Box::new(Here(Elsewhere::new()));
    rig.send(Message::Insert(TRACK, 2, Some(small)));
    let mut least = u32::MAX;
    for _ in 0..20 {
        rig.render(&mut [0.0; 2 * 480], 2);
        let [dear, _, small, ..] = rig.renderer.tracks[0].costs;
        assert!(dear >= 200_000, "{dear} ns");
        // The system can stop the thread there, but not each time.
        least = least.min(small);
    }
    assert!(least < 100_000, "{least} ns");
}

#[test]
fn a_track_that_gets_dear_on_a_helper_is_soon_known_as_dear() {
    // Four times as long can be a slow core, more cannot.
    assert_eq!(cost_for_renderer(100, 400, true), 100);
    assert_eq!(cost_for_renderer(100, 4_000, true), 1_000);
    assert_eq!(cost_for_renderer(100, 50, true), 50);
    assert_eq!(cost_for_renderer(100, 400, false), 400);
}

/// As on a slow core. Else the same work would wake more and more helpers.
#[test]
fn a_slow_helper_does_not_make_a_track_dearer() {
    struct SlowOnHelpers(ThreadId);
    impl AudioProcessor for SlowOnHelpers {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            let is_helper = thread::current().id() != self.0;
            // Long enough that a coarse clock or a busy system does not make 80 of the 20.
            let millis = if is_helper { 80 } else { 20 };
            thread::sleep(Duration::from_millis(millis));
        }
    }

    let tracks = (0..2).map(|key| PlanTrack {
        key,
        ..instrument(&[])
    });
    let mut rig = Rig::new(plan(125.0, tracks.collect()));
    rig.renderer = rig.renderer.with_helpers(1);
    for track in 0..2 {
        let slow = Box::new(SlowOnHelpers(thread::current().id()));
        rig.send(Message::Insert(track, 0, Some(slow)));
    }
    let mut dear = 0;
    for _ in 0..20 {
        rig.render(&mut [0.0; 2 * 480], 2);
        let tracks = &rig.renderer.tracks;
        dear += usize::from(tracks.iter().any(|track| track.costs[0] >= 80_000_000));
    }
    // The system can stop the renderer for so long, but not each time.
    assert!(dear < 5, "in {dear} of 20 blocks");
}
