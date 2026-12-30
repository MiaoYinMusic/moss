//! Curves that move behind the end of a region, where a print still follows the song.

use crate::tests::*;
use crate::{
    Automated, Bend, Bpm, BuiltIn, ClipTarget, Loop, NewPrint, PassageSound, PrintId, PrintJob,
    PrintRecipe, SlotId,
};

const BAR_FRAMES: u64 = 96_000;
const LEVEL_KNOBS: [u16; 4] = [2014, 2103, 2014, 4000];

fn instrument(e: &mut Editor, number: u16) -> (TrackId, SlotId) {
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let name = ["Synth", "Drums", "Sampler", "Wave Synth"][usize::from(number)].into();
    let slot = e
        .add_slot(track, Device::Instrument { number, name }, None, None)
        .unwrap();
    (track, slot)
}

fn equalizer(e: &mut Editor, track: TrackId) -> SlotId {
    let eq = Device::BuiltIn(BuiltIn {
        effect: 1,
        name: "Channel EQ".into(),
    });
    e.add_slot(track, eq, None, None).unwrap()
}

fn one_bar_of_audio(e: &mut Editor) -> TrackId {
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.trim_right(&[(clip, BAR)]).unwrap();
    track
}

fn effect(e: &mut Editor, track: TrackId) -> SlotId {
    e.add_slot(track, plugin("Gate", false), None, None)
        .unwrap()
}

fn recipe(e: &Editor, track: TrackId, segment: usize) -> PrintRecipe {
    let p = e.project();
    p.print_recipe(&p.passages(track)[0], &p.segments(track)[segment])
        .unwrap()
}

fn jobs(e: &Editor) -> Vec<PrintJob> {
    e.project()
        .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
}

fn publish(e: &mut Editor, job: &PrintJob, file: u8, frames: u64) -> PrintId {
    e.publish_print(&NewPrint {
        job: job.clone(),
        file: hash(file),
        gain: 1.,
        bpm: Bpm::default(),
        frames,
    })
    .unwrap()
}

/// Level up to a moment behind the end of the first bar. A point right at the end would change the
/// recipe of every version.
fn moving_behind(value: f64) -> [(Ticks, f64); 3] {
    [(0, 0.5), (BAR + BEAT / 40, 0.5), (BAR + BEAT / 20, value)]
}

fn draw(e: &mut Editor, of: Automated, points: &[(Ticks, f64)]) {
    e.delete_automation(&[of]).unwrap();
    e.add_points(of, points).unwrap();
}

fn just_inside_and_outside(e: &mut Editor, track: TrackId, of: Automated, moment: Ticks) {
    let (low, high) = match of {
        Automated::Volume(_) => (-12., -3.),
        _ => (0., 1.),
    };
    draw(e, of, &[(0, low), (BAR, low)]);
    let level = recipe(e, track, 0);
    draw(
        e,
        of,
        &[(0, low), (BAR + moment - 2, low), (BAR + moment - 1, high)],
    );
    assert_ne!(recipe(e, track, 0), level, "{of:?}");
    for first in [BAR + moment, BAR + moment + 1] {
        // At the end of the stretch it is still at the value it has at the end of the region.
        draw(e, of, &[(0, low), (first, low), (first + 1, high)]);
        assert_eq!(recipe(e, track, 0), level, "{of:?}");
    }
    // The effects die away with the value from where the stretch ends.
    for (jump, counts) in [(BAR + moment, true), (BAR + moment + 1, false)] {
        e.delete_automation(&[of]).unwrap();
        let points = [(0, low), (jump, low), (jump, high)].map(|(at, to)| (at, to, Bend::STRAIGHT));
        e.add_course(of, &points).unwrap();
        assert_eq!(recipe(e, track, 0) != level, counts, "{of:?}");
    }
}

/// `source` makes a region of one bar and says what has a curve there.
fn counts_behind_the_end(source: impl Fn(&mut Editor) -> (TrackId, Automated)) {
    // A print without a side chain keeps the tempo of its region behind the end.
    for (bpm, moment_of_the_song) in [(60., BEAT / 20), (120., BEAT / 10), (240., BEAT / 5)] {
        for is_steered in [false, true] {
            let mut e = editor(0);
            let (track, of) = source(&mut e);
            let gate = effect(&mut e, track);
            if is_steered {
                let (kick, _) = instrument(&mut e, 0);
                e.chords(kick, 0, BAR);
                e.set_side_chain(&[gate], Some(kick)).unwrap();
            }
            e.add_points(Automated::Tempo, &[(BAR, bpm)]).unwrap();
            let moment = match is_steered {
                true => moment_of_the_song,
                false => BEAT / 10,
            };
            just_inside_and_outside(&mut e, track, of, moment);
        }
    }
}

fn counts_for_the_instrument(number: u16) {
    counts_behind_the_end(|e| {
        let (track, slot) = instrument(e, number);
        e.chords(track, 0, BAR);
        (
            track,
            Automated::Knob(slot, LEVEL_KNOBS[usize::from(number)]),
        )
    });
}

#[test]
fn a_curve_right_behind_the_end_counts_for_the_synth() {
    counts_for_the_instrument(0);
}

#[test]
fn a_curve_right_behind_the_end_counts_for_the_drums() {
    counts_for_the_instrument(1);
}

#[test]
fn a_curve_right_behind_the_end_counts_for_the_sampler() {
    counts_for_the_instrument(2);
}

#[test]
fn a_curve_right_behind_the_end_counts_for_the_wave_synth() {
    counts_for_the_instrument(3);
}

#[test]
fn a_curve_right_behind_the_end_counts_for_an_effect_on_audio() {
    counts_behind_the_end(|e| {
        let track = one_bar_of_audio(e);
        (track, Automated::Knob(equalizer(e, track), 201))
    });
}

#[test]
fn a_curve_right_behind_the_end_counts_on_the_strip_that_steers() {
    for number in 0..=3 {
        for (bpm, moment) in [(60., BEAT / 20), (120., BEAT / 10), (240., BEAT / 5)] {
            let mut e = editor(0);
            let (lead, _) = instrument(&mut e, 0);
            let (kick, slot) = instrument(&mut e, number);
            e.chords(lead, 0, BAR);
            e.chords(kick, 0, BAR);
            let gate = effect(&mut e, lead);
            let bus = e.add_track(TrackKind::Bus, "", None).unwrap();
            e.set_output(&[kick], bus).unwrap();
            e.set_side_chain(&[gate], Some(bus)).unwrap();
            e.add_points(Automated::Tempo, &[(BAR, bpm)]).unwrap();
            for of in [
                Automated::Knob(slot, LEVEL_KNOBS[usize::from(number)]),
                Automated::Volume(kick),
                Automated::Mute(kick),
            ] {
                just_inside_and_outside(&mut e, lead, of, moment);
            }
        }
    }
}

#[test]
fn a_curve_counts_however_it_moves_right_behind_the_end() {
    let mut e = editor(0);
    let (track, slot) = instrument(&mut e, 0);
    e.chords(track, 0, BAR);
    effect(&mut e, track);
    let of = Automated::Knob(slot, LEVEL_KNOBS[0]);
    let middle = BAR + BEAT / 20;
    let bend = Bend::new(0.6).unwrap();

    for points in [
        vec![
            (BAR - 8, 0.25, Bend::STRAIGHT),
            (middle, 0.75, Bend::STRAIGHT),
        ],
        vec![(BAR, 0.25, bend), (middle, 0.75, Bend::STRAIGHT)],
        vec![
            (BAR, 0.25, Bend::STRAIGHT),
            (middle, 0.25, Bend::STRAIGHT),
            (middle, 0.75, Bend::STRAIGHT),
        ],
        vec![
            (BAR, 0.25, Bend::STRAIGHT),
            (middle, 0.75, Bend::STRAIGHT),
            (middle + 1, 0.25, Bend::STRAIGHT),
        ],
    ] {
        e.delete_automation(&[of]).unwrap();
        e.add_course(of, &points).unwrap();
        let moving = recipe(&e, track, 0);
        let p = e.project();
        let heard = p.heard_curve(of).unwrap();
        let mut before = heard.cut(0, BAR);
        before.last_mut().unwrap().2 = Bend::STRAIGHT;
        e.delete_automation(&[of]).unwrap();
        e.add_course(of, &before).unwrap();
        assert_ne!(moving, recipe(&e, track, 0), "{points:?}");
    }

    // The song with points in the tail has the same recipe as the song without them.
    draw(&mut e, of, &[(0, 0.25), (BAR, 0.25)]);
    let level = recipe(&e, track, 0);
    for value in [0.25, 0.5, 0.75] {
        draw(
            &mut e,
            of,
            &[
                (0, 0.25),
                (middle, 0.25),
                (BAR + BEAT / 10, 0.25),
                (BAR + BEAT / 10 + 2, value),
            ],
        );
        assert_eq!(recipe(&e, track, 0), level);
    }

    let (kick, _) = instrument(&mut e, 0);
    e.chords(kick, 0, BAR);
    let gate = e.project().segments(track)[0]
        .through
        .last()
        .copied()
        .unwrap();
    e.set_side_chain(&[gate], Some(kick)).unwrap();
    let mute = Automated::Mute(kick);
    draw(&mut e, mute, &[(0, 0.)]);
    let level = recipe(&e, track, 0);
    draw(&mut e, mute, &[(0, 0.), (middle, 1.), (middle + 1, 0.)]);
    assert_ne!(recipe(&e, track, 0), level);
}

#[test]
fn copies_loop_passes_and_aliases_find_their_own_prints_in_either_order() {
    for reverse in [false, true] {
        // A first region with the next one against it and a last region. The same for loop
        // passes and for an alias. In each pair only the curves in the tails differ.
        for placement in ["copy", "loop", "alias"] {
            let mut e = editor(0);
            let (track, slot) = instrument(&mut e, 0);
            let clip = e.chords(track, 0, BAR);
            let second = if placement == "alias" { 3 * BAR } else { BAR };
            if placement == "loop" {
                e.loop_clips(&[clip], Loop::Until(2 * BAR)).unwrap();
            } else {
                let target = ClipTarget {
                    clip,
                    track,
                    start: second,
                };
                e.copy_clips(&[target], placement == "alias").unwrap();
            }
            effect(&mut e, track);
            // Keep both passages level inside their edges, even when the two touch.
            let of = Automated::Knob(slot, LEVEL_KNOBS[0]);
            draw(
                &mut e,
                of,
                &[
                    (0, 0.5),
                    (second + BAR + BEAT / 40, 0.5),
                    (second + BAR + BEAT / 20, 0.9),
                ],
            );
            let todo = jobs(&e);
            let [first, last] = &todo[..] else {
                panic!("{placement}: {todo:?}")
            };
            assert_eq!([first.passage.start, last.passage.start], [0, second]);
            assert_ne!(first.recipe, last.recipe);
            assert_eq!(first.key.recipe, last.key.recipe);
            let mut order = [(first, 1), (last, 2)];
            if reverse {
                order.reverse();
            }
            let [(one, one_file), (other, other_file)] = order;
            publish(&mut e, one, one_file, BAR_FRAMES + 2_400);
            let left = jobs(&e);
            assert_eq!(left.len(), 1, "{placement}");
            assert_eq!(left[0].recipe, other.recipe, "{placement}");
            publish(&mut e, other, other_file, BAR_FRAMES + 2_400);
            assert!(jobs(&e).is_empty(), "{placement}");
            let p = e.project();
            let segment = &p.segments(track)[0];
            let files: Vec<_> = p
                .passages(track)
                .iter()
                .map(|passage| p.exact_print(passage, segment).unwrap().file)
                .collect();
            assert_eq!(files, [hash(1), hash(2)]);
        }
    }
}

/// `source` makes a region of one bar. The file of Anna's effect behind it is two bars long, and
/// Ben has another effect behind that.
fn counts_in_the_file_that_goes_in(source: impl Fn(&mut Editor) -> TrackId) {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = source(anna);
    let first = Automated::Knob(equalizer(anna, track), 201);
    effect(anna, track);
    let second = Automated::Knob(equalizer(anna, track), 201);
    let level = [(0, 0.5), (BAR, 0.5)];
    draw(anna, first, &level);
    draw(anna, second, &level);
    band.sync_all();
    effect(&mut band.editors[1], track);
    band.sync_all();
    let anna = &mut band.editors[0];
    let input = jobs(anna).remove(0);
    publish(anna, &input, 2, 2 * BAR_FRAMES);
    let recipes = |e: &Editor| [recipe(e, track, 0), recipe(e, track, 1)];
    let base = recipes(anna);
    let end = 2 * BAR + BEAT / 10;
    for (from, to, counts) in [
        (BAR + BEAT, BAR + 2 * BEAT, true),
        (end - 2, end - 1, true),
        (end, end + 1, false),
    ] {
        draw(anna, second, &[(0, 0.5), (from, 0.5), (to, 0.9)]);
        let [before, behind] = recipes(anna);
        assert_eq!((before, behind != base[1]), (base[0], counts), "{from}");
    }
    draw(anna, second, &level);
    // Her own is only in her file, and that has followed the song for 50 ms.
    draw(anna, first, &[(0, 0.5), (BAR + BEAT, 0.5), (2 * BAR, 0.9)]);
    assert_eq!(recipes(anna), base);
}

#[test]
fn a_second_owners_curve_follows_the_file_that_goes_in() {
    counts_in_the_file_that_goes_in(one_bar_of_audio);
    for number in [0, 3] {
        counts_in_the_file_that_goes_in(|e| {
            let (track, _) = instrument(e, number);
            e.chords(track, 0, BAR);
            track
        });
    }
}

#[test]
fn a_curve_follows_a_ringing_instrument_file_until_the_region_cuts_it() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.synth_track("Organ");
    let clip = anna.chords(track, 0, BAR);
    let version = anna.project().clip(clip).unwrap();
    let source = version.source;
    let version = NewVersion {
        is_cut: false,
        source,
        slots: anna
            .project()
            .first_segment(track)
            .iter()
            .map(|slot| slot.id)
            .collect(),
        recipe: anna.project().recipe_for(version).unwrap(),
        file: hash(1),
        gain: 1.,
        bpm: Bpm::default(),
        beat_zero: 0,
        frames: 2 * BAR_FRAMES,
        length: BAR,
    };
    anna.publish_version(version).unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    let eq = equalizer(ben, track);
    effect(ben, track);
    let of = Automated::Knob(eq, 201);
    for (end, rings) in [(BAR, true), (BAR / 2 + BEAT / 2, false)] {
        ben.trim_right(&[(clip, end)]).unwrap();
        let p = ben.project();
        let passage = &p.passages(track)[0];
        assert!(matches!(passage.sound, PassageSound::Notes { rings: it, .. } if it == rings));
        draw(ben, of, &[(0, 0.5), (end, 0.5)]);
        let base = recipe(ben, track, 0);
        draw(
            ben,
            of,
            &[(0, 0.5), (end + BEAT / 4, 0.5), (end + BEAT / 2, 0.9)],
        );
        assert_eq!(recipe(ben, track, 0) != base, rings);
        draw(
            ben,
            of,
            &[(0, 0.5), (2 * BAR + BEAT / 10, 0.5), (3 * BAR, 0.9)],
        );
        assert_eq!(recipe(ben, track, 0), base);
    }
}

#[test]
fn both_prints_keep_the_recipe_of_a_level_curve_and_changing_back_finds_the_first() {
    let mut e = editor(0);
    let (track, slot) = instrument(&mut e, 0);
    e.chords(track, 0, BAR);
    effect(&mut e, track);
    let knob = Automated::Knob(slot, LEVEL_KNOBS[0]);
    draw(&mut e, knob, &moving_behind(0.5));
    let level = recipe(&e, track, 0);
    let mut files = Vec::new();
    for (file, value) in [(1, 0.2), (2, 0.9)] {
        draw(&mut e, knob, &moving_behind(value));
        let todo = jobs(&e);
        assert_eq!(todo.len(), 1);
        assert_ne!(todo[0].recipe, level);
        let id = publish(&mut e, &todo[0], file, BAR_FRAMES + 2_400);
        assert_eq!(e.project().print(id).unwrap().recipe, level);
        files.push(id);
        assert!(jobs(&e).is_empty());
    }
    draw(&mut e, knob, &moving_behind(0.2));
    let p = e.project();
    assert_eq!(
        p.exact_print(&p.passages(track)[0], &p.segments(track)[0])
            .unwrap()
            .id,
        files[0]
    );
    assert!(jobs(&e).is_empty());
}

#[test]
fn a_print_with_another_end_stands_in_but_none_with_other_notes() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let (track, slot) = instrument(anna, 0);
    let clip = anna.chords(track, 0, BAR);
    effect(anna, track);
    let knob = Automated::Knob(slot, LEVEL_KNOBS[0]);
    draw(anna, knob, &moving_behind(0.5));
    let job = jobs(anna).pop().unwrap();
    let old = publish(anna, &job, 1, BAR_FRAMES + 2_400);
    draw(anna, knob, &moving_behind(0.9));
    band.sync_all();

    let ben = &band.editors[1];
    let p = ben.project();
    let passage = &p.passages(track)[0];
    let segment = &p.segments(track)[0];
    assert!(p.exact_print(passage, segment).is_none());
    let placed = p.placed(passage, p.print(old).unwrap());
    assert_eq!(
        p.older_print(passage, segment, |_| true, |_| true),
        Some(vec![placed])
    );
    assert!(
        p.print_jobs(ben.me(), Device::has_knobs, |_| false, |_, _| false)
            .is_empty()
    );
    assert_eq!(jobs(&band.editors[0]).len(), 1);

    let ben = &mut band.editors[1];
    let source = ben.project().clip(clip).unwrap().source;
    ben.add_notes(source, &[note(0, BEAT, 90)]).unwrap();
    let p = ben.project();
    assert!(
        p.older_print(&p.passages(track)[0], segment, |_| false, |_| true)
            .is_none()
    );
}

/// The curve is level in the region, so for a shorter one the effect in front is as it was.
#[test]
fn a_print_still_stands_in_for_a_shorter_region() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.trim_right(&[(clip, BAR)]).unwrap();
    let eq = equalizer(&mut e, track);
    let gate = effect(&mut e, track);
    draw(&mut e, Automated::Knob(eq, 201), &moving_behind(0.9));
    let job = jobs(&e).pop().unwrap();
    publish(&mut e, &job, 1, BAR_FRAMES + 2_400);
    e.trim_right(&[(clip, BAR - BEAT)]).unwrap();
    let p = e.project();
    let (passage, segment) = (&p.passages(track)[0], &p.segments(track)[0]);
    assert!(p.exact_print(passage, segment).is_none());
    // Everybody has the effect of Moss in front.
    let parts = p.older_print(passage, segment, |slot| slot != gate, |_| true);
    let [part] = &parts.unwrap()[..] else {
        panic!("one part")
    };
    assert_eq!((part.file, part.end), (hash(1), BAR - BEAT));
}

/// Her Moss may be an older one, for which a curve behind the end is nothing new.
#[test]
fn others_go_on_with_the_file_that_its_owner_does_not_make_again() {
    for (steers, before) in [(false, 0.5), (false, 0.7), (true, 0.5), (true, 0.7)] {
        let mut band = Band::new(3);
        let anna = &mut band.editors[0];
        let (hers, slot) = instrument(anna, 0);
        anna.chords(hers, 0, BAR);
        effect(anna, hers);
        let knob = Automated::Knob(slot, LEVEL_KNOBS[0]);
        draw(anna, knob, &moving_behind(before));
        band.sync_all();
        let ben = &mut band.editors[1];
        let his = match steers {
            true => {
                let (track, _) = instrument(ben, 0);
                ben.chords(track, 0, BAR);
                let gate = effect(ben, track);
                ben.set_side_chain(&[gate], Some(hers)).unwrap();
                track
            }
            false => {
                effect(ben, hers);
                hers
            }
        };
        band.sync_all();
        let todo = |band: &Band, who: usize| {
            // Everybody has the plug-ins, so only the owner of the last effect counts.
            let all = jobs(&band.editors[who]);
            all.into_iter()
                .map(|job| (job.passage.track, job))
                .collect::<Vec<_>>()
        };
        let print = |band: &mut Band, who: usize, file: u8| {
            let [(_, job)] = &todo(band, who)[..] else {
                panic!("one job for {who}")
            };
            let id = publish(&mut band.editors[who], job, file, BAR_FRAMES + 2_400);
            band.sync_all();
            id
        };
        print(&mut band, 0, 1);
        let old = print(&mut band, 1, 2);
        draw(&mut band.editors[0], knob, &moving_behind(0.9));
        band.sync_all();
        let heard = |band: &Band| {
            let p = band.editors[2].project();
            let (passage, segments) = (&p.passages(his)[0], p.segments(his));
            let last = segments.last().unwrap();
            let is_exact = p.exact_print(passage, last).is_some();
            let older = p.older_print(passage, last, |_| false, |_| true);
            (is_exact, older.map(|parts| parts[0].print))
        };
        // Nothing of his is new, and she makes nothing. What others hear is older all the same.
        assert!(todo(&band, 1).is_empty(), "{steers} {before}");
        assert_eq!(heard(&band), (false, Some(old)));
        // Now something of his is.
        equalizer(&mut band.editors[1], his);
        effect(&mut band.editors[1], his);
        band.sync_all();
        let new = print(&mut band, 1, 3);
        assert!(todo(&band, 1).is_empty(), "{steers} {before}");
        assert_eq!(heard(&band), (false, Some(new)));

        // As soon as she makes hers again, his follows once.
        print(&mut band, 0, 4);
        let last = print(&mut band, 1, 5);
        assert!([0, 1].iter().all(|who| todo(&band, *who).is_empty()));
        assert_eq!(heard(&band), (true, Some(last)));
    }
}
