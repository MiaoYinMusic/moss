//! What to play. The app builds a [`Plan`] from the project after every edit.

use std::sync::Arc;

use moss_project_model::{Bars, Choice, Curve, TempoMap, Ticks};

use crate::processor::NoteKind;
use crate::renderer::automation::{Timeline, TrackState};
use crate::renderer::graph::Graph;
use crate::renderer::track::MAX_SLOTS;

/// Names a track for as long as the app runs, and longer: the engine keeps the
/// processors, the sounding notes and the fader of a track with the same key
/// when one plan follows another.
pub type TrackKey = u128;

/// Everything that is played: an immutable snapshot of the project.
///
/// Plans are cheap to build again and again, because the long lists in them are
/// shared. Keep the `Arc` of each track that has not changed.
#[derive(Clone, Debug)]
pub struct Plan {
    pub tempo: TempoMap,
    pub bars: Bars,
    /// How loud the mix is played here, as a factor. It comes after everything
    /// else, and the metronome is not affected.
    pub master_gain: f32,
    /// Also buses and the main output. At most [`MAX_TRACKS`], each with a key of
    /// its own. The order does not matter.
    pub tracks: Vec<PlanTrack>,
}

/// More tracks than this in one plan are not played.
pub const MAX_TRACKS: usize = 1024;

impl Default for Plan {
    fn default() -> Self {
        Self {
            tempo: TempoMap::default(),
            bars: Bars::default(),
            master_gain: 1.0,
            tracks: Vec::new(),
        }
    }
}

/// A folder controls each path up to the first bus, without receiving audio.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteFader {
    /// Destinations where a later strip already applies this folder's gain.
    pub deferred: Arc<[TrackKey]>,
    pub gain: f32,
    pub volume: Option<Curve>,
    pub muted: bool,
    pub mute: Option<Curve>,
}

impl PlanTrack {
    pub(crate) fn muted_at(&self, tick: f64) -> bool {
        self.muted
            || self
                .automation
                .mute
                .as_ref()
                .is_some_and(|c| c.at(tick) >= 0.5)
            || self
                .remotes
                .iter()
                .any(|r| r.muted || r.mute.as_ref().is_some_and(|c| c.at(tick) >= 0.5))
    }
}

/// What is chosen for a region, and where it plays with its repetitions.
#[derive(Clone, Copy, Debug)]
pub struct PlanTake {
    pub choice: Choice,
    /// Whether its notes are in the plan. Otherwise it plays from a file.
    pub is_live: bool,
    pub start: Ticks,
    pub end: Ticks,
}

#[derive(Clone, Debug)]
pub struct PlanTrack {
    pub remotes: Arc<[RemoteFader]>,
    pub key: TrackKey,
    /// Whether slot 0 holds an instrument that plays `notes` and `controls`. On
    /// an audio track, slot 0 is not used.
    pub is_instrument: bool,
    /// Its sounds run to their own end, however long a note is. Started late,
    /// one would be out of time, so playback from the middle leaves it out.
    pub is_one_shot: bool,
    /// The chosen takes and comps of its regions.
    pub performance: Arc<[PlanTake]>,
    /// The volume fader, as a factor.
    pub gain: f32,
    /// From -1.0, left, to 1.0, right.
    pub pan: f32,
    /// The app decides here what a solo on another track means.
    pub muted: bool,
    /// Sorted, see [`PlanNote::sorted`].
    pub notes: Arc<[PlanNote]>,
    /// When present this score supplies the notes and merges keyboard input.
    pub midi_fx: Option<Arc<moss_project_model::MidiScore>>,
    /// Sorted by tick.
    pub controls: Arc<[PlanControl]>,
    /// Sorted by start. Clips that overlap sound together. On an instrument
    /// track, they go into the effects along with the instrument.
    pub clips: Arc<[PlanClip]>,
    /// Clips that have the sound of some of the slots already. Sorted by `before`,
    /// each place once. Places outside 1..=MAX_SLOTS are ignored, and only the
    /// first entry for a place counts.
    pub prints: Vec<PlanPrints>,
    /// From the left tick up to the right, replace clips and prints with
    /// the automatically monitored input (silence if there is none).
    pub punch: Option<(Ticks, Ticks)>,
    /// A new take is recorded over `notes` and `controls`, and they are silent already from the
    /// beginning of the cycle on. What they hold is let go there, which can be behind the
    /// playhead.
    pub is_silenced: bool,
    /// The track that its signal goes into, before the effects there. `None`: it
    /// is heard.
    ///
    /// No way along outputs and sends leads back to where it began. If one does,
    /// the engine leaves out the part of it that goes to a track further up.
    pub output: Option<TrackKey>,
    /// Nothing goes to `output`, because something else is soloed. Sends go on.
    pub output_is_off: bool,
    /// At most [`MAX_SENDS`].
    pub sends: Arc<[PlanSend]>,
    /// Post-insert, pre-fader source of each effect. Index zero is reserved.
    pub side_chains: [Option<TrackKey>; MAX_SLOTS],
    /// Additional instrument pair entering this bus, alongside its sends.
    pub input: Option<(TrackKey, u8)>,
    /// For an offline render of a single instrument. Bit n captures pair n.
    pub capture_outputs: u16,
    pub automation: PlanAutomation,
}

#[derive(Clone, Debug)]
pub struct PlanPrints {
    /// They join the signal in front of this slot, or behind all of them with
    /// [`MAX_SLOTS`]. Never 0; 1 is where [`PlanTrack::clips`] join on an instrument
    /// track.
    pub before: usize,
    /// As [`PlanTrack::clips`].
    pub clips: Arc<[PlanClip]>,
}

/// More sends than this of one track are not played.
pub const MAX_SENDS: usize = 8;

/// A copy of a track's signal that goes into another track.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanSend {
    pub to: TrackKey,
    /// As a factor.
    pub gain: f32,
    /// In decibels. Counts instead of `gain` where there is one.
    pub curve: Option<Curve>,
    pub tap: Tap,
    /// It is bypassed, or something else is soloed.
    pub is_off: bool,
}

/// Where a send takes the signal from. It is silent in all three if the track is
/// muted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tap {
    #[default]
    PostPan,
    PostFader,
    /// After the effects.
    PreFader,
}

/// What changes by itself while the track plays. Each curve counts instead of the
/// fixed value in [`PlanTrack`], also while nothing plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanAutomation {
    /// In decibels.
    pub volume: Option<Curve>,
    /// From -1 to 1.
    pub pan: Option<Curve>,
    /// Muted at 0.5 and above. `PlanTrack::muted` mutes all the same.
    pub mute: Option<Curve>,
    /// Sorted by slot and parameter, without duplicates.
    pub parameters: Arc<[PlanParameter]>,
}

/// A knob of a plug-in that turns by itself. The plug-in is told by
/// [`NoteKind::Parameter`].
#[derive(Clone, Debug, PartialEq)]
pub struct PlanParameter {
    pub slot: usize,
    pub parameter: u32,
    /// From 0 to 1.
    pub curve: Curve,
}

impl Default for PlanTrack {
    fn default() -> Self {
        Self {
            remotes: [].into(),
            key: 0,
            is_instrument: false,
            is_one_shot: false,
            performance: [].into(),
            gain: 1.0,
            pan: 0.0,
            muted: false,
            notes: [].into(),
            midi_fx: None,
            controls: [].into(),
            clips: [].into(),
            prints: Vec::new(),
            punch: None,
            is_silenced: false,
            output: None,
            output_is_off: false,
            sends: [].into(),
            side_chains: [None; MAX_SLOTS],
            input: None,
            capture_outputs: 0,
            automation: PlanAutomation::default(),
        }
    }
}

/// A note in project time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanNote {
    pub start: Ticks,
    pub end: Ticks,
    pub key: u8,
    /// In `0.0..=1.0`.
    pub velocity: f32,
}

impl PlanNote {
    /// Brings notes into the order that the engine needs.
    ///
    /// A key can only be struck once at a time. Overlapping clips may ask for
    /// more, and these notes become one. Notes without a length or with an
    /// impossible key are left out.
    pub fn sorted(notes: impl IntoIterator<Item = Self>) -> Arc<[Self]> {
        let mut notes: Vec<_> = notes
            .into_iter()
            .filter(|note| note.start < note.end && note.key < 128)
            .collect();
        notes.sort_by_key(|note| (note.start, note.key));
        notes.dedup_by(|next, kept| {
            let same = (next.start, next.key) == (kept.start, kept.key);
            if same {
                kept.end = kept.end.max(next.end);
                kept.velocity = kept.velocity.max(next.velocity);
            }
            same
        });
        notes.into()
    }
}

/// A pedal, a wheel or another controller is moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanControl {
    pub tick: Ticks,
    /// `On`, `Off` and `Parameter` are ignored here.
    pub kind: NoteKind,
}

/// A stretch of recorded sound on the timeline.
///
/// It begins at the exact sample and then runs at its own speed, whatever the
/// tempo. It stops at `end`, or earlier if the samples run out.
///
/// Where it is cut out of a longer sound, it fades within 2 ms, beyond its end
/// and from its start, so that there is no click. Two clips that continue each
/// other without a gap join up seamlessly.
#[derive(Clone, Debug)]
pub struct PlanClip {
    pub start: Ticks,
    pub end: Ticks,
    /// Interleaved stereo at the sample rate of the engine.
    pub samples: Arc<[f32]>,
    /// Read backwards from the exclusive upper edge instead.
    pub reversed: bool,
    /// What sounds at `start`.
    pub first_frame: u64,
    /// As a factor.
    pub gain: f32,
    pub fade_in: Fade,
    pub fade_out: Fade,
}

/// How a clip begins or ends: along a straight line, or at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fade {
    /// Zero: at once.
    pub frames: u32,
    /// How many of them lie outside of the clip, so that it begins louder than
    /// silence, or ends so. What is before or after it has the rest of the line.
    pub beyond: u32,
    /// Another take of the same music goes on here. They are mixed for a moment.
    pub is_seam: bool,
    pub curve: i8,
    /// A crossing uses the same interval and shape at both ends.
    pub cross: moss_project_model::FadeType,
    /// How much of a crossing at its outer end is not heard, because the other side does
    /// not reach that far.
    pub hidden: u32,
}

impl Fade {
    pub(crate) fn crossing(self) -> bool {
        self.cross != moss_project_model::FadeType::Out && self.frames > 0
    }

    /// Whether the middle of a crossing lies at this edge. If it lies behind another cut,
    /// only the rest of it is heard.
    pub(crate) fn crosses_here(self) -> bool {
        self.crossing() && !self.is_seam && self.beyond <= self.frames.div_ceil(2)
    }

    pub fn over(frames: u32) -> Self {
        Self {
            frames,
            ..Self::default()
        }
    }

    /// Whether silence is not reached at the edge.
    pub(crate) fn is_cut(self) -> bool {
        self.frames == 0 || self.beyond > 0
    }
}

impl PlanClip {
    /// The same sound at the same place.
    fn is_same(&self, other: &Self) -> bool {
        self.reversed == other.reversed
            && Arc::ptr_eq(&self.samples, &other.samples)
            && (self.start, self.end, self.first_frame)
                == (other.start, other.end, other.first_frame)
            && (self.gain, self.fade_in, self.fade_out)
                == (other.gain, other.fade_in, other.fade_out)
    }
}

/// The main thread shares equal curves so the callback need only compare
/// the storage, even on a send with a whole song's worth of points.
pub(crate) fn same_curve(a: Option<&Curve>, b: Option<&Curve>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => std::ptr::eq(a.points(), b.points()),
        _ => false,
    }
}

/// Whether two lists of clips sound the same.
pub(crate) fn same_clips(a: &Arc<[PlanClip]>, b: &Arc<[PlanClip]>) -> bool {
    Arc::ptr_eq(a, b) || (a.len() == b.len() && a.iter().zip(&**b).all(|(a, b)| a.is_same(b)))
}

/// Controllers 0 to 127, then channel pressure and the pitch wheel.
pub(crate) const CONTROLS: usize = 130;
pub(crate) const PRESSURE: usize = 128;
pub(crate) const PITCH_BEND: usize = 129;

/// Where to remember the value of a controller. `None` for notes.
pub(crate) fn control_of(kind: NoteKind) -> Option<(usize, f32)> {
    match kind {
        NoteKind::On { .. } | NoteKind::Off | NoteKind::Parameter { .. } => None,
        NoteKind::Control { controller, value } => Some((usize::from(controller & 127), value)),
        NoteKind::Pressure(value) => Some((PRESSURE, value)),
        NoteKind::PitchBend(value) => Some((PITCH_BEND, value)),
    }
}

/// The reverse of [`control_of`].
pub(crate) fn event_of(control: usize, value: f32) -> NoteKind {
    match control {
        PRESSURE => NoteKind::Pressure(value),
        PITCH_BEND => NoteKind::PitchBend(value),
        controller => NoteKind::Control {
            controller: controller as u8,
            value,
        },
    }
}

/// A plan with what the audio thread should not have to work out.
#[derive(Default)]
pub(crate) struct Compiled {
    pub plan: Plan,
    /// The keys of the tracks with their places in the plan, sorted.
    places: Vec<(TrackKey, usize)>,
    /// For each track.
    pub facts: Vec<Facts>,
    pub graph: Graph,
    pub timeline: Timeline,
    pub states: Vec<TrackState>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Facts {
    /// How many different controllers the track uses.
    pub controls_used: usize,
    /// No clip is longer than this, so most of them can be skipped.
    pub longest_clip: Ticks,
    pub cross_margin: i64,
}

pub(crate) fn cross_margin(clips: &[PlanClip]) -> i64 {
    clips
        .iter()
        .flat_map(|c| [c.fade_in, c.fade_out])
        .filter(|f| f.crossing())
        .map(|f| i64::from(f.frames.div_ceil(2)))
        .max()
        .unwrap_or(0)
}

impl Facts {
    fn of(track: &PlanTrack) -> Self {
        let mut used = [false; CONTROLS];
        for (control, _) in track.controls.iter().filter_map(|c| control_of(c.kind)) {
            used[control] = true;
        }
        let lengths = track.clips.iter().map(|clip| clip.end - clip.start);
        Self {
            controls_used: used.iter().filter(|used| **used).count(),
            cross_margin: cross_margin(&track.clips),
            longest_clip: lengths.max().unwrap_or(0),
        }
    }
}

impl Compiled {
    pub fn new(mut plan: Plan, sample_rate: f64) -> Box<Self> {
        plan.tracks.truncate(MAX_TRACKS);
        for track in &mut plan.tracks {
            if !track.prints.is_empty() {
                track.prints.retain(|p| (1..=MAX_SLOTS).contains(&p.before));
                track.prints.sort_by_key(|p| p.before);
                track.prints.dedup_by_key(|p| p.before);
                track.prints.retain(|p| !p.clips.is_empty());
            }
        }
        let mut places: Vec<_> = (plan.tracks.iter().enumerate())
            .map(|(place, track)| (track.key, place))
            .collect();
        places.sort_unstable();
        places.dedup_by_key(|(key, _)| *key);
        let facts = plan.tracks.iter().map(Facts::of).collect();
        let graph = Graph::new(&plan.tracks, &places);
        let timeline = Timeline::new(&plan.tracks);
        let mut states: Vec<_> = plan
            .tracks
            .iter()
            .zip(&graph.nodes)
            .map(|(track, node)| TrackState::new(track, node.has_input, sample_rate))
            .collect();
        for (from, node) in graph.nodes.iter().enumerate() {
            for &(to, slot) in &node.detectors {
                if slot == 0 {
                    states[to].pair_delay = Some((from, crate::renderer::mixer::DelayLine::new()));
                }
            }
        }
        Box::new(Self {
            graph,
            timeline,
            states,
            plan,
            places,
            facts,
        })
    }

    pub fn place_of(&self, key: TrackKey) -> Option<usize> {
        let found = self.places.binary_search_by_key(&key, |(key, _)| *key).ok();
        found.map(|i| self.places[i].1)
    }

    pub fn keys(&self) -> impl Iterator<Item = TrackKey> {
        self.places.iter().map(|(key, _)| *key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_struck_twice_at_once_becomes_one_note() {
        let note = |start, end, key, velocity| PlanNote {
            start,
            end,
            key,
            velocity,
        };
        let notes = PlanNote::sorted([
            note(200, 250, 60, 0.5),
            note(0, 100, 60, 1.0),
            note(0, 300, 60, 0.5),
            note(0, 10, 59, 1.0),
            note(5, 5, 60, 1.0),
            note(5, 9, 128, 1.0),
        ]);
        let expected = [
            note(0, 10, 59, 1.0),
            note(0, 300, 60, 1.0),
            note(200, 250, 60, 0.5),
        ];
        assert_eq!(*notes, expected);
    }
}
