//! Exercise CLAP plugins in process.

use super::*;
use crate::{ParameterEdit::*, hosted::HostedProcessor, vst3::processor::tests::ALLOCATIONS};
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind::*, Transport};
use std::ptr;
use std::time::{Duration, Instant};

const CLOCK: Transport = Transport {
    playing: true,
    bpm: 120.,
    position_beats: 5.,
    position_samples: 120000,
    continuous_samples: 321,
    time_signature: (4, 4),
    bar_start_beats: 4.,
    bar: 1,
    loop_beats: Some((4., 8.)),
};

struct Rig {
    main: Main,
    audio: Box<Processor>,
    trace: Arc<fixture::Trace>,
    queue: EditQueue,
}

fn rig(instrument: bool) -> Rig {
    make_rig(instrument, false)
}

fn make_rig(instrument: bool, offline: bool) -> Rig {
    rig_of(
        if instrument {
            ("org.moss.synth", "Instrument")
        } else {
            ("org.moss.gain", "Fx")
        },
        offline,
    )
}

fn rig_of((id, kind): (&str, &str), offline: bool) -> Rig {
    let info = PluginInfo {
        path: Default::default(),
        id: PluginId::clap(id),
        clap_id: id.into(),
        categories: kind.into(),
        name: String::new(),
        vendor: String::new(),
        version: String::new(),
    };
    let config = AudioConfig {
        sample_rate: 48000.,
        buffer_frames: 32,
    };
    let (main, audio) = create(&info, config, offline, &fixture::FACTORY, None).unwrap();
    let trace = fixture::trace(main.p());
    Rig {
        main,
        audio,
        trace,
        queue: EditQueue::default(),
    }
}

fn note(offset: u32, kind: moss_audio_engine::NoteKind) -> NoteEvent {
    NoteEvent {
        offset,
        key: 60,
        kind,
    }
}
fn play(a: &mut Processor, notes: &[NoteEvent]) -> (f32, f32) {
    let mut l = [0.25; 32];
    let mut r = [0.75; 32];
    a.process(&CLOCK, notes, Instant::now(), &mut l, &mut r);
    (l[31], r[31])
}

impl Rig {
    fn idle(&self) {
        self.main.idle(&self.queue)
    }
    fn audio<T: Send>(&mut self, f: impl FnOnce(&mut Processor) -> T + Send) -> T {
        let a = &mut self.audio;
        std::thread::scope(|s| {
            s.spawn(move || {
                let before = ALLOCATIONS.get();
                let result = f(a);
                assert_eq!(
                    before,
                    ALLOCATIONS.get(),
                    "allocation or deallocation on audio"
                );
                result
            })
            .join()
            .unwrap()
        })
    }
    fn restart(&mut self) {
        self.main.requests().restart.store(true, Release);
        self.audio(|a| a.flush());
        self.idle()
    }
    fn events(&self) -> Vec<(u32, u16, f64)> {
        (0..self.trace.event_count.load(Relaxed))
            .map(|i| {
                let e = self.trace.events[i].load(Relaxed);
                (
                    (e >> 16) as u32,
                    e as u16,
                    f64::from_bits(self.trace.values[i].load(Relaxed)),
                )
            })
            .collect()
    }
    fn finish(mut self) {
        self.audio(|a| a.stop());
        let t = self.trace.clone();
        drop(self);
        assert_eq!(t.errors.load(Relaxed), 0);
        assert_eq!(t.states[1].load(Relaxed), 1);
        assert_eq!(t.threads[1].load(Relaxed), host::thread());
    }
}

#[test]
fn events_keep_ties_use_plain_values_and_follow_the_first_note_port_without_allocating() {
    let mut f = rig(true);
    let notes = [
        note(5, Off),
        note(2, On { velocity: 0.5 }),
        note(
            2,
            Parameter {
                id: 1,
                value: 0.375,
            },
        ),
        note(2, PitchBend(-1.)),
        note(2, Pressure(0.5)),
        note(
            3,
            Control {
                controller: 1,
                value: 1.,
            },
        ),
        note(4, Parameter { id: 0, value: 0.75 }),
        note(32, Off),
    ];
    f.audio(|a| play(a, &notes));
    assert_eq!(
        f.events(),
        [
            (2, EVENT_NOTE_ON, 0.5),
            (2, EVENT_PARAM_VALUE, 2.),
            (2, EVENT_MIDI, 0xe00000 as f64),
            (2, EVENT_MIDI, 0xd04000 as f64),
            (3, EVENT_MIDI, 0xb0017f as f64),
            (4, EVENT_PARAM_VALUE, 1.5),
            (5, EVENT_NOTE_OFF, 0.)
        ]
    );
    assert_eq!(f.trace.steady.load(Relaxed), 321);
    assert_eq!(f.trace.flags.load(Relaxed), 0x5f);
    f.trace.dialect.store(DIALECT_CLAP, Relaxed);
    f.restart();
    f.audio(|a| play(a, &notes[3..6]));
    assert_eq!(
        f.events(),
        [
            (2, EVENT_NOTE_EXPRESSION, -2.),
            (2, EVENT_NOTE_EXPRESSION, 0.5)
        ]
    );
    f.trace.dialect.store(DIALECT_MIDI, Relaxed);
    f.restart();
    f.audio(|a| play(a, &notes[..2]));
    assert_eq!(
        f.events(),
        [
            (2, EVENT_MIDI, 0x903c40 as f64),
            (5, EVENT_MIDI, 0x803c00 as f64)
        ]
    );
    f.trace.dialect.store(0, Relaxed);
    f.restart();
    f.audio(|a| play(a, &notes[..2]));
    assert!(f.events().is_empty());
    f.finish();
}

#[test]
fn a_note_effect_sends_notes_and_lets_the_sound_pass() {
    use crate::process::note_ports;
    let ports = note_ports(true, false, true);
    assert_eq!(rig(false).main.note_ports(), ports);
    let mut f = rig_of(("org.moss.octave", "Fx|MIDI"), false);
    assert_eq!(f.main.note_ports(), note_ports(true, true, false));
    let wheel = NoteEvent {
        offset: 5,
        key: 0,
        kind: Control {
            controller: 1,
            value: 1.,
        },
    };
    let higher = |note: NoteEvent| NoteEvent { key: 72, ..note };
    let (on, off) = (note(2, On { velocity: 0.5 }), note(9, Off));
    assert_eq!(f.audio(|a| play(a, &[on, wheel, off])), (0.25, 0.75));
    assert_eq!(f.audio.sent_notes(), [higher(on), wheel, higher(off)]);
    // Nothing is sent outside of a block.
    f.main.requests().flush.store(true, Release);
    f.audio(|a| a.flush());
    assert_eq!(f.audio(|a| play(a, &[on])), (0.25, 0.75));
    assert_eq!(f.audio.sent_notes(), [higher(on)]);
    // A restart lets it forget the key that is down.
    f.main.requests().restart.store(true, Release);
    assert_eq!(f.audio(|a| play(a, &[])), (0., 0.));
    let zero = |controller| Control {
        controller,
        value: 0.,
    };
    let [keys, pedal, bend] = [zero(123), zero(64), PitchBend(0.)].map(|kind| NoteEvent {
        offset: 0,
        key: 0,
        kind,
    });
    assert_eq!(f.audio.sent_notes(), [keys, pedal, bend]);
    f.idle();
    assert_eq!(f.audio(|a| play(a, &[])), (0.25, 0.75));
    assert_eq!(f.audio.sent_notes(), []);
    // The same if it restarts between two blocks.
    f.restart();
    f.audio(|a| play(a, &[note(0, On { velocity: 0.5 })]));
    let first = NoteEvent { offset: 0, ..on };
    assert_eq!(f.audio.sent_notes(), [keys, pedal, bend, higher(first)]);
    f.finish();
}

#[test]
fn a_note_effect_without_an_output_for_sound_can_still_listen_to_the_track() {
    let mut f = rig_of(("org.moss.octave", "Fx|MIDI"), false);
    f.trace.habits.store(fixture::LISTENS, Relaxed);
    f.restart();
    let on = note(2, On { velocity: 0.5 });
    assert_eq!(f.audio(|a| play(a, &[on])), (0.25, 0.75));
    // Its input is mono.
    assert_eq!(f32::from_bits(f.trace.sample.load(Relaxed)), 0.5);
    assert_eq!(f.audio.sent_notes().last().unwrap().key, 72);
    f.finish();
}

#[test]
fn only_what_the_engine_understands_is_taken_from_the_first_note_port() {
    let requests = host::Requests::new();
    let (ranges, input) = (Default::default(), events::Events::new());
    let (mut sent, mut voices) = (crate::sent_notes::SentNotes::new(), Default::default());
    let output = events::Output::new(
        &requests,
        &ranges,
        &input,
        32,
        true,
        48000.,
        Some((&mut sent, &mut voices)),
    );
    let list = output.list();
    let push = |event: *const EventHeader| {
        // SAFETY: the list and a complete event, both alive.
        unsafe { list.try_push.unwrap()(&list, event) }
    };
    let strike = |kind, time, key, port_index, velocity| abi::NoteEvent {
        header: events::header::<abi::NoteEvent>(kind, time),
        note_id: -1,
        port_index,
        channel: 3,
        key,
        velocity,
    };
    for event in [
        strike(EVENT_NOTE_ON, 1, 60, 0, 0.5),
        strike(EVENT_NOTE_OFF, 99, 60, 0, 0.5),
        strike(EVENT_NOTE_CHOKE, 2, 61, 0, 0.),
        strike(EVENT_NOTE_OFF, 4, -1, -1, 0.),
        strike(EVENT_NOTE_ON, 5, 62, 0, f64::NAN),
        // A voice has ended, another port, and no keys.
        strike(EVENT_NOTE_END, 6, 60, 0, 0.),
        strike(EVENT_NOTE_ON, 6, 60, 1, 0.5),
        strike(EVENT_NOTE_ON, 6, 128, 0, 0.5),
        strike(EVENT_NOTE_ON, 6, -1, 0, 0.5),
    ] {
        assert!(push(ptr::from_ref(&event).cast()));
    }
    let bend = |key, expression, value| NoteExpressionEvent {
        header: events::header::<NoteExpressionEvent>(EVENT_NOTE_EXPRESSION, 7),
        expression,
        note_id: -1,
        port_index: 0,
        channel: 0,
        key,
        value,
    };
    for event in [
        bend(-1, EXPRESSION_TUNING, -1.),
        bend(-1, EXPRESSION_PRESSURE, 0.25),
        // Of one note only, and one that no event of the engine can say.
        bend(60, EXPRESSION_TUNING, 1.),
        bend(-1, EXPRESSION_PAN, 1.),
        bend(-1, EXPRESSION_TUNING, f64::NAN),
    ] {
        assert!(push(ptr::from_ref(&event).cast()));
    }
    let mut midi = MidiEvent {
        header: events::header::<MidiEvent>(EVENT_MIDI, 8),
        port_index: 0,
        data: [0xb5, 64, 127],
    };
    assert!(push(ptr::from_ref(&midi).cast()));
    midi.port_index = 2;
    assert!(push(ptr::from_ref(&midi).cast()));
    midi.header.size -= 1;
    assert!(!push(ptr::from_ref(&midi).cast()));
    let at = |offset, key, kind| NoteEvent { offset, key, kind };
    let control = |controller, value| Control { controller, value };
    assert_eq!(
        sent.as_slice(),
        [
            at(1, 60, On { velocity: 0.5 }),
            at(2, 61, Off),
            at(4, 0, control(123, 0.)),
            at(5, 62, Off),
            at(7, 0, PitchBend(-0.5)),
            at(7, 0, Pressure(0.25)),
            at(8, 0, control(64, 1.)),
            at(31, 60, Off),
        ]
    );
}

#[test]
fn a_note_can_end_by_its_number_alone() {
    let requests = host::Requests::new();
    let (ranges, input) = (Default::default(), events::Events::new());
    let mut sent = crate::sent_notes::SentNotes::new();
    let mut voices = events::Voices::default();
    let mut time = 0;
    let mut play = |kind, note_id, key| {
        let notes = Some((&mut sent, &mut voices));
        let output = events::Output::new(&requests, &ranges, &input, 32, true, 48000., notes);
        let list = output.list();
        time += 1;
        let event = abi::NoteEvent {
            header: events::header::<abi::NoteEvent>(kind, time),
            note_id,
            port_index: 0,
            channel: 0,
            key,
            velocity: 0.5,
        };
        // SAFETY: the list and a complete event, both alive.
        assert!(unsafe { list.try_push.unwrap()(&list, ptr::from_ref(&event).cast()) });
    };
    for (id, key) in [(5, 60), (6, 64), (7, 67)] {
        play(EVENT_NOTE_ON, id, key);
    }
    play(EVENT_NOTE_OFF, 7, -1);
    play(EVENT_NOTE_CHOKE, 5, -1);
    // Nobody has this one, and a number that comes again is the newer note.
    play(EVENT_NOTE_OFF, 8, -1);
    play(EVENT_NOTE_ON, 7, 72);
    play(EVENT_NOTE_OFF, 7, -1);
    play(EVENT_NOTE_OFF, -1, -1);
    let ends: Vec<_> = { sent.as_slice().iter() }
        .filter(|event| !matches!(event.kind, On { .. }))
        .map(|event| (event.offset, event.key, event.kind))
        .collect();
    let all = Control {
        controller: 123,
        value: 0.,
    };
    let wanted = [(4, 67, Off), (5, 60, Off), (8, 72, Off), (9, 0, all)];
    assert_eq!(ends, wanted);
}

#[test]
fn mono_and_side_chain_are_mixed_once_and_unused_channels_stay_constant() {
    let mut f = rig(false);
    assert!(f.main.has_side_chain());
    assert_eq!(
        f.audio(|a| {
            a.side_chain(&[0.5; 32], &[1.; 32]);
            play(a, &[])
        }),
        (1.25, 1.25)
    );
    assert_eq!(f.trace.silent.load(Relaxed), 0xf00);
    assert_eq!(f.audio(|a| play(a, &[])), (0.5, 0.5));
    assert_eq!(f.trace.silent.load(Relaxed), 0xf03);
    f.finish()
}

#[test]
fn restart_stops_at_a_boundary_and_replaces_every_output_before_resuming() {
    let mut f = rig(true);
    assert_eq!(f.main.output_names(), ["Main", "Extra"]);
    assert_eq!(
        f.audio(|a| play(
            a,
            &[
                note(0, On { velocity: 1. }),
                note(2, Parameter { id: 1, value: 0.5 })
            ]
        )),
        (1., 1.)
    );
    let revision = f.main.parameter_revision();
    assert_eq!(f.audio(|a| play(a, &[])), (0., 0.));
    assert_eq!(f.trace.state.load(Relaxed), 2);
    assert_eq!(f.audio(|a| play(a, &[])), (0., 0.));
    f.idle();
    assert!(f.main.parameter_revision() > revision);
    assert_eq!(f.main.latency(), 32);
    let result = f.audio(|a| {
        a.silence();
        let main = play(a, &[]);
        let mut l = [0.];
        let mut r = [0.];
        a.output_pair(2, &mut l, &mut r);
        (main, l[0], r[0])
    });
    assert_eq!(result, ((0., 0.), 2., 3.));
    for slot in [4, 5, 6, 15] {
        assert_ne!(f.trace.threads[slot].load(Relaxed), host::thread());
    }
    assert_eq!(f.trace.states[6].load(Relaxed), 2);
    f.finish()
}

#[test]
fn edits_flush_before_a_save_and_restart_even_without_a_block() {
    let mut f = rig(false);
    let p = f.main.catalog();
    assert_eq!(p.parameters[1].step_count, 4);
    assert!(p.parameters[2].is_list);
    assert_eq!(p.parameters[0].group, "Main/A");
    assert_eq!(f.main.text_of(0, 0.75).unwrap(), "1.5");
    assert_eq!(f.main.value_of(1, "3").unwrap(), 0.75);
    assert!(f.main.value_of(0, "NaN").is_err());
    let before = f.main.save_state().unwrap();
    f.main.set_parameter(1, 0.375).unwrap();
    assert!(f.main.setting());
    f.audio(|a| a.flush());
    assert!(f.main.setting());
    f.audio(|a| a.flush());
    f.idle();
    assert!(!f.main.setting());
    let saved = f.main.save_state().unwrap();
    assert_ne!(saved, before);
    assert_eq!(f.main.latency(), 32);
    assert_eq!(f.main.tail_frames(), 1_440_000);
    assert!(f.queue.take().is_empty());
    f.main.load_state(&before, &f.queue).unwrap();
    assert_eq!(f.main.values(&[1]).unwrap(), [0.]);
    f.main.load_state(&saved, &f.queue).unwrap();
    assert_eq!(f.main.values(&[1]).unwrap(), [0.5]);
    assert_eq!(f.trace.states[15].load(Relaxed), 2);
    f.finish()
}

#[test]
fn only_personal_edits_reach_the_queue_and_every_valid_value_dirties_state() {
    let mut f = rig(false);
    f.trace.gestures.store(1, Relaxed);
    f.audio(|a| play(a, &[]));
    f.idle();
    let events = f.queue.take();
    assert_eq!(
        events.iter().map(|e| e.edit).collect::<Vec<_>>(),
        // The last one was above the range.
        [Touched(0), Moved(0, 0.75), Released(0), Moved(0, 1.)]
    );
    assert_eq!(events[2].host_nanos - events[0].host_nanos, 41667);
    assert_eq!(f.main.changes(), 3);
    let h = &*f.main.instance._host;
    // SAFETY: ask the live host for the corresponding state and parameter tables.
    unsafe {
        let state = &*h.get_extension.unwrap()(h, EXT_STATE.as_ptr()).cast::<HostState>();
        state.mark_dirty.unwrap()(h);
        let params = &*h.get_extension.unwrap()(h, EXT_PARAMS.as_ptr()).cast::<HostParams>();
        params.rescan.unwrap()(h, PARAM_RESCAN_TEXT);
    }
    assert_eq!(f.main.changes(), 4);
    let revision = f.main.parameter_revision();
    f.idle();
    assert_ne!(f.main.parameter_revision(), revision);
    f.finish()
}

#[test]
fn malformed_parameters_and_port_counts_cannot_escape_validation() {
    let mut f = rig(false);
    f.trace.bad.store(3, Relaxed);
    f.main.refresh();
    assert_eq!(f.main.catalog().parameters.len(), 4);
    assert_eq!(f.main.value_of(9, "0").unwrap(), 0.);
    assert_eq!(f.main.text_of(9, 1.).unwrap(), "0");
    f.trace.bad.store(2, Relaxed);
    f.main.refresh();
    assert!(f.main.catalog().parameters.is_empty());
    f.trace.bad.store(1, Relaxed);
    f.restart();
    assert!(f.main.failed.get());
    assert_eq!(f.audio(|a| play(a, &[])), (0., 0.));
    f.finish()
}

#[test]
fn a_callback_timer_and_requested_process_run_without_live_audio() {
    let mut f = rig(false);
    std::thread::sleep(Duration::from_millis(18));
    f.idle();
    assert_eq!(f.trace.calls.load(Relaxed), 1);
    assert_eq!(f.trace.ticks.load(Relaxed), 1);
    let h = f.main.instance._host.as_ref();
    // SAFETY: the host remains live through these requests.
    unsafe { h.request_process.unwrap()(h) }
    assert!(f.main.needs_audio());
    f.audio(|a| a.flush());
    assert_eq!(f.trace.state.load(Relaxed), 3);
    f.finish()
}

#[test]
fn offline_render_precedes_activation_and_audio_calls_stay_on_the_worker() {
    let mut f = make_rig(false, true);
    assert_eq!(f.trace.states[9].load(Relaxed), 1);
    let worker = f.audio(|a| {
        a.silence();
        assert_eq!(play(a, &[]), (1.5, 1.5));
        a.stop();
        host::thread()
    });
    assert_ne!(worker, host::thread());
    for slot in [4, 5, 6, 15] {
        assert_eq!(f.trace.threads[slot].load(Relaxed), worker)
    }
    for slot in [0, 2, 8, 9, 10, 11] {
        assert_eq!(f.trace.threads[slot].load(Relaxed), host::thread())
    }
    f.finish()
}

#[test]
fn a_plugin_worker_can_request_flush_callback_and_restart() {
    let mut f = rig(false);
    let h = std::ptr::from_ref(f.main.instance._host.as_ref()).expose_provenance();
    std::thread::scope(|s| {
        s.spawn(move || {
            // SAFETY: the scoped worker finishes before the host can be destroyed.
            unsafe {
                let h = &*std::ptr::with_exposed_provenance::<Host>(h);
                let params =
                    &*h.get_extension.unwrap()(h, EXT_PARAMS.as_ptr()).cast::<HostParams>();
                params.request_flush.unwrap()(h);
                h.request_callback.unwrap()(h);
                h.request_restart.unwrap()(h);
            }
        });
    });
    assert!(f.main.needs_audio());
    f.audio(|a| a.flush());
    f.idle();
    assert_eq!(f.trace.calls.load(Relaxed), 1);
    f.audio(|a| a.flush());
    assert_eq!(f.trace.states[15].load(Relaxed), 3);
    assert!(!f.main.needs_audio());
    f.finish()
}

#[test]
fn a_value_echoed_in_the_next_block_is_not_a_personal_edit() {
    let mut f = rig(false);
    f.main.set_parameter(0, 0.75).unwrap();
    f.audio(|a| a.flush());
    f.trace.gestures.store(1, Relaxed);
    f.audio(|a| play(a, &[]));
    f.idle();
    assert!(
        !f.queue
            .take()
            .iter()
            .any(|event| event.edit == Moved(0, 0.75))
    );
    f.finish()
}

#[test]
fn transport_carries_musical_and_sample_positions() {
    let t = events::transport(&CLOCK, 48000.);
    assert_eq!(t.position_seconds, (2.5 * TIME_FACTOR) as i64);
    assert_eq!(t.position_beats, (5. * TIME_FACTOR) as i64);
    assert_eq!(t.bar_start, (4. * TIME_FACTOR) as i64);
    assert_eq!(t.bar_number, 1);
    assert_eq!(t.loop_start_seconds, (2. * TIME_FACTOR) as i64);
    assert_eq!(t.loop_end_beats, (8. * TIME_FACTOR) as i64);
    assert_eq!(
        (t.time_signature_numerator, t.time_signature_denominator),
        (4, 4)
    );
    assert_eq!(t.tempo, 120.);
}

#[test]
fn floating_gui_requests_are_serviced_on_main_and_destroyed_once() {
    // SAFETY: an empty shared key queue contains only zeroed atomics.
    static KEYS: KeyQueue = unsafe { std::mem::zeroed() };
    let f = rig(false);
    f.trace.floating.store(1, Relaxed);
    f.main.connect(&KEYS);
    let h = f.main.instance._host.as_ref();
    // SAFETY: the initialized host provides the GUI table through destroy.
    let gui = unsafe { &*h.get_extension.unwrap()(h, EXT_GUI.as_ptr()).cast::<HostGui>() };
    // SAFETY: requests are allowed from a worker and the host outlives the scope.
    let address = std::ptr::from_ref(h).expose_provenance();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let h = std::ptr::with_exposed_provenance(address);
            // SAFETY: worker joined before the end of the host's lifetime.
            unsafe {
                assert!(!gui.request_resize.unwrap()(h, u32::MAX, 0));
                assert!(gui.request_show.unwrap()(h));
            }
        });
    });
    f.idle();
    assert!(f.main.is_editor_open());
    f.main.open_editor(&KEYS).unwrap();
    assert_eq!(f.trace.shown.load(Relaxed), 2);
    // SAFETY: host and GUI table still live.
    unsafe { gui.closed.unwrap()(h, true) }
    assert!(!f.main.is_editor_open());
    f.idle();
    assert_eq!(f.trace.closed.load(Relaxed), 1);
    f.main.open_editor(&KEYS).unwrap();
    // SAFETY: request on the same live instance.
    assert!(unsafe { gui.request_hide.unwrap()(h) });
    f.idle();
    assert!(!f.main.is_editor_open());
    f.main.close_editor();
    assert_eq!(f.trace.closed.load(Relaxed), 2);
    f.finish();
}

#[test]
fn what_comes_during_a_restart_is_played_after_it() {
    let mut f = rig(true);
    f.audio(|a| play(a, &[note(0, On { velocity: 1. })]));
    f.main.requests().restart.store(true, Release);
    let pedal = |value| Control {
        controller: 64,
        value,
    };
    f.audio(|a| play(a, &[note(3, Off), note(4, pedal(1.))]));
    f.audio(|a| {
        play(
            a,
            &[
                note(0, Parameter { id: 0, value: 0.5 }),
                note(5, Parameter { id: 0, value: 0.75 }),
                note(6, pedal(0.)),
            ],
        )
    });
    f.idle();
    assert_eq!(f.audio(|a| play(a, &[note(7, pedal(1.))])), (0., 0.));
    assert_eq!(
        f.events(),
        [
            (0, EVENT_NOTE_OFF, 0.),
            (0, EVENT_MIDI, 0xb04000 as f64),
            (0, EVENT_PARAM_VALUE, 1.5),
            (7, EVENT_MIDI, 0xb0407f as f64),
        ]
    );
    // Once only.
    f.audio(|a| play(a, &[]));
    assert!(f.events().is_empty());
    // Keys from before a stop do not sound after it.
    f.main.requests().restart.store(true, Release);
    f.audio(|a| play(a, &[note(0, On { velocity: 1. })]));
    f.idle();
    f.audio(|a| {
        a.silence();
        play(a, &[])
    });
    assert!(f.events().iter().all(|e| e.1 != EVENT_NOTE_ON));
    f.finish()
}

#[test]
fn a_restart_leaves_no_hole_in_a_file() {
    let mut f = make_rig(true, true);
    f.audio(|a| play(a, &[note(0, On { velocity: 1. })]));
    let Rig { main, audio, .. } = &mut f;
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let done = &done;
        s.spawn(move || {
            // The second parameter makes the plugin ask for a restart.
            play(audio, &[note(0, Parameter { id: 1, value: 0.5 })]);
            let levels = [0; 3].map(|_| play(audio, &[]).0);
            done.store(true, Release);
            assert_eq!(levels, [2.; 3]);
        });
        let start = std::time::Instant::now();
        while !done.load(Acquire) {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(5));
            main.service();
        }
    });
    assert_eq!(f.main.latency(), 32);
    f.finish()
}

#[test]
fn a_refused_block_is_silent_and_reported() {
    let mut f = make_rig(false, true);
    for (habits, refuses) in [(0, false), (fixture::REFUSES, true), (0, false)] {
        f.trace.habits.store(habits, Relaxed);
        let (heard, has_refused) = f.audio(|a| (play(a, &[]).0, a.has_refused()));
        assert_eq!((heard == 0., has_refused), (refuses, refuses));
    }
    f.finish()
}

#[test]
fn a_latency_is_read_again_without_a_restart() {
    let mut f = rig(false);
    f.main.set_parameter(1, 0.5).unwrap();
    f.audio(|a| a.flush());
    f.audio(|a| a.flush());
    f.idle();
    let delayed = f.main.save_state().unwrap();
    f.finish();
    let f = rig(false);
    f.trace.habits.store(fixture::ONLY_TELLS_LATENCY, Relaxed);
    f.main.load_state(&delayed, &f.queue).unwrap();
    assert!(!f.main.setting());
    assert_eq!(f.main.latency(), 32);
    f.finish()
}

#[test]
fn a_plugin_that_always_wants_a_restart_still_plays() {
    let mut f = rig(false);
    f.trace.habits.store(fixture::NEVER_CONTENT, Relaxed);
    f.restart();
    assert!(f.main.setting());
    for _ in 0..2 {
        f.audio(|a| a.flush());
        f.idle();
    }
    assert!(!f.main.setting());
    assert_eq!(f.audio(|a| play(a, &[])), (0.5, 0.5));
    f.finish()
}

#[test]
fn loaded_settings_and_meters_are_not_edits_of_a_person() {
    let mut f = rig(false);
    let state = f.main.save_state().unwrap();
    f.main.load_state(&state, &f.queue).unwrap();
    let changes = f.main.changes();
    for personal in [false, true] {
        f.trace.gestures.store(1, Relaxed);
        f.audio(|a| play(a, &[]));
        f.idle();
        let edits = f.queue.take();
        // The end always passes, so that no knob stays in the hand.
        assert!(edits.iter().any(|e| e.edit == Released(0)));
        assert_eq!(edits.iter().any(|e| e.edit == Touched(0)), personal);
        assert_eq!(edits.iter().any(|e| e.edit == Moved(0, 0.75)), personal);
        assert_eq!(f.main.changes() != changes, personal);
    }
    f.trace.habits.store(fixture::METER, Relaxed);
    f.restart();
    let changes = f.main.changes();
    f.trace.gestures.store(1, Relaxed);
    f.audio(|a| play(a, &[]));
    f.idle();
    assert!(f.queue.take().is_empty());
    assert_eq!(f.main.changes(), changes);
    f.finish()
}

#[test]
fn a_plugin_without_settings_can_be_opened_again() {
    let f = rig(false);
    f.trace.habits.store(fixture::NO_SETTINGS, Relaxed);
    let state = f.main.save_state().unwrap();
    f.main.load_state(&state, &f.queue).unwrap();
    f.finish()
}

#[test]
fn names_fit_the_protocol() {
    let mut name = [b'a' as std::ffi::c_char; 1024];
    name[1023] = 0;
    assert_eq!(parameters::label(&name).unwrap().len(), 384);
}
