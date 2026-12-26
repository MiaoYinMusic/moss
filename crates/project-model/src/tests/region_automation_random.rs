//! Play a short song on paper, then compare it with what the edit plays.
//! Set MOSS_SEEDS_FROM and MOSS_SEEDS=1 to repeat one case.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::*;
use crate::change::MixEdit;
use crate::demo::SplitMix64;
use crate::project::value::Birth;
use crate::{
    Automated, Bend, BuiltIn, ClipTarget, DragMode, Loop, Motion, Point, SongSectionId, UndoScope,
};

fn cases(name: &str, count: u64, run: impl Fn(u64) + std::panic::RefUnwindSafe) {
    let number = |key| std::env::var(key).ok().and_then(|s| s.parse::<u64>().ok());
    let first = number("MOSS_SEEDS_FROM").unwrap_or(0);
    for offset in 0..number("MOSS_SEEDS").unwrap_or(count) {
        let seed = first.wrapping_add(offset);
        let result = std::panic::catch_unwind(|| run(seed));
        assert!(result.is_ok(), "{name}, seed {seed}");
    }
}

const END: usize = 200;
const KNOB: f64 = 0.375;
type Mixer = BTreeMap<TrackId, [Option<Automated>; 5]>;

// A cell holds the value at the tick, halfway to the next tick and just
// before that tick. So even a jump on a cut belongs to the correct side.
type Song = BTreeMap<Automated, Vec<[f64; 3]>>;

fn value(points: &[Point], motion: Motion, t: f64, left: bool) -> f64 {
    let mut last = points[0];
    for &p in points {
        if p.tick as f64 > t || left && p.tick as f64 == t {
            if last.tick == p.tick {
                return last.value;
            }
            let share = (t - last.tick as f64) / (p.tick - last.tick) as f64;
            return motion.between(last.value, p.value, last.bend.way(share));
        }
        last = p;
    }
    last.value
}

fn samples(p: &Project, of: Automated) -> Vec<[f64; 3]> {
    let points = p.points(of);
    if points.is_empty() {
        return vec![[p.fixed_value(of).unwrap_or(KNOB); 3]; END];
    }
    let at = |t, left| value(&points, of.motion(), t, left);
    (0..END)
        .map(|i| {
            let t = i as f64;
            [at(t, false), at(t + 0.5, false), at(t + 1., true)]
        })
        .collect()
}

fn read(p: &Project, mixer: &Mixer) -> Song {
    let mut song = Song::new();
    for (track, lanes) in mixer {
        if p.track(*track).is_none() {
            continue;
        }
        for &of in lanes.iter().flatten() {
            song.insert(of, samples(p, of));
        }
    }
    song
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-8
}

struct Trip {
    track: TrackId,
    old: Range<usize>,
    to: Option<(TrackId, Range<usize>)>,
}

fn cut(p: &Project, id: ClipId) -> Trip {
    let c = p.clip(id).unwrap();
    Trip {
        track: c.track,
        old: c.start as usize..c.repeats_until as usize,
        to: None,
    }
}

// Each track has a stationary last region beyond every possible drop.
fn trips(p: &Project, targets: &[ClipTarget], copy: bool) -> Vec<Trip> {
    let mut trips = Vec::new();
    for t in targets {
        let c = p.clip(t.clip).unwrap();
        if !copy && (c.track, c.start) == (t.track, t.start) {
            continue;
        }
        let mut trip = cut(p, c.id);
        let mut length = c.repeats_until - c.start;
        if c.looped == Loop::UntilNext {
            let staying = p
                .clips_on(t.track)
                .filter(|c| copy || !targets.iter().any(|t| t.clip == c.id))
                .map(|c| c.start);
            let coming = targets
                .iter()
                .filter(|u| u.track == t.track)
                .map(|u| u.start);
            let next = staying
                .chain(coming)
                .filter(|&s| s > t.start)
                .min()
                .unwrap();
            length = length.min(c.length.max(next - t.start));
        }
        trip.to = Some((t.track, t.start as usize..(t.start + length) as usize));
        trips.push(trip);
    }
    trips
}

fn travels(p: &Project, song: &Song, of: Automated, trips: &[Trip], track: TrackId) -> bool {
    let points = p.points(of);
    trips.iter().filter(|r| r.track == track).any(|r| {
        points.iter().any(|p| r.old.contains(&(p.tick as usize)))
            || song[&of][r.old.clone()].iter().any(|s| !same(s[0], s[2]))
    })
}

// Colour the ticks to erase. Touching regions leave just one hole.
fn erase(line: &mut [[f64; 3]], marked: &[bool], motion: Motion) {
    let mut i = 0;
    while i < END {
        if !marked[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < END && marked[i] {
            i += 1;
        }
        let right = line[i][0];
        let left = if start == 0 {
            right
        } else {
            line[start - 1][2]
        };
        for (j, sample) in line[start..i].iter_mut().enumerate() {
            *sample = [0., 0.5, 1.].map(|offset| {
                motion.between(left, right, (j as f64 + offset) / (i - start) as f64)
            });
        }
    }
}

// The clipboard and the song about to receive it can be different ages.
fn expected(
    mixer: &Mixer,
    saved: &Project,
    before: &Project,
    trips: &[Trip],
    leaves: bool,
) -> (Song, BTreeSet<Automated>) {
    let old = read(saved, mixer);
    let mut want = read(before, mixer);
    let mut holes = BTreeMap::new();
    let mut copies = Vec::new();
    let mut skipped = BTreeSet::new();
    for r in trips {
        for (i, &lane) in mixer[&r.track].iter().enumerate() {
            let Some(of) = lane else { continue };
            if !travels(saved, &old, of, trips, r.track) {
                continue;
            }
            if let Some((track, span)) = &r.to {
                let Some(dest) = mixer[track][i] else {
                    skipped.insert(of);
                    continue;
                };
                let start = r.old.start;
                copies.push((dest, span.clone(), &old[&of][start..start + span.len()]));
            }
            if leaves {
                holes.entry(of).or_insert([false; END])[r.old.clone()].fill(true);
            }
        }
    }
    for (of, marked) in holes {
        erase(want.get_mut(&of).unwrap(), &marked, of.motion());
    }
    for (of, span, slice) in copies {
        want.get_mut(&of).unwrap()[span].copy_from_slice(slice);
    }
    (want, skipped)
}

fn check_song(after: &Project, want: &Song) {
    for (&of, line) in want {
        let points = after.points(of);
        assert!(points.iter().all(|p| p.tick < END as Ticks));
        let curve = after.curve(of);
        let fixed = after.fixed_value(of).unwrap_or(KNOB);
        for (i, sample) in line.iter().enumerate() {
            let t = i as f64;
            let got = match curve {
                None => [fixed; 3],
                Some(c) => [
                    c.at(t),
                    c.at(t + 0.5),
                    value(&points, of.motion(), t + 1., true),
                ],
            };
            assert!(
                got.iter().zip(sample).all(|(&a, &b)| same(a, b)),
                "{of:?}, tick {i} (start, middle, end): got {got:?}, want {sample:?}"
            );
        }
    }
}

// Even an inaudible rewrite matters if someone else is editing those ids.
fn unchanged(before: &Project, want: &Song, regions: bool) -> BTreeSet<Automated> {
    let mut stays = BTreeSet::new();
    for (&of, line) in want {
        if !regions && before.points.contains_key(&of) {
            continue;
        }
        let old = samples(before, of);
        let mut pairs = old.iter().flatten().zip(line.iter().flatten());
        if pairs.all(|(&a, &b)| same(a, b)) {
            stays.insert(of);
        }
    }
    stays
}

fn check_points(e: &Editor, before: &Project, want: &Song, changes: &[Change], regions: bool) {
    let after = e.project();
    let stays = unchanged(before, want, regions);
    for of in before.points.keys().chain(after.points.keys()) {
        if before.points.contains_key(of) {
            assert!(after.points.contains_key(of), "lost {of:?}");
        }
        if stays.contains(of) || !want.contains_key(of) {
            assert_eq!(after.points.get(of), before.points.get(of), "{of:?}");
        }
    }
    for change in changes {
        for write in &change.writes {
            let birth = e.document().record(write.object).and_then(|r| r.birth());
            if let Some(Birth::Point { of, .. }) = birth {
                assert!(want.contains_key(of) && !stays.contains(of), "wrote {of:?}");
            }
        }
        if regions && stays.len() == want.len() {
            assert!(!change.mix_edits().any(|m| matches!(m, MixEdit::Ride(..))));
        }
    }
}

fn share(band: &mut Band, want: &Project) {
    band.sync(0);
    band.sync(1);
    for e in &band.editors {
        assert_eq!(e.project(), want);
        assert_eq!(e.document(), band.editors[0].document());
    }
}

fn verify(band: &mut Band, before: &Project, want: &Song, regions: bool) {
    let after = band.editors[0].project().clone();
    let start = band.server.len();
    share(band, &after);
    let changes = &band.server[start..];
    assert_eq!(changes.len(), usize::from(before != &after));
    check_song(&after, want);
    check_points(&band.editors[0], before, want, changes, regions);
    if !changes.is_empty() {
        band.editors[0].undo(UndoScope::Edits).unwrap();
        share(band, before);
        band.editors[0].redo(UndoScope::Edits).unwrap();
        share(band, &after);
    }
}

fn mixer(e: &mut Editor, count: usize, rng: &mut SplitMix64) -> Mixer {
    let mut mixer = Mixer::new();
    let bus = e.add_track(TrackKind::Bus, "", None).unwrap();
    for i in 0..count {
        let track = e.audio_track();
        let level = (i == 0 || rng.below(3) > 0).then(|| {
            let send = e.add_send(track, bus).unwrap();
            e.set_send_level(send, -12.).unwrap();
            Automated::Level(send)
        });
        let knob = (i == 0 || rng.below(3) > 0).then(|| {
            let eq = Device::BuiltIn(BuiltIn {
                effect: 1,
                name: "EQ".into(),
            });
            Automated::Knob(e.add_slot(track, eq, None, None).unwrap(), 3)
        });
        mixer.insert(
            track,
            [
                Some(Automated::Volume(track)),
                Some(Automated::Pan(track)),
                Some(Automated::Mute(track)),
                level,
                knob,
            ],
        );
    }
    mixer
}

fn points(e: &mut Editor, lanes: &[Option<Automated>], edges: &[Ticks], rng: &mut SplitMix64) {
    for &of in lanes.iter().flatten() {
        let a = edges[rng.below(edges.len() as u64) as usize];
        let mut ticks = match rng.below(8) {
            0 => continue,
            1 => vec![a],
            2 => vec![rng.below(151) as Ticks],
            3 => vec![0, 171],
            4 => vec![0, (a - 1).max(0), a, a, a, a + 1],
            _ => {
                let mut ticks = edges.to_vec();
                ticks.extend([0, a, a, a + 1, (a - 1).max(0), 170]);
                ticks.extend((0..4).map(|_| rng.below(150) as Ticks));
                ticks
            }
        };
        ticks.sort_unstable();
        let values: Vec<_> = ticks
            .into_iter()
            .map(|t| (t, of.value_at((1 + rng.below(16)) as f64 / 16.)))
            .collect();
        e.add_points(of, &values).unwrap();
        bend(e, of, rng);
    }
}

// Every third line stays straight.
fn bend(e: &mut Editor, of: Automated, rng: &mut SplitMix64) {
    if of.motion() == Motion::Step {
        return;
    }
    let mut points = e.project().points(of).to_vec();
    for point in &mut points {
        let by = rng.below(201) as f64 / 100. - 1.;
        point.bend = Bend::new(by)
            .filter(|_| rng.below(3) > 0)
            .unwrap_or_default();
    }
    e.change_points(of, &points, "Bend").unwrap();
}

// Ordinary audio copies share their source, so even the source table must
// match exactly after undo. At 120 bpm 25 frames last 16 ticks.
fn region(e: &mut Editor, track: TrackId, start: Ticks, length: Ticks) -> ClipId {
    let recording = NewRecording {
        frames: (length as u64 * 25).div_ceil(16),
        follow_tempo: true,
        ..two_bars(1)
    };
    let id = e.add_recording(track, recording, start, 0, "").unwrap();
    assert_eq!(e.span(id), (start, start + length));
    id
}

fn standing(_: &Project, of: Automated) -> Option<f64> {
    matches!(of, Automated::Knob(..)).then_some(KNOB)
}

fn pair(e: &mut Editor, track: TrackId, start: Ticks, rng: &mut SplitMix64) -> [ClipId; 2] {
    let length = 16 + rng.below(10) as Ticks;
    let gap = match rng.below(3) {
        0 => length,
        1 => rng.below(length as u64) as Ticks,
        _ => length + 1 + rng.below(14) as Ticks,
    };
    let second = start + gap;
    let a = region(e, track, start, length);
    let b = region(e, track, second, 16 + rng.below(10) as Ticks);
    match rng.below(4) {
        0 => e.loop_clips(&[a], Loop::UntilNext).unwrap(),
        1 => e.loop_clips(&[b], Loop::UntilNext).unwrap(),
        2 => e.loop_clips(&[a], Loop::Until(second + 29)).unwrap(),
        _ => {}
    }
    [a, b]
}

fn targets(e: &mut Editor, mixer: &Mixer, seed: u64, rng: &mut SplitMix64) -> Vec<ClipTarget> {
    let tracks: Vec<_> = mixer.keys().copied().collect();
    let mut targets = Vec::new();
    for (i, &track) in tracks.iter().enumerate() {
        region(e, track, 156, 16);
        let start = if i == 0 && seed / 4 % 6 < 2 {
            0
        } else {
            1 + rng.below(25) as Ticks
        };
        let ids = pair(e, track, start, rng);
        let edges = ids.map(|id| {
            let c = e.project().clip(id).unwrap();
            [c.start, c.repeats_until]
        });
        points(e, &mixer[&track], edges.as_flattened(), rng);
        let dest = match seed % 4 {
            0 => track,
            1 if i + 1 < tracks.len() => tracks[i + 1],
            1 => continue,
            2 => *tracks.last().unwrap(),
            _ => tracks[rng.below(tracks.len() as u64) as usize],
        };
        for clip in ids {
            targets.push(ClipTarget {
                clip,
                track: dest,
                start: e.span(clip).0,
            });
        }
    }
    shift(&mut targets, seed, rng);
    targets
}

fn shift(targets: &mut [ClipTarget], seed: u64, rng: &mut SplitMix64) {
    let first = targets.iter().map(|t| t.start).min().unwrap();
    let by = match seed / 4 % 6 {
        0 => 0,
        1 => 1,
        2 => -first,
        3 => 2 + rng.below(13) as Ticks,
        4 => -1,
        _ => rng.below(66 + first as u64) as Ticks - first,
    };
    for t in targets.iter_mut() {
        t.start += by;
    }
    if seed % 4 == 2 {
        // Force an overlap between targets from different tracks.
        let start = targets[0].start + 1;
        targets.last_mut().unwrap().start = start;
    }
    if rng.below(2) == 0 {
        targets.reverse();
    }
}

fn drag(seed: u64, copy: bool) {
    let mut rng = SplitMix64(seed);
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let count = match seed % 4 {
        1 | 2 => 3 + rng.below(2),
        _ => 1 + rng.below(4),
    };
    let mixer = mixer(e, count as usize, &mut rng);
    let targets = targets(e, &mixer, seed, &mut rng);
    e.add_points(Automated::Tempo, &[(12, 110.), (64, 128.)])
        .unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    let before = e.project().clone();
    let paths = trips(&before, &targets, copy);
    let (want, missing) = expected(&mixer, &before, &before, &paths, !copy);
    let (ids, skipped) = e
        .drag_regions_with_automation(&targets, copy, false, DragMode::Overlap, &standing)
        .unwrap();
    assert_eq!(skipped.into_iter().collect::<BTreeSet<_>>(), missing);
    assert_eq!(ids.len(), targets.len());
    for (t, id) in targets.iter().zip(ids) {
        let c = e.project().clip(id).unwrap();
        assert_eq!((c.track, c.start), (t.track, t.start));
        assert_eq!(id != t.clip, copy);
    }
    if paths.is_empty() {
        assert_eq!(e.project(), &before);
    }
    verify(&mut band, &before, &want, true);
}

#[test]
fn moving_regions() {
    cases("move", 48, |seed| drag(seed, false));
}

#[test]
fn copying_regions() {
    cases("copy", 48, |seed| drag(seed, true));
}

#[test]
fn matching_ramps_need_no_automation_writes() {
    cases("matching ramps", 12, |seed| {
        let mut rng = SplitMix64(seed);
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let mixer = mixer(e, 1, &mut rng);
        let track = *mixer.keys().next().unwrap();
        let clip = region(e, track, 10, 20);
        let start = 40 + rng.below(100) as Ticks;
        let pan = Automated::Pan(track);
        let middle = 11 + rng.below(19) as Ticks;
        // The point inside the first ramp is on the line. The second ramp
        // has no such point. They still play exactly the same thing.
        let points = [
            (10, -1.),
            (middle, (middle - 20) as f64 / 10.),
            (30, 1.),
            (start, -1.),
            (start + 20, 1.),
        ];
        e.add_points(pan, &points).unwrap();
        e.add_points(Automated::Mute(track), &[(middle, 1.)])
            .unwrap();
        band.sync_all();
        let e = &mut band.editors[0];
        let before = e.project().clone();
        let target = ClipTarget { clip, track, start };
        let copy = seed.is_multiple_of(2);
        let (ids, _) = e
            .drag_regions_with_automation(&[target], copy, false, DragMode::Overlap, &standing)
            .unwrap();
        assert_eq!(e.span(ids[0]).0, start);
        verify(&mut band, &before, &read(&before, &mixer), true);
    });
}

fn cut_region(band: &mut Band, mixer: &Mixer, id: ClipId) -> (Project, crate::RegionAutomation) {
    band.sync_all();
    let e = &mut band.editors[0];
    let old = e.project().clone();
    let saved = old.region_automation(&[id]);
    let (want, _) = expected(mixer, &old, &old, &[cut(&old, id)], true);
    e.group("Cut", |e| {
        assert!(e.carry_automation(&saved, &[], true, &standing)?.is_empty());
        e.delete_clips(&[id])
    })
    .unwrap();
    assert!(e.project().clip(id).is_none());
    verify(band, &old, &want, true);
    (old, saved)
}

fn clipboard(seed: u64) {
    let mut rng = SplitMix64(seed);
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let mixer = mixer(e, 2, &mut rng);
    let from = *mixer.keys().next().unwrap();
    let other = *mixer.keys().last().unwrap();
    let start = rng.below(36) as Ticks;
    let length = 16 + rng.below(26) as Ticks;
    let id = region(e, from, start, length);
    // Leave a copy of the same recording available even after deleting its track.
    let spare = ClipTarget {
        clip: id,
        track: other,
        start: 150,
    };
    let spare = e.copy_clips(&[spare], false).unwrap()[0];
    for lanes in mixer.values() {
        points(e, lanes, &[start, start + length], &mut rng);
    }
    let pan = Automated::Pan(from);
    e.add_points(pan, &[(start + 4, -1.), (start + 8, 1.)])
        .unwrap();
    let (old, saved) = cut_region(&mut band, &mixer, id);
    let e = &mut band.editors[0];
    if seed.is_multiple_of(3) {
        e.delete_tracks(&[from]).unwrap();
    } else {
        e.add_points(pan, &[(start + 4, 0.5), (start + 8, -0.5)])
            .unwrap();
    }
    band.sync_all();
    let e = &mut band.editors[0];
    let before = e.project().clone();
    let track = if seed % 3 == 1 { from } else { other };
    let at = rng.below(100) as Ticks;
    let target = ClipTarget {
        clip: spare,
        track,
        start: at,
    };
    let mut trip = cut(&old, id);
    trip.to = Some((track, at as usize..(at + length) as usize));
    let (want, missing) = expected(&mixer, &old, &before, &[trip], false);
    let skipped = e
        .group("Paste", |e| {
            let placed = e.copy_clips(&[target], false)?[0];
            e.carry_automation(&saved, &[(id, placed)], false, &standing)
        })
        .unwrap();
    assert_eq!(skipped.into_iter().collect::<BTreeSet<_>>(), missing);
    verify(&mut band, &before, &want, true);
}

#[test]
fn pasting_after_the_original_changed_or_disappeared() {
    cases("cut and paste", 24, clipboard);
}

fn sections(
    e: &mut Editor,
    mixer: &Mixer,
    rng: &mut SplitMix64,
) -> Vec<(SongSectionId, Range<Ticks>)> {
    let mut sections = Vec::new();
    let mut ticks = Vec::new();
    let mut end = 0;
    for _ in 0..4 + rng.below(3) {
        let length = 1 + rng.below(20) as Ticks;
        let id = e.add_song_section("", length).unwrap();
        sections.push((id, end..end + length));
        ticks.extend([end, end, end + length - 1]);
        end += length;
    }
    ticks.extend([end, end, end + 13, end + 33]);
    for &of in mixer.values().flatten().flatten() {
        let values: Vec<_> = ticks
            .iter()
            .map(|&t| (t, of.value_at((1 + rng.below(10)) as f64 / 10.)))
            .collect();
        e.add_points(of, &values).unwrap();
        bend(e, of, rng);
    }
    sections
}

fn arrangement(seed: u64, remove: bool) {
    let mut rng = SplitMix64(seed);
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let mixer = mixer(e, 1, &mut rng);
    let sections = sections(e, &mixer, &mut rng);
    let end = sections.last().unwrap().1.end;
    let mut order: Vec<_> = (0..sections.len()).collect();
    let picked = rng.below(order.len() as u64) as usize;
    let mut selected = vec![picked];
    if rng.below(2) == 0 {
        selected.push((picked + 2) % order.len());
        selected.sort_unstable();
    }
    order.retain(|i| !selected.contains(i));
    let ids: Vec<_> = selected.iter().map(|&i| sections[i].0).collect();
    let mut at = rng.below(order.len() as u64 + 1) as usize;
    if selected.len() == 1 && at == picked {
        at = (at + 1) % (order.len() + 1);
    }
    let before_id = order.get(at).map(|&i| sections[i].0);
    if !remove {
        order.splice(at..at, selected);
    }

    // Read the old tick numbers in the requested order, including the tail.
    let times: Vec<_> = order
        .iter()
        .flat_map(|&i| sections[i].1.clone())
        .chain(end..)
        .take(END)
        .collect();
    band.sync_all();
    let e = &mut band.editors[0];
    let before = e.project().clone();
    let mut want = read(&before, &mixer);
    for line in want.values_mut() {
        *line = times
            .iter()
            .map(|&t| line[(t as usize).min(END - 1)])
            .collect();
    }
    if remove {
        e.remove_song_sections(&ids).unwrap();
    } else {
        e.move_song_sections(&ids, before_id).unwrap();
    }
    let result = e.project().song_sections();
    let wanted = order.iter().map(|&i| sections[i].0);
    assert!(result.iter().map(|s| s.id).eq(wanted));
    verify(&mut band, &before, &want, false);
}

#[test]
fn moving_sections_with_jumps() {
    cases("move sections", 24, |seed| arrangement(seed, false));
}

#[test]
fn removing_sections_with_jumps() {
    cases("remove sections", 24, |seed| arrangement(seed, true));
}

fn meet(band: &mut Band, first: usize) {
    let mut quiet = 0;
    for _ in 0..20 {
        let count = band.server.len();
        for who in [first, 1 - first] {
            band.sync(who);
            band.editors[who].settle_crossings().unwrap();
        }
        quiet = if band.server.len() == count {
            quiet + 1
        } else {
            0
        };
        if quiet == 2 {
            band.sync_all();
            return;
        }
    }
    panic!("edits did not settle");
}

fn other_edit(e: &mut Editor, target: ClipTarget, of: Automated, seed: u64, rng: &mut SplitMix64) {
    let points = e.project().points(of);
    let mut point = points[1 + rng.below(3) as usize];
    match seed % 4 {
        0 => {
            point.tick += 1 + rng.below(20) as Ticks;
            e.move_points(of, &[point]).unwrap();
        }
        1 => {
            point.value = of.value_at(0.125);
            e.change_points(of, &[point], "Change Point").unwrap();
        }
        2 => {
            let start = 105 + rng.below(20) as Ticks;
            e.move_clips(&[ClipTarget { start, ..target }]).unwrap();
        }
        _ => {
            let at = 140 + rng.below(30) as Ticks;
            let ride = [(at, of.value_at(0.3)), (at + 6, of.value_at(0.9))];
            e.write_automation(of, at..at + 7, &ride, 0.).unwrap();
        }
    }
}

fn concurrent(case: u64) {
    // Replay the very same two edits with either clock ahead and either
    // change reaching the server first. Each delivery has its own case.
    let first = (case % 2) as usize;
    let late = (case / 2 % 2) as usize;
    let seed = case / 4;
    let mut rng = SplitMix64(seed);
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.audio_track();
    let at = rng.below(30) as Ticks;
    let clip = region(e, track, at, 24);
    let of = [Automated::Volume, Automated::Pan][rng.below(2) as usize](track);
    let values = [(0, 0.2), (4, 0.7), (8, 0.4), (15, 0.8), (24, 0.2)];
    e.add_points(of, &values.map(|(n, h)| (at + n, of.value_at(h))))
        .unwrap();
    bend(e, of, &mut rng);
    let start = at + 1 + rng.below(50) as Ticks;
    let target = ClipTarget { clip, track, start };
    band.sync_all();
    for e in &mut band.editors {
        assert!(e.settle_crossings().unwrap().is_empty());
    }
    band.editors[late].set_clock_correction(60_000);
    let before = band.server.len();
    band.editors[0]
        .drag_regions_with_automation(&[target], false, false, DragMode::Overlap, &standing)
        .unwrap();
    other_edit(&mut band.editors[1], target, of, seed, &mut rng);
    meet(&mut band, first);
    assert!(band.server.len() >= before + 2);
    for e in &band.editors {
        assert!(!e.project().points(of).is_empty());
    }
}

#[test]
fn moving_while_someone_edits_the_same_track() {
    cases("concurrent move", 80, concurrent);
}
