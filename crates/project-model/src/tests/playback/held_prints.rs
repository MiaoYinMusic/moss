//! Prints behind which Freeze of a Reverb or a Delay holds a sound: the song then plays on for up
//! to 30 s, so all of that belongs to them.

use crate::tests::*;
use crate::{
    Automated, Bpm, BuiltIn, NewPrint, PassageSound, PrintJob, PrintUntil, SlotId, TimeSignature,
};

/// Of a region of audio that is one bar long, at 120 BPM.
const BAR_FRAMES: u64 = 96_000;
const SECOND: Ticks = BAR / 2;
/// The effects and their Freeze.
const HOLDS: [(u16, &str, u16); 2] = [(3, "Reverb", 20), (4, "Delay", 22)];
const WET: u16 = 11;

fn built_in(e: &mut Editor, track: TrackId, effect: u16, name: &str) -> SlotId {
    let name = name.to_owned();
    e.add_slot(track, Device::BuiltIn(BuiltIn { effect, name }), None, None)
        .unwrap()
}

fn gate(e: &mut Editor, track: TrackId) -> SlotId {
    e.add_slot(track, plugin("Gate", false), None, None)
        .unwrap()
}

fn one_bar_of_audio(e: &mut Editor, file: u8) -> TrackId {
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(file), 0, 0, "").unwrap();
    e.trim_right(&[(clip, BAR)]).unwrap();
    track
}

fn jobs(e: &Editor) -> Vec<PrintJob> {
    e.project()
        .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
}

fn publish(e: &mut Editor, job: &PrintJob, file: u8, frames: u64) {
    e.publish_print(&NewPrint {
        job: job.clone(),
        file: hash(file),
        gain: 1.,
        bpm: Bpm::default(),
        frames,
    })
    .unwrap();
}

/// What the file of a job has in it, and what 0.2.13 finds it by.
fn of_job(e: &Editor, track: TrackId) -> ([u8; 32], [u8; 32]) {
    let job = jobs(e).into_iter().find(|job| job.passage.track == track);
    let job = job.unwrap();
    (job.recipe, job.key.recipe)
}

fn draw(e: &mut Editor, of: Automated, points: &[(Ticks, f64)]) {
    e.delete_automation(&[of]).unwrap();
    e.add_points(of, points).unwrap();
}

/// On from the middle of the first bar.
fn freeze(e: &mut Editor, slot: SlotId, knob: u16, is_on: bool) {
    let to = f64::from(u8::from(is_on));
    let half = BAR / 2;
    draw(e, Automated::Knob(slot, knob), &[(0, 0.), (half, to)]);
}

/// After `change`, the print of `track` is another one only if `counts`. 0.2.13 finds both.
fn compare(
    e: &mut Editor,
    track: TrackId,
    counts: bool,
    what: &str,
    change: impl FnOnce(&mut Editor),
) {
    let before = of_job(e, track);
    change(e);
    let after = of_job(e, track);
    assert_eq!(after.0 != before.0, counts, "{what}");
    assert_eq!(after.1, before.1, "{what}");
}

#[test]
fn a_side_chain_print_knows_the_clock_until_its_tail_ends() {
    let end = BAR + BEAT / 10 + 30 * SECOND;
    for steered in [true, false] {
        for at in [BAR, BAR + 1, BAR + 20 * SECOND, end - 1, end, end + BEAT] {
            for signature in [false, true] {
                let mut e = editor(0);
                let track = one_bar_of_audio(&mut e, 1);
                let slot = gate(&mut e, track);
                if steered {
                    let key = e.audio_track();
                    e.set_side_chain(&[slot], Some(key)).unwrap();
                }
                let what = format!("steered {steered}, tick {at}, signature {signature}");
                compare(&mut e, track, steered && at < end, &what, |e| {
                    if signature {
                        e.set_signature(at, TimeSignature::new(3, 4)).unwrap();
                    } else {
                        e.add_tempo_point(at, Bpm::new(90.)).unwrap();
                    }
                });
            }
        }
    }
}

#[test]
fn a_tempo_after_the_tail_does_not_move_the_end_of_a_side_chain_print() {
    let mut e = editor(0);
    e.set_bpm(Bpm::new(145.).unwrap()).unwrap();
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let end = BAR + 80;
    e.trim_right(&[(clip, end)]).unwrap();
    let slot = gate(&mut e, track);
    let key = e.audio_track();
    e.set_side_chain(&[slot], Some(key)).unwrap();

    let job = jobs(&e).remove(0);
    assert_eq!(job.passage.end, end);
    let until = |e: &Editor| e.project().print_until(&job.passage, &job.segment, None);
    let before = until(&e);
    e.add_tempo_point(before.clock + BEAT, Bpm::new(90.))
        .unwrap();
    assert_eq!(until(&e), before);
    assert_eq!(jobs(&e)[0].recipe, job.recipe);
}

#[test]
fn a_curve_twenty_seconds_behind_the_end_counts_only_during_a_hold() {
    for (effect, name, knob) in HOLDS {
        for is_on in [false, true] {
            let mut e = editor(0);
            let track = one_bar_of_audio(&mut e, 1);
            let slot = built_in(&mut e, track, effect, name);
            gate(&mut e, track);
            let wet = Automated::Knob(slot, WET);
            draw(&mut e, wet, &[(0, 0.5)]);
            freeze(&mut e, slot, knob, is_on);
            for (seconds, is_near) in [(1, true), (20, true), (31, false)] {
                let what = format!("{name} {is_on}, {seconds} s");
                let at = BAR + seconds * SECOND;
                draw(&mut e, wet, &[(0, 0.5), (at, 0.5)]);
                compare(&mut e, track, is_on && is_near, &what, |e| {
                    e.add_points(wet, &[(at + BEAT, 0.9)]).unwrap();
                });
            }
        }
    }
}

/// Her file rings for three bars behind the region, so the 30 s begin there.
#[test]
fn a_hold_behind_the_file_of_somebody_else_counts_from_the_end_of_that_file() {
    for (effect, name, knob) in HOLDS {
        for is_on in [false, true] {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = one_bar_of_audio(anna, 1);
            gate(anna, track);
            let slot = built_in(anna, track, effect, name);
            band.sync_all();
            gate(&mut band.editors[1], track);
            band.sync_all();
            let anna = &mut band.editors[0];
            freeze(anna, slot, knob, is_on);
            let wet = Automated::Knob(slot, WET);
            draw(anna, wet, &[(0, 0.5)]);
            let first = jobs(anna).remove(0);
            publish(anna, &first, 2, 4 * BAR_FRAMES);
            band.sync_all();
            // An effect of Moss belongs to the plug-in behind it.
            let ben = &mut band.editors[1];
            let segments = ben.project().segments(track);
            assert_eq!(segments[1].through[segments[1].before..][0], slot);
            for (seconds, is_near) in [(20, true), (35, true), (38, false)] {
                let what = format!("{name} {is_on}, {seconds} s");
                let at = BAR + seconds * SECOND;
                draw(ben, wet, &[(0, 0.5), (at, 0.5)]);
                compare(ben, track, is_on && is_near, &what, |e| {
                    e.add_points(wet, &[(at + BEAT, 0.9)]).unwrap();
                });
            }
        }
    }
}

/// The Gate on the bass hears the kick through a bus that has the Reverb or the Delay.
#[test]
fn a_hold_on_the_strip_that_steers_counts_like_one_of_its_own() {
    for (effect, name, knob) in HOLDS {
        for is_on in [false, true] {
            let mut e = editor(0);
            let kick = one_bar_of_audio(&mut e, 1);
            let bus = e.add_track(TrackKind::Bus, "", None).unwrap();
            e.set_output(&[kick], bus).unwrap();
            let slot = built_in(&mut e, bus, effect, name);
            let bass = one_bar_of_audio(&mut e, 2);
            let eq = built_in(&mut e, bass, 1, "EQ");
            let gate = gate(&mut e, bass);
            e.set_side_chain(&[gate], Some(bus)).unwrap();
            freeze(&mut e, slot, knob, is_on);
            let at = BAR + 20 * SECOND;
            for (of, from, to) in [
                (Automated::Knob(slot, WET), 0.5, 0.9),
                (Automated::Volume(kick), -12., -3.),
                (Automated::Knob(eq, 201), 0.5, 0.9),
            ] {
                draw(&mut e, of, &[(0, from), (at, from)]);
                compare(&mut e, bass, is_on, &format!("{name} {of:?}"), |e| {
                    e.add_points(of, &[(at + BEAT, to)]).unwrap();
                });
            }
            compare(&mut e, bass, is_on, "a region of the kick", |e| {
                e.add_recording(kick, two_bars(3), at, 0, "").unwrap();
            });
        }
    }
}

#[test]
fn during_a_hold_the_clock_and_the_side_chain_go_on() {
    for (effect, name, knob) in HOLDS {
        for (is_on, is_steered) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut e = editor(0);
            let track = one_bar_of_audio(&mut e, 1);
            let slot = built_in(&mut e, track, effect, name);
            let gate = gate(&mut e, track);
            let keys = e.add_track(TrackKind::Instrument, "", None).unwrap();
            let synth = Device::Instrument {
                number: 0,
                name: "Synth".into(),
            };
            e.add_slot(keys, synth, None, None).unwrap();
            e.chords(keys, 0, BAR);
            if is_steered {
                e.set_side_chain(&[gate], Some(keys)).unwrap();
            }
            freeze(&mut e, slot, knob, is_on);
            let what = format!("{name}, held {is_on}, steered {is_steered}");
            for (seconds, is_near) in [(10, true), (32, false)] {
                let at = BAR + seconds * SECOND;
                let counts = is_on && is_near;
                let note = format!("{what}: a note after {seconds} s");
                compare(&mut e, track, counts && is_steered, &note, |e| {
                    e.chords(keys, at, BAR);
                });
                let bar = format!("{what}: a signature after {seconds} s");
                compare(&mut e, track, (is_on || is_steered) && is_near, &bar, |e| {
                    e.set_signature(at, TimeSignature::new(3, 4)).unwrap();
                });
            }
            // The later one first, because it does not change how long 30 s are.
            for (seconds, is_near) in [(32, false), (10, true)] {
                let at = BAR + seconds * SECOND;
                let tempo = format!("{what}: a tempo after {seconds} s");
                compare(
                    &mut e,
                    track,
                    (is_on || is_steered) && is_near,
                    &tempo,
                    |e| {
                        let points = [(0, 120.), (at, 90.)];
                        e.add_points(Automated::Tempo, &points).unwrap();
                    },
                );
            }
        }
    }
}

#[test]
fn the_blocker_comes_from_the_side_chain_range_used_by_the_recipe() {
    let mut e = editor(0);
    let bass = one_bar_of_audio(&mut e, 1);
    let mut keys = [e.audio_track(), e.audio_track()];
    keys.sort_unstable();
    let [late, early] = keys;
    e.add_recording(late, two_bars(2), 2 * BAR, 0, "").unwrap();
    e.add_recording(early, two_bars(3), 0, 0, "").unwrap();
    gate(&mut e, late);
    gate(&mut e, early);
    let reverb = built_in(&mut e, bass, 3, "Reverb");
    let first = gate(&mut e, bass);
    let second = gate(&mut e, bass);
    e.set_side_chain(&[first], Some(late)).unwrap();
    e.set_side_chain(&[second], Some(early)).unwrap();
    freeze(&mut e, reverb, 20, true);

    let blocker = |e: &Editor| {
        let mut blockers = [(bass, None)].into();
        e.project().print_jobs_with_blockers(
            e.me(),
            |_| true,
            |_| true,
            |_, _| false,
            &mut blockers,
        );
        blockers[&bass]
    };
    assert_eq!(blocker(&e), Some(early));

    let job = jobs(&e)
        .into_iter()
        .find(|job| job.passage.track == early)
        .unwrap();
    publish(&mut e, &job, 4, 2 * BAR_FRAMES);
    assert_eq!(blocker(&e), Some(late));

    freeze(&mut e, reverb, 20, false);
    assert_eq!(blocker(&e), None);
    assert!(jobs(&e).iter().any(|job| job.passage.track == bass));
}

#[test]
fn a_hold_that_is_over_before_the_end_does_not_let_the_song_go_on() {
    for (effect, name, knob) in HOLDS {
        let mut e = editor(0);
        let track = one_bar_of_audio(&mut e, 1);
        let slot = built_in(&mut e, track, effect, name);
        gate(&mut e, track);
        let until = |e: &Editor| {
            let p = e.project();
            p.print_until(&p.passages(track)[0], &p.segments(track)[0], None)
        };
        let of = Automated::Knob(slot, knob);
        draw(&mut e, of, &[(0, 1.), (BAR - 2, 1.), (BAR - 1, 0.)]);
        let range = BAR + BEAT / 10;
        let dies_away = PrintUntil {
            begins: BAR,
            range,
            until: range,
            clock: BAR,
        };
        assert_eq!(until(&e), dies_away, "{name}");
        freeze(&mut e, slot, knob, true);
        let end = range + 30 * SECOND;
        let held = PrintUntil {
            begins: end,
            range,
            until: end,
            clock: end,
        };
        assert_eq!(until(&e), held, "{name}");
        e.bypass_slot(slot, true).unwrap();
        assert_eq!(until(&e), dies_away, "{name}");
    }
}

/// Ben's plug-in is behind one of Moss that sounds different since 0.2.13.
#[test]
fn a_file_of_0_2_13_is_older_until_its_owner_makes_a_new_one() {
    let effects = [
        (2, "Compressor"),
        (3, "Reverb"),
        (4, "Delay"),
        (5, "Limiter"),
        (6, "Gate"),
    ];
    let effects = effects.map(|(effect, name)| {
        let name = name.to_owned();
        Device::BuiltIn(BuiltIn { effect, name })
    });
    let instruments = [(1, "Drums"), (2, "Sampler")].map(|(number, name)| {
        let name = name.to_owned();
        Device::Instrument { number, name }
    });
    for device in effects.into_iter().chain(instruments) {
        let name = device.name().to_owned();
        let mut e = editor(0);
        let track = if device.is_instrument() {
            let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
            e.chords(track, 0, BAR);
            track
        } else {
            one_bar_of_audio(&mut e, 1)
        };
        e.add_slot(track, device, None, None).unwrap();
        gate(&mut e, track);
        let [job] = &jobs(&e)[..] else {
            panic!("one job behind {name}")
        };
        let is_live = matches!(job.passage.sound, PassageSound::Live { .. });
        assert_eq!(is_live, ["Drums", "Sampler"].contains(&&*name));
        let old = e.project().print_of_0_2_13(job);
        assert_eq!(old.key.recipe, job.key.recipe, "{name}");
        publish(&mut e, &old, 1, BAR_FRAMES);
        let heard = |e: &Editor| {
            let p = e.project();
            let (passage, segment) = (&p.passages(track)[0], &p.segments(track)[0]);
            let is_exact = p.exact_print(passage, segment).is_some();
            let older = p.older_print(passage, segment, |_| false, |_| true);
            (is_exact, older.map(|parts| parts[0].file))
        };
        assert_eq!(heard(&e), (false, Some(hash(1))), "{name}");
        let [job] = &jobs(&e)[..] else {
            panic!("one new file behind {name}")
        };
        publish(&mut e, &job.clone(), 2, BAR_FRAMES);
        assert_eq!(heard(&e), (true, Some(hash(2))), "{name}");
        assert!(jobs(&e).is_empty(), "{name}");
    }
}

/// The kick steers Ben's plug-in, and its file is from 0.2.13. Then Anna gets a new Moss, which makes
/// that one again, while Ben is away. He has an old Moss or a new one.
#[test]
fn an_older_print_stands_in_although_the_strip_that_steers_it_has_a_new_one() {
    for (is_live, is_from_old_moss) in [(false, false), (false, true), (true, false), (true, true)]
    {
        let what = format!("live {is_live}, from an old Moss {is_from_old_moss}");
        let mut e = editor(0);
        let kick = one_bar_of_audio(&mut e, 1);
        built_in(&mut e, kick, 2, "Compressor");
        gate(&mut e, kick);
        let bass = if is_live {
            let bass = e.add_track(TrackKind::Instrument, "", None).unwrap();
            let (number, name) = (0, "Synth".to_owned());
            e.add_slot(bass, Device::Instrument { number, name }, None, None)
                .unwrap();
            e.chords(bass, 0, BAR);
            bass
        } else {
            one_bar_of_audio(&mut e, 2)
        };
        // It does not listen. An old Moss has the kick in its recipe all the same.
        let eq = built_in(&mut e, bass, 1, "EQ");
        let steered = gate(&mut e, bass);
        e.set_side_chain(&[eq, steered], Some(kick)).unwrap();
        let kick_now = jobs(&e).remove(0);
        assert_eq!(kick_now.passage.track, kick);
        let old = e.project().print_of_0_2_13(&kick_now);
        publish(&mut e, &old, 1, BAR_FRAMES);
        let not_the_kick = |device: &Device| device.name() != "Compressor";
        let p = e.project();
        let mut job = p.print_jobs(e.me(), not_the_kick, |_| true, |_, _| false);
        let mut job = job.remove(0);
        assert_eq!(job.passage.track, bass);
        if is_from_old_moss {
            job = p.print_of_0_2_13(&job);
        }
        publish(&mut e, &job, 2, BAR_FRAMES);
        let heard = |e: &Editor| {
            let p = e.project();
            let (passage, segment) = (&p.passages(bass)[0], &p.segments(bass)[0]);
            assert!(p.exact_print(passage, segment).is_none(), "{what}");
            let older = p.older_print(passage, segment, |_| true, |_| true);
            older.map(|parts| parts[0].file)
        };
        assert_eq!(heard(&e), Some(hash(2)), "{what}");
        publish(&mut e, &kick_now, 3, BAR_FRAMES);
        assert_eq!(heard(&e), Some(hash(2)), "{what}, a new kick");
    }
}

/// Anna's Gate and her EQ are in one file. Ben has no Gate, but his Moss would play the EQ as it is
/// set now. So an older file may stand in only if the EQ in it is set like that. Its hash also says
/// what is heard in front of it and behind the end, but that must not hide this.
#[test]
fn whoever_has_only_the_last_effect_still_hears_an_older_print() {
    for (what, compressor, is_moving) in [
        ("nothing", false, false),
        ("a new sound in front", true, false),
        ("a curve behind the end", false, true),
    ] {
        let mut e = editor(0);
        let track = e.audio_track();
        let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
        e.trim_right(&[(clip, BAR)]).unwrap();
        if compressor {
            built_in(&mut e, track, 2, "Compressor");
        }
        gate(&mut e, track);
        let last = e
            .add_slot(track, plugin("Echo", false), None, None)
            .unwrap();
        if is_moving {
            let of = Automated::Parameter(last, 1);
            let points = [(0, 0.5), (BAR + BEAT / 40, 0.5), (BAR + BEAT / 20, 0.9)];
            draw(&mut e, of, &points);
        }
        let job = jobs(&e).remove(0);
        publish(&mut e, &job, 1, BAR_FRAMES + 2_400);
        e.trim_right(&[(clip, BAR - BEAT)]).unwrap();
        let stands_in = |e: &Editor| {
            let p = e.project();
            let (passage, segment) = (&p.passages(track)[0], &p.segments(track)[0]);
            assert!(p.exact_print(passage, segment).is_none());
            let parts = p.older_print(passage, segment, |slot| slot == last, |_| true);
            parts.is_some()
        };
        assert!(stands_in(&e), "{what}");
        e.set_slot_state(last, hash(9)).unwrap();
        assert!(!stands_in(&e), "{what}");
    }
}
