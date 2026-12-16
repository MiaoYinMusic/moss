//! Microphones that Quantize Locked keeps together. The seeds are fixed. To look for more,
//! set `MOSS_SEEDS` to a number.

use super::*;
use crate::demo::SplitMix64;
use crate::{
    Choice, Clip, ClipTarget, Field, FlexMap, FlexMode, FlexPoint, Loop, NewTake, NewTakes, Stroke,
    UndoScope,
};

const MICROPHONES: usize = 3;
const PASSES: usize = 3;
const PER_TICK: f64 = 24_000. / BEAT as f64;

/// Three microphones, two bars, three passes of a cycle. By how many frames a microphone
/// was aligned later is added.
fn recorded(rng: &mut SplitMix64) -> Editor {
    let mut e = editor(0);
    let tracks: Vec<_> = (0..MICROPHONES).map(|_| e.audio_track()).collect();
    let group = e.add_group("Kit", 1, &tracks).unwrap();
    e.set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    // As the recorder does it, and as somebody who imports one file after the other.
    let is_one_file = rng.below(2) == 0;
    let pass = |e: &mut Editor, passes: std::ops::Range<usize>| {
        e.group("Record", |e| {
            for (mic, &track) in tracks.iter().enumerate() {
                let takes = passes.clone().map(|pass| NewTake {
                    start: 0,
                    end: 2 * BAR,
                    frame: if is_one_file {
                        pass as f64 * 192_000.
                    } else {
                        0.
                    },
                });
                let number = if is_one_file { 0 } else { passes.start };
                let new = NewTakes {
                    file: hash((10 * mic + number) as u8),
                    frames: if is_one_file { 576_000 } else { 192_000 },
                    bpm: e.project().bpm(),
                    takes: takes.collect(),
                };
                e.record_takes(track, &new, "Mic")?;
            }
            Ok(())
        })
        .unwrap();
    };
    match is_one_file {
        true => pass(&mut e, 0..PASSES),
        false => (0..PASSES).for_each(|i| pass(&mut e, i..i + 1)),
    }
    let late = [0, rng.below(12), rng.below(30)].map(|ms| ms as Ticks * BEAT / 500);
    let clips: Vec<_> = e.project().clips().cloned().collect();
    for clip in clips {
        let mic = tracks.iter().position(|t| *t == clip.track).unwrap();
        let (clip, track) = (clip.id, clip.track);
        let start = late[mic];
        e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
    }
    e
}

/// What a region plays at this time: where its clock is in frames since the beginning of
/// the pass, which pass, and with which markers.
struct Heard {
    clock: f64,
    pass: Option<usize>,
    zero: f64,
    map: FlexMap,
    flex: Option<FlexMode>,
    is_folder: bool,
}

fn heard(e: &Editor, clip: &Clip, tick: Ticks) -> Option<Heard> {
    let p = e.project();
    if !(clip.start..clip.repeats_until).contains(&tick) {
        return None;
    }
    let source_tick = clip.source_start + (tick - clip.start) % clip.length;
    let clock = source_tick as f64 * PER_TICK;
    let section = (p.sections(clip).into_iter()).find(|s| (s.start..s.end).contains(&source_tick));
    let playing = section.map(|section| {
        let recording = p.recording(section.source).unwrap();
        let number = recording.file.0[0] as usize % 10;
        let pass = number + (recording.beat_zero + 96_000) as usize / 192_000;
        (pass, recording.beat_zero as f64, p.flex(section.source))
    });
    let (pass, zero, map) = playing.map_or((None, 0., FlexMap::default()), |(pass, zero, map)| {
        (Some(pass), zero, map)
    });
    Some(Heard {
        clock,
        pass,
        zero,
        map,
        flex: p.track(clip.track).unwrap().flex,
        is_folder: clip.chosen.is_some(),
    })
}

/// Why two regions do not sound together at this time, although they play one moment.
fn is_apart(x: &Heard, y: &Heard) -> Option<&'static str> {
    // 45 of the 50 ms.
    if (x.clock - y.clock).abs() > 45. * 48. {
        return None;
    }
    // Where one of them has nothing to choose, the other may be silent.
    let is_silent = x.pass.is_none() || y.pass.is_none();
    if x.pass != y.pass {
        return (!is_silent || (x.is_folder && y.is_folder)).then_some("take");
    }
    if is_silent {
        return None;
    }
    let frames = [x, y].map(|h| h.map.frame_at(h.zero + x.clock) - h.zero);
    if (frames[0] - frames[1]).abs() > 2. {
        return Some("markers");
    }
    let is_moved = (frames[0] - x.clock).abs() > 2.;
    (x.flex != y.flex && is_moved).then_some("flex")
}

fn out_of_step(e: &Editor) -> Vec<(ClipId, ClipId, &'static str)> {
    // The cuts of aligned microphones lie a moment apart, and twice as much if their loops
    // differ by that.
    let (step, most) = (997, 110 * BEAT / 500);
    let clips: Vec<_> = e.project().clips().collect();
    let mut found = Vec::new();
    for a in &clips {
        for b in clips.iter().filter(|b| a.track < b.track) {
            let (mut last, mut ticks) = (None, 0);
            for tick in (a.start.max(b.start)..a.repeats_until.min(b.repeats_until)).step_by(step) {
                let (x, y) = (heard(e, a, tick).unwrap(), heard(e, b, tick).unwrap());
                let why = is_apart(&x, &y);
                ticks = if why == last {
                    ticks + step as Ticks
                } else {
                    0
                };
                last = why;
                if let Some(why) = why.filter(|_| ticks > most) {
                    found.push((a.id, b.id, why));
                }
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

fn arrange(e: &mut Editor, rng: &mut SplitMix64) -> Result<(), crate::EditError> {
    let clips: Vec<_> = e.project().clips().cloned().collect();
    let clip = &clips[rng.below(clips.len() as u64) as usize];
    let tick = rng.below(16) as Ticks * BEAT / 2;
    // Most of the time all microphones are edited alike.
    let mut ids: Vec<_> = (clips
        .iter()
        .filter(|c| c.start.abs_diff(clip.start) < BEAT as u64))
    .map(|c| c.id)
    .collect();
    if rng.below(3) == 0 {
        ids = vec![clip.id];
    }
    let targets: Vec<_> = (clips.iter().filter(|c| ids.contains(&c.id)))
        .map(|c| ClipTarget {
            clip: c.id,
            track: c.track,
            start: c.start + tick,
        })
        .collect();
    let edges: Vec<_> = ids.iter().map(|id| (*id, clip.start + tick)).collect();
    let edit = rng.below(8);
    if edit == 7 {
        return e.undo(UndoScope::Edits).map(drop);
    }
    e.group("Arrange", |e| {
        match edit {
            0 => drop(e.split_clips(&ids, clip.start + tick)?),
            1 => e.trim_left(&edges)?,
            2 => e.trim_right(&edges)?,
            3 => e.loop_clips(&ids, Loop::Until(clip.end() + tick))?,
            4 => drop(e.copy_clips(&targets, false)?),
            5 => e.move_clips(&targets)?,
            _ => drop(e.flatten_takes(&ids)?),
        }
        // Passes of a loop as short as the alignment meet by accident.
        match e.project().clips().any(|c| c.length < BEAT / 4) {
            true => Err(crate::EditError::Impossible("too short")),
            false => Ok(()),
        }
    })
}

/// An edit that the lock has to spread, or to refuse.
fn perform(e: &mut Editor, rng: &mut SplitMix64) -> Result<(), crate::EditError> {
    let clips: Vec<_> = e.project().clips().cloned().collect();
    let clip = &clips[rng.below(clips.len() as u64) as usize];
    let folder = e.project().takes_of(clip).cloned();
    let frame = (e.project().flex_edges(clip)).map_or(0, |(first, last)| {
        first.frame + (last.frame - first.frame) * (1 + rng.below(18) as i64) / 20
    });
    let mode = [FlexMode::Slicing, FlexMode::Polyphonic][rng.below(2) as usize];
    let comps = folder.as_ref().map_or(0, |f| f.comps.len() as u64);
    match (rng.below(9), folder) {
        (0, _) => {
            let hits = [frame, frame + 9_000, frame + 20_000];
            e.quantize_recording(clip.id, &hits, BEAT / 2, mode)
        }
        (1, _) => {
            let heard = e.project().flex(clip.source).heard_at(frame as f64) as i64;
            let to = FlexPoint::new(frame, heard + rng.below(4_000) as i64 - 2_000);
            e.flex(clip.id, &[to], "Move")
        }
        (2, _) => e.reset_flex(&[clip.id]),
        (3, _) => {
            let mode = (rng.below(3) > 0).then_some(mode);
            e.set_track_flex(clip.track, mode)
        }
        (4, Some(folder)) => {
            let take = folder.takes[rng.below(folder.takes.len() as u64) as usize].id;
            e.choose_take(clip.id, Choice::Take(take))
        }
        (5, Some(folder)) if comps > 0 => {
            let comp = folder.comps[rng.below(comps) as usize].id;
            e.choose_take(clip.id, Choice::Comp(comp))
        }
        (6, Some(_)) => e.new_comp(clip.id).map(drop),
        (7 | 8, Some(folder)) => {
            let take = &folder.takes[rng.below(folder.takes.len() as u64) as usize];
            let start = folder.start + rng.below(14) as Ticks * BEAT / 2;
            let stroke = Stroke {
                start,
                end: start + (1 + rng.below(6) as Ticks) * BEAT / 2,
                take: (rng.below(6) > 0).then_some(take.id),
            };
            e.comp(clip.id, &[stroke]).map(drop)
        }
        _ => Ok(()),
    }
}

/// For somebody who wants to know what went wrong.
fn describe(e: &Editor) -> String {
    let p = e.project();
    let label = (e.document().len(), e.undo_label(UndoScope::Edits));
    let line = |c: &Clip| {
        let beats = |tick: Ticks| tick as f64 / BEAT as f64;
        let sections: Vec<_> = (p.sections(c).iter())
            .map(|s| {
                (
                    beats(s.start),
                    beats(s.end),
                    p.recording(s.source).map(|r| (r.file.0[0], r.beat_zero)),
                    p.flex(s.source).points().len(),
                )
            })
            .collect();
        format!(
            "\n{:?} on {:?} from {} to {}, until {}, clock {}: {:?} {sections:?}",
            c.id,
            c.track,
            beats(c.start),
            beats(c.end()),
            beats(c.repeats_until),
            beats(c.source_start),
            c.chosen
        )
    };
    format!("{label:?}{}", p.clips().map(line).collect::<String>())
}

#[test]
fn locked_microphones_stay_together() {
    let seeds = std::env::var("MOSS_SEEDS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(300);
    let mut done = 0;
    let first = std::env::var("MOSS_SEED").ok();
    let first = first.and_then(|text| text.parse().ok()).unwrap_or(0);
    // A few milliseconds of the next loop used to count as another take.
    for seed in (first..seeds).chain([447742, 450210, 457518, 458295, 471478]) {
        let mut rng = SplitMix64(seed);
        let mut e = recorded(&mut rng);
        assert_eq!(out_of_step(&e), [], "seed {seed}");
        for step in 0..25 {
            // Somebody can undo the recording itself.
            if e.project().clips().next().is_none() {
                break;
            }
            if rng.below(3) == 0 {
                let before = e.project().clone();
                if arrange(&mut e, &mut rng).is_err() {
                    assert!(*e.project() == before);
                }
                continue;
            }
            let before = out_of_step(&e);
            let old = std::env::var("MOSS_SEED").is_ok().then(|| describe(&e));
            let project = e.project().clone();
            match perform(&mut e, &mut rng) {
                Ok(()) => done += usize::from(*e.project() != project),
                Err(_) => assert!(*e.project() == project),
            }
            // What was apart before can stay so, as no single region stands for all.
            let mut now = out_of_step(&e);
            now.retain(|pair| !before.contains(pair));
            assert_eq!(
                now,
                [],
                "seed {seed}, step {step}: {old:?} {}",
                describe(&e)
            );
        }
    }
    assert!(
        done as u64 > 5 * (seeds - first),
        "only {done} edits were possible"
    );
}

#[test]
fn the_check_measures_what_a_partial_undo_left_behind() {
    let mut e = editor(0);
    let tracks = [e.audio_track(), e.audio_track()];
    let group = e.add_group("Kit", 1, &tracks).unwrap();
    e.set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    let targets = e
        .group("Record", |e| {
            let mut targets = Vec::new();
            for (i, track) in tracks.into_iter().enumerate() {
                let clip = e.add_recording(track, two_bars(i as u8), 0, 0, "Mic")?;
                targets.push(ClipTarget {
                    clip,
                    track,
                    start: BEAT,
                });
            }
            Ok(targets)
        })
        .unwrap();
    let agent = |task| crate::Agent {
        name: "Desk".into(),
        task,
    };
    let start = e.history_len();
    e.set_agent(Some(agent(1)));
    e.move_clips(&targets).unwrap();
    e.set_agent(None);
    let ids: Vec<_> = e.changes_since(start).map(|change| change.id).collect();
    e.move_clips(&[ClipTarget {
        start: BEAT + BEAT / 50,
        ..targets[0]
    }])
    .unwrap();
    assert!(e.out_of_step().is_empty());
    e.undo_agent_partly(&ids, agent(2), 1, |_| Ok(())).unwrap();
    let rows = e.out_of_step();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].what, crate::Step::Timing);
    assert!((rows[0].ms.unwrap() - 510.).abs() < 0.1);
}

#[test]
fn a_late_microphone_is_told_once_and_one_without_the_lock_stays_out() {
    let mut e = editor(0);
    let tracks: Vec<_> = (0..20).map(|_| e.audio_track()).collect();
    // A chain of locked groups, and one at its end that is not locked.
    for (i, pair) in tracks.windows(2).enumerate() {
        let group = e.add_group("Kit", 1, pair).unwrap();
        let setting = Field::GROUP_QUANTIZE_LOCKED;
        e.set_group_setting(group, setting, i < 18).unwrap();
    }
    let [first, second] = [0, 2 * BAR].map(|start| {
        e.group("Record", |e| {
            (tracks.iter().enumerate())
                .map(|(i, &track)| e.add_recording(track, two_bars(i as u8), start, 0, "Mic"))
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap()
    });
    assert_eq!(e.out_of_step(), []);
    let late = |i: usize, start| ClipTarget {
        clip: if start == 0 { first[i] } else { second[i] },
        track: tracks[i],
        start: start + BEAT / 5,
    };
    e.move_clips(&[late(3, 0), late(3, 2 * BAR), late(7, 2 * BAR), late(19, 0)])
        .unwrap();
    let rows = e.out_of_step();
    let found: Vec<_> = rows.iter().map(|r| (r.what, r.clips, r.ms)).collect();
    let row = |clips| (crate::Step::Timing, clips, Some(100.));
    assert_eq!(
        found,
        [row([first[0], first[3]]), row([second[0], second[3]])]
    );
}

#[test]
fn many_pairs_in_a_row_need_only_a_few_scans_of_the_song() {
    use crate::project::CLIP_VISITS;
    let mut e = editor(0);
    let tracks = [e.audio_track(), e.audio_track()];
    let group = e.add_group("Drums", 1, &tracks).unwrap();
    e.set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    let [a, b] = [0, 1].map(|i| {
        e.add_recording(tracks[i], two_bars(i as u8), 0, 0, "")
            .unwrap()
    });
    let targets: Vec<_> = (1..256)
        .flat_map(|i| {
            [a, b]
                .into_iter()
                .zip(tracks)
                .map(move |(clip, track)| ClipTarget {
                    clip,
                    track,
                    start: i * 2 * BAR,
                })
        })
        .collect();
    let copies = e.copy_clips(&targets, true).unwrap();
    let moving: Vec<_> = copies
        .iter()
        .zip(targets)
        .map(|(&clip, t)| ClipTarget {
            clip,
            start: t.start + BAR,
            ..t
        })
        .collect();
    CLIP_VISITS.set(0);
    e.move_clips(&moving).unwrap();
    let moves = CLIP_VISITS.get();
    CLIP_VISITS.set(0);
    assert!(e.out_of_step().is_empty());
    let checks = CLIP_VISITS.get();
    assert!(
        moves < 512 * 20 && checks < 512 * 20,
        "{moves} move, {checks} check"
    );
}
