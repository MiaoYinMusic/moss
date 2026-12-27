//! What several microphones recorded of one performance, on tracks that are Quantize
//! Locked. It only sounds right as long as they have the same Flex markers, play the same
//! take and use the same Flex mode. Here is which regions belong to one performance, and
//! what keeps them from staying together. Quantizing, marker edits, the choice of a take,
//! the window, agents and the check all ask here.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use crate::project::flex::CLOSEST;
use crate::project::takes::cover;
use crate::project::value::Birth;
use crate::{
    ChangeId, Choice, Chosen, Clip, ClipId, CompPart, Document, EditError, Editor, Field, FileHash,
    FlexMap, Project, Recording, SAMPLE_RATE, SourceId, TakeFolder, TakeId, Ticks, TrackId,
};

/// Microphones that were moved against each other by less than this still belong together.
/// Nobody moves a part of a song by so little, but whoever aligns a room with the drum does.
const ALIGNED_MS: f64 = 50.;

/// Why regions that hang together would not stay together.
#[derive(Clone, Debug, PartialEq)]
pub enum Apart {
    Playback,
    Tempo,
    Loops,
    /// The second one is heard this much later.
    Ms(f64),
    /// The second one plays a comp.
    Comp,
    /// The second one has no take that was recorded with this one.
    Take(String),
    /// Other places need other markers for one of the takes.
    Markers,
}

impl Apart {
    /// What the user is told about two regions or tracks.
    pub(crate) fn say(&self, [a, b]: [&str; 2]) -> String {
        let (why, advice) = match self {
            Self::Playback => (
                "they are stretched, reversed or follow the tempo differently".into(),
                "Match them",
            ),
            Self::Tempo => ("their recorded tempos differ".into(), "Match them"),
            Self::Loops => (
                "their loops play different places of the recording at the same time".into(),
                "Match them",
            ),
            Self::Ms(ms) => {
                let why = match *ms < 0. {
                    true => format!("{b} lies {:.0} ms earlier than {a}", ms.abs()),
                    false => format!("{b} lies {ms:.0} ms later than {a}"),
                };
                (why, "Move one of them")
            }
            Self::Comp => (
                format!("{b} plays a comp of several takes"),
                "Choose one take or flatten them",
            ),
            Self::Markers => (
                "their takes have different Flex markers".into(),
                "Reset Flex on one of them",
            ),
            Self::Take(name) => {
                return format!(
                    "Quantize Locked keeps {a} and {b} on the same take, but {b} has none that \
                     was recorded with “{name}”. Choose another one, or switch Quantize Locked \
                     off in their group"
                );
            }
        };
        format!(
            "Quantize Locked moves {a} and {b} together, but {why}. {advice}, or switch Quantize \
             Locked off in their group"
        )
    }
}

/// Two recordings of one performance that no longer agree.
#[derive(Clone, Debug, PartialEq)]
pub struct OutOfStep {
    pub clips: [ClipId; 2],
    pub what: Step,
    /// Where the affected part begins, or the cut of a crossfade.
    pub at: Ticks,
    /// Greatest separation in that part, or the difference in fade lengths.
    pub ms: Option<f64>,
}

/// What recordings of one performance have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Take,
    Markers,
    FlexMode,
    Timing,
    Crossfade,
}

/// One recording, as a region plays it in one pass of its loop between two times.
#[derive(Clone, Copy)]
struct Heard<'a> {
    clip: &'a Clip,
    source: SourceId,
    recording: &'a Recording,
    take: Option<TakeId>,
    pass: Ticks,
    from: Ticks,
    to: Ticks,
}

impl Heard<'_> {
    fn frame_at(&self, tick: Ticks) -> f64 {
        (self.clip).frame_in_pass(self.recording, self.pass, tick as f64)
    }
}

/// Two of them, where they sound at the same time.
struct Meeting {
    from: Ticks,
    ticks: Ticks,
    /// The frames of both files there, and at the end.
    frames: [[f64; 2]; 2],
    /// Milliseconds per frame on the slower clock. When one microphone
    /// runs out first, measure how long the other takes to catch up.
    ms: f64,
}

impl Meeting {
    /// By how much the second one is heard later, at the beginning and at the end.
    fn apart(&self) -> [f64; 2] {
        self.frames.map(|[a, b]| (a - b) * self.ms)
    }

    fn is_near(&self) -> [bool; 2] {
        self.apart().map(|ms| ms.abs() < ALIGNED_MS)
    }

    /// Whether the same markers keep them as they are. A trim of a recording that does
    /// not follow the tempo is rounded.
    fn is_steady(&self) -> bool {
        let [first, last] = self.frames.map(|[a, b]| a - b);
        self.is_near() == [true; 2] && (first - last).abs() <= CLOSEST as f64
    }

    /// Whether they play some of the same time of their files.
    fn is_same_moment(&self) -> bool {
        let [x, y] = [0, 1].map(|i| {
            let (from, to) = (self.frames[0][i], self.frames[1][i]);
            (from.min(to), from.max(to))
        });
        x.1.min(y.1) - x.0.max(y.0) > CLOSEST as f64
    }
}

/// Another microphone of a take folder, in time of its own folder.
pub(super) struct Partner {
    pub clip: Clip,
    /// The takes that are to be heard, with the ones here that were recorded together with
    /// them. `None` if this is an ordinary region, which is its only take.
    pub takes: Vec<(TakeId, Option<TakeId>)>,
    /// What it plays if it was together with the one that is edited.
    pub before: Vec<CompPart>,
    /// What it has to play from now on.
    pub after: Vec<CompPart>,
}

/// Follows the chain of regions from this one to its end.
fn last_of(chain: &HashMap<ClipId, ClipId>, mut id: ClipId) -> ClipId {
    while let Some(&next) = chain.get(&id) {
        id = next;
    }
    id
}

fn is_comp(clip: &Clip) -> bool {
    matches!(clip.chosen.map(|c| c.choice), Some(Choice::Comp(_)))
}

fn is_one_folder(a: &Clip, b: &Clip) -> bool {
    a.chosen.is_some() && a.chosen.map(|c| c.folder) == b.chosen.map(|c| c.folder)
}

struct Microphones<'a> {
    project: &'a Project,
    document: &'a Document,
    recorded: OnceCell<HashMap<FileHash, ChangeId>>,
}

impl<'a> Microphones<'a> {
    fn new(editor: &'a Editor) -> Self {
        Self {
            project: &editor.project,
            document: &editor.document,
            recorded: OnceCell::new(),
        }
    }

    /// One pass creates its sources in the same change. A region that became different
    /// from its copies has a source of its own since then, so this is the oldest one with
    /// the same file, also if nothing plays it now.
    fn recorded(&self, recording: &Recording) -> Option<ChangeId> {
        let all = self.recorded.get_or_init(|| {
            let mut all: HashMap<FileHash, ChangeId> = HashMap::new();
            for (_, record) in self.document.objects() {
                if let Some(Birth::Recording(birth)) = record.birth() {
                    let first = all.entry(birth.file).or_insert(record.created());
                    *first = record.created().min(*first);
                }
            }
            all
        });
        all.get(&recording.file).copied()
    }

    /// What is heard of a region in all passes that touch the time between these two.
    fn heard(&self, clip: &'a Clip, from: Ticks, to: Ticks) -> Vec<Heard<'a>> {
        let sections = self.project.sections(clip);
        let passes = clip.passes().skip_while(|pass| pass.1 <= from);
        let mut heard = Vec::new();
        for (pass, until) in passes.take_while(|pass| pass.0 < to) {
            for section in &sections {
                let Some(recording) = self.project.recording(section.source) else {
                    continue;
                };
                let edge = |tick| clip.time.edge(pass, clip.source_start, tick);
                let is_whole = (section.start, section.end) == (clip.source_start, clip.source_end);
                let (start, end) = match is_whole {
                    true => (pass, until),
                    false => (edge(section.start), edge(section.end).min(until)),
                };
                if start < end {
                    heard.push(Heard {
                        clip,
                        source: section.source,
                        recording,
                        take: section.take,
                        pass,
                        from: start,
                        to: end,
                    });
                }
            }
        }
        heard
    }

    /// Where two of them sound at the same time. The end of a region that only reaches
    /// into the next one by as much as microphones are aligned does not count.
    fn meeting(&self, a: &Heard, b: &Heard) -> Option<Meeting> {
        let (from, to) = (a.from.max(b.from), a.to.min(b.to));
        if from >= to {
            return None;
        }
        let song = self.project.tempo().frames_between(from, to);
        let ms = song * 1000. / SAMPLE_RATE;
        let shorter = (a.to - a.from).min(b.to - b.from);
        if ms < ALIGNED_MS && (to - from) * 2 < shorter {
            return None;
        }
        let frames = [from, to].map(|tick| [a, b].map(|heard| heard.frame_at(tick)));
        let [x, y] = [0, 1].map(|i| frames[1][i] - frames[0][i]);
        let distance = x.abs().min(y.abs());
        if distance == 0. {
            return None;
        }
        Some(Meeting {
            from,
            ticks: to - from,
            frames,
            ms: ms / distance.copysign(x),
        })
    }

    /// Both lists are in the order of time.
    fn meetings_of(
        &self,
        ones: impl IntoIterator<Item = Heard<'a>>,
        others: impl IntoIterator<Item = Heard<'a>>,
    ) -> Vec<(Heard<'a>, Heard<'a>, Meeting)> {
        let mut meetings = Vec::new();
        let mut others = others.into_iter().peekable();
        for one in ones {
            while let Some(&other) = others.peek() {
                if let Some(meeting) = self.meeting(&one, &other) {
                    meetings.push((one, other, meeting));
                }
                if other.to > one.to {
                    break;
                }
                others.next();
            }
        }
        meetings
    }

    /// Everything that two regions on different tracks play at the same time.
    fn meetings(&self, a: &'a Clip, b: &'a Clip) -> Vec<(Heard<'a>, Heard<'a>, Meeting)> {
        let from = a.start.max(b.start);
        let to = a.repeats_until.min(b.repeats_until);
        if a.track == b.track || from >= to {
            return Vec::new();
        }
        self.meetings_of(self.heard(a, from, to), self.heard(b, from, to))
    }

    /// Whether two regions are recordings of one performance, and if so, what would move
    /// them against each other although they get the same markers.
    ///
    /// What lies at the same place belongs together, whoever recorded or imported it, and
    /// however long its file is. What was recorded together belongs together also after it
    /// was moved. Every pass of a loop counts like a region of its own.
    fn bond(&self, a: &'a Clip, b: &'a Clip) -> Option<Result<(), (Apart, Ticks, f64)>> {
        let mut found = None;
        for (one, other, meeting) in self.meetings(a, b) {
            if meeting.is_steady() {
                found = Some(Ok(()));
                continue;
            }
            let hangs_together = meeting.is_near() != [false; 2]
                || meeting.is_same_moment()
                    && self.recorded(one.recording) == self.recorded(other.recording);
            if !hangs_together {
                continue;
            }
            let playback = |c: &Clip| (c.stretch, c.follow_tempo, c.reversed);
            let [first, last] = meeting.apart();
            let ms = if last.abs() > first.abs() {
                last
            } else {
                first
            };
            let why = if playback(a) != playback(b) {
                Apart::Playback
            } else if one.recording.tempo != other.recording.tempo {
                Apart::Tempo
            } else if one.pass != a.start || other.pass != b.start {
                Apart::Loops
            } else {
                Apart::Ms(ms)
            };
            return Some(Err((why, meeting.from, ms.abs())));
        }
        found
    }

    /// The first region, and every one on these tracks that hangs together with it, directly
    /// or through others. Each comes with the index of the one that it was found by.
    fn together(
        &self,
        first: &'a Clip,
        tracks: &[TrackId],
        mut hang: impl FnMut(&'a Clip, &'a Clip) -> bool,
    ) -> Vec<(usize, &'a Clip)> {
        let mut rest: Vec<_> = tracks
            .iter()
            .flat_map(|&track| self.project.clips_on(track))
            .filter(|c| c.id != first.id && self.project.recording(c.source).is_some())
            .collect();
        let mut found = vec![(0, first)];
        let mut next = 0;
        while let Some(&(_, one)) = found.get(next) {
            found.extend((rest.extract_if(.., |other| hang(one, other))).map(|c| (next, c)));
            next += 1;
        }
        found
    }

    fn not_together(&self, clips: [&Clip; 2], why: Apart) -> EditError {
        let name = |c: &Clip| {
            let track = self.project.track(c.track);
            track.map_or(String::new(), |t| format!("‘{}’", t.name))
        };
        EditError::NotTogether {
            clips: clips.map(|c| c.id),
            names: clips.map(name),
            why,
        }
    }

    fn partners(&self, first: &'a Clip, tracks: &[TrackId]) -> Result<Vec<ClipId>, EditError> {
        // Markers belong to a recording, and a comp has several.
        if is_comp(first) {
            return Ok(Vec::new());
        }
        // All regions of a folder that play a take share its markers.
        let is_same_take = |a: &Clip, b: &Clip| a.chosen.is_some() && a.chosen == b.chosen;
        let mut failed = None;
        let found = self.together(first, tracks, |one, other| {
            let bond = match failed {
                None if is_same_take(one, other) => return true,
                None => self.bond(one, other),
                Some(_) => None,
            };
            let why = match bond {
                None => return false,
                Some(Err((why, ..))) => why,
                Some(Ok(())) if is_comp(other) => Apart::Comp,
                Some(Ok(())) => return true,
            };
            failed = Some(self.not_together([one, other], why));
            false
        });
        let error = failed.or_else(|| self.left_behind(&found, tracks));
        let found = &found[1..];
        match error {
            Some(error) => Err(error),
            None if found.iter().all(|(_, c)| is_same_take(c, first)) => Ok(Vec::new()),
            None => Ok(found.iter().map(|(_, c)| c.id).collect()),
        }
    }

    /// A comp can use a take that gets markers elsewhere, such as in another copy of its
    /// folder. Then the microphones that sound together with the comp need them too.
    fn left_behind(&self, found: &[(usize, &'a Clip)], tracks: &[TrackId]) -> Option<EditError> {
        let regions: HashSet<_> = found.iter().map(|(_, c)| c.id).collect();
        let takes: HashSet<_> = found.iter().filter_map(|(_, c)| c.chosen).collect();
        // Ordinary copies keep their markers, also while they still share the recording.
        let is_changed = |heard: &Heard| {
            let take = heard.clip.chosen.zip(heard.take);
            let take = take.map(|(chosen, take)| Chosen {
                choice: Choice::Take(take),
                ..chosen
            });
            regions.contains(&heard.clip.id) || take.is_some_and(|take| takes.contains(&take))
        };
        let all = || tracks.iter().flat_map(|&t| self.project.clips_on(t));
        let is_copy = |c: &Clip| {
            takes
                .iter()
                .any(|t| c.chosen.map(|c| c.folder) == Some(t.folder))
        };
        for comp in all().filter(|c| is_comp(c) && is_copy(c)) {
            for other in all() {
                let mut meetings = self.meetings(comp, other).into_iter();
                if meetings
                    .any(|(a, b, meeting)| meeting.is_steady() && is_changed(&a) && !is_changed(&b))
                {
                    return Some(self.not_together([other, comp], Apart::Comp));
                }
            }
        }
        None
    }

    // ---- takes -------------------------------------------------------------

    /// The takes of a region. An ordinary one has the recording that it is.
    fn takes(&self, clip: &Clip) -> Vec<(Option<TakeId>, &'a Recording)> {
        let recording = |source| self.project.recording(source);
        match self.project.takes_of(clip) {
            Some(folder) => (folder.takes.iter())
                .filter_map(|take| Some((Some(take.id), recording(take.source)?)))
                .collect(),
            None => recording(clip.source)
                .map(|it| (None, it))
                .into_iter()
                .collect(),
        }
    }

    /// The passes of two regions in which these recordings lie at the same place.
    fn same_place(
        &self,
        (a, x): (&'a Clip, &'a Recording),
        (b, y): (&'a Clip, &'a Recording),
    ) -> Option<[Ticks; 2]> {
        let (from, to) = (a.start.max(b.start), a.repeats_until.min(b.repeats_until));
        let heard = |clip: &'a Clip, recording| {
            let passes = clip.passes().skip_while(move |pass| pass.1 <= from);
            let passes = passes.take_while(move |pass| pass.0 < to);
            passes.map(move |(pass, until)| Heard {
                clip,
                source: clip.source,
                recording,
                take: None,
                pass,
                from: pass,
                to: until,
            })
        };
        let meetings = self.meetings_of(heard(a, x), heard(b, y)).into_iter();
        let same = meetings.filter(|(_, _, meeting)| meeting.is_steady());
        let longest = same.max_by_key(|(_, _, meeting)| meeting.ticks);
        longest.map(|(one, other, _)| [one.pass, other.pass])
    }

    /// For each take of the first region the one of the second that recorded the same
    /// performance, with the passes of both in which they meet.
    ///
    /// Takes that were recorded together are known by that. Files that were imported one
    /// after the other are not: what is left of both has to have the same number.
    fn matches(&self, a: &'a Clip, b: &'a Clip) -> Vec<Option<(usize, [Ticks; 2])>> {
        if a.track == b.track || a.start.max(b.start) >= a.repeats_until.min(b.repeats_until) {
            return Vec::new();
        }
        let (xs, ys) = (self.takes(a), self.takes(b));
        // Consecutive takes of one cycle share a file. A short loop tail
        // can line up with the next take, but cannot change which pass was
        // recorded together, even after one folder was flattened.
        let cycle = |takes: &[(Option<TakeId>, &Recording)]| {
            let mut files = HashSet::new();
            takes.iter().any(|(_, r)| !files.insert(r.file))
        };
        let in_cycle = cycle(&xs) || cycle(&ys);
        let place = |x: &'a Recording, y: &'a Recording| {
            if in_cycle && x.beat_zero != y.beat_zero && self.recorded(x) == self.recorded(y) {
                return None;
            }
            self.same_place((a, x), (b, y))
        };
        let places: Vec<Vec<_>> = (xs.iter())
            .map(|(_, x)| ys.iter().map(|(_, y)| place(x, y)).collect())
            .collect();
        let is_one = |i: usize, j: usize| {
            places[i][j].is_some() && self.recorded(xs[i].1) == self.recorded(ys[j].1)
        };
        let is_alone = |i| {
            !(0..ys.len()).any(|j| is_one(i, j)) && !(0..xs.len()).any(|other| is_one(other, i))
        };
        let find = |i| {
            // A cycle records several takes at once, which are in the same order everywhere.
            if i < ys.len() && is_one(i, i) {
                return Some(i);
            }
            let others = (0..ys.len()).filter(|&j| j >= xs.len() || !is_one(j, j));
            let other = others.into_iter().find(|&j| is_one(i, j));
            other.or((xs.len() == ys.len() && is_alone(i)).then_some(i))
        };
        (0..xs.len())
            .map(|i| {
                let j = find(i)?;
                Some((j, places[i][j]?))
            })
            .collect()
    }

    fn has_match(&self, a: &'a Clip, b: &'a Clip) -> bool {
        self.matches(a, b).iter().any(Option::is_some)
    }

    /// The take folders on these tracks that go along when the choice of the first one
    /// changes, and the ordinary regions that are together with them. An edit of a comp is
    /// heard in all regions that play it.
    fn folders(
        &self,
        first: &'a Clip,
        tracks: &[TrackId],
        edits_comp: bool,
    ) -> Vec<(usize, &'a Clip)> {
        self.together(first, tracks, |one, other| {
            one.chosen.is_some()
                && (edits_comp && is_comp(one) && one.chosen == other.chosen
                    || self.has_match(one, other))
        })
    }

    /// What the other microphones have to play once the first one plays `after`. Fails if
    /// one of them has no such take. A comp, with what it was `before`, only counts as far
    /// as its folder goes: what others have beyond that stays.
    fn plans(
        &self,
        first: &'a Clip,
        before: Option<&[CompPart]>,
        after: &[CompPart],
        tracks: &[TrackId],
    ) -> Result<Vec<Partner>, EditError> {
        let is_edit = before.is_some_and(|before| before != after);
        let found = self.folders(first, tracks, is_edit && is_comp(first));
        let mut takes: Vec<_> = after.iter().map(|p| (p.take, Some(p.take))).collect();
        takes.sort_unstable();
        takes.dedup();
        let mut plans = vec![Partner {
            clip: first.clone(),
            takes,
            before: before.unwrap_or_default().to_vec(),
            after: after.to_vec(),
        }];
        let keeps = before.is_some();
        for &(by, clip) in &found[1..] {
            let one = found[by].1;
            let along = |parts| self.translated(one, parts, clip, keeps).1;
            let matches = self.matches(one, clip);
            let (xs, ys) = (self.takes(one), self.takes(clip));
            let same = |take| {
                if is_one_folder(one, clip) {
                    return Some(take);
                }
                let index = xs.iter().position(|(x, _)| *x == take)?;
                let (other, _) = matches.get(index).copied().flatten()?;
                Some(ys[other].0)
            };
            let takes = plans[by].takes.iter();
            plans.push(Partner {
                clip: clip.clone(),
                takes: takes
                    .filter_map(|(first, take)| Some((*first, same(*take)?)))
                    .collect(),
                before: along(&plans[by].before),
                after: along(&plans[by].after),
            });
        }
        // Not only where each was found, also what hangs together without any such take.
        for (plan, &(_, one)) in plans.iter().zip(&found) {
            let all = tracks.iter().flat_map(|&t| self.project.clips_on(t));
            for other in all.filter(|c| c.track != one.track) {
                if let Some(name) = self.translated(one, &plan.after, other, keeps).0 {
                    let why = match self.bond(one, other) {
                        Some(Err((why, ..))) => why,
                        Some(Ok(())) => Apart::Take(name),
                        None if self.has_match(one, other) => Apart::Take(name),
                        None => continue,
                    };
                    return Err(self.not_together([one, other], why));
                }
            }
        }
        plans.remove(0);
        Ok(plans)
    }

    /// The parts of a folder for another region, and the first take that is missing there
    /// although it would be heard.
    fn translated(
        &self,
        a: &'a Clip,
        parts: &[CompPart],
        b: &'a Clip,
        keeps: bool,
    ) -> (Option<String>, Vec<CompPart>) {
        if is_one_folder(a, b) {
            return (None, parts.to_vec());
        }
        let (Some(folder), matches) = (self.project.takes_of(a), self.matches(a, b)) else {
            return (None, Vec::new());
        };
        // At the same time of the song, also if the microphones were aligned.
        let there = |tick, [pass, other]: [Ticks; 2]| {
            b.source_at(other, a.when(pass, tick as f64)).round() as Ticks
        };
        let theirs = self.project.takes_of(b);
        let others = theirs.map_or(&[][..], |f| &f.takes);
        let takes = self.takes(a);
        let (mut missing, mut new) = (None, Vec::new());
        if keeps
            && let (Some(theirs), Some(chosen)) = (theirs, b.chosen)
            && let Some((_, place)) = matches.iter().flatten().next()
        {
            new = theirs.parts(chosen.choice);
            let [start, end] = [folder.start, folder.end].map(|tick| there(tick, *place));
            cover(&mut new, start, end, None);
        }
        for part in parts {
            let index = takes.iter().position(|(take, _)| *take == Some(part.take));
            let (Some(index), Some(take)) = (index, folder.take(part.take)) else {
                continue;
            };
            let Some((other, place)) = matches.get(index).copied().flatten() else {
                let shown = [part.start, part.end].map(|t| t.clamp(a.source_start, a.source_end));
                let is_heard = a.passes().any(|(pass, until)| {
                    let [start, end] = shown.map(|tick| a.when(pass, tick as f64) as Ticks);
                    start.max(b.start) < end.min(until).min(b.repeats_until)
                });
                if is_heard && missing.is_none() {
                    missing = Some(take.name.clone());
                }
                continue;
            };
            let Some(other) = others.get(other) else {
                continue;
            };
            // Files can differ in length: all of one is all of the other.
            let edge = |tick, whole, all| {
                if tick == whole {
                    all
                } else {
                    there(tick, place)
                }
            };
            let start = edge(part.start, take.start, other.start);
            let end = edge(part.end, take.end, other.end);
            cover(&mut new, start, end, Some(other.id));
        }
        (missing, new)
    }

    // ---- the check ---------------------------------------------------------

    fn out_of_step(&self) -> Vec<OutOfStep> {
        let mut rows = Vec::new();
        let mut checked = HashSet::<TrackId>::new();
        for group in self.project.groups() {
            let lock = Field::GROUP_QUANTIZE_LOCKED;
            let Some(track) = self.project.group_members(group.id).next() else {
                continue;
            };
            if !group.links(lock) || checked.contains(&track) {
                continue;
            }
            let tracks = self.project.linked_tracks(track, lock);
            checked.extend(tracks.iter().copied());
            let mut clips: Vec<_> = self
                .project
                .clips()
                .filter(|c| {
                    !c.muted
                        && tracks.contains(&c.track)
                        && self.project.recording(c.source).is_some()
                })
                .collect();
            clips.sort_by_key(|c| (c.start, c.id));
            let fades = self
                .project
                .crossing_lengths(tracks.iter().copied(), |_| true);
            // Skip whole stretches in which all earlier recordings have ended.
            let mut end = 0;
            let ends: Vec<_> = clips
                .iter()
                .map(|c| {
                    end = end.max(c.repeats_until);
                    end
                })
                .collect();
            let mut known = HashSet::new();
            let mut visited = HashSet::new();
            let mut queue = std::collections::VecDeque::new();
            let mut apart = Vec::new();
            // Leads from a region to another one that it is in step with.
            let mut steady = HashMap::new();
            for &first in &clips {
                if !known.insert(first.id) {
                    continue;
                }
                queue.push_back(first);
                while let Some(one) = queue.pop_front() {
                    visited.insert(one.id);
                    let from = ends.partition_point(|&end| end <= one.start);
                    let to = clips.partition_point(|c| c.start < one.repeats_until);
                    for &other in &clips[from..to] {
                        if other.repeats_until <= one.start || visited.contains(&other.id) {
                            continue;
                        }
                        let bond = self.bond(one, other);
                        if bond.is_none() && !self.has_match(one, other) {
                            continue;
                        }
                        let clips = [one.id, other.id];
                        match bond {
                            Some(Err((_, at, ms))) => apart.push(OutOfStep {
                                clips,
                                what: Step::Timing,
                                at,
                                ms: Some(ms),
                            }),
                            Some(Ok(())) => {
                                let [one, other] = clips.map(|id| last_of(&steady, id));
                                if one != other {
                                    steady.insert(other, one);
                                }
                            }
                            None => {}
                        }
                        // Two microphones can each be within tolerance of a
                        // third and still be too far apart from each other.
                        if known.insert(other.id) {
                            queue.push_back(other);
                            rows.extend(self.difference(one, other));
                            rows.extend(self.different_crossing(one, other, &fades));
                        }
                    }
                }
            }
            // One late microphone is late against all others. Tell it once.
            apart.sort_by_key(|row| (row.at, row.clips));
            let mut told = HashSet::new();
            apart.retain(|row| {
                let mut ends = row.clips.map(|id| last_of(&steady, id));
                ends.sort_unstable();
                ends[0] == ends[1] || told.insert(ends)
            });
            rows.extend(apart);
        }
        rows.sort_by_key(|row| (row.at, row.clips));
        rows
    }

    fn different_crossing(
        &self,
        a: &Clip,
        b: &Clip,
        fades: &std::collections::BTreeMap<ClipId, f64>,
    ) -> Option<OutOfStep> {
        let at = a.repeats_until.min(b.repeats_until);
        let fade = |c: &Clip| {
            let ms = fades.get(&c.id).copied()?;
            let late = self.project.tempo().frames_between(at, c.repeats_until);
            (late * 1000. / SAMPLE_RATE < ALIGNED_MS).then_some((ms, c.fade_type, c.fade_out_curve))
        };
        let (x, y) = (fade(a), fade(b));
        let is_same = match (x, y) {
            (Some(x), Some(y)) => (x.1, x.2) == (y.1, y.2) && (x.0 - y.0).abs() < ALIGNED_MS,
            _ => x == y,
        };
        if is_same {
            return None;
        }
        // The last piece of a split owns the crossing, even when the split
        // is just a few frames before the cut. Compare that piece instead.
        for (clip, crossing) in [(a, x), (b, y)] {
            if crossing.is_none()
                && clip.repeats_until == at
                && a.repeats_until != b.repeats_until
                && self.project.clips_on(clip.track).any(|c| {
                    c.start == at && c.source == clip.source && c.source_start == clip.source_end
                })
            {
                return None;
            }
        }
        let ms = (x.map_or(0., |f| f.0) - y.map_or(0., |f| f.0)).abs();
        Some(OutOfStep {
            clips: [a.id, b.id],
            what: Step::Crossfade,
            at,
            ms: Some(ms),
        })
    }

    /// The first thing that two regions of one performance do not have in common.
    fn difference(&self, a: &'a Clip, b: &'a Clip) -> Option<OutOfStep> {
        let row = |what, (at, ms)| OutOfStep {
            clips: [a.id, b.id],
            what,
            at,
            ms,
        };
        let meetings = self.meetings(a, b);
        let matches = self.matches(a, b);
        let index = |clip, take: Option<TakeId>| {
            let takes = self.takes(clip);
            takes.iter().position(|(id, _)| *id == take)
        };
        let has_choice = a.chosen.is_some() || b.chosen.is_some();
        for (one, other, meeting) in meetings.iter().filter(|_| has_choice) {
            let (i, j) = (index(a, one.take), index(b, other.take));
            let wanted = i.and_then(|i| matches.get(i).copied().flatten());
            let is_chosen = matches.iter().flatten().any(|(there, _)| Some(*there) == j);
            let is_other = match wanted {
                Some((wanted, _)) => Some(wanted) != j,
                None => is_chosen,
            };
            let (from, to) = (meeting.from, one.to.min(other.to));
            let ms = self.project.tempo().frames_between(from, to) * 1000. / SAMPLE_RATE;
            // Edges of comps on aligned microphones lie a moment apart.
            if is_other && ms >= ALIGNED_MS {
                return Some(row(Step::Take, (from, None)));
            }
        }
        let modes = [a, b].map(|c| self.project.track(c.track).and_then(|t| t.flex));
        let (mut markers, mut mode) = (None, None);
        for (one, other, meeting) in &meetings {
            if !meeting.is_steady() {
                continue;
            }
            let maps = [one, other].map(|heard| self.project.flex(heard.source));
            markers = markers.or_else(|| self.first_difference([one, other], meeting, &maps));
            if modes[0] != modes[1] {
                let plain = FlexMap::default();
                let moved = maps.iter().find_map(|map| {
                    let maps = [map.clone(), plain.clone()];
                    self.first_difference([one, other], meeting, &maps)
                });
                mode = mode.or(moved);
            }
        }
        let is_off = modes.contains(&None);
        let markers = markers.map(|(at, ms)| row(Step::Markers, (at, Some(ms))));
        let mode = mode.map(|(at, ms)| row(Step::FlexMode, (at, is_off.then_some(ms))));
        // What brings the markers together also sets the mode.
        markers.or(mode)
    }

    /// The first place of the file that the markers of two regions put at different
    /// times, on the timeline, and how many milliseconds lie between them.
    fn first_difference(
        &self,
        [one, other]: [&Heard; 2],
        meeting: &Meeting,
        maps: &[FlexMap; 2],
    ) -> Option<(Ticks, f64)> {
        let frames = one.recording.frames.min(other.recording.frames);
        let edges = meeting.frames.map(|[frame, _]| maps[0].frame_at(frame));
        let first = edges[0].min(edges[1]).max(0.);
        let last = edges[0].max(edges[1]).min(frames as f64);
        let markers = maps
            .iter()
            .flat_map(|map| map.points())
            .map(|p| p.frame as f64);
        let mut places: Vec<_> = (markers.filter(|frame| first < *frame && *frame < last))
            .chain([first, last])
            .collect();
        places.sort_by(f64::total_cmp);
        places.into_iter().find_map(|frame| {
            let [a, b] = [0, 1].map(|i| maps[i].heard_at(frame));
            // Positions are whole frames.
            let is_apart = (a - b).abs() > 2.;
            let tick = (one.clip).when(one.pass, one.recording.tick_of(a));
            is_apart.then(|| (tick.round() as Ticks, ((a - b) * meeting.ms).abs()))
        })
    }
}

impl Editor {
    /// The tracks whose microphones stay together with those of this one. While groups are
    /// switched off it is alone.
    pub(super) fn locked_tracks(&self, track: TrackId) -> Vec<TrackId> {
        if self.gesture.as_ref().is_some_and(|g| !g.active) {
            return vec![track];
        }
        let tracks = (self.project).linked_tracks(track, Field::GROUP_QUANTIZE_LOCKED);
        tracks.into_iter().collect()
    }

    /// The other regions of the performance that this one recorded, on its track and those
    /// that are Quantize Locked with it. They all get the same markers. Fails if one of
    /// them would not sound together with the others then.
    pub fn quantize_partners(&self, id: ClipId) -> Result<Vec<ClipId>, EditError> {
        let clip = self.find_clip(id)?;
        if self.document.record(clip.source.0).is_none() {
            return Err(EditError::NoSuchSource(clip.source));
        }
        if self.project.recording(clip.source).is_none() {
            return Ok(Vec::new());
        }
        let tracks = (self.project).linked_tracks(clip.track, Field::GROUP_QUANTIZE_LOCKED);
        let tracks: Vec<_> = tracks.into_iter().collect();
        Microphones::new(self).partners(&clip, &tracks)
    }

    /// What the other microphones of a take folder have to play once it plays `after`.
    /// Ordinary regions are among them, which keep their only take.
    pub(super) fn partners_in_choice(
        &self,
        clip: &Clip,
        before: Option<&[CompPart]>,
        after: &[CompPart],
    ) -> Result<Vec<Partner>, EditError> {
        if clip.kind != crate::TrackKind::Audio {
            return Ok(Vec::new());
        }
        let tracks = self.locked_tracks(clip.track);
        Microphones::new(self).plans(clip, before, after, &tracks)
    }

    /// The microphones of a folder that has just got another choice need the same markers.
    /// A take that nothing has played may have missed those that the others got.
    pub(super) fn share_markers(
        &mut self,
        first: &Clip,
        partners: &[Partner],
    ) -> Result<(), EditError> {
        self.settle();
        let mut takes: Vec<_> = partners
            .iter()
            .flat_map(|p| &p.takes)
            .map(|t| t.0)
            .collect();
        takes.sort_unstable();
        takes.dedup();
        let mut changed = HashSet::new();
        for take in takes {
            let others = partners.iter().filter_map(|partner| {
                let (_, theirs) = partner.takes.iter().find(|(first, _)| *first == take)?;
                Some((partner.clip.id, *theirs))
            });
            let members: Vec<_> = [(first.id, Some(take))].into_iter().chain(others).collect();
            changed.extend(self.share_markers_of(&members)?);
        }
        if changed.is_empty() {
            return Ok(());
        }
        // Another copy of the folder can be together with a region that has kept its own.
        let is_changed = |id: &ClipId| {
            changed.contains(id) || {
                let folder = |id| self.project.clip(id)?.chosen.map(|c| c.folder);
                folder(*id).is_some_and(|f| changed.iter().any(|&c| folder(c) == Some(f)))
            }
        };
        let microphones = Microphones::new(self);
        for row in microphones.out_of_step() {
            if row.what == Step::Markers && row.clips.iter().any(is_changed) {
                let clips = row.clips.map(|id| self.find_clip(id));
                let [a, b] = clips;
                return Err(microphones.not_together([&a?, &b?], Apart::Markers));
            }
        }
        Ok(())
    }

    /// Recordings of one performance on Quantize Locked tracks that do not have the same
    /// timing, markers, take, crossfade or Flex mode, such as after an edit without the lock.
    pub fn out_of_step(&self) -> Vec<OutOfStep> {
        Microphones::new(self).out_of_step()
    }
}

impl TakeFolder {
    /// Whether two lists of parts are the same comp. Those of aligned microphones are cut a
    /// moment apart.
    pub(super) fn is_same_comp(&self, a: &[CompPart], b: &[CompPart]) -> bool {
        let is_near = |x: Ticks, y: Ticks| {
            let frames = self.tempo.frames_between(x, y);
            frames.abs() * 1000. / SAMPLE_RATE < ALIGNED_MS
        };
        let is_same = |(a, b): (&CompPart, &CompPart)| {
            a.take == b.take && is_near(a.start, b.start) && is_near(a.end, b.end)
        };
        a.len() == b.len() && a.iter().zip(b).all(is_same)
    }
}
