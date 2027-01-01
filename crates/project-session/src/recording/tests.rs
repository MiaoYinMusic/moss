//! What needs the inside of a session: plugins and inputs with latency, inputs
//! with other sample rates, and what the engine plays during a recording.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use moss_audio_engine::{
    AudioProcessor, NoteEvent, TakeStatus, TestSynth, Transport, host_time_from_nanos,
};
use moss_media_files::{Sound, Store};
use moss_midi_input::Message;
use moss_project_model::{ChangeId, TICKS_PER_QUARTER as BEAT, Ticks, TrackKind};

use super::capture_tests::send;
use super::*;
use crate::support::{Rig, TICK, peak};
use crate::test_server::TestServer;
use crate::{Effect, FactoryDevice, MidiEvent};

const BAR: Ticks = 4 * BEAT;
/// At 120 bpm.
const BAR_TIME: Duration = Duration::from_secs(2);
/// Frames of it.
const BAR_FRAMES: usize = 96_000;

#[test]
fn held_keys_follow_fingers_without_a_live_track() {
    let mut rig = Rig::new("Lee");
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    rig.select_track(Some(voice));
    assert!(rig.live_tracks().is_empty());
    let send = |rig: &Rig, source, message| {
        rig.keyboards.inject(MidiEvent {
            source,
            host_time: rig.host_time(),
            channel: 0,
            message,
        })
    };
    let on = Message::NoteOn {
        key: 64,
        velocity: 90,
    };
    let off = Message::NoteOff {
        key: 64,
        velocity: 0,
    };
    send(&rig, 1, off);
    rig.play_live(LiveEvent::Sustain(true));
    assert!(!rig.tick().held_keys);
    send(&rig, 1, on);
    assert!(rig.tick().held_keys);
    send(&rig, 2, on);
    assert!(!rig.tick().held_keys);
    for key in [67, 60] {
        rig.play_live(LiveEvent::NoteOn { key, velocity: 80 });
    }
    assert!(rig.tick().held_keys);
    assert!(rig.held_keys().eq([60, 64, 67]));
    send(&rig, 1, off);
    assert!(!rig.tick().held_keys);
    assert!(rig.held_keys().eq([60, 64, 67]));
    send(&rig, 2, off);
    for key in [60, 67] {
        rig.play_live(LiveEvent::NoteOff { key });
    }
    assert!(rig.tick().held_keys);
    assert!(rig.held_keys().next().is_none());
    send(&rig, 1, on);
    send(&rig, 1, off);
    assert!(!rig.tick().held_keys);
}

#[test]
fn a_keyboard_lets_go_of_its_own_keys_only() {
    let mut rig = Rig::new("Lee");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    rig.set_cycle(Some((0, BAR)), true);
    rig.set_punch(Some((BEAT, 2 * BEAT)), true).unwrap();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + TICK);
    let send = |rig: &Rig, source, message| {
        rig.keyboards.inject(MidiEvent {
            source,
            host_time: rig.host_time(),
            channel: 0,
            message,
        })
    };
    let velocity = 90;
    for source in [1, 2] {
        send(&rig, source, Message::NoteOn { key: 60, velocity });
    }
    send(&rig, 1, Message::NoteOn { key: 64, velocity });
    // Keyboard 3 went down in another project.
    send(&rig, 3, Message::NoteOff { key: 60, velocity });
    rig.tick();
    assert!(rig.held_keys().eq([60, 64]));
    for source in [1, 2] {
        send(&rig, source, Message::NoteOn { key: 62, velocity });
    }
    let all_notes_off = Message::Control {
        controller: 123,
        value: 0,
    };
    send(&rig, 1, all_notes_off);
    rig.tick();
    assert!(rig.held_keys().eq([60, 62]));
    assert!(rig.recording.hands[&track].held(), "by keyboard 2");
    send(&rig, 2, all_notes_off);
    rig.tick();
    assert!(rig.held_keys().next().is_none());
    assert!(!rig.recording.hands[&track].held());
    rig.play_for(2 * BAR_TIME);
    rig.stop();
    assert!(rig.project().clips_on(track).next().is_none());
}

#[test]
fn a_key_that_ended_with_all_notes_off_ends_no_other_note_later() {
    for controller in [120, 123, 124, 125, 126, 127] {
        let mut rig = Rig::new("Lee");
        let send = |rig: &Rig, source, channel, message| {
            rig.keyboards.inject(MidiEvent {
                source,
                host_time: rig.host_time(),
                channel,
                message,
            })
        };
        let on = |key| Message::NoteOn { key, velocity: 90 };
        let off = |key| Message::NoteOff { key, velocity: 0 };
        rig.set_keyboard_transpose(2);
        for (source, channel) in [(1, 0), (1, 1), (2, 0)] {
            send(&rig, source, channel, on(60));
        }
        let value = 0;
        send(&rig, 1, 0, Message::Control { controller, value });
        rig.set_keyboard_transpose(0);
        // Now C is a new key on the first channel. The other two still play their D.
        send(&rig, 1, 0, on(62));
        send(&rig, 1, 0, on(60));
        send(&rig, 1, 1, off(60));
        send(&rig, 2, 0, off(60));
        rig.tick();
        assert!(rig.held_keys().eq([60, 62]), "{controller}");
        send(&rig, 1, 0, off(60));
        send(&rig, 1, 0, off(62));
        rig.tick();
        assert!(rig.held_keys().next().is_none());
    }
}

#[test]
fn stopping_releases_the_instrument_but_the_key_stays_down_until_lifted() {
    let mut rig = Rig::new("Lee");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    rig.play_from(0);
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 80,
    });
    assert!(rig.tick().held_keys);
    rig.stop();
    assert!(!rig.tick().held_keys);
    assert!(rig.held_keys().eq([60]));
    rig.play_live(LiveEvent::NoteOff { key: 60 });
    assert!(rig.tick().held_keys);
    assert!(rig.held_keys().next().is_none());
}

#[test]
fn a_new_project_does_not_inherit_keys_from_the_last_one() {
    let mut rig = Rig::new("Lee");
    let mut event = MidiEvent {
        source: 1,
        host_time: 0,
        channel: 0,
        message: Message::NoteOn {
            key: 60,
            velocity: 80,
        },
    };
    rig.keyboards.inject(event);
    assert!(rig.tick().held_keys);
    rig.close();
    let mut next = crate::Session::create(&rig.folder().join("Next.moss"), rig.setup()).unwrap();
    event.message = Message::NoteOff {
        key: 60,
        velocity: 0,
    };
    rig.keyboards.inject(event);
    assert!(!next.tick().held_keys);
    assert!(next.held_keys().next().is_none());
}

#[test]
fn a_new_project_takes_the_keyboard_transpose_from_the_settings() {
    let mut rig = Rig::new("Lee");
    let mut setup = rig.setup();
    setup.preferences.keyboard_transpose = -3;
    rig.close();
    let mut next = crate::Session::create(&rig.folder().join("Next.moss"), setup).unwrap();
    let send = |message| {
        rig.keyboards.inject(MidiEvent {
            source: 1,
            host_time: 0,
            channel: 0,
            message,
        });
    };
    send(Message::NoteOn {
        key: 60,
        velocity: 80,
    });
    // This is no key.
    send(Message::Control {
        controller: 60,
        value: 127,
    });
    next.tick();
    assert!(next.held_keys().eq([57]));
}

/// An effect that gives its input back later, as a limiter does.
struct Limiter(VecDeque<f32>);

impl AudioProcessor for Limiter {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        for (left, right) in left.iter_mut().zip(right) {
            self.0.push_back(*left);
            *left = self.0.pop_front().unwrap_or_default();
            *right = *left;
        }
    }

    fn latency(&self) -> u32 {
        self.0.len() as u32
    }
}

/// Sounds all the time, as if there were a region everywhere.
struct Hum;

impl AudioProcessor for Hum {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        left.fill(0.5);
        right.fill(0.5);
    }
}

fn add_limiter(rig: &mut Rig) {
    let add = rig.edit(|e| e.add_track(TrackKind::Audio, "Drums", None));
    let limiter = Limiter(vec![0.0; 1_000].into());
    let track = key_of(add.unwrap());
    (rig.core.engine).set_processor(track, 1, Some(Box::new(limiter)));
    rig.play_for(Duration::from_millis(50));
    assert_eq!(rig.core.engine.plugin_latency(), 1_000);
}

/// Where the metronome begins to click.
fn clicks(samples: &[f32]) -> Vec<usize> {
    let mut quiet_for = 0;
    let mut clicks = Vec::new();
    for (i, sample) in samples.iter().enumerate() {
        if sample.abs() < 0.02 {
            quiet_for += 1;
            continue;
        }
        if quiet_for > 2_000 {
            clicks.push(i);
        }
        quiet_for = 0;
    }
    clicks
}

/// By how many frames the first of these lies behind a beat.
fn behind_the_beat(frame: f64) -> i64 {
    let beat = BAR_FRAMES as f64 / 4.0;
    (frame - (frame / beat).round() * beat).round() as i64
}

#[test]
fn a_key_that_is_pressed_with_the_click_lies_on_the_beat() {
    for has_limiter in [false, true] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Keys");
        rig.select_track(Some(track));
        if has_limiter {
            add_limiter(&mut rig);
        }
        rig.record().unwrap();
        let heard = rig.play_for(BAR_TIME + BAR_TIME / 2);
        let heard: Vec<_> = heard.iter().copied().step_by(2).collect();
        let last = *clicks(&heard).last().unwrap();
        // The event arrives late, but says when it has happened.
        let ago = Duration::from_secs_f64((heard.len() - last) as f64 / SAMPLE_RATE);
        let ago = host_time_from_nanos(ago.as_nanos() as u64);
        rig.keyboards.inject(MidiEvent {
            source: 1,
            host_time: rig.host_time() - ago,
            channel: 0,
            message: Message::NoteOn {
                key: 60,
                velocity: 1,
            },
        });
        rig.play_for(Duration::from_millis(100));
        rig.stop();
        let clip = rig.project().clips_on(track).next().unwrap();
        let start = clip.to_timeline(rig.project().notes(clip.source)[0].start);
        // The wave of the click needs some frames to become loud.
        let late = behind_the_beat(start as f64 * BAR_FRAMES as f64 / BAR as f64);
        assert!((0..40).contains(&late), "{start} {has_limiter}");
        assert!((BEAT / 2..BAR).contains(&start));
    }
}

/// Records the metronome for two bars with an input like this one, and returns how
/// far each click lies behind its beat, in frames.
fn record_clicks(rate: f64, latency: Duration, has_limiter: bool) -> Vec<i64> {
    let mut rig = Rig::new("Ben");
    let add = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = add.unwrap();
    if has_limiter {
        add_limiter(&mut rig);
    }
    let (input, mut microphone) = rig.core.engine.open_offline_input(rate, 1, latency);
    let session = &mut *rig;
    // The cable loop below feeds the output back to its own input.
    session.set_software_monitoring(false);
    session.recording.use_input(&mut session.core, input);
    rig.arm_track(track, true);

    let start = rig.host_time();
    let mut heard: Vec<f32> = Vec::new();
    let mut fed = 0;
    let mut listen = |rig: &mut Rig, time: Duration| {
        for _ in 0..time.as_millis() / TICK.as_millis() {
            rig.tick();
            heard.extend(rig.let_pass(TICK).iter().step_by(2));
            let seconds = fed as f64 / rate + latency.as_secs_f64();
            let mut buffer = Vec::new();
            loop {
                let place = fed as f64 / rate * SAMPLE_RATE;
                let Some(pair) = heard.get(place as usize..place as usize + 2) else {
                    break;
                };
                buffer.push(pair[0] + (pair[1] - pair[0]) * place.fract() as f32);
                fed += 1;
            }
            let at = start + host_time_from_nanos((seconds * 1e9) as u64);
            microphone.feed(&buffer, at);
        }
    };
    rig.record().unwrap();
    // Until shortly after the last click.
    listen(&mut rig, 3 * BAR_TIME + Duration::from_millis(100));
    rig.stop();
    listen(&mut rig, latency + Duration::from_millis(50));
    rig.until("it is there", |session| session.recording().is_empty());

    let clip = rig.project().clips_on(track).next().unwrap();
    assert_eq!(clip.start, 0);
    let recording = rig.project().recording(clip.source).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = store
        .path(&moss_media_files::Hash(recording.file.0))
        .unwrap();
    let sound = Sound::load(file, SAMPLE_RATE, |_| true).unwrap();
    let samples: Vec<_> = sound.samples.iter().copied().step_by(2).collect();
    let start = recording.beat_zero as usize - 2_500;
    (clicks(&samples[start..]).iter())
        .map(|click| behind_the_beat(*click as f64 - 2_500.0))
        .collect()
}

#[test]
fn a_voice_is_in_time_whatever_the_devices_are_like() {
    let expected = record_clicks(SAMPLE_RATE, Duration::ZERO, false);
    assert_eq!(expected.len(), 9);
    assert!(expected.iter().all(|late| (0..40).contains(late)));
    for (rate, latency, has_limiter) in [(44_100.0, 23, false), (96_000.0, 7, true)] {
        let found = record_clicks(rate, Duration::from_millis(latency), has_limiter);
        assert_eq!(found.len(), expected.len(), "{found:?}");
        for (found, expected) in found.iter().zip(&expected) {
            // Other rates have no sample at the same place.
            assert!((found - expected).abs() <= 2, "{rate}: {found} {expected}");
        }
    }
}

#[test]
fn what_was_played_in_one_pass_is_heard_in_the_next() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    let synth = || Some(Box::new(TestSynth::new(SAMPLE_RATE)) as Box<dyn AudioProcessor>);
    (rig.core.engine).set_processor(key_of(track), 0, synth());
    let preferences = Preferences {
        metronome_while_recording: false,
        count_in_bars: 0,
        ..Preferences::default()
    };
    rig.set_preferences(preferences).unwrap();
    rig.set_cycle(Some((0, BAR)), true);
    rig.record().unwrap();
    rig.play_for(BAR_TIME / 4);
    let event = |message| MidiEvent {
        source: 1,
        host_time: 0,
        channel: 0,
        message,
    };
    let now = |rig: &Rig| rig.host_time();
    let velocity = 127;
    let on = event(Message::NoteOn { key: 60, velocity });
    let host_time = now(&rig);
    rig.keyboards.inject(MidiEvent { host_time, ..on });
    assert!(
        peak(&rig.play_for(BAR_TIME / 8)) > 0.01,
        "it is heard at once"
    );
    let off = event(Message::NoteOff { key: 60, velocity });
    let host_time = now(&rig);
    rig.keyboards.inject(MidiEvent { host_time, ..off });
    // To the middle between the jump and the note.
    let rest = rig.play_for(BAR_TIME * 6 / 8);
    assert_eq!(rig.recording()[0].pass, 1);
    assert!(peak(&rest[rest.len() - 10_000..]) < 1e-3, "it was released");
    let again = rig.play_for(BAR_TIME / 4);
    assert!(peak(&again) > 0.01, "the second pass");
    // And it goes on like that afterwards.
    rig.record().unwrap();
    let rest = rig.play_for(BAR_TIME * 3 / 4);
    assert!(peak(&rest[rest.len() - 10_000..]) < 1e-3);
    assert!(peak(&rig.play_for(BAR_TIME / 4)) > 0.01, "the third pass");
    assert_eq!(rig.project().clips_on(track).count(), 1);
}

#[test]
fn the_old_take_is_silent_while_a_new_one_is_recorded() {
    let mut rig = Rig::new("Ben");
    let add = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = add.unwrap();
    (rig.core.engine).set_processor(key_of(track), 1, Some(Box::new(Hum)));
    let preferences = Preferences {
        software_monitoring: false,
        metronome_while_recording: false,
        ..Preferences::default()
    };
    rig.set_preferences(preferences).unwrap();
    let _microphone = rig.use_offline_input(1);
    rig.arm_track(track, true);
    let last = |heard: Vec<f32>| peak(&heard[heard.len() - 2_000..]);
    rig.play();
    assert!(last(rig.play_for(BAR_TIME / 4)) > 0.1);
    rig.record().unwrap();
    assert_eq!(last(rig.play_for(BAR_TIME / 4)), 0.0);
    rig.record().unwrap();
    assert!(last(rig.play_for(BAR_TIME / 4)) > 0.1);
}

/// A voice track that is armed, with a microphone.
fn singer() -> (Rig, TrackId, OfflineInput) {
    let mut rig = Rig::new("Ben");
    let add = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = add.unwrap();
    let microphone = rig.use_offline_input(1);
    rig.arm_track(track, true);
    (rig, track, microphone)
}

fn sing(rig: &mut Rig, microphone: &mut OfflineInput, time: Duration) {
    for _ in 0..time.as_millis() / TICK.as_millis() {
        rig.tick();
        let at = rig.host_time();
        let heard = rig.let_pass(TICK);
        microphone.feed(&vec![0.2; heard.len() / 2], at);
    }
}

#[test]
fn a_recording_sounds_the_same_when_it_is_added_again() {
    let (mut rig, track, mut microphone) = singer();
    rig.set_preferences(Preferences {
        count_in_bars: 1,
        metronome_while_recording: false,
        ..Preferences::default()
    })
    .unwrap();
    rig.record().unwrap();
    let mut noise = 1_u32;
    for tick in 0..(3 * BAR_TIME).as_millis() / TICK.as_millis() {
        rig.tick();
        let at = rig.host_time();
        let frames = rig.let_pass(TICK).len() / 2;
        // Nobody sings during the count-in.
        let level = f32::from(TICK * tick as u32 >= BAR_TIME);
        let sung = std::iter::repeat_with(|| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            level * noise as f32 / u32::MAX as f32
        });
        microphone.feed(&sung.take(frames).collect::<Vec<_>>(), at);
    }
    rig.stop();
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("it is there", |s| !s.has_pending_recording());
    rig.arm_track(track, false);
    let clip = rig.project().clips_on(track).next().unwrap();
    assert_eq!(clip.start, 0);
    let (clip, source) = (clip.id, clip.source);
    let file = rig.project().recording(source).unwrap().file;

    let first_bar = |rig: &mut Rig| {
        rig.until("it is loaded", |s| s.frames(file).is_some());
        rig.play_from(0);
        let mut heard = rig.play_for(BAR_TIME + TICK);
        rig.stop();
        rig.play_for(BAR_TIME / 4);
        heard.truncate(2 * BAR_FRAMES);
        assert_eq!(heard.len(), 2 * BAR_FRAMES);
        heard
    };
    let first = first_bar(&mut rig);
    assert!(peak(&first[..2_000]) > 0.5, "the music begins at once");
    let frames = rig.file_frames(file).unwrap();
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    rig.edit(|e| e.add_audio_file(file, frames, e.free_place(file, frames, Some(track), 0)))
        .unwrap();
    assert!(first_bar(&mut rig) == first);
}

#[test]
fn an_instrument_alone_gets_the_punch_before_playback_even_in_merge() {
    let mut rig = Rig::new("Ben");
    let (keys, _) = rig.add_instrument("Keys");
    rig.select_track(Some(keys));
    rig.set_overlapping_midi(moss_project_model::OverlappingMidi::Merge);
    let range = Some((BEAT, 2 * BEAT));
    rig.set_punch(range, true).unwrap();
    rig.record().unwrap();
    assert_eq!(rig.core.mix.punch, range);
    assert!(!rig.core.mix.is_new);
    rig.cancel_recording();
    assert_eq!(rig.core.mix.punch, None);
    assert!(!rig.core.mix.is_new);
}

#[test]
fn autopunch_switches_between_the_region_and_the_microphone_at_both_ends() {
    use moss_media_files::{Format, write_wav};

    for how in ["auto", "software off", "I", "auto off", "inside", "playing"] {
        let (mut rig, track, mut mic) = singer();
        let path = rig.folder().join("Voice.wav");
        let old = [0.5, 0.].repeat(BAR_FRAMES);
        write_wav(&path, &old, SAMPLE_RATE, 2, Format::Float32).unwrap();
        rig.import_audio(&path, Some(track), 0).unwrap();
        rig.until("import", |s| s.project().clips().next().is_some());
        rig.set_preferences(Preferences {
            count_in_bars: u32::from(how == "auto"),
            metronome_while_recording: false,
            software_monitoring: how != "software off",
            auto_input_monitoring: how != "auto off",
            ..Preferences::default()
        })
        .unwrap();
        rig.set_monitoring(track, how == "I").unwrap();
        rig.set_punch(Some((BEAT / 2, BEAT)), true).unwrap();
        if how == "inside" {
            rig.seek(3 * BEAT / 4);
        } else if how == "playing" {
            rig.play();
        }
        let mut block = |rig: &mut Rig| {
            mic.feed(&[0.25; 256], rig.host_time());
            rig.advance(Duration::from_millis(5))
        };
        for _ in 0..8 {
            block(&mut rig);
        }
        let start = match how {
            "inside" => 18_000,
            "playing" => 8 * 256,
            _ => 0,
        };
        rig.record().unwrap();
        if how == "auto" {
            for _ in 0..BAR_FRAMES / 256 {
                block(&mut rig);
                rig.tick();
            }
        }
        let mut heard = Vec::new();
        while start + heard.len() / 2 < 28_000 {
            heard.extend(block(&mut rig));
            rig.tick();
        }
        assert!(rig.transport().recording);
        // Only the microphone reaches the right channel.
        for (i, &[sum, input]) in heard.as_chunks::<2>().0.iter().enumerate() {
            let at = start + i;
            let region = sum - input;
            if at < 256 {
                continue; // The input heard while stopped fades out.
            }
            if matches!(how, "I" | "auto off") || how == "inside" && at < 24_000 {
                assert_eq!([region, input], [0., 0.25], "{at}");
                continue;
            }
            if at == 12_000 || at == 24_000 {
                assert!((0.001..0.499).contains(&region), "{at}: {region}");
                if how != "software off" {
                    assert!((0.0001..0.25).contains(&input), "{at}: {input}");
                }
            }
            if !(12_000..24_240).contains(&at) {
                assert_eq!([region, input], [0.5, 0.], "{at}");
            } else if (12_240..24_000).contains(&at) {
                let mic = if how == "software off" { 0. } else { 0.25 };
                assert_eq!([region, input], [0., mic], "{at}");
            }
        }
        match how {
            "software off" => rig.stop(),
            "I" | "auto off" => rig.cancel_recording(),
            _ => rig.record().unwrap(),
        }
        assert_eq!(rig.core.mix.punch, None);
        assert_eq!(rig.transport().active_punch(), Some((BEAT / 2, BEAT)));
        rig.set_auto_input_monitoring(true);
        rig.set_monitoring(track, false).unwrap();
        // Replay inside the range before the next tick can send another plan.
        rig.play_from(3 * BEAT / 4);
        let replay = rig.advance(TICK);
        assert_eq!(replay.last_chunk::<2>(), Some(&[0.5, 0.]));
    }
}

#[test]
fn an_older_reader_keeps_both_short_punches_after_a_crash_in_the_gap() {
    let (mut rig, _, mut mic) = singer();
    rig.set_cycle(Some((0, BAR)), true);
    let range = (BEAT, 2 * BEAT);
    rig.set_punch(Some(range), true).unwrap();
    rig.record().unwrap();
    sing(&mut rig, &mut mic, BAR_TIME * 11 / 4);
    crate::support::wait_for_message([&mut rig], "both punches", |[rig]| {
        let preview = &rig.recording()[0];
        preview.first_frame > 24_000
            && preview
                .peaks
                .as_ref()
                .is_some_and(|peaks| peaks.frames() as u64 >= preview.first_frame + preview.frames)
    });
    let path = &rig.recording.running.audio[0].path;
    let text = std::fs::read_to_string(audio_take::note_of(path)).unwrap();
    let mut facts = Facts::parse(&text).unwrap();
    facts.punch = None;
    let frames = rig.recording()[0].peaks.as_ref().unwrap().frames();
    let stretches = facts.stretches(frames as u64);
    let kept = facts.without_remains(stretches, rig.project().bars());
    assert_eq!(kept.len(), 2);
    assert_eq!(facts.cycle, Some(range));
    rig.cancel_recording();
}

#[test]
fn recording_after_the_punch_waits_for_the_next_pass() {
    let (mut rig, track, mut microphone) = singer();
    rig.set_cycle(Some((0, BAR)), true);
    let range = (BEAT, 2 * BEAT);
    rig.set_punch(Some(range), true).unwrap();
    rig.play();
    sing(&mut rig, &mut microphone, BAR_TIME * 7 / 4);
    rig.record().unwrap();
    let facts = &rig.recording.running.audio[0].facts;
    assert_eq!((facts.first_pass, facts.from), (2, BEAT));
    sing(&mut rig, &mut microphone, BAR_TIME / 8);
    rig.tick();
    let heard = rig.core.engine.heard_at(rig.host_time());
    let preview = preview_of_audio(&rig.recording.running.audio[0], heard);
    assert_eq!((preview.start, preview.end), (BEAT, BEAT));
    assert!(rig.recording().is_empty());
    sing(&mut rig, &mut microphone, BAR_TIME * 7 / 8);
    rig.tick();
    let preview = &rig.recording()[0];
    assert_eq!(preview.pass, 0);
    assert_eq!((preview.start, preview.end), range);
    rig.stop();
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("the first punch lands", |s| !s.has_pending_recording());
    let clip = rig.project().clips_on(track).next().unwrap();
    assert_eq!((clip.start, clip.end()), range);
    assert!(clip.chosen.is_none());
}

#[test]
fn opening_the_input_across_a_jump_keeps_the_pass_of_the_playhead() {
    for punch in [false, true] {
        let (mut rig, _, mut mic) = singer();
        let (keys, _) = rig.add_instrument("Keys");
        rig.arm_track(keys, true);
        rig.set_cycle(Some((0, BAR)), true);
        rig.set_punch(Some((BEAT, 2 * BEAT)), punch).unwrap();
        rig.play();
        sing(&mut rig, &mut mic, BAR_TIME * 7 / 4);
        let (tick, pass) = rig.core.engine.playhead_and_pass();
        assert_eq!(pass, 1);
        sing(&mut rig, &mut mic, BAR_TIME / 3);
        let session = &mut *rig;
        let (recording, core) = (&mut session.recording, &mut session.core);
        assert_eq!(core.engine.playhead_and_pass().1, 2);
        recording.prepare(core, tick as Ticks, pass).unwrap();
        let first = if punch { 2 } else { 1 };
        assert_eq!(recording.running.audio[0].facts.first_pass, first);
        recording.start(core, tick as Ticks);
        sing(&mut rig, &mut mic, BAR_TIME / 3);
        rig.tick();
        let notes = &rig.recording.running.notes[0];
        if punch {
            assert_eq!(notes.range(), (BEAT, rig.playhead().round() as Ticks));
        } else {
            assert_eq!(notes.pass(), 1);
        }
        rig.cancel_recording();
    }
}

#[test]
fn recording_right_after_a_seek_goes_on_in_the_same_pass() {
    let (mut rig, _, mut mic) = singer();
    let (keys, _) = rig.add_instrument("Keys");
    rig.arm_track(keys, true);
    rig.set_cycle(Some((0, BAR)), true);
    rig.play();
    sing(&mut rig, &mut mic, BAR_TIME * 5 / 4);
    rig.seek(2 * BEAT);
    rig.record().unwrap();
    sing(&mut rig, &mut mic, BAR_TIME / 4);
    rig.tick();
    let running = &rig.recording.running;
    assert_eq!(
        (running.audio[0].facts.first_pass, running.notes[0].pass()),
        (1, 0)
    );
    rig.cancel_recording();
}

#[test]
fn a_key_played_to_what_is_still_heard_after_r_gets_no_place_there() {
    let punch = Some((3 * BAR, 5 * BAR));
    for (punch, goes_on) in [(None, false), (None, true), (punch, false), (punch, true)] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Keys");
        rig.arm_track(track, true);
        rig.core.preferences.count_in_bars = 0;
        rig.set_punch(punch, punch.is_some()).unwrap();
        rig.play_from(4 * BAR);
        rig.play_for(BAR_TIME / 4);
        if !goes_on {
            rig.stop();
        }
        rig.seek(0);
        rig.record().unwrap();
        // The tap is over before the recording is heard, but waits in the queue until then.
        let now = rig.host_time();
        let on = |key| Message::NoteOn { key, velocity: 90 };
        let off = |key| Message::NoteOff { key, velocity: 0 };
        send(&rig, 1, now - host_time_from_nanos(20_000_000), on(60));
        send(&rig, 1, now, off(60));
        rig.let_pass(2 * TICK);
        rig.play_for(BAR_TIME * 7 / 2);
        send(&rig, 1, rig.host_time(), on(62));
        rig.play_for(BAR_TIME / 8);
        send(&rig, 1, rig.host_time(), off(62));
        rig.play_for(TICK);
        rig.stop();
        let notes = rig.project().performance(track).notes;
        let keys: Vec<_> = notes.iter().map(|n| (n.start / BEAT, n.key)).collect();
        assert_eq!(keys, [(14, 62)], "{punch:?}, {goes_on}");
    }
}

#[test]
fn an_input_problem_during_the_wait_has_its_own_notice() {
    let (mut rig, _, mut microphone) = singer();
    rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
    rig.record().unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    microphone.disconnect();
    rig.until("the microphone is gone", |s| !s.has_pending_recording());
    let notices = rig.notices();
    assert_eq!(
        notices,
        [
            "The input was disconnected before anything was recorded. Connect it again, then press R."
        ]
    );
    assert_eq!(rig.project().clips().count(), 0);
}

#[test]
fn the_microphone_is_closed_after_the_last_recording() {
    let (mut rig, _, mut microphone) = singer();
    rig.record().unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    rig.stop();
    // From here on as with a device: an input that nobody needs is closed. None is
    // opened, because the one that is there works.
    rig.core.is_offline = false;
    rig.recording.input_is_fed = false;
    rig.disarm_tracks();
    assert!(
        rig.recording.input.is_some(),
        "the last samples are missing"
    );
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("it is complete", |session| {
        !session.recording.is_finishing()
    });
    assert!(rig.recording.input.is_none());
}

/// Settings shows the size of the preferences, and the output has the new one already.
#[test]
fn the_buffer_size_can_change_while_the_input_is_away() {
    let (mut rig, _, mut microphone) = singer();
    // From here on as with a device. No other one is opened, because the engine is offline.
    rig.core.is_offline = false;
    rig.recording.input_is_fed = false;
    microphone.disconnect();
    // Before Moss has looked, and after.
    for buffer_frames in [32, 64] {
        let smaller = Preferences {
            buffer_frames,
            ..rig.preferences().clone()
        };
        let result = rig
            .set_preferences(smaller)
            .map_err(|error| error.to_string());
        let size = rig.preferences().buffer_frames;
        assert_eq!((result, size), (Ok(()), buffer_frames));
        rig.tick();
        assert!(rig.recording.input.is_none());
    }
}

/// The system can use another input by now, such as headphones that came later.
#[test]
fn another_buffer_size_is_no_choice_of_another_input() {
    let old = Preferences::default();
    assert_eq!(old.input, None);
    let new = Preferences {
        input: Some("Moss: the interface".into()),
        ..old.clone()
    };
    let open = Some("Moss: the open one");
    assert_eq!(input_to_open(&old, &old, open), Some(open));
    assert_eq!(input_to_open(&new, &old, open), Some(new.input.as_deref()));
    assert_eq!(input_to_open(&old, &new, open), Some(None));
    assert_eq!(input_to_open(&old, &old, None), None);
}

#[test]
fn a_short_dropout_is_told() {
    let (mut rig, _, mut microphone) = singer();
    rig.record().unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    // Buffers of less than 3 ms, and one of them is missing.
    let start = rig.host_time();
    let buffers = rig.let_pass(Duration::from_millis(80)).len() as u64 / 2 / 128;
    for number in 0..buffers {
        match number {
            10 => microphone.overload(),
            _ => microphone.feed(
                &[0.2; 128],
                start + host_time_from_nanos(number * 128 * 1_000_000_000 / 48_000),
            ),
        }
    }
    rig.stop();
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("it is complete", |session| {
        !session.recording.is_finishing()
    });
    let told = "0.01 seconds of the recording are silent";
    assert!(rig.notices()[0].starts_with(told), "{:?}", rig.notices());
}

/// From here on as with a device. The engine is offline, so it can open none.
fn as_with_a_device(rig: &mut Rig) {
    rig.core.is_offline = false;
    rig.recording.input_is_fed = false;
}

fn with_buffer(rig: &Rig, buffer_frames: u32) -> Preferences {
    Preferences {
        buffer_frames,
        ..rig.preferences().clone()
    }
}

/// Moss stood still for good if the callback of an open input saw a buffer of another size.
#[test]
fn another_buffer_size_closes_the_input_before_the_output_opens() {
    let (mut rig, track, _microphone) = singer();
    as_with_a_device(&mut rig);
    let before = rig.preferences().buffer_frames;
    let input = rig.recording.input.as_mut().unwrap();
    let id = input.info().id.clone();
    let take = input.start_takes(&[InputChannels::default()]).unwrap();
    let open = take[0].handle();
    let mut opened = Vec::new();
    let new = with_buffer(&rig, 32);
    let result = rig.change_preferences(new, |_, preferences, restoring| {
        opened.push((preferences.buffer_frames, open.status(), restoring));
        Ok(())
    });
    assert!(rig.recording.input.is_none());
    assert!(rig.core.mix.armed.contains(&track));
    if HAS_INPUTS {
        // This engine opens no input. So the old size is back, and Moss looks for the input
        // that was open. The system can use another one by now, and nobody has chosen that.
        let closed = TakeStatus::Stopped;
        assert_eq!(opened, [(32, closed, false), (before, closed, true)]);
        assert!(result.is_err());
        assert_eq!(rig.preferences().buffer_frames, before);
        assert_eq!(rig.recording.lost.as_ref().unwrap().id, id);
        assert_eq!(rig.core.changed.notices[0].text, DISCONNECTED);
    } else {
        assert_eq!(opened, [(32, TakeStatus::Stopped, false)]);
        assert_eq!(rig.preferences().buffer_frames, 32);
    }
}

#[test]
fn a_refused_buffer_size_keeps_the_input() {
    let (mut rig, track, _microphone) = singer();
    as_with_a_device(&mut rig);
    let before = rig.preferences().clone();
    let id = rig.recording.input.as_ref().unwrap().info().id.clone();
    let new = with_buffer(&rig, 32);
    let result = rig.change_preferences(new, |_, _, restoring| {
        assert!(!restoring);
        Err(moss_audio_engine::EngineError::NoOutputDevice)
    });
    assert!(result.unwrap_err().to_string().contains("audio output"));
    assert_eq!(*rig.preferences(), before);
    assert!(rig.core.mix.armed.contains(&track));
    // It was closed, and is the only one that Moss opens again. Here it is away, and Moss says so.
    assert_eq!(rig.recording.lost.as_ref().unwrap().id, id);
    assert_eq!(rig.core.changed.notices[0].text, DISCONNECTED);
}

#[test]
fn another_output_of_the_same_buffer_size_leaves_the_input_open() {
    let (mut rig, _, mut microphone) = singer();
    as_with_a_device(&mut rig);
    let other = Preferences {
        output: Some("Moss: other speakers".into()),
        ..rig.preferences().clone()
    };
    rig.change_preferences(other, |_, _, restoring| {
        assert!(!restoring);
        Ok(())
    })
    .unwrap();
    microphone.feed(&[0.5; 256], rig.host_time());
    let input = rig.recording.input.as_ref().unwrap();
    assert_eq!(input.buffers(), 1);
    assert!(rig.recording.lost.is_none());
}

#[test]
fn the_buffer_size_waits_for_the_end_of_a_recording() {
    let (mut rig, track, mut microphone) = singer();
    let mut preferences = rig.preferences().clone();
    preferences.count_in_bars = 0;
    rig.set_preferences(preferences).unwrap();
    let before = rig.preferences().buffer_frames;
    rig.record().unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    let change = |rig: &mut Rig| {
        let new = with_buffer(rig, 32);
        rig.set_preferences(new).map_err(|error| error.to_string())
    };
    let refused = "Stop recording first, and then choose another buffer size.";
    assert_eq!(change(&mut rig), Err(refused.to_owned()));
    assert!(rig.transport().recording);
    assert_ne!(rig.preferences().buffer_frames, 32);
    rig.stop();
    assert!(rig.recording.is_finishing());
    assert_eq!(change(&mut rig), Err(refused.to_owned()));
    assert_eq!(rig.preferences().buffer_frames, before);
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("it is complete", |session| {
        !session.recording.is_finishing()
    });
    assert_eq!(rig.project().clips_on(track).count(), 1);
    assert_eq!(change(&mut rig), Ok(()));
    assert_eq!(rig.preferences().buffer_frames, 32);
}

/// "Ok" would mean that it uses what the system uses now.
#[test]
fn a_recording_keeps_its_input_and_says_so_if_the_same_is_chosen_again() {
    let (mut rig, ..) = singer();
    rig.record().unwrap();
    let said = rig.choose_input_again().map_err(|error| error.to_string());
    assert_eq!(said, Err(STOP_FIRST.to_owned()));
    assert!(rig.transport().recording);
}

#[cfg(target_os = "linux")]
mod output {
    use moss_audio_engine::test_host::{self, DeviceDirection, Installed};

    use super::*;
    use crate::support::{attempts, instrument};
    use crate::{Output, Session};

    const SPEAKERS: (&str, DeviceDirection) = ("alsa_output.speakers", DeviceDirection::Duplex);
    const INTERFACE: (&str, DeviceDirection) = ("alsa_output.interface", DeviceDirection::Duplex);
    const DEFAULT: &str = "output_default";
    const BUFFER_FRAMES: u32 = 256;

    fn on_the_default(rig: &Rig) -> Session {
        let mut setup = rig.setup();
        setup.output = Output::Device { muted: true };
        setup.preferences.output = Some(INTERFACE.0.to_owned());
        setup.preferences.count_in_bars = 0;
        setup.preferences.buffer_frames = BUFFER_FRAMES;
        let session = Session::create(&rig.song(), setup).unwrap();
        assert_eq!(session.output().id, DEFAULT);
        assert_eq!(session.output_problem(), None);
        session
    }

    fn reconnect(host: &mut Installed, session: &mut Session) {
        host.set_nodes(&[SPEAKERS, INTERFACE]);
        session.core.engine.make_output_retry_due();
    }

    #[test]
    fn a_returning_output_waits_until_the_midi_recording_ends() {
        let mut host = test_host::install(&[SPEAKERS]);
        let rig = Rig::without_project("Anna");
        let mut session = on_the_default(&rig);
        let track = session
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        session.insert_plugin(track, instrument(), None).unwrap();
        session.select_track(Some(track));
        session.record().unwrap();
        let start = session.host_time().saturating_sub(10_000_000);
        test_host::play_a_buffer(start, 0);
        let on = Message::NoteOn {
            key: 60,
            velocity: 90,
        };
        let off = Message::NoteOff {
            key: 60,
            velocity: 0,
        };
        send(&rig, 1, start, on);
        send(&rig, 1, start + 4_000_000, off);

        reconnect(&mut host, &mut session);
        session.tick();
        assert!(session.transport().recording);
        assert_eq!(session.output().id, DEFAULT);

        session.stop();
        assert!(session.tick().devices);
        assert_eq!(session.output().id, INTERFACE.0);
        let notes = session.project().performance(track).notes;
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].key, 60);
    }

    #[test]
    fn a_returning_output_waits_for_the_last_samples_after_stop() {
        let mut host = test_host::install(&[SPEAKERS]);
        let rig = Rig::without_project("Ben");
        let mut session = on_the_default(&rig);
        let track = session
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let mut microphone = session.use_offline_input(1);
        session.arm_track(track, true);
        session.record().unwrap();
        let samples = [0.25; BUFFER_FRAMES as usize];
        let buffer_nanos = (samples.len() as f64 / SAMPLE_RATE * 1e9) as u64;
        let first = session.host_time().saturating_sub(2 * buffer_nanos);
        let last = first + buffer_nanos;
        test_host::play_a_buffer(first, 0);
        test_host::play_a_buffer(last, 0);
        microphone.feed(&samples, first);

        reconnect(&mut host, &mut session);
        session.tick();
        assert!(session.transport().recording);
        assert_eq!(session.output().id, DEFAULT);

        session.stop();
        assert!(!session.transport().recording);
        session.tick();
        assert!(session.has_pending_recording());
        assert_eq!(session.output().id, DEFAULT);

        microphone.feed(&samples, last);
        for () in attempts() {
            let changed = session.tick();
            if !session.has_pending_recording() {
                assert!(changed.devices);
                assert_eq!(session.output().id, INTERFACE.0);
                let project = session.project();
                let clip = project.clips_on(track).next().unwrap();
                let recording = project.recording(clip.source).unwrap();
                assert_eq!(recording.frames, 2 * samples.len() as u64);
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("waited for the recording to finish");
    }
}

/// As Settings does it with each key that somebody types into Recording Delay.
#[test]
fn a_new_recording_delay_leaves_no_hole_in_the_running_take() {
    let (mut rig, track, mut microphone) = singer();
    rig.record().unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    for recording_delay in [9, 96, 960] {
        let preferences = Preferences {
            recording_delay,
            ..rig.preferences().clone()
        };
        rig.set_preferences(preferences).unwrap();
        sing(&mut rig, &mut microphone, BAR_TIME / 4);
    }
    rig.stop();
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("it is complete", |session| {
        !session.recording.is_finishing()
    });
    assert_eq!(rig.project().clips_on(track).count(), 1);
    assert_eq!(rig.notices(), [""; 0]);
}

/// Moss could not play there what it has recorded.
#[cfg(not(target_os = "macos"))]
#[test]
fn audio_is_recorded_only_on_the_mac_yet() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let why = match cfg!(windows) {
        true => "Recording audio is not available on Windows yet.",
        false => "Recording audio is not available on Linux yet.",
    };
    // This asks for no device in a test. If it is not refused, end here: the rest would open one.
    let refused = rig.test_input(true).map_err(|error| error.to_string());
    assert_eq!(refused, Err(why.to_owned()));
    // As in the app, where arming says at once why it will not work.
    rig.core.is_offline = false;
    rig.arm_track(voice.unwrap(), true);
    rig.play_for(BAR_TIME / 4);
    assert_eq!(rig.notices(), [why]);
    let refused = rig.record().map_err(|error| error.to_string());
    assert_eq!(refused, Err(why.to_owned()));
    assert!(!rig.transport().recording && !rig.transport().playing);
    assert!(!rig.song().join("unfinished").exists());
}

#[test]
fn notes_that_the_disk_refuses_are_tried_again() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    let record = |rig: &mut Rig| {
        rig.record().unwrap();
        rig.play_for(BAR_TIME);
        rig.play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 100,
        });
        rig.play_for(BAR_TIME / 4);
        rig.recording.disk_is_full = true;
        rig.stop();
        rig.play_for(3 * BAR_TIME);
    };
    record(&mut rig);
    assert_eq!(rig.project().clips().len(), 0);
    assert_eq!(rig.notices().len(), 1, "{:?}", rig.notices());
    assert!(rig.notices()[0].contains("tries again"));

    rig.recording.disk_is_full = false;
    rig.play_for(BAR_TIME);
    assert_eq!(rig.project().clips_on(track).count(), 1);
    assert_eq!(rig.notices().len(), 2);
    let unfinished = rig.song().join("unfinished");
    assert_eq!(std::fs::read_dir(&unfinished).unwrap().count(), 0);

    // If it does not work until the end, the file is offered the next time.
    record(&mut rig);
    rig.open();
    assert_eq!(rig.project().clips_on(track).count(), 1);
    assert_eq!(rig.interrupted_recordings().len(), 1);
}

#[test]
fn a_file_without_a_place_is_offered() {
    let (mut rig, track, mut microphone) = singer();
    rig.seek(BAR);
    rig.record().unwrap();
    // The output has no device: time goes on, but not the song.
    for _ in 0..30 {
        microphone.feed(&[0.3; 4_800], rig.host_time());
        std::thread::sleep(Duration::from_millis(1));
    }
    rig.core.engine.stop();
    rig.stop();
    microphone.feed(&[0.3; 4_800], rig.host_time());
    rig.until("it is complete", |session| session.recording().is_empty());
    assert_eq!(rig.project().clips().len(), 0);
    let [kept] = rig.interrupted_recordings() else {
        panic!("it is lost: {:?}", rig.notices());
    };
    let kept = kept.clone();
    assert!((kept.seconds - 3.0).abs() < 0.3, "{kept:?}");
    assert!(rig.notices()[0].contains("kept as an interrupted recording"));
    rig.recover_recording(&kept.path).unwrap();
    rig.until("it is recovered", |session| {
        session.project().clips_on(track).count() == 1
    });
    assert_eq!(rig.project().clips().next().unwrap().start, BAR);
}

#[test]
fn a_bad_placement_leaves_one_undo_step_for_the_other_tracks() {
    let mut rig = Rig::new("Anna");
    for (name, from) in [
        ("One", 0),
        ("Two", moss_project_model::MAX_TIME),
        ("Three", 0),
    ] {
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, name, None))
            .unwrap();
        let path = rig.folder().join(format!("{name}.caf"));
        let mut file = moss_media_files::Recorder::create(&path, SAMPLE_RATE, 1).unwrap();
        file.append(&[0.1; 4800]).unwrap();
        file.finish().unwrap();
        let mut facts = Facts::of_lost_file(SAMPLE_RATE, rig.project().bpm());
        facts.track = track;
        facts.from = from;
        facts.segments[0].tick = from as f64;
        let mut take = AudioTake::of_file(&path, facts, 4800, rig.core.store.clone()).unwrap();
        assert!(take.wait(Instant::now() + crate::support::LIMIT));
        rig.recording.finishing.audio.push(take);
    }
    rig.tick();
    assert_eq!(rig.interrupted_recordings().len(), 1);
    assert_eq!(rig.project().clips().len(), 2);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(rig.project().clips().len(), 0);
    assert_eq!(rig.redo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(rig.project().clips().len(), 2);
}

#[test]
fn a_crash_with_no_output_still_offers_each_microphone() {
    let (mut rig, _, _) = singer();
    let second = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Room", None))
        .unwrap();
    let mut stereo = rig.use_offline_input(2);
    rig.set_track_input(
        second,
        InputChannels {
            first: 1,
            stereo: false,
        },
    )
    .unwrap();
    rig.arm_track(second, true);
    rig.record().unwrap();
    // As in a_file_without_a_place_is_offered, the song never moves.
    stereo.feed(&vec![0.1; 2 * 48_000], rig.host_time());
    stereo.disconnect();
    for mut take in std::mem::take(&mut rig.recording.running.audio) {
        assert!(take.wait(Instant::now() + crate::support::LIMIT));
    }
    rig.open();
    assert_eq!(rig.interrupted_recordings().len(), 2);
}

#[test]
fn the_key_and_the_impulse_land_on_the_same_sample() {
    for bars in [0, 1] {
        let mut rig = Rig::new("Anna");
        let (keys, _) = rig.add_instrument("Keys");
        rig.select_track(Some(keys));
        let voice = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        rig.set_preferences(Preferences {
            count_in_bars: bars,
            ..Preferences::default()
        })
        .unwrap();
        add_limiter(&mut rig);
        let latency = Duration::from_millis(23);
        let (input, mut feed) = rig.core.engine.open_offline_input(SAMPLE_RATE, 1, latency);
        let session = &mut *rig;
        session.recording.use_input(&mut session.core, input);
        rig.arm_track(voice, true);
        rig.seek(BAR);
        rig.record().unwrap();
        let start = rig.host_time();
        // The downbeat passes the output limiter 1000 samples after the count-in.
        let downbeat = bars as usize * BAR_FRAMES + 1_000;
        let at = |frame: usize| {
            start + host_time_from_nanos((frame as f64 * 1e9 / SAMPLE_RATE).round() as u64)
        };
        let mut frames = 0;
        while frames < downbeat + 12_000 {
            rig.tick();
            let n = rig.let_pass(TICK).len() / 2;
            let mut samples = vec![0.0; n];
            if (frames..frames + n).contains(&downbeat) {
                samples[downbeat - frames] = 0.75;
                rig.keyboards.inject(MidiEvent {
                    source: 1,
                    host_time: at(downbeat),
                    channel: 0,
                    message: Message::NoteOn {
                        key: 60,
                        velocity: 100,
                    },
                });
            }
            feed.feed(&samples, at(frames) + host_time_from_nanos(23_000_000));
            frames += n;
        }
        rig.stop();
        feed.feed(&[0.; 4800], at(frames) + host_time_from_nanos(23_000_000));
        rig.until("both parts landed", |s| s.recording().is_empty());
        let project = rig.project();
        let note = project.performance(keys).notes[0].start;
        let clip = project.clips_on(voice).next().unwrap();
        assert_eq!((note, clip.start), (BAR, BAR));
        let audio = project.recording(clip.source).unwrap();
        let store = Store::open(rig.song().join("files")).unwrap();
        let file = store.path(&moss_media_files::Hash(audio.file.0)).unwrap();
        let sound = Sound::load(file, SAMPLE_RATE, |_| true).unwrap();
        let impulse = sound
            .samples
            .iter()
            .step_by(2)
            .position(|s| *s == 0.75)
            .unwrap();
        assert_eq!(impulse, downbeat);
        assert_eq!(impulse, audio.beat_zero as usize);
    }
}

#[test]
fn a_full_project_disk_retries_notes_and_audio_in_one_step() {
    let (mut rig, voice, mut mic) = singer();
    let (keys, _) = rig.add_instrument("Keys");
    rig.arm_track(keys, true);
    rig.record().unwrap();
    sing(&mut rig, &mut mic, BAR_TIME);
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 90,
    });
    sing(&mut rig, &mut mic, BAR_TIME / 4);
    rig.recording.disk_is_full = true;
    rig.stop();
    sing(&mut rig, &mut mic, 4 * TICK);
    rig.until("disk refused the edit", |s| s.recording.retry_at.is_some());
    assert_eq!(rig.project().clips().len(), 0);
    assert_eq!(rig.recording().len(), 2);
    rig.recording.disk_is_full = false;
    rig.play_for(BAR_TIME);
    assert_eq!(rig.project().clips_on(voice).count(), 1);
    assert_eq!(rig.project().performance(keys).notes.len(), 1);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(rig.project().clips().len(), 0);
}

/// Notes and a voice are in no project, because its disk is full.
fn refused() -> (Rig, TrackId, TrackId, OfflineInput) {
    let (mut rig, voice, mut mic) = singer();
    let (keys, _) = rig.add_instrument("Keys");
    rig.arm_track(keys, true);
    rig.edit(|e| e.rename_track(voice, "Lead")).unwrap();
    rig.record().unwrap();
    sing(&mut rig, &mut mic, BAR_TIME);
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 90,
    });
    sing(&mut rig, &mut mic, BAR_TIME / 4);
    rig.recording.disk_is_full = true;
    rig.stop();
    sing(&mut rig, &mut mic, 4 * TICK);
    rig.until("disk refused the edit", |s| s.recording.is_refused());
    (rig, voice, keys, mic)
}

#[test]
fn redo_brings_back_a_rename_and_then_a_refused_take() {
    let (mut rig, voice, keys, _mic) = refused();
    let scope = UndoScope::Edits;
    let name = |rig: &Rig| rig.project().track(voice).unwrap().name.clone();
    assert_eq!(rig.undo(scope).unwrap(), "Record");

    // The step before it has to wait. The take could not come back after that one.
    let refused = rig.undo(scope).unwrap_err().to_string();
    assert!(refused.contains("The disk is full"), "{refused}");
    assert_eq!(name(&rig), "Lead");
    assert_eq!(rig.redo(scope).unwrap(), "Record");
    assert_eq!(rig.recording().len(), 2);
    assert_eq!(rig.undo(scope).unwrap(), "Record");

    rig.recording.disk_is_full = false;
    assert_eq!(rig.undo(scope).unwrap(), "Rename Track");
    assert_eq!(name(&rig), "Voice");
    assert_eq!(rig.project().clips().len(), 0);
    assert_eq!(rig.redo(scope).unwrap(), "Rename Track");
    assert_eq!(name(&rig), "Lead");
    assert_eq!(rig.redo(scope).unwrap(), "Record");
    assert_eq!(rig.project().clips_on(voice).count(), 1);
    assert_eq!(rig.project().performance(keys).notes.len(), 1);
}

/// The next Undo after that of a recording. A slow disk makes Moss ask for another try.
fn undo_again(rig: &mut Rig) -> Result<String, EditError> {
    (0..40)
        .map(|_| rig.undo(UndoScope::Edits))
        .find(|undone| !matches!(undone, Err(EditError::Impossible(why)) if *why == STILL_WRITING))
        .expect("the recording is written")
}

/// A voice alone is not tried again, so the second Undo is the last that can say it.
#[test]
fn a_second_undo_leaves_the_step_before_a_refused_voice_alone() {
    let (mut rig, voice, mut mic) = singer();
    let scope = UndoScope::Edits;
    let name = |rig: &Rig| rig.project().track(voice).unwrap().name.clone();
    rig.edit(|e| e.rename_track(voice, "Lead")).unwrap();
    rig.record().unwrap();
    // The first bar is the count-in.
    sing(&mut rig, &mut mic, 2 * BAR_TIME);
    rig.recording.disk_is_full = true;
    rig.stop();
    // The last samples arrive, and nothing has looked at them yet.
    let at = rig.host_time();
    let heard = rig.let_pass(4 * TICK);
    mic.feed(&vec![0.2; heard.len() / 2], at);
    assert_eq!(rig.undo(scope).unwrap(), "Record");

    let refused = undo_again(&mut rig).unwrap_err().to_string();
    assert!(refused.contains("nothing more was undone"), "{refused}");
    assert_eq!(name(&rig), "Lead");
    assert_eq!(rig.interrupted_recordings().len(), 1);
    assert_eq!(rig.undo(scope).unwrap(), "Rename Track");
    assert_eq!(name(&rig), "Voice");
}

/// It is no step, so it neither ends Redo nor comes between the two.
#[test]
fn a_preset_on_trial_leaves_undo_and_redo_of_a_recording_alone() {
    let (mut rig, voice, mut mic) = singer();
    let scope = UndoScope::Edits;
    let name = |rig: &Rig| rig.project().track(voice).unwrap().name.clone();
    let gain = rig.insert_effect(voice, Effect::Gain, None).unwrap();
    let device = FactoryDevice::Fx(Effect::Gain);
    rig.turn_knobs(gain, &[(0, Some(-24.))]).unwrap();
    rig.save_instrument_preset(gain, "Quiet", "", None, false)
        .unwrap();
    let quiet = rig.instrument_presets().named(device, "Quiet").unwrap();
    rig.turn_knobs(gain, &[(0, None)]).unwrap();
    rig.edit(|e| e.rename_track(voice, "Lead")).unwrap();
    rig.record().unwrap();
    sing(&mut rig, &mut mic, 2 * BAR_TIME);
    rig.stop();
    let at = rig.host_time();
    let heard = rig.let_pass(4 * TICK);
    mic.feed(&vec![0.2; heard.len() / 2], at);

    assert_eq!(rig.undo(scope).unwrap(), "Record");
    rig.try_preset(gain, Some(&quiet)).unwrap();
    assert_eq!(undo_again(&mut rig).unwrap(), "Rename Track");
    rig.tick();
    assert_eq!(
        (name(&rig), rig.project().clips().len()),
        ("Voice".into(), 0)
    );
    assert_eq!(rig.slot_tried(), Some(gain));
    assert_eq!(rig.redo(scope).unwrap(), "Rename Track");
    assert_eq!(rig.redo(scope).unwrap(), "Record");
    rig.tick();
    assert_eq!(
        (name(&rig), rig.project().clips().len()),
        ("Lead".into(), 1)
    );
    assert_eq!(rig.knob(gain, 0), Some(-24.));
    rig.keep_tried().unwrap();
    assert_eq!(rig.undo(scope).unwrap(), "Load Preset");
    assert_eq!(rig.undo(scope).unwrap(), "Record");
}

#[test]
fn what_a_full_disk_refuses_can_be_saved_on_another_one() {
    let (mut rig, voice, keys, _mic) = refused();
    // Nothing is being recorded any more, and nobody is told so.
    assert!(!rig.recording.is_recording_audio());
    assert_eq!(rig.recording.main_tracks(), [None, None]);
    let error = rig.record().unwrap_err().to_string();
    assert!(error.contains("The disk is full"), "{error}");

    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    rig.recording.disk_is_full = false;
    rig.play_for(BAR_TIME);
    assert_eq!(rig.project().performance(keys).notes.len(), 1);
    let sung = rig.project().clips_on(voice).next().unwrap().source;
    let file = rig.project().recording(sung).unwrap().file;
    let path = rig
        .core
        .store
        .path(&moss_media_files::Hash(file.0))
        .expect("the copy has the audio");
    assert!(path.starts_with(&copy), "{path:?}");
}

#[test]
fn what_a_full_disk_refuses_and_undo_hides_goes_into_no_other_alternative() {
    for begins in [true, false] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Keys");
        rig.new_alternative("Slow").unwrap();
        rig.select_track(Some(track));
        rig.record().unwrap();
        rig.play_for(BAR_TIME);
        rig.play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 100,
        });
        rig.play_for(BAR_TIME / 4);
        rig.recording.disk_is_full = true;
        rig.stop();
        rig.play_for(3 * BAR_TIME);
        assert!(rig.recording.is_refused());
        // It must go somewhere first.
        assert!(rig.open_alternative(ChangeId::MAIN).is_err());
        assert!(rig.new_alternative("Short").is_err());
        rig.undo(UndoScope::Edits).unwrap();
        rig.recording.disk_is_full = false;
        match begins {
            true => rig.new_alternative("Short").map(drop).unwrap(),
            false => rig.open_alternative(ChangeId::MAIN).unwrap(),
        }
        assert!(!rig.can_redo_recording());
        rig.play_for(BAR_TIME);
        assert!(rig.redo(UndoScope::Edits).is_err());
        assert_eq!(rig.project().clips().len(), 0);
    }
}

#[test]
fn what_a_full_disk_refuses_can_be_undone_without_losing_the_notes() {
    let (mut rig, ..) = refused();
    let told = rig.notices().len();
    rig.undo(UndoScope::Edits).unwrap();
    rig.recording.disk_is_full = false;
    rig.play_for(BAR_TIME);
    assert_eq!(rig.project().clips().len(), 0);
    assert_eq!(rig.notices().len(), told, "{:?}", rig.notices());
    rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().clips().len(), 2);

    // Undone, and then recorded over. Nothing can be written meanwhile.
    let (mut rig, ..) = refused();
    let unfinished = rig.song().join("unfinished");
    let notes = |folder: &Path| {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        files
            .filter(|file| file.path().extension().is_some_and(|it| it == "notes"))
            .count()
    };
    assert_eq!(notes(&unfinished), 1);
    rig.undo(UndoScope::Edits).unwrap();
    rig.recording
        .finishing
        .notes
        .first_mut()
        .unwrap()
        .break_file();
    rig.recording.forget_undone();
    assert_eq!(notes(&unfinished), 0);
    assert_eq!(notes(&unfinished.join("discarded")), 1);
}

#[test]
fn punch_out_keeps_playing_the_notes_until_the_audio_lands() {
    let (mut rig, _, mut mic) = singer();
    let (keys, _) = rig.add_instrument("Keys");
    rig.arm_track(keys, true);
    rig.set_preferences(Preferences {
        metronome_while_recording: false,
        ..Preferences::default()
    })
    .unwrap();
    rig.set_cycle(Some((0, BAR)), true);
    rig.play();
    sing(&mut rig, &mut mic, BAR_TIME / 4);
    rig.record().unwrap();
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 127,
    });
    sing(&mut rig, &mut mic, BAR_TIME / 8);
    rig.play_live(LiveEvent::NoteOff { key: 60 });
    rig.record().unwrap();
    assert!(rig.transport().playing && !rig.transport().recording);
    // Hold the last input buffer back across a jump.
    let rest = rig.play_for(BAR_TIME * 3 / 4);
    assert!(peak(&rest[rest.len() - 10_000..]) < 1e-3);
    assert!(peak(&rig.play_for(BAR_TIME / 4)) > 0.01);
    assert_eq!(rig.project().clips().len(), 0);
    assert_eq!(rig.recording().len(), 2);
    rig.undo(UndoScope::Edits).unwrap();
    let muted = rig.play_for(BAR_TIME);
    assert!(peak(&muted[muted.len() / 2..]) < 1e-3);
    rig.redo(UndoScope::Edits).unwrap();
    assert!(peak(&rig.play_for(BAR_TIME)) > 0.01);
    sing(&mut rig, &mut mic, 3 * TICK);
    rig.until("the project takes over", |s| s.recording().is_empty());
    assert!(rig.recording.unsaved.is_empty());
    assert_eq!(rig.project().clips().len(), 2);
}

#[test]
fn muting_a_call_leaves_recording_monitoring_and_the_input_test_alone() {
    let (mut rig, track, mut microphone) = singer();
    rig.use_server(&TestServer::start());
    rig.share().unwrap();
    rig.until("ready", |s| s.call().status == crate::CallStatus::Ready);
    rig.test_input(true).unwrap();
    rig.set_monitoring(track, true).unwrap();
    rig.record().unwrap();
    rig.set_microphone(true).unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    rig.set_microphone(false).unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    rig.stop();
    sing(&mut rig, &mut microphone, Duration::from_millis(50));
    rig.until("recorded", |s| !s.recording.is_finishing());
    assert_eq!(rig.project().clips_on(track).count(), 1);
    rig.disarm_tracks();
    assert!(rig.track_state(track).monitoring);
    rig.set_monitoring(track, false).unwrap();
    assert!(rig.recording.is_testing);
    rig.test_input(false).unwrap();
    assert!(!rig.recording.needs_input(&rig.core));
}

#[test]
fn a_new_sample_rate_restarts_only_the_call_input() {
    let mut rig = Rig::new("Anna");
    rig.use_server(&TestServer::start());
    rig.share().unwrap();
    rig.until("ready", |s| s.call().status == crate::CallStatus::Ready);
    assert!(rig.recording.input.is_none());
    let mut old = rig.use_offline_input(2);
    rig.set_microphone(true).unwrap();
    old.disconnect();
    rig.tick();
    let session = &mut *rig;
    let (input, _feed) = session
        .core
        .engine
        .open_offline_input(44_100., 2, Duration::ZERO);
    session.recording.use_input(&mut session.core, input);
    rig.tick();
    assert!(rig.call().microphone);
    assert!(rig.recording.take_voice().is_none());
    let mut preferences = rig.preferences().clone();
    let second = InputChannels {
        first: 1,
        stereo: false,
    };
    preferences.call_input = Some(second);
    rig.set_preferences(preferences).unwrap();
    rig.tick();
    assert_eq!(rig.recording.talks_on(), Some(second));
}

/// The file is a moment behind what is heard: at the beginning, and when the cycle jumps.
#[test]
fn a_pass_counts_before_its_first_sound_is_in_the_file() {
    let (mut rig, _, mut microphone) = singer();
    rig.set_cycle(Some((0, BAR)), true);
    rig.core.preferences.count_in_bars = 0;
    rig.record().unwrap();
    rig.tick();
    assert_eq!(rig.recording()[0].passes, [(0, 0)]);
    sing(&mut rig, &mut microphone, BAR_TIME * 3 / 4);
    rig.until("something is in the file", |rig| {
        rig.recording()[0].frames > 0
    });
    let take = &rig.recording.running.audio[0];
    let next = Heard {
        tick: BEAT as f64,
        pass: take.facts.first_pass + 1,
        playing: true,
        ..Heard::default()
    };
    let preview = preview_of_audio(take, Some(next));
    assert_eq!(preview.passes, [(0, BAR), (0, BEAT)]);
}

/// The finished recording makes none of it, see `a_dropout_in_a_pass_makes_no_takes`.
#[test]
fn a_dropout_in_a_pass_is_not_shown_as_a_take() {
    let (mut rig, track, mut microphone) = singer();
    rig.core.preferences.count_in_bars = 0;
    rig.record().unwrap();
    sing(&mut rig, &mut microphone, BAR_TIME);
    rig.until("half of it is in the file", |rig| {
        let peaks = rig.recording()[0].peaks.as_ref();
        peaks.is_some_and(|peaks| peaks.frames() > BAR_FRAMES / 2)
    });
    let heard = rig.core.engine.heard_at(rig.host_time());
    let take = &mut rig.recording.running.audio[0];
    let first = *take.facts.segments.last().unwrap();
    // From here on, everything is heard 30 ms later.
    let frame = first.frame + BAR_FRAMES as u64 / 4;
    take.facts.segments.push(moss_audio_engine::Segment {
        frame,
        tick: first.tick_at(frame) - 1_440.0 * first.ticks_per_frame,
        ..first
    });
    let preview = preview_of_audio(take, heard);
    let [before, after] = preview.passes[..] else {
        panic!("{:?}", preview.passes);
    };
    assert!(
        before.0 < before.1 && before.1 == after.0,
        "{before:?}, {after:?}"
    );
    let mode = OverlappingAudio::TakeFolder;
    let numbers = (rig.core.editor).take_numbers(track, &preview.passes, mode, None);
    assert_eq!(numbers, [None, None]);
}
