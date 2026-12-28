//! Notes on their way from device to device.

use super::*;
use crate::bounce::render_offline;

type Heard = Arc<Mutex<Listened>>;

#[derive(Default)]
struct Listened {
    events: Vec<(i64, u8, NoteKind)>,
    down: u128,
    resets: usize,
}

impl Listened {
    /// Frame, key and whether it was pressed.
    fn take(&mut self) -> Vec<(i64, u8, bool)> {
        // It has to keep its capacity.
        (self.events.drain(..))
            .filter_map(|(frame, key, kind)| match kind {
                NoteKind::On { .. } => Some((frame, key, ON)),
                NoteKind::Off => Some((frame, key, OFF)),
                _ => None,
            })
            .collect()
    }
}

/// An effect that takes notes. Like a plugin, it lets go of its keys at a reset.
struct Listener(Heard);

impl AudioProcessor for Listener {
    fn takes_notes(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        let mut heard = self.0.lock().unwrap();
        heard.down = 0;
        heard.resets += 1;
    }

    fn process(
        &mut self,
        t: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        _: &mut [f32],
    ) {
        assert!(notes.len() <= crate::MAX_EVENTS && notes.is_sorted_by_key(|n| n.offset));
        let mut heard = self.0.lock().unwrap();
        for n in notes {
            assert!((n.offset as usize) < left.len());
            match n.kind {
                NoteKind::On { .. } => heard.down |= 1 << n.key,
                NoteKind::Off => heard.down &= !(1 << n.key),
                _ => {}
            }
            let frame = t.continuous_samples + i64::from(n.offset);
            if heard.events.len() < heard.events.capacity() {
                heard.events.push((frame, n.key, n.kind));
            }
        }
    }
}

fn listener() -> (Heard, Option<Box<dyn AudioProcessor>>) {
    let heard = Heard::default();
    heard.lock().unwrap().events.reserve(4096);
    (heard.clone(), Some(Box::new(Listener(heard))))
}

/// Has no sound, and sends the notes that it hears, but higher. The sound that passes and
/// its notes are late.
struct Transposer {
    by: u8,
    /// As the processor of a plugin keeps them.
    down: u128,
    late: Late,
    waiting: std::collections::VecDeque<(i64, NoteEvent)>,
    sent: Vec<NoteEvent>,
}

fn transposer(by: u8, latency: usize) -> Option<Box<dyn AudioProcessor>> {
    Some(Box::new(Transposer {
        by,
        down: 0,
        late: Late::new(latency),
        waiting: std::collections::VecDeque::with_capacity(4096),
        sent: Vec::with_capacity(crate::MAX_EVENTS),
    }))
}

impl AudioProcessor for Transposer {
    fn takes_notes(&self) -> bool {
        true
    }

    fn sends_notes(&self) -> bool {
        true
    }

    fn only_makes_notes(&self) -> bool {
        true
    }

    fn sent_notes(&self) -> &[NoteEvent] {
        &self.sent
    }

    fn silence(&mut self) {
        self.down = 0;
    }

    fn latency(&self) -> u32 {
        self.late.latency()
    }

    fn process(
        &mut self,
        t: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let start = t.continuous_samples;
        for &note in notes {
            let key = match note.kind {
                NoteKind::On { .. } | NoteKind::Off => note.key + self.by,
                _ => note.key,
            };
            let at = start + i64::from(note.offset) + self.late.frames as i64;
            self.waiting.push_back((at, NoteEvent { key, ..note }));
        }
        self.sent.clear();
        while let Some(&(at, event)) = self.waiting.front()
            && at < start + left.len() as i64
        {
            self.waiting.pop_front();
            let bit = 1 << event.key;
            match event.kind {
                NoteKind::On { .. } => self.down |= bit,
                // Nobody behind it knows this key.
                NoteKind::Off if self.down & bit == 0 => continue,
                NoteKind::Off => self.down &= !bit,
                _ => {}
            }
            let offset = (at - start) as u32;
            self.sent.push(NoteEvent { offset, ..event });
        }
        self.late.process(t, notes, deadline, left, right);
    }
}

/// Runs the rig as the audio thread does, without allocating.
fn run(rig: &mut Rig, frames: usize, callback: usize) {
    let mut out = vec![0.0; frames * 2];
    let before = crate::engine::realtime::violations_on_this_thread();
    {
        let _guard = crate::engine::realtime::AudioThreadGuard::enter();
        for chunk in out.chunks_mut(callback * 2) {
            rig.render(chunk, 2);
        }
    }
    assert_eq!(before, crate::engine::realtime::violations_on_this_thread());
}

fn expect(heard: &Heard, wanted: &[(i64, u8, bool)]) {
    assert_eq!(heard.lock().unwrap().take(), wanted);
}

#[test]
fn an_effect_hears_the_notes_together_with_the_sound_that_they_belong_to() {
    for (instrument, before, after) in [(0, 0, 0), (700, 0, 9), (0, 803, 5), (300, 1400, 0)] {
        for block in [1, 37, 512, 1103] {
            let mut rig = Rig::new(notes_plan(&[(0, 10 * T, 60), (5 * T, 40 * T, 64)]));
            rig.insert(0, Some(Box::new(Late::new(instrument))));
            rig.insert(2, Some(Box::new(Late::new(before))));
            let (heard, processor) = listener();
            rig.insert(3, processor);
            rig.insert(4, Some(Box::new(Late::new(after))));
            rig.send(Message::Play);
            run(&mut rig, 4000, block);
            let late = (instrument + before) as i64;
            let wanted = [(0, 60, ON), (120, 64, ON), (240, 60, OFF), (960, 64, OFF)];
            expect(&heard, &wanted.map(|(at, key, on)| (at + late, key, on)));
        }
    }
}

#[test]
fn effects_behind_a_note_effect_hear_only_what_it_sends() {
    for (latency, block) in [(0, 512), (0, 100), (333, 64), (900, 512)] {
        let mut rig = Rig::new(notes_plan(&[(0, 10 * T, 60)]));
        rig.insert(0, transposer(0, 0));
        let (first, processor) = listener();
        rig.insert(1, processor);
        rig.insert(2, transposer(12, latency));
        let (second, processor) = listener();
        rig.insert(3, processor);
        // An effect without a note output passes the notes on, one block behind.
        rig.insert(4, Some(Box::new(Late::new(500))));
        let (third, processor) = listener();
        rig.insert(5, processor);
        rig.insert(6, transposer(12, 0));
        let (last, processor) = listener();
        rig.insert(8, processor);
        rig.send(Message::Play);
        run(&mut rig, 3000, block);
        let late = latency as i64;
        expect(&first, &[(0, 60, ON), (240, 60, OFF)]);
        expect(&second, &[(late, 72, ON), (240 + late, 72, OFF)]);
        expect(&third, &[(500 + late, 72, ON), (740 + late, 72, OFF)]);
        expect(&last, &[(500 + late, 84, ON), (740 + late, 84, OFF)]);
    }
}

/// Has a note output, and sends its first note with the second one that it hears.
struct Riff(Vec<NoteEvent>, usize);

impl AudioProcessor for Riff {
    fn takes_notes(&self) -> bool {
        true
    }

    fn sends_notes(&self) -> bool {
        true
    }

    fn sent_notes(&self) -> &[NoteEvent] {
        &self.0
    }

    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        self.0.clear();
        for &note in notes {
            self.1 += usize::from(matches!(note.kind, NoteKind::On { .. }));
            if self.1 > 1 && note.key == 64 {
                self.0.push(NoteEvent { key: 100, ..note });
            }
        }
    }
}

#[test]
fn a_plugin_with_an_unused_note_output_does_not_keep_the_notes() {
    for slot in [0, 1] {
        let mut rig = Rig::new(notes_plan(&[(0, 100 * T, 60), (30 * T, 40 * T, 64)]));
        rig.insert(0, Some(Box::new(Late::new(0))));
        rig.insert(slot, Some(Box::new(Riff(Vec::with_capacity(64), 0))));
        let (heard, processor) = listener();
        rig.insert(2, processor);
        rig.send(Message::Play);
        run(&mut rig, 700, 100);
        expect(&heard, &[(0, 60, ON)]);
        // From here on it plays by itself, so the key of the track has to end.
        run(&mut rig, 4000, 100);
        expect(&heard, &[(720, 100, ON), (960, 100, OFF)]);
        let heard = heard.lock().unwrap();
        assert_eq!((heard.down, heard.resets), (0, 1));
    }
}

const SILENT: usize = 0;
const HIGHER: usize = 1;
const CLICK: usize = 2;

/// Makes sound, and sends notes in some of its modes only: an octave higher, or once
/// that of a click on a key in its window.
struct Sometimes(Arc<std::sync::atomic::AtomicUsize>, Vec<NoteEvent>);

impl AudioProcessor for Sometimes {
    fn takes_notes(&self) -> bool {
        true
    }

    fn sends_notes(&self) -> bool {
        true
    }

    fn sent_notes(&self) -> &[NoteEvent] {
        &self.1
    }

    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        self.1.clear();
        match self.0.load(std::sync::atomic::Ordering::Relaxed) {
            HIGHER => self.1.extend(notes.iter().map(|&note| NoteEvent {
                key: note.key + 12,
                ..note
            })),
            CLICK => {
                self.0.store(SILENT, std::sync::atomic::Ordering::Relaxed);
                self.1.extend([HIT, NoteKind::Off].map(|kind| NoteEvent {
                    offset: 0,
                    key: 90,
                    kind,
                }));
            }
            _ => {}
        }
    }
}

#[test]
fn a_plugin_that_stops_to_send_notes_does_not_keep_them_for_good() {
    let song = notes_plan(&[(0, 10 * T, 60)]);
    let first = [(60, ON), (60, OFF)];
    for slot in [0, 1] {
        let mode = Arc::new(std::sync::atomic::AtomicUsize::new(HIGHER));
        let set = |new| mode.store(new, std::sync::atomic::Ordering::Relaxed);
        let sometimes = || Box::new(Sometimes(mode.clone(), Vec::with_capacity(64))) as Box<_>;
        let mut rig = Rig::new(song.clone());
        rig.insert(0, Some(Box::new(Late::new(0))));
        rig.insert(slot, Some(sometimes()));
        let (heard, processor) = listener();
        rig.insert(2, processor);
        let keys = |rig: &mut Rig| {
            run(rig, 1000, 250);
            let heard = heard.lock().unwrap().take().into_iter();
            heard.map(|(_, key, on)| (key, on)).collect::<Vec<_>>()
        };
        rig.send(Message::Play);
        assert_eq!(keys(&mut rig), [(72, ON), (72, OFF)]);

        // After a stop, a jump and in the next pass of a cycle it is as in an export.
        rig.send(Message::Stop(0));
        set(SILENT);
        rig.send(Message::Seek(0));
        rig.send(Message::Play);
        assert_eq!(keys(&mut rig), first);
        set(HIGHER);
        rig.send(Message::Loop(Some((0, BEAT))));
        rig.send(Message::Seek(0));
        assert_eq!(keys(&mut rig), [(72, ON), (72, OFF)]);
        set(SILENT);
        run(&mut rig, FRAMES_PER_BEAT - 1000, 480);
        assert_eq!(keys(&mut rig), first);

        // A click while the song stands.
        rig.send(Message::Stop(0));
        rig.send(Message::Seek(0));
        set(CLICK);
        assert_eq!(keys(&mut rig), [(90, ON), (90, OFF)]);
        rig.send(Message::Play);
        assert_eq!(keys(&mut rig), first);

        let (exported, processor) = listener();
        let mut processors = vec![(TRACK, slot, sometimes()), (TRACK, 2, processor.unwrap())];
        if slot != 0 {
            processors.push((TRACK, 0, Box::new(Late::new(0))));
        }
        render_offline(&song, processors, 0..BEAT, RATE, |_| true);
        expect(&exported, &[(0, 60, ON), (240, 60, OFF)]);
    }
}

#[test]
fn a_key_that_is_held_live_goes_on_in_the_next_pass_of_a_cycle() {
    let mode = Arc::new(std::sync::atomic::AtomicUsize::new(HIGHER));
    let mut rig = Rig::new(notes_plan(&[]));
    rig.insert(0, Some(Box::new(Sometimes(mode, Vec::with_capacity(64)))));
    let (heard, processor) = listener();
    rig.insert(1, processor);
    rig.listen(&[TRACK]);
    rig.send(Message::Loop(Some((0, BEAT))));
    rig.play_live(HIT, 60);
    run(&mut rig, 1000, 250);
    let resets = heard.lock().unwrap().resets;
    rig.send(Message::Play);
    run(&mut rig, 3 * FRAMES_PER_BEAT, 480);
    assert_eq!(heard.lock().unwrap().down, 1 << 72);
    assert_eq!(heard.lock().unwrap().resets, resets);
    rig.play_live(NoteKind::Off, 60);
    run(&mut rig, 1000, 250);
    assert_eq!(heard.lock().unwrap().down, 0);
}

#[test]
fn notes_and_automation_reach_an_effect_in_order() {
    let mut track = instrument(&[(0, 10 * T, 60), (20 * T, 30 * T, 62)]);
    track.controls = [PlanControl {
        tick: 3 * T,
        kind: PEDAL,
    }]
    .into();
    track.automation.parameters = [crate::PlanParameter {
        slot: 2,
        parameter: 7,
        curve: moss_project_model::Curve::new(
            moss_project_model::Motion::Step,
            [(0, 0.25), (15 * T, 0.75)],
        )
        .unwrap(),
    }]
    .into();
    let mut rig = Rig::new(plan(125.0, vec![track]));
    rig.insert(0, Some(Box::new(Late::new(0))));
    let (heard, processor) = listener();
    rig.insert(2, processor);
    rig.send(Message::Play);
    run(&mut rig, 1000, 256);
    let events = std::mem::take(&mut heard.lock().unwrap().events);
    let point = |value| NoteKind::Parameter { id: 7, value };
    let on = NoteKind::On { velocity: 1.0 };
    assert_eq!(
        events,
        [
            (0, 60, on),
            (0, 0, point(0.25)),
            (72, 0, PEDAL),
            (240, 60, NoteKind::Off),
            (360, 0, point(0.75)),
            (480, 62, on),
            (720, 62, NoteKind::Off),
        ]
    );
}

#[test]
fn nothing_hangs_when_the_way_of_the_notes_changes() {
    let mut rig = Rig::new(notes_plan(&[(0, 100 * BEAT, 60)]));
    rig.insert(0, Some(Box::new(Late::new(0))));
    rig.insert(1, transposer(12, 0));
    let (heard, processor) = listener();
    rig.insert(2, processor);
    let down = |rig: &mut Rig| {
        run(rig, 1024, 256);
        heard.lock().unwrap().down
    };
    let key = |key: u8| 1u128 << key;
    rig.send(Message::Play);
    assert_eq!(down(&mut rig), key(72));
    rig.send(Message::Bypass(TRACK, 1, true));
    assert_eq!(down(&mut rig), 0, "the note effect is off");
    rig.send(Message::Seek(BEAT));
    assert_eq!(down(&mut rig), key(60), "it hears the track itself");
    rig.send(Message::Bypass(TRACK, 1, false));
    assert_eq!(down(&mut rig), 0, "the note effect is on again");
    rig.send(Message::Seek(BEAT));
    assert_eq!(down(&mut rig), key(72));
    rig.insert(1, transposer(7, 0));
    assert_eq!(down(&mut rig), 0, "another one took its place");
    rig.send(Message::Seek(BEAT));
    assert_eq!(down(&mut rig), key(67));
    rig.insert(1, None);
    assert_eq!(down(&mut rig), 0, "it was removed");
    rig.send(Message::Seek(BEAT));
    assert_eq!(down(&mut rig), key(60));
    rig.insert(0, Some(Box::new(Late::new(0))));
    assert_eq!(down(&mut rig), key(60), "a new instrument strikes it again");
    rig.send(Message::Bypass(TRACK, 0, true));
    assert_eq!(down(&mut rig), key(60), "the track goes on without it");
    rig.send(Message::Bypass(TRACK, 0, false));
    assert_eq!(down(&mut rig), key(60), "and both strike it again");
    rig.insert(0, None);
    assert_eq!(down(&mut rig), key(60));
    // An effect that is off hears nothing, and starts anew.
    rig.send(Message::Bypass(TRACK, 2, true));
    run(&mut rig, 1024, 256);
    rig.send(Message::Seek(BEAT));
    run(&mut rig, 1024, 256);
    rig.send(Message::Bypass(TRACK, 2, false));
    assert_eq!(down(&mut rig), 0);
    rig.send(Message::Seek(BEAT));
    assert_eq!(down(&mut rig), key(60));
    rig.send(Message::Stop(0));
    assert_eq!(down(&mut rig), 0);
}

#[test]
fn an_effect_that_leaves_its_slot_lets_go_of_its_keys() {
    let mut rig = Rig::new(notes_plan(&[(0, 100 * BEAT, 60)]));
    rig.insert(0, Some(Box::new(Late::new(0))));
    let (heard, processor) = listener();
    rig.insert(1, processor);
    rig.send(Message::Play);
    run(&mut rig, 1024, 1024);
    assert_eq!(heard.lock().unwrap().down, 1 << 60);
    // With long callbacks nothing is rendered between the two.
    rig.send(Message::Bypass(TRACK, 1, true));
    rig.insert(1, None);
    run(&mut rig, 1024, 1024);
    assert_eq!(heard.lock().unwrap().down, 0);
}

#[test]
fn nothing_hangs_if_a_note_effect_is_off_only_for_a_moment() {
    // Its second one passes on notes, but could have a sound of its own.
    for only_makes_notes in [true, false] {
        for blocks in 1..5 {
            let mut rig = Rig::new(notes_plan(&[(0, 100 * T, 60)]));
            rig.insert(0, Some(Box::new(Late::new(0))));
            let effect = transposer(12, 0).unwrap();
            rig.insert(1, Some(Box::new(Told(effect, only_makes_notes))));
            let (heard, processor) = listener();
            rig.insert(2, processor);
            rig.send(Message::Play);
            run(&mut rig, 1024, 256);
            assert_eq!(heard.lock().unwrap().down, 1 << 72);
            // The fade takes 240 frames.
            rig.send(Message::Bypass(TRACK, 1, true));
            run(&mut rig, 256 * blocks, 256);
            rig.send(Message::Bypass(TRACK, 1, false));
            run(&mut rig, 4096, 256);
            assert_eq!(heard.lock().unwrap().down, 0, "after {blocks} blocks");
        }
    }
}

/// Says by itself whether it only makes notes.
struct Told(Box<dyn AudioProcessor>, bool);

impl AudioProcessor for Told {
    fn takes_notes(&self) -> bool {
        true
    }

    fn sends_notes(&self) -> bool {
        true
    }

    fn only_makes_notes(&self) -> bool {
        self.1
    }

    fn sent_notes(&self) -> &[NoteEvent] {
        self.0.sent_notes()
    }

    fn silence(&mut self) {
        self.0.silence();
    }

    fn process(
        &mut self,
        t: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.0.process(t, notes, deadline, left, right);
    }
}

#[test]
fn an_effect_hears_the_notes_of_a_print_but_no_keys_without_an_instrument() {
    let samples = impulse(1000);
    for list in [&[(0, 10 * T, 60)][..], &[]] {
        let mut track = instrument(list);
        track.clips = [clip(0, BEAT, &samples)].into();
        let mut rig = Rig::new(plan(125.0, vec![track]));
        rig.insert(1, Some(Box::new(Late::new(100))));
        let (heard, processor) = listener();
        rig.insert(2, processor);
        rig.listen(&[TRACK]);
        rig.send(Message::Play);
        if list.is_empty() {
            rig.play_live(HIT, 64);
        }
        run(&mut rig, 1000, 250);
        let wanted = [(100, 60, ON), (340, 60, OFF)];
        expect(&heard, &wanted[..2 * list.len()]);
    }
}

#[test]
fn a_jump_a_cycle_and_a_stop_end_every_note_behind_a_late_note_effect() {
    // The keys of the first two beats go on into the third.
    let list = [
        (0, 3 * BEAT, 60),
        (BEAT, 3 * BEAT, 64),
        (2 * BEAT, 3 * BEAT, 67),
    ];
    for latency in [0, 100, 5000] {
        let mut rig = Rig::new(notes_plan(&list));
        rig.insert(0, Some(Box::new(Late::new(latency))));
        rig.insert(1, transposer(12, latency));
        let (heard, processor) = listener();
        rig.insert(2, processor);
        rig.send(Message::Loop(Some((0, 2 * BEAT + BEAT / 2))));
        rig.send(Message::Play);
        let mut dice = 7u64;
        for _ in 0..200 {
            dice = dice
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040);
            if (dice >> 33).is_multiple_of(5) {
                rig.send(Message::Seek((dice >> 40) as Ticks % (3 * BEAT)));
            }
            run(&mut rig, 1000, 480);
        }
        rig.send(Message::Stop(0));
        run(&mut rig, 2 * 5000 + 1000, 480);
        let heard = heard.lock().unwrap();
        assert_eq!(heard.down, 0, "latency {latency}");
        assert!(heard.events.len() > 100);
    }
}

#[test]
fn a_latency_that_changes_neither_loses_nor_repeats_a_note() {
    let list: Vec<_> = (0..200)
        .map(|n| (n * 20 * T, n * 20 * T + 10 * T, 40 + (n % 50) as u8))
        .collect();
    let mut rig = Rig::new(notes_plan(&list));
    rig.insert(0, Some(Box::new(Late::new(0))));
    let latency = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    rig.insert(
        1,
        Some(Box::new(Variable(latency.clone(), DelayLine::new()))),
    );
    let (heard, processor) = listener();
    rig.insert(2, processor);
    rig.send(Message::Play);
    for late in [0, 3000, 10, 700, 0, 6000, 0] {
        latency.store(late, std::sync::atomic::Ordering::Relaxed);
        run(&mut rig, 15_000, 500);
    }
    let keys: Vec<_> = { heard.lock().unwrap().take().into_iter() }
        .map(|(_, key, on)| (key, on))
        .collect();
    let wanted: Vec<_> = { list.iter() }
        .flat_map(|(_, _, key)| [(*key, ON), (*key, OFF)])
        .collect();
    assert_eq!(keys, wanted);
}

#[test]
fn a_render_passes_notes_on_as_playback_does() {
    let song = notes_plan(&[(0, 10 * T, 60), (BEAT, BEAT + 10 * T, 62)]);
    let (heard, processor) = listener();
    let processors = vec![
        (TRACK, 0, Some(Box::new(Late::new(40)) as Box<_>)),
        (TRACK, 1, transposer(12, 500)),
        (TRACK, 2, processor),
    ];
    let processors = processors
        .into_iter()
        .map(|(track, slot, processor)| (track, slot, processor.unwrap()));
    render_offline(&song, processors.collect(), 0..2 * BEAT, RATE, |_| true);
    let beat = FRAMES_PER_BEAT as i64;
    let wanted = [
        (0, 72, ON),
        (240, 72, OFF),
        (beat, 74, ON),
        (beat + 240, 74, OFF),
    ];
    expect(&heard, &wanted.map(|(at, key, on)| (at + 540, key, on)));
}

#[test]
fn an_effect_on_an_audio_track_can_send_notes_too() {
    let mut rig = Rig::new(plan(125.0, vec![audio(TRACK, vec![])]));
    let mut riff = Riff(Vec::with_capacity(4), 1);
    riff.0.push(NoteEvent {
        offset: 0,
        key: 64,
        kind: NoteKind::On { velocity: 1.0 },
    });
    /// Sends its note once.
    struct Once(Riff, bool);
    impl AudioProcessor for Once {
        fn sends_notes(&self) -> bool {
            true
        }
        fn sent_notes(&self) -> &[NoteEvent] {
            if self.1 { &self.0.0 } else { &[] }
        }
        fn process(
            &mut self,
            t: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            self.1 = t.continuous_samples == 0;
        }
    }
    rig.insert(1, Some(Box::new(Once(riff, false))));
    let (heard, processor) = listener();
    rig.insert(2, processor);
    run(&mut rig, 1000, 100);
    expect(&heard, &[(0, 64, ON)]);
}
