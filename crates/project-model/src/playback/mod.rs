//! What is heard when: the notes and the audio of a track, with regions, loops
//! and overlaps worked out.

mod algorithms;
pub(super) mod freeze_key;
pub(crate) mod heard;
mod holds;
pub(super) mod instrument_renders;
pub(super) mod print_until;
mod side_chains;
pub(super) mod track_renders;

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::sync::Arc;

#[cfg(any(test, feature = "clip-visits"))]
use crate::project::CLIP_VISITS;
use crate::{
    Bend, Clip, ClipId, ControlKind, Curve, FileHash, FlexMap, FlexMode, Hold, Motion, Project,
    SAMPLE_RATE, Section, SourceId, TakeId, Ticks, TrackId, TrackKind,
};

/// A note in time of the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayNote {
    pub start: Ticks,
    pub end: Ticks,
    pub key: u8,
    pub velocity: u8,
    pub hold: Hold,
}

/// A controller event in time of the project.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayControl {
    pub tick: Ticks,
    pub kind: ControlKind,
    pub amount: f32,
    pub hold: Hold,
}

/// What an instrument has to play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Performance {
    /// Sorted by start and key. No key is struck again before it is released.
    pub notes: Vec<PlayNote>,
    /// Sorted by time. They include what a region needs when it starts in the
    /// middle of its source, and pedals going up at the end of a region.
    pub controls: Vec<PlayControl>,
    /// Plug-in parameters in project time. Keys include the plug-in format.
    pub parameters: BTreeMap<ControlKind, Curve>,
    /// Edges of regions over which something held goes on.
    pub joined: BTreeSet<Ticks>,
}

impl Performance {
    /// Close the gate at each pass end, except where the same source continues over a split,
    /// another region is still playing or something held goes on in the next one.
    pub fn midi_ends<'a>(&self, clips: impl IntoIterator<Item = &'a Clip>) -> Vec<Ticks> {
        let mut windows = Project::windows(clips);
        windows.sort_by_key(|w| w.from);
        let mut ends = Project::window_ends(&windows);
        ends.retain(|end| !self.joined.contains(end));
        ends
    }
}

/// The regions of one source on a track, which can play on into each other. A muted region and
/// one with a pinned version do not.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Halves {
    /// Of the regions that play once, joined where one goes on in the next.
    once: Vec<Window>,
    /// Sorted by their first `zero`.
    loops: Vec<Passes>,
}

/// All passes of a loop, which can be very many.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Passes {
    /// Where beat zero of the source lies in the first pass. In the last one it lies before
    /// `until`.
    zero: Ticks,
    until: Ticks,
    /// The latest `until` of this one and all before it.
    through: Ticks,
    source_start: Ticks,
    length: Ticks,
}

impl Passes {
    fn of(clip: &Clip) -> Self {
        let until = clip.repeats_until - clip.source_start;
        Self {
            zero: clip.start - clip.source_start,
            until,
            through: until,
            source_start: clip.source_start,
            length: clip.length,
        }
    }

    /// The pass that shows its source with beat zero at this tick.
    fn at(&self, zero: Ticks) -> Option<(Ticks, Ticks)> {
        let is_pass =
            (self.zero..self.until).contains(&zero) && (zero - self.zero) % self.length == 0;
        let to = (zero + self.length).min(self.until);
        is_pass.then_some((zero + self.source_start, to + self.source_start))
    }
}

impl Halves {
    pub(super) fn of<'a>(clips: impl IntoIterator<Item = &'a Clip>) -> Self {
        let heard = (clips.into_iter()).filter(|c| !c.muted && c.pinned.is_none());
        let (loops, once): (Vec<_>, Vec<_>) = heard.partition(|c| c.repeats_until > c.end());
        let mut loops: Vec<_> = loops.into_iter().map(Passes::of).collect();
        loops.sort_by_key(|l| (l.zero, l.until, l.source_start, l.length));
        let mut through = Ticks::MIN;
        for l in &mut loops {
            through = through.max(l.until);
            l.through = through;
        }
        Self {
            once: Project::windows(once),
            loops,
        }
    }

    /// This part of the timeline, with everything that plays on into it and out of it. Beat
    /// zero of the source lies at `zero`.
    fn around(&self, zero: Ticks, part: (Ticks, Ticks)) -> (Ticks, Ticks) {
        let with_once = |(from, to): (Ticks, Ticks)| {
            let first = (self.once).partition_point(|w| (w.zero, w.to) < (zero, from));
            let behind = (self.once).partition_point(|w| (w.zero, w.from) <= (zero, to));
            // A silent pass can touch two separate windows. Both go on into it.
            let touching = &self.once[first..behind];
            let from = touching.first().map_or(from, |w| w.from.min(from));
            (from, touching.last().map_or(to, |w| w.to.max(to)))
        };
        let mut part = with_once(part);
        let first = self.loops.partition_point(|l| l.through <= zero);
        let behind = self.loops.partition_point(|l| l.zero <= zero);
        let near = &self.loops[first.min(behind)..behind];
        #[cfg(any(test, feature = "clip-visits"))]
        CLIP_VISITS.set(CLIP_VISITS.get() + near.len());
        // Of loops that lie over each other, most show nothing more than the part itself.
        let mut passes: Vec<_> = { near.iter() }
            .filter_map(|l| l.at(zero))
            .filter(|pass| pass.0 < part.0 || part.1 < pass.1)
            .collect();
        // From the inside out, so that once through them is enough in each direction.
        passes.sort_unstable();
        for &(from, to) in passes.iter().rev() {
            if from < part.0 && part.0 <= to {
                part = with_once((from, part.1.max(to)));
            }
        }
        for &(from, to) in &passes {
            if from <= part.1 && part.1 < to {
                part = with_once((part.0, to));
            }
        }
        part
    }
}

/// A stretch of a file on an audio track. Those of one track never overlap.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSpan {
    /// The clip, or the first one if several split ones play on without a seam.
    pub clip: ClipId,
    /// The one that is heard, if the region is a take folder.
    pub take: Option<TakeId>,
    pub source: SourceId,
    pub file: FileHash,
    /// On the timeline.
    pub start: Ticks,
    pub end: Ticks,
    /// In the file, counted at [`SAMPLE_RATE`]. With `flex`: in what it makes of
    /// the file, which is as long.
    pub first_frame: u64,
    pub frames: u64,
    pub gain_db: f64,
    pub reversed: bool,
    pub(crate) dormant_reverse: bool,
    pub(crate) joined: Vec<JoinedFade>,
    pub stretch: f64,
    pub fade_in_curve: i8,
    pub fade_out_curve: i8,
    pub fade_type: crate::FadeType,
    pub cross_in: crate::FadeType,
    pub cross_out: crate::FadeType,
    /// How far its sound may go on outside of it in a crossing, before and behind it. Only
    /// a copy of the middle of a crossing has less than it would need.
    pub(crate) handles_ms: [f64; 2],
    /// Who requested a crossing here, even after joining continuous cuts.
    cross_owner: Option<ClipId>,
    /// Zero where the span begins or ends because of another clip.
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
    /// How much of the fades lies before and behind the span. They go on through the
    /// seams of a comp.
    pub fade_in_before_ms: f64,
    pub fade_out_after_ms: f64,
    /// Whether another take goes on here in the same region.
    pub seam_before: bool,
    pub seam_after: bool,
    /// How much faster than recorded it must be played so that it fits the
    /// tempo, without a change of pitch. 1 for clips that do not follow it.
    pub speed: f64,
    /// How its flex markers bend it, before it is played faster. `None` if they
    /// do not.
    pub flex: Option<(FlexMode, FlexMap)>,
    pub pitch: crate::RegionPitch,
}

/// A cut through continuous audio has no effect on samples, but its
/// settings still belong to the collaborators' print recipe.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct JoinedFade {
    pub at: Ticks,
    pub kind: crate::FadeType,
    pub ms: f64,
    pub curves: [i8; 2],
}

impl JoinedFade {
    fn crosses(&self, tick: Ticks) -> bool {
        self.at == tick && self.kind != crate::FadeType::Out && self.ms > 0.
    }
}

/// More repeats than anybody hears, so that a tiny loop cannot fill the memory.
const MOST_PASSES: usize = 100_000;

impl Clip {
    /// Where it sounds: the clip itself and the repeats of its loop. The last
    /// one may be cut off.
    pub fn passes(&self) -> impl Iterator<Item = (Ticks, Ticks)> + use<> {
        let (length, until) = (self.length, self.repeats_until);
        let passes = std::iter::successors(Some(self.start), move |start| Some(start + length))
            .take_while(move |start| *start < until)
            .take(MOST_PASSES)
            .map(move |start| (start, (start + length).min(until)));
        #[cfg(test)]
        let passes = passes.inspect(|_| {
            use crate::project::PASS_VISITS;
            PASS_VISITS.set(PASS_VISITS.get() + 1);
        });
        passes
    }
}

/// A part of a source, on the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Window {
    source: SourceId,
    /// Where beat zero of the source lies.
    zero: Ticks,
    from: Ticks,
    to: Ticks,
    curves_rest: bool,
}

#[derive(Clone)]
struct MidiPlacement {
    source: SourceId,
    start: Ticks,
    offset: Ticks,
    length: Ticks,
    until: Ticks,
    notes: Arc<Vec<crate::Note>>,
    controls: Arc<Vec<crate::Control>>,
}

impl PartialEq for MidiPlacement {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
            && self.start == other.start
            && self.offset == other.offset
            && self.length == other.length
            && self.until == other.until
            && (Arc::ptr_eq(&self.notes, &other.notes)
                || self.notes.is_empty() && other.notes.is_empty())
            && (Arc::ptr_eq(&self.controls, &other.controls)
                || self.controls.is_empty() && other.controls.is_empty())
    }
}

struct MidiParts {
    track: (TrackId, TrackId),
    inputs: Vec<MidiPlacement>,
    chain: crate::MidiChain,
    notes: Arc<MidiNotes>,
}

type MidiNotes = BTreeMap<(SourceId, Ticks, Ticks), Vec<PlayNote>>;

thread_local! {
    static MIDI_PARTS: std::cell::RefCell<Vec<MidiParts>> = const { std::cell::RefCell::new(Vec::new()) };
    #[cfg(test)]
    pub(crate) static MIDI_PART_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Project {
    /// What the instrument of `track` plays for the regions on this track.
    /// Muted regions are silent; the mute button of the track does not count.
    pub fn performance(&self, track: TrackId) -> Performance {
        self.performance_from(track, track)
    }

    /// What the instrument of `sound_from` plays for the regions on `track`.
    /// They differ for regions that somebody has moved away from an instrument
    /// that only another person has.
    pub fn performance_from(&self, track: TrackId, sound_from: TrackId) -> Performance {
        let clips = self.played_on(track).filter(|clip| {
            !clip.muted && clip.kind == TrackKind::Instrument && clip.sound_from == sound_from
        });
        let clips: Vec<_> = clips.collect();
        let mut music = self.performance_of(clips.iter().copied());
        self.process_midi(sound_from, &mut music, clips);
        music
    }

    fn window_ends(windows: &[Window]) -> Vec<Ticks> {
        let mut ends = Vec::<Ticks>::new();
        for w in windows {
            if let Some(last) = ends.last_mut()
                && *last > w.from
            {
                *last = (*last).max(w.to);
            } else {
                ends.push(w.to);
            }
        }
        ends
    }

    pub fn process_midi<'a>(
        &self,
        track: TrackId,
        music: &mut Performance,
        clips: impl IntoIterator<Item = &'a Clip>,
    ) {
        if let Some(chain) = self.midi_chain(track) {
            chain.process(music, music.midi_ends(clips));
        }
    }

    pub(crate) fn midi_part(&self, clip: &Clip, pass: Ticks) -> Option<Vec<PlayNote>> {
        if clip.muted || clip.pinned.is_some() {
            let chain = self.midi_chain(clip.sound_from)?;
            let to = (pass + clip.length).min(clip.repeats_until);
            let window = Window {
                source: clip.source,
                zero: pass - clip.source_start,
                from: pass,
                to,
                curves_rest: clip.above.is_some(),
            };
            let mut music = self.performance_in(&[window], false, None, None);
            chain.process(&mut music, [to]);
            return Some(music.notes);
        }
        let parts = self.midi_parts((clip.track, clip.sound_from), || {
            self.played_on(clip.track)
                .filter(|c| c.sound_from == clip.sound_from && !c.muted && c.pinned.is_none())
        })?;
        Some(Self::midi_notes_at(&parts, clip, pass).to_vec())
    }

    /// The expanded performance can be reused while its placements, source events
    /// and effect chain match, including when a caller reads an older snapshot.
    fn midi_parts<'a, I: Iterator<Item = &'a Clip>>(
        &self,
        track: (TrackId, TrackId),
        clips: impl Fn() -> I,
    ) -> Option<Arc<MidiNotes>> {
        let chain = self.midi_chain(track.1)?;
        let inputs = || {
            clips().map(|c| MidiPlacement {
                source: c.source,
                start: c.start,
                offset: c.source_start,
                length: c.length,
                until: c.repeats_until,
                notes: self.notes(c.source),
                controls: self.controls(c.source),
            })
        };
        MIDI_PARTS.with_borrow_mut(|recent| {
            let i = recent.iter().position(|p| p.track == track);
            let cached = i.map(|i| recent.swap_remove(i));
            let parts = cached
                .filter(|p| p.chain == chain && inputs().eq(p.inputs.iter().cloned()))
                .unwrap_or_else(|| {
                    let windows = Self::windows(clips());
                    MidiParts {
                        track,
                        inputs: inputs().collect(),
                        notes: Arc::new(self.divide_midi(&chain, windows)),
                        chain,
                    }
                });
            let notes = parts.notes.clone();
            if recent.len() == 8 {
                recent.remove(0);
            }
            recent.push(parts);
            Some(notes)
        })
    }

    fn midi_notes_at<'a>(parts: &'a MidiNotes, clip: &Clip, pass: Ticks) -> &'a [PlayNote] {
        let zero = pass - clip.source_start;
        parts
            .range((clip.source, zero, Ticks::MIN)..=(clip.source, zero, pass))
            .next_back()
            .map_or(&[], |(_, notes)| notes.as_slice())
    }

    fn divide_midi(&self, chain: &crate::MidiChain, mut windows: Vec<Window>) -> MidiNotes {
        let mut music = self.performance_in(&windows, false, None, None);
        windows.sort_by_key(|w| w.from);
        #[cfg(test)]
        MIDI_PART_RUNS.set(MIDI_PART_RUNS.get() + 1);
        chain
            .clone()
            .process(&mut music, Self::window_ends(&windows));

        // At each attack the window with the furthest end owns the gate.
        // Starts are sorted, so a shorter window can never take over later.
        let mut parts = BTreeMap::new();
        for w in &windows {
            parts.insert((w.source, w.zero, w.from), Vec::new());
        }
        let mut starts = windows.into_iter().peekable();
        let mut owner = None::<Window>;
        for n in music.notes {
            while let Some(w) = starts.next_if(|w| w.from <= n.start) {
                if owner.is_none_or(|old| old.to <= w.to) {
                    owner = Some(w);
                }
            }
            if let Some(w) = owner
                && n.start < w.to
            {
                parts.entry((w.source, w.zero, w.from)).or_default().push(n);
            }
        }
        parts
    }

    /// Other tracks whose instruments regions on `track` use.
    pub fn borrowed_instruments(&self, track: TrackId) -> Vec<TrackId> {
        let clips = self.clips_on(track).map(|clip| clip.sound_from);
        let others: BTreeSet<_> = clips.filter(|from| *from != track).collect();
        others.into_iter().collect()
    }

    /// What an instrument plays for these regions together.
    pub fn performance_of<'a>(&self, clips: impl IntoIterator<Item = &'a Clip>) -> Performance {
        let mut has_layers = false;
        let clips = clips
            .into_iter()
            .inspect(|clip| has_layers |= clip.above.is_some());
        let mut windows = Self::unmerged_windows(clips);
        let parameters = has_layers.then(|| {
            // Notes can join across windows from both levels, but their plug-in curves cannot.
            let mut own = windows.iter().copied().filter(|w| !w.curves_rest).collect();
            Self::merge_windows(&mut own);
            self.play_parameters(&own)
        });
        Self::merge_windows(&mut windows);
        self.performance_in(&windows, true, None, parameters)
    }

    /// The same for a join, with the silent ends of keys whose attack stays outside of it.
    /// `pairs` gets the parts that became one sound, each with the one before it.
    pub(crate) fn music_to_join(
        &self,
        clips: &[Clip],
        pairs: &mut Vec<(PlayNote, PlayNote)>,
    ) -> Performance {
        self.performance_in(&Self::windows(clips), true, Some(pairs), None)
    }

    /// `join` makes one sound of the parts of what somebody held over an edge, see [`Hold`].
    /// `keep` leaves those in that make no sound of their own, and gets the pairs.
    fn performance_in(
        &self,
        windows: &[Window],
        join: bool,
        mut keep: Option<&mut Vec<(PlayNote, PlayNote)>>,
        parameters: Option<BTreeMap<ControlKind, Curve>>,
    ) -> Performance {
        let mut performance = Performance {
            parameters: parameters.unwrap_or_else(|| self.play_parameters(windows)),
            ..Performance::default()
        };
        let mut releases = Vec::new();
        let mut attacks = BTreeMap::<_, Vec<_>>::new();
        let (notes, controls) = (&mut performance.notes, &mut performance.controls);
        for &window in windows {
            let first = notes.len();
            self.play_notes(window, notes);
            self.play_controls(window, controls, &mut releases);
            if join {
                let new = notes.iter().enumerate().skip(first);
                for (i, n) in new.filter(|(_, n)| n.hold != Hold::default()) {
                    let place = (n.start, n.key, n.hold.from);
                    attacks.entry(place).or_default().push(i);
                }
            }
        }
        // Back to front, so a note can go on through any number of short regions.
        let mut continued = BTreeSet::new();
        for &i in attacks.values().rev().flatten() {
            let n = notes[i];
            let Some(to) = n.hold.to else { continue };
            if let Some(next) = attacks.get(&(n.end, n.key, Some(to))) {
                performance.joined.insert(n.end);
                for &j in next {
                    if notes[j].end > notes[i].end {
                        if let Some(pairs) = &mut keep {
                            pairs.push((n, notes[j]));
                        }
                        notes[i].end = notes[j].end;
                        notes[i].hold.to = notes[j].hold.to;
                    }
                    continued.insert(j);
                }
            }
        }
        // Two regions on top of each other can both go on there, so it is only taken out now.
        for i in continued {
            notes[i].end = notes[i].start;
        }
        notes.retain(|n| n.start < n.end);
        let mut silent: Vec<_> = notes.extract_if(.., |n| n.velocity == 0).collect();
        *notes = one_per_key(std::mem::take(notes));
        if keep.is_some() && !silent.is_empty() {
            // They must neither cut a note that sounds nor make it go on from another one.
            let overlap =
                |s: &PlayNote, n: &PlayNote| n.key == s.key && n.start < s.end && s.start < n.end;
            silent.retain(|s| !notes.iter().any(|n| overlap(s, n)));
            notes.append(&mut silent);
            notes.sort_by_key(|n| (n.start, n.key));
        }
        let pedals = controls.iter().filter(|_| join);
        let pedals = pedals.filter_map(|c| Some((c.tick, c.kind, c.hold.from?)));
        let pedals: BTreeSet<_> = pedals.collect();
        releases.retain(|up| {
            let to = up.hold.to.map(|to| (up.tick, up.kind, to));
            let goes_on = to.is_some_and(|to| pedals.contains(&to));
            if goes_on {
                performance.joined.insert(up.tick);
            }
            !goes_on
        });
        // The pedal of one region goes up before that of the next goes down.
        releases.append(controls);
        *controls = releases;
        controls.sort_by_key(|control| control.tick);
        performance
    }

    /// What these regions of one track play without the others. Controllers start
    /// with the values that the regions before them have left.
    pub fn performance_alone(&self, clips: &[&Clip]) -> Performance {
        let mut played = self.performance_of(clips.iter().copied());
        let mut starts = BTreeMap::<_, BTreeSet<_>>::new();
        for clip in clips {
            starts
                .entry(clip.sound_from)
                .or_default()
                .insert(clip.start);
        }
        let mut initial = Vec::new();
        for (track, times) in starts {
            let live = self
                .played_on(track)
                .filter(|c| !c.muted && c.sound_from == track && c.pinned.is_none());
            let mut events = self.persistent_events(live);
            events.sort_by_key(|c| c.tick);
            let mut past = events.iter().enumerate().peekable();
            let mut last = BTreeMap::<_, Vec<usize>>::new();
            for tick in times {
                while let Some((i, c)) = past.next_if(|(_, c)| c.tick < tick) {
                    let indices = last.entry(c.kind).or_default();
                    if indices.first().is_some_and(|&j| events[j].tick != c.tick) {
                        indices.clear();
                    }
                    indices.push(i);
                }
                let first = played.controls.partition_point(|c| c.tick < tick);
                let present: BTreeSet<_> = played.controls[first..]
                    .iter()
                    .take_while(|c| c.tick == tick)
                    .map(|c| c.kind)
                    .collect();
                let mut indices: Vec<_> = last
                    .iter()
                    .filter(|(kind, _)| !present.contains(kind))
                    .flat_map(|(_, indices)| indices.iter().copied())
                    .collect();
                indices.sort_unstable();
                initial.extend(
                    indices
                        .into_iter()
                        .map(|i| PlayControl { tick, ..events[i] }),
                );
            }
        }
        if !initial.is_empty() {
            initial.append(&mut played.controls);
            initial.sort_by_key(|c| c.tick);
            played.controls = initial;
        }
        played
    }

    /// Where MIDI controllers stand when a region begins, before its own events:
    /// from a part that has been cut off, or from regions before it. Those that are
    /// not here are at rest if their kind [is held](ControlKind::is_held), and
    /// nobody can know the others.
    pub fn controllers_before(&self, clip: &Clip) -> BTreeMap<ControlKind, f32> {
        let earlier = self.played_on(clip.sound_from).filter(|c| {
            c.start < clip.start && !c.muted && c.sound_from == c.track && c.pinned.is_none()
        });
        // Between two ticks, because an event at the start belongs to this region.
        let before = clip.start as f64 - 0.5;
        let mut values: BTreeMap<_, _> = (self.persistent_controllers(earlier).into_iter())
            .filter(|(_, curve)| (curve.points()[0].0 as f64) < before)
            .map(|(kind, curve)| (kind, curve.at(before) as f32))
            .collect();
        let controls = self.controls(clip.source);
        let cut_off = (controls.iter()).take_while(|c| c.tick < clip.source_start);
        values.extend(
            cut_off
                .filter(|c| c.kind.motion() == Motion::Step)
                .map(|c| (c.kind, c.amount)),
        );
        values
    }

    fn persistent_events<'a>(&self, clips: impl Iterator<Item = &'a Clip>) -> Vec<PlayControl> {
        let persists = |kind: ControlKind| kind.motion() == Motion::Step && !kind.is_held();
        let clips = clips.filter(|c| self.controls(c.source).iter().any(|c| persists(c.kind)));
        let mut played = Vec::new();
        let mut releases = Vec::new();
        for window in Self::windows(clips) {
            self.play_controls(window, &mut played, &mut releases);
        }
        played.retain(|c| persists(c.kind));
        played
    }

    pub(crate) fn persistent_controllers<'a>(
        &self,
        clips: impl Iterator<Item = &'a Clip>,
    ) -> BTreeMap<ControlKind, Curve> {
        let mut lanes = BTreeMap::<_, Vec<_>>::new();
        for event in self.persistent_events(clips) {
            lanes
                .entry(event.kind)
                .or_default()
                .push((event.tick, f64::from(event.amount)));
        }
        lanes
            .into_iter()
            .filter_map(|(kind, points)| {
                Curve::new(Motion::Step, points).map(|curve| (kind, curve))
            })
            .collect()
    }

    pub(crate) fn parameters_of<'a>(
        &self,
        clips: impl Iterator<Item = &'a Clip>,
    ) -> BTreeMap<ControlKind, Curve> {
        // A track without parameter events need not expand its loops.
        let clips = clips.filter(|c| {
            self.events
                .get(&c.source)
                .is_some_and(|events| events.controls.iter().any(|c| c.kind.is_parameter()))
        });
        self.play_parameters(&Self::windows(clips))
    }

    fn windows<'a>(clips: impl IntoIterator<Item = &'a Clip>) -> Vec<Window> {
        let mut windows = Self::unmerged_windows(clips);
        Self::merge_windows(&mut windows);
        windows
    }

    fn unmerged_windows<'a>(clips: impl IntoIterator<Item = &'a Clip>) -> Vec<Window> {
        (clips.into_iter())
            .flat_map(|clip| {
                let (source, start) = (clip.source, clip.source_start);
                clip.passes().map(move |(from, to)| Window {
                    source,
                    zero: from - start,
                    from,
                    to,
                    curves_rest: clip.above.is_some(),
                })
            })
            .collect()
    }

    fn merge_windows(windows: &mut Vec<Window>) {
        // Two windows that show the same source at the same place are one. So a
        // note goes on over a split, and nothing sounds twice after two people
        // have split the same region.
        windows.sort_unstable();
        windows.dedup_by(|next, kept| {
            let continues =
                (next.source, next.zero) == (kept.source, kept.zero) && next.from <= kept.to;
            if continues {
                kept.to = kept.to.max(next.to);
            }
            continues
        });
    }

    /// Where the notes around a pass begin and end: they go on from one half of a split
    /// region to the other, as in [`Self::windows`].
    pub(crate) fn unbroken(&self, clip: &Clip, pass: Ticks) -> (Ticks, Ticks) {
        let own = (pass, (pass + clip.length).min(clip.repeats_until));
        let of = |c: &Clip| (c.track, c.sound_from, c.source);
        let with_another_take;
        let halves = if self.played(clip.id, clip.track) == Some(clip) {
            self.joined.get(&of(clip))
        } else {
            // A template asks what a region would play with another of its takes.
            let others = self.played_on(clip.track);
            let others = others.filter(|c| of(c) == of(clip) && c.id != clip.id);
            with_another_take = Halves::of(others);
            Some(&with_another_take)
        };
        halves.map_or(own, |halves| halves.around(pass - clip.source_start, own))
    }

    /// A lane in source time, including the parts outside the visible region.
    pub fn parameter_curve(&self, source: SourceId, kind: ControlKind) -> Option<Curve> {
        let controls = self.controls(source);
        let lane = controls.iter().filter(|c| c.kind == kind);
        Curve::bent(
            kind.motion(),
            lane.map(|c| (c.tick, f64::from(c.amount), c.bend)),
        )
    }

    fn play_parameters(&self, windows: &[Window]) -> BTreeMap<ControlKind, Curve> {
        // Windows are grouped by source. Build its curves just once even if a
        // short region repeats thousands of times.
        let mut lanes = BTreeMap::<_, Vec<_>>::new();
        for group in windows.chunk_by(|a, b| a.source == b.source) {
            let mut source = BTreeMap::<_, Vec<_>>::new();
            for c in self.controls(group[0].source).iter() {
                if c.kind.is_parameter() {
                    source
                        .entry(c.kind)
                        .or_default()
                        .push((c.tick, f64::from(c.amount), c.bend));
                }
            }
            for (kind, points) in source {
                if let Some(curve) = Curve::bent(Motion::Straight, points) {
                    let lane = lanes.entry(kind).or_default();
                    lane.extend(group.iter().map(|w| (*w, curve.clone())));
                }
            }
        }
        lanes
            .into_iter()
            .filter_map(|(kind, mut lane)| parameter_lane(&mut lane).map(|curve| (kind, curve)))
            .collect()
    }

    /// Notes that begin before the left edge of a region and sound into it. Every pass
    /// plays them from its beginning, see `play_notes`.
    pub fn notes_held_into(&self, clip: &Clip) -> Vec<crate::Note> {
        (self.notes(clip.source).iter())
            .take_while(|n| n.start < clip.source_start)
            .filter(|n| n.velocity > 0 && n.end() > clip.source_start)
            .copied()
            .collect()
    }

    fn play_notes(&self, window: Window, played: &mut Vec<PlayNote>) {
        let Some(events) = self.events.get(&window.source) else {
            return;
        };
        for note in events.notes.iter() {
            let start = window.zero + note.start;
            if start >= window.to {
                break;
            }
            let (start, end) = (start.max(window.from), (start + note.length).min(window.to));
            if start < end {
                played.push(PlayNote {
                    hold: note.hold,
                    start,
                    end,
                    key: note.key,
                    velocity: note.velocity,
                });
            }
        }
    }

    /// `releases` gets what the source lets go of at the end of the window, or where it was
    /// cut off before a join. Another region can go on with it there.
    fn play_controls(
        &self,
        window: Window,
        played: &mut Vec<PlayControl>,
        releases: &mut Vec<PlayControl>,
    ) {
        let Some(events) = self.events.get(&window.source) else {
            return;
        };
        let event = |tick, c: &crate::Control| PlayControl {
            tick,
            kind: c.kind,
            amount: c.amount,
            hold: c.hold,
        };
        let mut last = BTreeMap::new();
        let mut play = |tick, c: &crate::Control| {
            let control = event(tick, c);
            let before: Option<PlayControl> = last.insert(c.kind, control);
            // It must not come before a press of its own source at the same tick.
            let is_first = before.is_none_or(|b| b.tick != tick || b.amount == 0.);
            match c.amount == 0. && c.hold.to.is_some() && is_first {
                true => releases.push(control),
                false => played.push(control),
            }
        };
        let controls = events.controls.as_slice();
        let first = controls.partition_point(|c| window.zero + c.tick < window.from);
        let end = controls.partition_point(|c| window.zero + c.tick < window.to);
        let mut before = BTreeMap::new();
        for control in controls[..first]
            .iter()
            .filter(|c| c.kind.motion() == Motion::Step)
        {
            before.insert(control.kind, control.tick);
        }
        // Replay the last tick of each lane in source order. RPN selection
        // and deselection can both occur on that tick, around Data Entry.
        for c in &controls[..first] {
            if before.get(&c.kind) == Some(&c.tick) {
                play(window.from, c);
            }
        }
        for control in controls[first..end]
            .iter()
            .filter(|c| c.kind.motion() == Motion::Step)
        {
            play(window.zero + control.tick, control);
        }
        let held = (last.into_values()).filter(|c| c.kind.is_held() && c.amount != 0.0);
        releases.extend(held.map(|c| PlayControl {
            amount: 0.0,
            tick: window.to,
            ..c
        }));
    }

    /// What an audio track plays. Only one region sounds at a time: the one that
    /// starts last, as in Logic Pro. Muted regions are left out.
    pub fn audio_spans(&self, track: TrackId) -> Vec<AudioSpan> {
        self.audio_spans_of(track, |_| true)
    }

    /// Include the audible handles of a centred crossing even when
    /// exporting one side without effect tails. A comp seam has no handle.
    pub fn span_range(&self, s: &AudioSpan) -> (Ticks, Ticks) {
        let mut range = (s.start, s.end);
        let incoming = s.cross_in != crate::FadeType::Out && !s.seam_before;
        let outgoing = s.cross_out != crate::FadeType::Out && !s.seam_after;
        if !incoming && !outgoing {
            return range;
        }
        let Some((head, tail)) = self.material(s) else {
            return range;
        };
        if incoming {
            let frames = (s.fade_in_frames() / 2).min(s.handle_frames(true));
            let frames = f64::from(frames).min(head.max(0.));
            range.0 = (s.start + self.tempo.after_frames(s.start, -frames).floor() as Ticks).max(0);
        }
        if outgoing {
            let available = tail - self.tempo.frames_between(s.start, s.end);
            let frames = s.fade_out_frames().div_ceil(2).min(s.handle_frames(false));
            let frames = f64::from(frames).min(available.max(0.));
            range.1 += self.tempo.after_frames(s.end, frames).ceil() as Ticks;
        }
        range
    }

    /// How many frames of its file it could play before its left edge, and from there on.
    fn material(&self, s: &AudioSpan) -> Option<(f64, f64)> {
        let recording = self.recording(s.source)?;
        let output = |frame: u64| {
            let frame = frame as f64;
            (s.flex
                .as_ref()
                .map_or(frame, |(_, m)| m.output_frame(frame))
                / s.speed)
                .round()
        };
        let first = output(s.start_frame());
        let length = output(recording.frames);
        Some(if s.reversed {
            (length - first, first)
        } else {
            (first, length - first)
        })
    }

    /// Raw material for metering, independent of mute, overlap and neighbours.
    pub fn region_spans(&self, clip: &Clip) -> Vec<AudioSpan> {
        let sections = self.sections(clip);
        let mut spans = Vec::new();
        for (from, to) in clip.passes() {
            for section in &sections {
                if let Some(mut span) = self.audio_span(clip, section, from, (from, to)) {
                    span.gain_db = 0.;
                    span.fade_in_ms = 0.;
                    span.fade_out_ms = 0.;
                    span.fade_in_before_ms = 0.;
                    span.fade_out_after_ms = 0.;
                    span.fade_in_curve = 0;
                    span.fade_out_curve = 0;
                    span.fade_type = crate::FadeType::Out;
                    spans.push(span);
                }
            }
        }
        spans
    }

    /// The same as if only some regions were there. What others cover is heard then.
    pub fn audio_spans_of(
        &self,
        track: TrackId,
        is_there: impl Fn(&Clip) -> bool,
    ) -> Vec<AudioSpan> {
        self.solve(
            self.clips_on(track),
            |c| !c.muted && is_there(c),
            |_| true,
            |_| {},
        )
    }

    /// Only the parts of the selected regions that can be heard in the song.
    pub fn heard_spans(&self, track: TrackId, selected: impl Fn(&Clip) -> bool) -> Vec<AudioSpan> {
        self.solve(self.clips_on(track), |c| !c.muted, selected, |_| {})
    }

    /// Render just the selected contributions, retaining their share of each
    /// crossing without importing a whole unselected neighbour or its effects.
    pub fn render_spans(
        &self,
        track: TrackId,
        selected: impl Fn(&Clip) -> bool,
        in_place: bool,
    ) -> Vec<AudioSpan> {
        let mut result = if in_place {
            self.heard_spans(track, &selected)
        } else {
            self.audio_spans_of(track, &selected)
        };
        if result.is_empty()
            || !self
                .clips_on(track)
                .any(|c| c.fade_type != crate::FadeType::Out && c.fade_out_ms > 0.)
        {
            return result;
        }
        let full = self.audio_spans(track);
        for span in &mut result {
            let i = full.partition_point(|s| s.end <= span.start);
            if let Some(s) = full.get(i)
                && s.file == span.file
                && s.joined.iter().any(|f| f.crosses(span.start))
            {
                span.fade_in_ms = 0.;
            } else if let Some(s) = full.get(i)
                && s.start == span.start
                && s.source == span.source
                && s.reversed == span.reversed
                && s.start_frame() == span.start_frame()
                && (s.cross_in != crate::FadeType::Out || s.seam_before)
            {
                span.cross_in = s.cross_in;
                span.handles_ms[0] = s.handles_ms[0];
                span.fade_in_ms = s.fade_in_ms;
                span.fade_in_curve = s.fade_in_curve;
                span.fade_in_before_ms = s.fade_in_before_ms;
            }
            let j = full.partition_point(|s| s.end < span.end);
            if let Some(s) = full.get(j)
                && s.file == span.file
                && s.joined.iter().any(|f| f.crosses(span.end))
            {
                span.fade_out_ms = 0.;
            } else if let Some(s) = full.get(j)
                && s.end == span.end
                && s.source == span.source
                && s.reversed == span.reversed
                && (s.cross_out != crate::FadeType::Out || s.seam_after)
            {
                span.cross_out = s.cross_out;
                span.handles_ms[1] = s.handles_ms[1];
                span.fade_out_ms = s.fade_out_ms;
                span.fade_out_curve = s.fade_out_curve;
                span.fade_out_after_ms = s.fade_out_after_ms;
            }
        }
        result
    }

    /// Works out one track, whose regions the caller may already have. `window` gets each
    /// part of a region that is heard, before those that play on without a seam become one.
    pub(crate) fn solve<'a>(
        &self,
        clips: impl Iterator<Item = &'a Clip>,
        is_there: impl Fn(&Clip) -> bool,
        selected: impl Fn(&Clip) -> bool,
        mut window: impl FnMut(&AudioSpan),
    ) -> Vec<AudioSpan> {
        let clips: Vec<_> = clips
            .filter(|clip| clip.kind == TrackKind::Audio && is_there(clip))
            .map(|clip| (clip, self.sections(clip)))
            .collect();
        let mut passes: Vec<_> = clips
            .iter()
            .flat_map(|clip| clip.0.passes().map(move |pass| (pass, clip)))
            .collect();
        passes.sort_by_key(|(pass, (clip, _))| (*pass, clip.id));

        let mut spans: Vec<AudioSpan> = Vec::new();
        // The last region in each, if several split ones play on without a seam.
        let mut lasts = Vec::new();
        // Sounding now, the one on top first.
        let mut active = BinaryHeap::new();
        let mut upcoming = passes.iter().enumerate().peekable();
        let mut now = 0;
        loop {
            while let Some((index, ((from, _), (clip, _)))) =
                upcoming.next_if(|(_, ((from, _), _))| active.is_empty() || *from <= now)
            {
                now = now.max(*from);
                active.push((clip.height(), Reverse(index)));
            }
            let Some((.., Reverse(top))) = active.peek() else {
                // Resolve the seams first. A crossing can continue over
                // several of them, on either side of the cut.
                for i in 1..spans.len() {
                    let (left, right) = spans.split_at_mut(i);
                    self.take_seam(&mut left[i - 1], lasts[i - 1], &mut right[0]);
                }
                for parts in spans.chunk_by_mut(AudioSpan::joins_take) {
                    self.continue_fades(parts);
                }
                for i in 1..spans.len() {
                    let (left, right) = spans.split_at_mut(i);
                    if self.crosses(&left[i - 1], &right[0]) {
                        self.cross_fades(left, right);
                    }
                }
                return spans;
            };
            let ((from, to), (clip, sections)) = passes[*top];
            if to <= now {
                active.pop();
                continue;
            }
            let until = upcoming
                .peek()
                .map_or(to, |(_, ((next, _), _))| to.min(*next));
            // Filter before joining adjacent regions, which loses the second id.
            if until > now && selected(clip) {
                let parts = sections.iter();
                for span in parts.filter_map(|s| self.audio_span(clip, s, from, (now, until))) {
                    window(&span);
                    if let (Some(last), Some(id)) = (spans.last_mut(), lasts.last_mut())
                        && last.adjoins(&span, self.crosses(last, &span))
                    {
                        if (last.speed, &last.flex) == (span.speed, &span.flex) {
                            last.extend(&span);
                            *id = clip.id;
                            continue;
                        }
                        // A cut right at a tempo change can leave two steady
                        // halves. Stretch the continuous recording in one go.
                        let zero = from - clip.source_start;
                        if clip.follow_tempo
                            && !clip.reversed
                            && clip.stretch == 1.
                            && last.source == span.source
                            && self
                                .clip(last.clip)
                                .is_some_and(|c| c.follow_tempo && c.start - c.source_start == zero)
                            && let Some(shape) = self.audio_shape(
                                clip,
                                from,
                                span.source,
                                last.start - zero,
                                span.end - zero,
                            )
                        {
                            (last.speed, last.flex) = shape;
                            last.extend(&span);
                            *id = clip.id;
                            continue;
                        }
                    }
                    spans.push(span);
                    lasts.push(clip.id);
                }
            }
            now = until;
        }
    }

    fn take_seam(&self, a: &mut AudioSpan, last: ClipId, b: &mut AudioSpan) {
        if a.end != b.start || a.clip == b.clip {
            return;
        }
        let (Some(left), Some(right)) = (self.clip(last), self.clip(b.clip)) else {
            return;
        };
        if left.comp_seam && self.crosses(a, b) {
            a.cross_owner = None;
            a.fade_out_ms = 0.;
            a.fade_type = crate::FadeType::Out;
        } else if left.chosen.is_none()
            || left.chosen != right.chosen
            || left.source_end != right.source_start
            || a.take == b.take
            || a.cross_owner.is_some()
        {
            return;
        }
        a.seam_after = true;
        b.seam_before = true;
    }

    /// A flattened comp keeps its outer fades, including the part of a
    /// fade that falls on the next take. The inner edges carry the seams.
    fn continue_fades(&self, parts: &mut [AudioSpan]) {
        let ms = |a, b| self.tempo.frames_between(a, b) / SAMPLE_RATE * 1000.;
        let [first, rest @ ..] = parts else { return };
        for part in rest {
            let before = first.fade_in_before_ms + ms(first.start, part.start);
            if before >= first.fade_in_ms {
                break;
            }
            if part.fade_in_ms == 0. {
                part.fade_in_ms = first.fade_in_ms;
                part.fade_in_before_ms = before;
                part.fade_in_curve = first.fade_in_curve;
            }
        }
        let [rest @ .., last] = parts else { return };
        for part in rest.iter_mut().rev() {
            let after = last.fade_out_after_ms + ms(part.end, last.end);
            if after >= last.fade_out_ms {
                break;
            }
            if part.fade_out_ms == 0. {
                part.fade_out_ms = last.fade_out_ms;
                part.fade_out_after_ms = after;
                part.fade_out_curve = last.fade_out_curve;
            }
        }
    }

    fn crosses(&self, a: &AudioSpan, b: &AudioSpan) -> bool {
        a.end == b.start
            && a.clip != b.clip
            && a.cross_owner.is_some()
            && self.clip(b.clip).is_some_and(|c| c.start == b.start)
    }

    pub(crate) fn crossing_lengths(
        &self,
        tracks: impl Iterator<Item = TrackId>,
        is_there: impl Fn(&Clip) -> bool,
    ) -> BTreeMap<ClipId, f64> {
        let mut owners = BTreeMap::new();
        for track in tracks.collect::<BTreeSet<_>>() {
            if self
                .clips_on(track)
                .any(|c| c.fade_type != crate::FadeType::Out && c.fade_out_ms > 0.)
            {
                owners.extend(
                    self.audio_spans_of(track, &is_there)
                        .into_iter()
                        .filter(|s| s.cross_out != crate::FadeType::Out)
                        .filter_map(|s| Some((s.cross_owner?, s.fade_out_ms))),
                );
            }
        }
        owners
    }

    /// A crossing is centred on the cut. Neither handle may outlast
    /// the recording on the other side. The inspector keeps the request.
    pub fn crossfade_ms(&self, a: &Clip, b: &Clip) -> Option<f64> {
        let edge = b.start;
        if a.muted
            || b.muted
            || a.track != b.track
            || a.repeats_until != edge
            || a.fade_type == crate::FadeType::Out
            || a.fade_out_after_ms != 0.
            || a.fade_out_ms <= 0.
            || (edge - a.start) % a.length != 0
        {
            return None;
        }
        if a.comp_seam {
            return None;
        }
        if a.cross_length > 0. {
            return Some(a.cross_length);
        }
        let room = self.limit_fade(a.fade_out_ms, edge - a.length, edge, b.end());
        if room == a.fade_out_ms {
            return Some(room);
        }
        // The span may include several pieces of a split recording.
        self.audio_spans(a.track)
            .into_iter()
            .find(|s| s.cross_owner == Some(a.id) && s.cross_out != crate::FadeType::Out)
            .map(|s| s.fade_out_ms)
    }

    fn limit_fade(&self, ms: f64, start: Ticks, edge: Ticks, end: Ticks) -> f64 {
        let frames = self
            .tempo
            .frames_between(start, edge)
            .min(self.tempo.frames_between(edge, end));
        ms.min(2000. * frames.floor() / SAMPLE_RATE)
    }

    fn cross_fades(&self, left: &mut [AudioSpan], right: &mut [AudioSpan]) {
        let Some(a) = left
            .last()
            .and_then(|s| s.cross_owner)
            .and_then(|id| self.clip(id))
        else {
            return;
        };
        let Some(b) = self.clip(right[0].clip) else {
            return;
        };
        let edge = b.start;
        if (edge - a.start) % a.length != 0 {
            return;
        }
        // Only consecutive sections of the same pass share an envelope.
        let mut first = left.len() - 1;
        while first > 0 && left[first - 1].joins_take(&left[first]) {
            first -= 1;
        }
        let mut last = 0;
        while last + 1 < right.len() && right[last].joins_take(&right[last + 1]) {
            last += 1;
        }
        // A split inside a handle does not shorten it. A copy of the middle keeps its
        // place in the fade, but has no room for the rest of the sound on either side.
        let (from, to) = (left[first].start, right[last].end);
        let ms = if a.cross_length > 0. {
            let room = |a, b| self.tempo.frames_between(a, b) * 1000. / SAMPLE_RATE;
            right[0].handles_ms[0] = room(from, edge);
            if let Some(s) = left.last_mut() {
                s.handles_ms[1] = room(edge, to);
            }
            a.cross_length
        } else {
            self.limit_fade(a.fade_out_ms, from, edge, to)
        };
        for s in &mut left[first..] {
            let after = self.tempo.frames_between(s.end, edge) * 1000. / SAMPLE_RATE;
            if after < ms / 2. {
                s.cross_out = a.fade_type;
                s.fade_out_curve = a.fade_out_curve;
                s.fade_out_ms = ms;
                s.fade_out_after_ms = after;
            } else {
                s.fade_out_ms = 0.;
                s.fade_out_after_ms = 0.;
            }
        }
        for s in &mut right[..=last] {
            let before = self.tempo.frames_between(edge, s.start) * 1000. / SAMPLE_RATE;
            if before < ms / 2. {
                s.cross_in = a.fade_type;
                s.fade_in_curve = a.fade_out_curve;
                s.fade_in_ms = ms;
                s.fade_in_before_ms = before;
            } else {
                s.fade_in_ms = 0.;
                s.fade_in_before_ms = 0.;
            }
        }
    }

    fn audio_shape(
        &self,
        clip: &Clip,
        pass: Ticks,
        source: SourceId,
        start: Ticks,
        end: Ticks,
    ) -> Option<(f64, Option<(FlexMode, FlexMap)>)> {
        let recording = self.recording(source)?;
        let track = self.track(clip.track)?;
        let map = self.flex(source);
        if clip.follow_tempo && (clip.stretch != 1. || clip.reversed) {
            if let (Some(a), Some(b)) = (recording.tempo.constant(), self.tempo.constant()) {
                let speed = b.get() / a.get() / clip.stretch;
                // The fixed-speed vocoder accepts only a fourfold change.
                // For larger combined changes use the same bounded hops as
                // a tempo ramp, with the source and song edges as markers.
                if Clip::limit_stretch(speed) == speed {
                    return Some((speed, track.bend(&map, speed)));
                }
            }
            let map = if track.flex.is_some() {
                map
            } else {
                FlexMap::default()
            };
            return Some((
                1.,
                Some((
                    track.flex.unwrap_or(FlexMode::Polyphonic),
                    map.for_region(recording, &self.tempo, clip, pass),
                )),
            ));
        }
        let target = if clip.follow_tempo {
            let zero = pass - clip.source_start;
            let source = self.source(source)?;
            self.tempo
                .recording(zero, zero + source.start, zero + source.end)
        } else {
            clip.time.source.clone()
        };
        let a = recording.tempo.steady(start, end);
        let b = target.steady(start, end);
        Some(if let (Some(a), Some(b)) = (a, b) {
            let speed = b.get() / a.get() / clip.stretch;
            (speed, track.bend(&map, speed))
        } else if recording.tempo.same_between(&target, start, end) {
            (clip.stretch.recip(), track.bend(&map, clip.stretch.recip()))
        } else {
            let map = if track.flex.is_some() {
                map
            } else {
                crate::FlexMap::default()
            };
            let map = map.retimed(
                &recording.tempo,
                &target,
                recording.beat_zero,
                recording.frames,
            );
            (
                clip.stretch.recip(),
                Some((track.flex.unwrap_or(crate::FlexMode::Polyphonic), map)),
            )
        })
    }

    /// What a section plays between two times, in the pass of a clip that starts at
    /// `pass`.
    fn audio_span(
        &self,
        clip: &Clip,
        section: &Section,
        pass: Ticks,
        (from, until): (Ticks, Ticks),
    ) -> Option<AudioSpan> {
        let recording = self.recording(section.source)?;
        let edge = |tick| clip.time.edge(pass, clip.source_start, tick);
        let pass_end = edge(clip.source_end).min(pass + clip.length);
        let edge = |tick| {
            if tick == clip.source_end && pass == clip.start && !clip.fixed_pass {
                clip.end()
            } else {
                edge(tick)
            }
        };
        let (first, last) = (edge(section.start), edge(section.end));
        let (start, end) = (from.max(first), until.min(last));
        if end <= start {
            return None;
        }
        let frame = |tick: Ticks| {
            // The edges are known. Converting their rounded time on the timeline
            // back to the file can miss them by frames.
            let source_tick = if tick == last {
                section.end as f64
            } else if tick == first {
                section.start as f64
            } else {
                clip.source_at(pass, tick as f64)
            };
            let fraction = if tick == last {
                clip.time.fraction(section.end)
            } else if tick == first {
                clip.time.fraction(section.start)
            } else {
                0.
            };
            let frame =
                recording.beat_zero as f64 + recording.tempo.frames_at(source_tick) + fraction;
            (frame.round().max(0.0) as u64).min(recording.frames)
        };
        let (low, high) = if clip.reversed {
            // Reversal is only available for a single recording.
            let boundary = |tick| {
                if tick == first {
                    frame(last)
                } else if tick == last {
                    frame(first)
                } else {
                    frame(tick)
                }
            };
            (boundary(end), boundary(start))
        } else {
            (frame(start), frame(end))
        };
        let first_frame = low;
        let (speed, flex) =
            self.audio_shape(clip, pass, section.source, section.start, section.end)?;
        let ms = |a, b| self.tempo.frames_between(a, b) / SAMPLE_RATE * 1000.0;
        // The length of a fade, and how much of it is over at this distance from the
        // edge of the region.
        let fade = |is_edge: bool, length: f64, over: f64| match over {
            over if is_edge && over < length => (length, over),
            _ => (0.0, 0.0),
        };
        let (fade_in_ms, fade_in_before_ms) = fade(
            from == pass,
            clip.fade_in_ms,
            clip.fade_in_before_ms + ms(pass, start),
        );
        let (fade_out_ms, fade_out_after_ms) = fade(
            until >= pass_end,
            clip.fade_out_ms,
            clip.fade_out_after_ms + ms(end, pass_end),
        );
        let mut pitch = crate::RegionPitch {
            transpose: clip.transpose,
            fine_tune: clip.fine_tune,
            ..Default::default()
        };
        if self.track(clip.track)?.flex == Some(FlexMode::Pitch) {
            pitch.notes = self.pitch_notes(section.source, &[]).into();
        }
        if pitch.active() {
            pitch.version = crate::PITCH_VERSION;
        }
        Some(AudioSpan {
            pitch,
            clip: clip.id,
            cross_owner: (end == clip.repeats_until
                && clip.fade_type != crate::FadeType::Out
                && fade_out_ms > 0.
                && fade_out_after_ms == 0.)
                .then_some(clip.id),
            take: section.take,
            source: section.source,
            file: recording.file,
            start,
            end,
            first_frame,
            frames: high.saturating_sub(first_frame),
            reversed: clip.reversed,
            dormant_reverse: clip.reverse && !clip.reversed,
            joined: Vec::new(),
            stretch: clip.stretch,
            fade_in_curve: clip.fade_in_curve,
            fade_out_curve: clip.fade_out_curve,
            fade_type: clip.fade_type,
            cross_in: crate::FadeType::Out,
            cross_out: crate::FadeType::Out,
            handles_ms: [f64::INFINITY; 2],
            gain_db: clip.gain_db,
            fade_in_ms,
            fade_out_ms,
            fade_in_before_ms,
            fade_out_after_ms,
            seam_before: start == first && first > pass,
            seam_after: end == last && last < pass_end,
            speed,
            flex,
        })
    }
}

impl AudioSpan {
    /// Boundary in the recording at the left edge of this span.
    pub fn start_frame(&self) -> u64 {
        if self.reversed {
            self.first_frame + self.frames
        } else {
            self.first_frame
        }
    }

    pub fn fade_in_frames(&self) -> u32 {
        (self.fade_in_ms / 1000. * SAMPLE_RATE).round() as u32
    }

    pub fn fade_out_frames(&self) -> u32 {
        (self.fade_out_ms / 1000. * SAMPLE_RATE).round() as u32
    }

    /// How many frames of its sound may be heard before it, or behind it.
    pub fn handle_frames(&self, before: bool) -> u32 {
        (self.handles_ms[usize::from(!before)] / 1000. * SAMPLE_RATE) as u32
    }

    fn joins_take(&self, next: &Self) -> bool {
        self.end == next.start && self.seam_after && next.seam_before
    }

    /// Whether `next` is the same sound going on, so that no seam may be heard.
    fn adjoins(&self, next: &Self, crosses: bool) -> bool {
        let (low, high) = if self.reversed {
            (next, self)
        } else {
            (self, next)
        };
        let end = low.first_frame + low.frames;
        self.file == next.file
            && self.end == next.start
            // The rounding allowance must not swallow a one-frame repeat.
            && self.reversed == next.reversed
            && self.dormant_reverse == next.dormant_reverse
            && self.stretch == next.stretch
            && self.pitch == next.pitch
            && (end == high.first_frame
                || (high.first_frame > low.first_frame && end.abs_diff(high.first_frame) == 1))
            && self.gain_db == next.gain_db
            && (crosses || (self.fade_out_ms, next.fade_in_ms) == (0.0, 0.0))
    }

    fn extend(&mut self, next: &Self) {
        if self.fade_type != crate::FadeType::Out
            || self.fade_out_curve != 0
            || next.fade_in_curve != 0
        {
            self.joined.push(JoinedFade {
                at: self.end,
                kind: self.fade_type,
                ms: self.fade_out_ms,
                curves: [self.fade_out_curve, next.fade_in_curve],
            });
        }
        self.end = next.end;
        self.cross_owner = next.cross_owner;
        if self.reversed {
            self.frames = self.first_frame + self.frames - next.first_frame;
            self.first_frame = next.first_frame;
        } else {
            self.frames = next.first_frame + next.frames - self.first_frame;
        }
        self.fade_type = next.fade_type;
        self.fade_out_curve = next.fade_out_curve;
        self.fade_out_ms = next.fade_out_ms;
        self.fade_out_after_ms = next.fade_out_after_ms;
        self.seam_after = next.seam_after;
    }
}

impl ControlKind {
    /// A pedal that is pressed at least this far is down.
    pub const PEDAL_DOWN: f32 = 0.5;

    /// Whether it would go on sounding after its region if nobody let go. Moss lets
    /// go of it there, so each region begins with it at rest.
    pub fn is_held(self) -> bool {
        match self {
            Self::Parameter { .. } => false,
            Self::PitchBend | Self::Pressure => true,
            // Modulation wheel and pedals.
            Self::Controller(number) => number == 1 || (64..=69).contains(&number),
        }
    }
}

/// Like another stroke of the same key, the next region with this parameter
/// takes over. Equal starts follow the same stable window order as controllers.
fn parameter_lane(lane: &mut [(Window, Curve)]) -> Option<Curve> {
    lane.sort_by_key(|(w, _)| w.from);
    let mut points = Vec::new();
    for (i, (window, curve)) in lane.iter().enumerate() {
        let Window { zero, from, to, .. } = *window;
        let next = lane.get(i + 1).map(|(w, _)| w.from);
        let end = next.map_or(to, |at| to.min(at - 1));
        if end < from {
            continue;
        }
        let mut part = curve.cut(from - zero, end - zero);
        // Of several events at its end, a region has only ever played the last.
        part.retain(|p| p.0 + zero < end);
        points.extend(part.iter().map(|&(t, v, bend)| (t + zero, v, bend)));
        let last = curve.at((end - zero) as f64);
        points.push((end, last, Bend::STRAIGHT));
        if let Some(start) = next
            && start - 1 > end
        {
            points.push((start - 1, last, Bend::STRAIGHT));
        }
    }
    Curve::bent(Motion::Straight, points)
}

/// An instrument has one of each key. If regions on top of each other ask for
/// the same one twice, the second stroke ends the first.
fn one_per_key(mut notes: Vec<PlayNote>) -> Vec<PlayNote> {
    notes.sort_unstable_by_key(|note| (note.start, note.key, note.end));
    let mut sounding: [Option<usize>; 128] = [None; 128];
    let mut played: Vec<PlayNote> = Vec::with_capacity(notes.len());
    for note in notes {
        let last = &mut sounding[usize::from(note.key & 127)];
        if let Some(index) = *last {
            let before = &mut played[index];
            if before.start == note.start {
                if before.hold.from != note.hold.from {
                    before.hold.from = None;
                }
                // Shorter notes come first.
                if before.end < note.end || note.hold.to.is_some() {
                    before.hold.to = note.hold.to;
                }
                before.end = note.end;
                before.velocity = before.velocity.max(note.velocity);
                continue;
            }
            before.end = before.end.min(note.start);
        }
        *last = Some(played.len());
        played.push(note);
    }
    played
}
