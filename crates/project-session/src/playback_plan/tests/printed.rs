//! What Ben hears of an effect that only Anna has, against what she hears. Every
//! recording here sounds all the time, so a hole in a file or between two of them shows.
//!
//! The seeds of the random songs are fixed. To look for more, set `MOSS_SEEDS` and
//! optionally `MOSS_SEEDS_FROM`.

use std::cell::RefCell;
use std::time::Instant;

use moss_audio_engine::{
    AudioProcessor, NoteEvent, Transport, render_offline, render_offline_with,
};
use moss_project_model::{
    EditError, FadeType, FlexMode, NewPrint, NewTake, NewTakes, Stroke, TimeSignature,
    demo::SplitMix64,
};

use super::*;

type Stretched = HashMap<(ShapeKey, usize, usize), Arc<[f32]>>;

/// The files of one computer, stretched without a vocoder: only the time counts.
#[derive(Default)]
struct Shelf {
    files: HashMap<FileHash, Arc<[f32]>>,
    stretched: RefCell<Stretched>,
    /// Whether the effect runs here. It changes nothing.
    has_effect: bool,
}

impl Material for Shelf {
    fn samples(&self, file: FileHash, shape: &Shape) -> Option<Samples> {
        let data = self.files.get(&file)?;
        if shape.speed == 1.0 && shape.flex.is_none() {
            return Some(Samples {
                map: None,
                data: data.clone(),
                start: 0,
                speed: 1.0,
            });
        }
        let frames = data.len() / 2;
        let part = shape.part.padded(frames);
        let map = shape.flex.as_ref().map(|(_, map)| map.clone());
        let mut known = self.stretched.borrow_mut();
        let key = (shape.key(file), part.start, part.end);
        let stretched = known.entry(key).or_insert_with(|| {
            let output = |frame: usize| {
                let retimed = map.as_ref().filter(|map| map.changes_tempo());
                let frame = retimed.map_or(frame as f64, |map| map.output_frame(frame as f64));
                (frame / shape.speed).round() as usize
            };
            let samples = (output(part.start)..output(part.end)).flat_map(|at| {
                let at = at as f64 * shape.speed;
                let frame = map.as_ref().map_or(at, |map| map.frame_at(at)).round();
                let frame = (frame.max(0.0) as usize).min(frames - 1);
                [data[2 * frame], data[2 * frame + 1]]
            });
            samples.collect()
        });
        Some(Samples {
            data: stretched.clone(),
            map,
            start: part.start,
            speed: shape.speed,
        })
    }

    fn plays_live(&self, _: TrackId) -> bool {
        false
    }

    fn file_state(&self, file: FileHash) -> FileState {
        match self.is_here(file) {
            true => FileState::Ready,
            false => FileState::Missing,
        }
    }

    fn is_here(&self, file: FileHash) -> bool {
        self.files.contains_key(&file)
    }

    fn place_of(&self, _: SlotId) -> Option<usize> {
        self.has_effect.then_some(1)
    }

    fn is_in_hand(&self, _: SlotId) -> bool {
        false
    }
}

/// An audio track with an effect of Anna's.
struct Song {
    editor: Editor,
    track: TrackId,
    anna: Shelf,
    ben: Shelf,
    prints: u32,
}

/// Of `file(1)` and `file(2)`.
const RECORDED: [u64; 2] = [144_000, 192_777];

#[test]
fn a_print_tail_can_resume_after_silence_during_a_hold() {
    use moss_audio_engine::Tail;
    use moss_project_model::BuiltIn;

    let mut song = Song::new();
    song.record_takes(1, 0, BAR).unwrap();
    let reverb = Device::BuiltIn(BuiltIn {
        effect: 3,
        name: "Reverb".into(),
    });
    let e = &mut song.editor;
    let slot = e.add_slot(song.track, reverb, Some(0), None).unwrap();
    let freeze = [(0, 0.), (BAR / 2, 1.), (2 * BAR, 1.), (2 * BAR + 1, 0.)];
    e.add_points(Automated::Knob(slot, 20), &freeze).unwrap();
    let job = e
        .project()
        .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
        .remove(0);
    let plan = PrintPlan::new(e.project(), &song.anna, &job).unwrap();
    assert!(matches!(plan.tail, Tail::Playing { may_return: true }));
}

struct ClockedTail;

impl AudioProcessor for ClockedTail {
    fn process(
        &mut self,
        time: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        if time.position_beats < 12.0 {
            let level = time.bpm as f32 / 480.0 + f32::from(time.time_signature.0) / 8.0;
            left.fill(level);
            right.fill(level);
        }
    }
}

#[test]
fn a_side_chain_print_is_replaced_when_its_tail_hears_a_new_clock() {
    for signature in [false, true] {
        let mut song = Song::new();
        song.record_takes(1, 0, BAR).unwrap();
        let e = &mut song.editor;
        let key = e.add_track(TrackKind::Audio, "", None).unwrap();
        let slot = e.project().segments(song.track)[0].through[0];
        e.set_side_chain(&[slot], Some(key)).unwrap();

        let job = |e: &Editor, again| {
            e.project()
                .print_jobs(e.me(), |_| true, |_| true, |_, _| again)
                .pop()
        };
        let play = |e: &Editor, job: &moss_project_model::PrintJob| {
            let PrintPlan { plan, range, tail } =
                PrintPlan::new(e.project(), &song.anna, job).unwrap();
            let insert = (
                key_of(song.track),
                1,
                Box::new(ClockedTail) as Box<dyn AudioProcessor>,
            );
            render_offline_with(&plan, vec![insert], range, tail, 0, SAMPLE_RATE, |_| true)
                .unwrap()
                .samples
        };
        let before = job(e, false).unwrap();
        let old = play(e, &before);
        e.publish_print(&NewPrint {
            bpm: before.tempo.bpm_at(0.0),
            job: before.clone(),
            file: file(3),
            gain: 1.0,
            frames: old.len() as u64 / 2,
        })
        .unwrap();
        assert!(job(e, false).is_none());

        if signature {
            e.set_signature(2 * BAR, TimeSignature::new(3, 4)).unwrap();
        } else {
            e.add_tempo_point(BAR + BAR / 4, Bpm::new(90.)).unwrap();
        }
        let fresh = play(e, &job(e, true).unwrap());
        assert_ne!(old, fresh);
        let replacement = job(e, false).map_or(old, |new| {
            assert_ne!(new.recipe, before.recipe);
            play(e, &new)
        });
        assert_same(&replacement, &fresh, "the file after changing the clock");

        let current = job(e, true).unwrap();
        e.add_tempo_point(25 * BAR, Bpm::new(150.)).unwrap();
        e.set_signature(25 * BAR, TimeSignature::new(5, 4)).unwrap();
        let later = job(e, true).unwrap();
        assert_eq!(current.recipe, later.recipe);
        assert_eq!(play(e, &later), fresh);
    }
}

impl Song {
    fn new() -> Self {
        let mut editor = editor();
        let track = editor.add_track(TrackKind::Audio, "", None).unwrap();
        let effect = Device::Plugin(support::effect());
        editor.add_slot(track, effect, None, None).unwrap();
        let mut anna = Shelf {
            has_effect: true,
            ..Shelf::default()
        };
        let mut ben = Shelf::default();
        for (number, frames) in (1..).zip(RECORDED) {
            // Slowly up and down, so that a wrong place shows, too.
            let level = |frame: u64| {
                let turns = frame as f32 / 170_000.0 + f32::from(number) * 0.37;
                0.5 + 0.2 * (turns * std::f32::consts::TAU).sin()
            };
            let samples: Arc<[f32]> = (0..frames).flat_map(|frame| [level(frame); 2]).collect();
            anna.files.insert(file(number), samples.clone());
            ben.files.insert(file(number), samples);
        }
        Self {
            editor,
            track,
            anna,
            ben,
            prints: 0,
        }
    }

    /// Two passes of a cycle.
    fn record_takes(&mut self, number: u8, start: Ticks, end: Ticks) -> Result<(), EditError> {
        let take = |frame| NewTake { start, end, frame };
        let takes = NewTakes {
            file: file(number),
            frames: RECORDED[usize::from(number) - 1],
            bpm: self.editor.project().tempo().bpm_at(start as f64),
            takes: vec![take(0.0), take(30_000.0)],
        };
        self.editor.record_takes(self.track, &takes, "").map(drop)
    }

    /// Anna's computer makes all files that are due, and Ben gets them.
    fn print(&mut self) {
        loop {
            let project = self.editor.project();
            let jobs = project.print_jobs(self.editor.me(), |_| true, |_| true, |_, _| false);
            let plans = jobs.into_iter().filter_map(|job| {
                let PrintPlan { plan, range, .. } = PrintPlan::new(project, &self.anna, &job)?;
                Some((job, render(&plan, range)))
            });
            // A recording can end before the part of it that a region shows.
            let mut plans = plans.filter(|(_, samples)| !samples.is_empty());
            let Some((job, samples)) = plans.next() else {
                return;
            };
            drop(plans);
            self.prints += 1;
            let mut hash = [0xff; 32];
            hash[..4].copy_from_slice(&self.prints.to_le_bytes());
            let print = NewPrint {
                bpm: job.tempo.bpm_at(0.0),
                job,
                file: FileHash(hash),
                gain: 1.0,
                frames: samples.len() as u64 / 2,
            };
            self.ben.files.insert(print.file, samples.into());
            self.editor.publish_print(&print).unwrap();
        }
    }

    /// The left side of the whole song, on this computer.
    fn heard(&self, shelf: &Shelf) -> Vec<f32> {
        let project = self.editor.project();
        let plan = Planner::default().plan(project, shelf, &Mix::default(), None, false);
        let ends = project.clips().map(|clip| clip.repeats_until);
        let samples = render(&plan, 0..ends.max().unwrap_or(0));
        samples.into_iter().step_by(2).collect()
    }

    /// Does something that people do to regions. Some of it is refused.
    fn change(&mut self, rng: &mut SplitMix64) -> Result<(), EditError> {
        let clips: Vec<_> = (self.editor.project().clips_on(self.track))
            .cloned()
            .collect();
        let Some(clip) = clips.get(rng.below(clips.len().max(1) as u64) as usize) else {
            return Ok(());
        };
        let mut number = rng.below(28);
        // Half of the time on the grid.
        let mut tick = |length: Ticks| {
            let tick = rng.below(length.max(1) as u64) as Ticks;
            let grid = [1, BAR / 16, BAR / 4, 1][rng.below(4) as usize];
            tick / grid * grid
        };
        let (any, inside) = (tick(4 * BAR), clip.start + tick(clip.length));
        let length = BAR / 16 + tick(BAR);
        let target = ClipTarget {
            clip: clip.id,
            track: self.track,
            start: any,
        };
        let ids = &[clip.id];
        let mut pick = |n| rng.below(n) as usize;
        if clips.len() > 8 && number < 4 {
            number = 27;
        }
        let e = &mut self.editor;
        match number {
            0 | 1 => e.copy_clips(&[target], false).map(drop),
            2 => e.move_clips(&[target]),
            3..=5 => e.split_clips(ids, inside).map(drop),
            6 => e.trim_left(&[(clip.id, inside)]),
            7 => e.trim_right(&[(clip.id, inside)]),
            8 => e.loop_clips(ids, Loop::Until(clip.end() + any)),
            9 => e.set_clip_gain(ids, pick(7) as f64 - 3.0),
            10..=12 => e.set_clip_fades(ids, pick(1_500) as f64, pick(1_500) as f64),
            13 | 14 => {
                let kinds = [FadeType::X, FadeType::EqP, FadeType::XS, FadeType::Out];
                e.set_fade_type(ids, kinds[pick(4)])?;
                e.set_fade_length(ids, false, pick(400) as f64)
            }
            15 => e.set_region_reverse(ids, !clip.reverse),
            16 => e.set_region_stretch(ids, [50.0, 80.0, 100.0, 133.0, 150.0][pick(5)]),
            17 => e.set_follow_tempo(ids, !clip.follow_tempo),
            18 | 19 => {
                let number = 1 + pick(2) as u8;
                self.record_takes(number, any / 2, any / 2 + length)
            }
            20..=22 => {
                let Some(folder) = e.project().takes_of(clip) else {
                    return Ok(());
                };
                let take = folder.takes[pick(folder.takes.len() as u64)].id;
                let start = any / 4;
                let stroke = Stroke {
                    start,
                    end: start + length / 2,
                    take: (pick(6) > 0).then_some(take),
                };
                e.comp(clip.id, &[stroke]).map(drop)
            }
            23 => {
                let bpm = Bpm::new(60.0 + pick(120) as f64);
                e.add_tempo_point(any, bpm)?;
                e.bend_tempo_start((pick(2) == 0).then_some(0.0))
            }
            24 => {
                let modes = [None, Some(FlexMode::Slicing), Some(FlexMode::Polyphonic)];
                e.set_track_flex(self.track, modes[pick(3)])
            }
            25 => {
                let frame = pick(144_000) as i64;
                let heard_at = frame + pick(20_000) as i64 - 10_000;
                e.flex(clip.id, &[FlexPoint::new(frame, heard_at)], "")
            }
            26 => {
                let signature = TimeSignature::new(3 + pick(3) as u8, 4);
                e.set_signature(any / BAR * BAR, signature)
            }
            _ => match clips.len() {
                ..3 => Ok(()),
                _ => e.delete_clips(ids),
            },
        }
    }
}

fn render(plan: &Plan, range: std::ops::Range<Ticks>) -> Vec<f32> {
    render_offline(plan, Vec::new(), range, SAMPLE_RATE, |_| true).samples
}

/// The first frame and the length of the longest passage in which this is true of what
/// the two hear.
fn longest(anna: &[f32], ben: &[f32], is_so: impl Fn(f32, f32) -> bool) -> (usize, usize) {
    let mut longest = (0, 0);
    let mut start = 0;
    for frame in 0..anna.len().max(ben.len()) {
        let [a, b] = [anna, ben].map(|sound| sound.get(frame).copied().unwrap_or(0.0));
        if !is_so(a, b) {
            start = frame + 1;
        } else if frame + 1 - start > longest.1 {
            longest = (start, frame + 1 - start);
        }
    }
    longest
}

/// Where Ben hears next to nothing in the middle of what Anna hears.
#[track_caller]
fn assert_no_hole(anna: &[f32], ben: &[f32], what: &str) {
    let (start, frames) = longest(anna, ben, |a, b| a > 0.05 && b < 0.6 * a);
    // Where silence follows for her, a seam rings on a little longer than a cut.
    let around = start.saturating_sub(2_000)..start + frames + 2_000;
    let goes_on = anna.get(around);
    let goes_on = goes_on.is_some_and(|sound| sound.iter().all(|sample| *sample > 0.1));
    assert!(
        frames < 200 || !goes_on,
        "{what}: a hole of {frames} frames at {start}"
    );
}

#[track_caller]
fn assert_same(anna: &[f32], ben: &[f32], what: &str) {
    let (start, frames) = longest(anna, ben, |a, b| (a - b).abs() > 0.02);
    // The place of an edge is rounded.
    assert!(frames < 5, "{what}: {frames} frames differ at {start}");
}

/// The first and the last part of the comp are shorter than the fades of the region, so
/// these go on in their neighbours. The third part is silent.
#[test]
fn fades_over_the_seams_of_a_comp_leave_no_hole_in_an_older_print() {
    let mut song = Song::new();
    song.record_takes(1, 0, BAR).unwrap();
    let clip = song
        .editor
        .project()
        .clips_on(song.track)
        .next()
        .unwrap()
        .id;
    let folder = song.editor.project().clip(clip).unwrap();
    let folder = song.editor.project().takes_of(folder).unwrap();
    let [a, b] = [0, 1].map(|index| Some(folder.takes[index].id));
    let edges = [0, 1, 4, 5, 7, 8].map(|eighth| eighth * BAR / 8);
    let parts = edges.windows(2).zip([a, b, None, a, b]);
    let strokes = parts.map(|(edges, take)| Stroke {
        start: edges[0],
        end: edges[1],
        take,
    });
    let strokes: Vec<_> = strokes.collect();
    song.editor.comp(clip, &strokes).unwrap();
    song.print();
    assert_same(&song.heard(&song.anna), &song.heard(&song.ben), "printed");

    song.editor.set_clip_fades(&[clip], 500.0, 500.0).unwrap();
    let anna = song.heard(&song.anna);
    for what in ["older", "printed"] {
        let ben = song.heard(&song.ben);
        assert_no_hole(&anna, &ben, what);
        assert_same(&anna, &ben, what);
        // Beyond the seams, which ring on for 10 ms.
        let silence = 48_000 + 500..60_000;
        for sound in [&anna, &ben] {
            assert!(sound[silence.clone()].iter().all(|sample| *sample == 0.0));
        }
        song.print();
    }
}

#[test]
fn random_songs_have_no_hole_in_older_or_new_prints() {
    let number = |name: &str, default: u64| {
        let found = std::env::var(name).ok().and_then(|n| n.parse().ok());
        found.unwrap_or(default)
    };
    let from = number("MOSS_SEEDS_FROM", 0);
    for seed in from..from + number("MOSS_SEEDS", 10) {
        let mut rng = SplitMix64(seed);
        let mut song = Song::new();
        for number in 1..=2u8 {
            let recording = NewRecording {
                file: file(number),
                frames: RECORDED[usize::from(number) - 1],
                beat_zero: [0, 100, -50][rng.below(3) as usize],
                bpm: Bpm::new([120.0, 97.3, 140.0][rng.below(3) as usize]),
                follow_tempo: rng.below(3) == 0,
            };
            let at = rng.below(2 * BAR as u64) as Ticks;
            let added = (song.editor).add_recording(song.track, recording, at, at, "");
            added.unwrap();
        }
        for round in 0..3 {
            for _ in 0..=rng.below(8) {
                let _ = song.change(&mut rng);
            }
            let project = song.editor.project();
            let is_long = |clip: &Clip| clip.repeats_until > 12 * BAR;
            if project.clips().any(is_long) || project.passages(song.track).len() > 40 {
                break;
            }
            let anna = song.heard(&song.anna);
            let what = format!("seed {seed}, round {round}");
            assert_no_hole(&anna, &song.heard(&song.ben), &format!("{what}, older"));
            song.print();
            assert_same(&anna, &song.heard(&song.ben), &what);
        }
    }
}
