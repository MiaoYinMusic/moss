//! Joins and merges in songs that nobody has thought of. The bounce must stay the same,
//! or nothing is joined. `MOSS_RANDOM_SONGS=9000` tries that many. Four of those differ
//! by one frame, where another tempo puts a cut between two frames.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use moss_project_model::demo::SplitMix64;
use moss_project_model::{Bpm, EditError, Editor, FadeType, Loop, NewTake, NewTakes, Stroke};

const SONG: Ticks = 2 * BAR;
/// Whole frames at all the tempos here. If a cut lies between two frames, a join of one
/// half can move the other half by one, as every edit of one half does.
const GRID: Ticks = BEAT / 32;
/// The seam of a comp. What is shorter can sound different for that long.
const SHORTEST: f64 = 480.;

/// What Moss did or why it refused, with the largest difference outside of the joined
/// regions and in them.
type Tried = (String, [f32; 2]);

pub fn one_of<T: Copy>(random: &mut SplitMix64, from: &[T]) -> T {
    from[random.below(from.len() as u64) as usize]
}

/// In an order that does not depend on their random ids.
pub fn sorted<'a>(clips: impl Iterator<Item = &'a Clip>) -> Vec<&'a Clip> {
    let mut clips: Vec<_> = clips.collect();
    clips.sort_by_key(|c| (c.start, c.end(), c.source_start, c.height(), c.name.clone()));
    clips
}

/// Often at the edge of a region or on a beat.
pub fn place(random: &mut SplitMix64, project: &Project, track: TrackId) -> Ticks {
    let clips = sorted(project.clips_on(track));
    match random.below(4) {
        0 if !clips.is_empty() => one_of(random, &clips).start,
        1 if !clips.is_empty() => one_of(random, &clips).repeats_until,
        2 => random.below(8 * 4) as Ticks * BEAT / 4,
        _ => random.below((SONG / GRID) as u64) as Ticks * GRID,
    }
}

/// One of the things that people do with regions. If it is not possible, nothing changes.
pub fn change(
    e: &mut Editor,
    random: &mut SplitMix64,
    track: TrackId,
    file: FileHash,
) -> Result<(), EditError> {
    let p = e.project();
    let clips = sorted(p.clips_on(track));
    let (from, until) = (place(random, p, track), place(random, p, track));
    if clips.is_empty() {
        return Ok(());
    }
    let clip = one_of(random, &clips).clone();
    let ids = [clip.id];
    let length = one_of(random, &[4., 40., 250., 900., 2000.]);
    let kind = one_of(random, &[FadeType::X, FadeType::EqP, FadeType::XS]);
    match random.below(20) {
        0..=3 => e.split_clips(&ids, from).map(drop),
        4 => e.trim_left(&[(clip.id, from)]),
        5 => e.trim_right(&[(clip.id, from)]),
        6 => e.move_clips(&[to(clip.id, track, from)]),
        7 | 8 => e.copy_clips(&[to(clip.id, track, from)], false).map(drop),
        9..=11 => {
            e.set_fade_type(&ids, kind)?;
            e.set_fade_length(&ids, false, length)
        }
        12 => e.set_fade_length(&ids, random.below(2) == 0, length),
        13 => {
            let curve = random.below(199) as i32 - 99;
            e.set_fade_curve(&ids, random.below(2) == 0, curve as i8)
        }
        14 => {
            let looped = one_of(random, &[Loop::Off, Loop::UntilNext, Loop::Until(until)]);
            e.loop_clips(&ids, looped)
        }
        15 => e.set_region_reverse(&ids, !clip.reverse),
        16 => e.set_clip_gain(&ids, one_of(random, &[-6., 0., 3.])),
        17 => e.mute_clips(&ids, !clip.muted),
        _ => e.group("Record", |e| {
            record_folder(e, random, track, file, (from.min(until), from.max(until)))
        }),
    }
}

fn record_folder(
    e: &mut Editor,
    random: &mut SplitMix64,
    track: TrackId,
    file: FileHash,
    (start, end): (Ticks, Ticks),
) -> Result<(), EditError> {
    let take = |random: &mut SplitMix64| NewTake {
        start,
        end,
        frame: random.below(200_000) as f64,
    };
    let takes = NewTakes {
        file,
        frames: 288_000,
        bpm: e.project().bpm(),
        takes: (0..2 + random.below(2)).map(|_| take(random)).collect(),
    };
    let tempo = e.project().tempo().clone();
    let id = e.record_takes_over(track, &takes, "Takes", &tempo, Default::default())?[0];
    for _ in 0..random.below(3) {
        let p = e.project();
        let clip = p.clip(id).ok_or(EditError::NoSuchClip(id))?;
        let Some(folder) = p.takes_of(clip) else {
            break;
        };
        let ids: Vec<_> = folder.takes.iter().map(|t| t.id).collect();
        let steps = ((clip.source_end - clip.source_start) / GRID) as u64 + 1;
        let [a, b] = [0; 2].map(|_| clip.source_start + random.below(steps) as Ticks * GRID);
        let stroke = Stroke {
            start: a.min(b),
            end: a.max(b),
            take: (random.below(4) > 0).then(|| one_of(random, &ids)),
        };
        e.comp(id, &[stroke])?;
    }
    if random.below(3) == 0 {
        e.flatten_takes(&[id])?;
    }
    Ok(())
}

/// Which regions somebody joins, or which take folders they merge.
fn choose(random: &mut SplitMix64, project: &Project, track: TrackId) -> (bool, Vec<ClipId>) {
    let with_muted = random.below(8) == 0;
    let clips = project.clips_on(track).filter(|c| !c.muted || with_muted);
    let clips = sorted(clips);
    let folders = clips.iter().filter(|c| c.chosen.is_some());
    let mut ids: Vec<_> = folders.map(|c| c.id).collect();
    if !ids.is_empty() && random.below(3) == 0 {
        ids.truncate(1 + random.below(2) as usize);
        return (true, ids);
    }
    let from = random.below(clips.len().max(2) as u64 - 1) as usize;
    let some = clips.iter().skip(from).take(2 + random.below(3) as usize);
    ids = some.map(|c| c.id).collect();
    // Now and then they forget one.
    if ids.len() > 2 && random.below(8) == 0 {
        ids.remove(1);
    }
    let mut loops = clips.iter().filter(|c| c.repeats_until > c.end());
    if random.below(3) == 0
        && let Some(looped) = loops.next()
    {
        ids = vec![looped.id];
    }
    (false, ids)
}

/// None if there is nothing to join.
fn try_song(seed: u64) -> Option<Tried> {
    let mut random = SplitMix64(seed);
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 3);
    let file = file_of(&rig, first);
    let song = rig.edit(|e| {
        let end = place(&mut random, e.project(), track).max(BEAT);
        e.trim_right(&[(first, end)])?;
        if random.below(4) == 0 {
            let bpm = one_of(&mut random, &[50., 60., 75., 100., 150.]);
            let at = random.below(8) as Ticks * BEAT;
            e.write_tempo(&[(at, Bpm::new(bpm).unwrap(), None)])?;
        }
        if random.below(4) == 0 {
            e.set_follow_tempo(&[first], true)?;
        }
        for _ in 0..4 + random.below(12) {
            let _ = change(e, &mut random, track, file);
        }
        Ok(())
    });
    song.unwrap();

    let p = rig.project();
    let (merges, ids) = choose(&mut random, p, track);
    let chosen: Vec<_> = ids.iter().filter_map(|&id| p.clip(id)).collect();
    let frames = |a, b| p.tempo().frames_between(a, b);
    let is_short = |a, b| frames(a, b) < SHORTEST;
    if chosen.is_empty()
        || (p.audio_spans(track).iter()).any(|s| is_short(s.start, s.end))
        || p.clips_on(track).any(|c| is_short(c.start, c.end()))
    {
        return None;
    }
    let start = chosen.iter().map(|c| c.start).min().unwrap();
    let end = chosen.iter().map(|c| c.repeats_until).max().unwrap();
    let joined = [start, end].map(|tick| 2 * frames(0, tick) as usize);

    let (before, old) = (bounce(&mut rig), regions(&rig));
    if peak(&before) < 0.01 {
        return None;
    }
    let result = match merges {
        true => rig.flatten_and_merge(&ids, None),
        false => rig.join_regions(&ids, None),
    };
    let outcome = match result {
        Ok(Joined::Now(_)) => "at once".to_owned(),
        Ok(Joined::Later(id)) => {
            let done = finish_join(&mut rig, id);
            done.unwrap_or_else(|why| panic!("song {seed}: {why}"));
            "recorded".to_owned()
        }
        Err(why) => {
            assert_eq!(regions(&rig), old, "song {seed}");
            return Some((why.to_string(), [0.; 2]));
        }
    };
    let after = bounce(&mut rig);
    let mut most = [0_f32; 2];
    for i in 0..before.len().max(after.len()) {
        let [a, b] = [&before, &after].map(|sound| sound.get(i).copied().unwrap_or(0.));
        let is_inside = (joined[0]..joined[1]).contains(&i);
        let most = &mut most[usize::from(is_inside)];
        *most = most.max((a - b).abs());
    }
    Some((outcome, most))
}

#[test]
fn random_joins_sound_the_same() {
    let count = std::env::var("MOSS_RANDOM_SONGS").ok();
    let count = count.map_or(60, |count| count.parse().unwrap());
    let next = AtomicU64::new(0);
    let outcomes = Mutex::new(BTreeMap::<String, u32>::new());
    let different = Mutex::new(Vec::new());
    let work = || {
        loop {
            let seed = next.fetch_add(1, Ordering::Relaxed);
            if seed >= count {
                return;
            }
            let Some((outcome, [outside, inside])) = try_song(seed) else {
                continue;
            };
            if outside.max(inside) > 1e-5 {
                let text = format!("song {seed}, {outcome}: {outside} outside, {inside} inside");
                different.lock().unwrap().push(text);
            }
            *outcomes.lock().unwrap().entry(outcome).or_default() += 1;
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(work);
        }
    });
    let outcomes = outcomes.into_inner().unwrap();
    println!("{outcomes:#?}");
    for way in ["at once", "recorded"] {
        assert!(outcomes.contains_key(way), "no song was joined: {way}");
    }
    let different = different.into_inner().unwrap();
    assert!(different.is_empty(), "{different:#?}");
}
