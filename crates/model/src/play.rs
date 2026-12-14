//! What is heard when: the notes and the audio of a track, with regions, loops
//! and overlaps worked out.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use crate::{
    Clip, ClipId, ControlKind, FileHash, FlexMap, FlexMode, Project, SAMPLE_RATE, SourceId, Ticks,
    TrackId, TrackKind,
};

/// A note in time of the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayNote {
    pub start: Ticks,
    pub end: Ticks,
    pub key: u8,
    pub velocity: u8,
}

/// A controller event in time of the project.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayControl {
    pub tick: Ticks,
    pub kind: ControlKind,
    pub amount: f32,
}

/// What an instrument has to play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Performance {
    /// Sorted by start and key. No key is struck again before it is released.
    pub notes: Vec<PlayNote>,
    /// Sorted by time. They include what a region needs when it starts in the
    /// middle of its source, and pedals going up at the end of a region.
    pub controls: Vec<PlayControl>,
}

/// A stretch of a file on an audio track. Those of one track never overlap.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSpan {
    /// The clip, or the first one if several split ones play on without a seam.
    pub clip: ClipId,
    pub file: FileHash,
    /// On the timeline.
    pub start: Ticks,
    pub end: Ticks,
    /// In the file, counted at [`SAMPLE_RATE`]. With `flex`: in what it makes of
    /// the file, which is as long.
    pub first_frame: u64,
    pub frames: u64,
    pub gain_db: f64,
    /// Zero where the span begins or ends because of another clip.
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
    /// How much faster than recorded it must be played so that it fits the
    /// tempo, without a change of pitch. 1 for clips that do not follow it.
    pub speed: f64,
    /// How its flex markers bend it, before it is played faster. `None` if they
    /// do not.
    pub flex: Option<(FlexMode, FlexMap)>,
}

/// More repeats than anybody hears, so that a tiny loop cannot fill the memory.
const MOST_PASSES: usize = 100_000;

impl Clip {
    /// Where it sounds: the clip itself and the repeats of its loop. The last
    /// one may be cut off.
    pub fn passes(&self) -> impl Iterator<Item = (Ticks, Ticks)> + use<> {
        let (length, until) = (self.length, self.repeats_until);
        std::iter::successors(Some(self.start), move |start| Some(start + length))
            .take_while(move |start| *start < until)
            .take(MOST_PASSES)
            .map(move |start| (start, (start + length).min(until)))
    }
}

/// A part of a source, on the timeline.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Window {
    source: SourceId,
    /// Where beat zero of the source lies.
    zero: Ticks,
    from: Ticks,
    to: Ticks,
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
        let clips = self.clips_on(track).filter(|clip| {
            !clip.muted && clip.kind == TrackKind::Instrument && clip.sound_from == sound_from
        });
        self.performance_of(clips)
    }

    /// Other tracks whose instruments regions on `track` use.
    pub fn borrowed_instruments(&self, track: TrackId) -> Vec<TrackId> {
        let clips = self.clips_on(track).map(|clip| clip.sound_from);
        let others: BTreeSet<_> = clips.filter(|from| *from != track).collect();
        others.into_iter().collect()
    }

    /// What an instrument plays for these regions together.
    pub fn performance_of<'a>(&self, clips: impl IntoIterator<Item = &'a Clip>) -> Performance {
        let mut windows: Vec<_> = (clips.into_iter())
            .flat_map(|clip| {
                let (source, start) = (clip.source, clip.source_start);
                clip.passes().map(move |(from, to)| Window {
                    source,
                    zero: from - start,
                    from,
                    to,
                })
            })
            .collect();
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

        let mut performance = Performance::default();
        let mut releases = Vec::new();
        for window in windows {
            self.play_notes(window, &mut performance.notes);
            self.play_controls(window, &mut performance.controls, &mut releases);
        }
        performance.notes = one_per_key(performance.notes);
        // The pedal of one region goes up before that of the next goes down.
        releases.append(&mut performance.controls);
        releases.sort_by_key(|control| control.tick);
        performance.controls = releases;
        performance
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
                    start,
                    end,
                    key: note.key,
                    velocity: note.velocity,
                });
            }
        }
    }

    fn play_controls(
        &self,
        window: Window,
        played: &mut Vec<PlayControl>,
        releases: &mut Vec<PlayControl>,
    ) {
        let Some(events) = self.events.get(&window.source) else {
            return;
        };
        let play = |tick, kind, amount| PlayControl { tick, kind, amount };
        let controls = events.controls.as_slice();
        let first = controls.partition_point(|c| window.zero + c.tick < window.from);
        let end = controls.partition_point(|c| window.zero + c.tick < window.to);
        let mut last = BTreeMap::new();
        for control in &controls[..first] {
            last.insert(control.kind, control.amount);
        }
        played.extend((last.iter()).map(|(kind, amount)| play(window.from, *kind, *amount)));
        for control in &controls[first..end] {
            last.insert(control.kind, control.amount);
            played.push(play(
                window.zero + control.tick,
                control.kind,
                control.amount,
            ));
        }
        let held = (last.into_iter()).filter(|(kind, amount)| kind.is_held() && *amount != 0.0);
        releases.extend(held.map(|(kind, _)| play(window.to, kind, 0.0)));
    }

    /// What an audio track plays. Only one region sounds at a time: the one that
    /// starts last, as in Logic Pro. Muted regions are left out.
    pub fn audio_spans(&self, track: TrackId) -> Vec<AudioSpan> {
        let mut passes: Vec<_> = (self.clips_on(track))
            .filter(|clip| !clip.muted && clip.kind == TrackKind::Audio)
            .flat_map(|clip| clip.passes().map(move |pass| (pass, clip)))
            .collect();
        passes.sort_by_key(|(pass, clip)| (*pass, clip.id));

        let mut spans: Vec<AudioSpan> = Vec::new();
        // Sounding now, the one on top first.
        let mut active = BinaryHeap::new();
        let mut upcoming = passes.iter().enumerate().peekable();
        let mut now = 0;
        loop {
            while let Some((index, ((from, _), clip))) =
                upcoming.next_if(|(_, ((from, _), _))| active.is_empty() || *from <= now)
            {
                now = now.max(*from);
                active.push((clip.height(), Reverse(index)));
            }
            let Some((.., Reverse(top))) = active.peek() else {
                return spans;
            };
            let ((from, to), clip) = passes[*top];
            if to <= now {
                active.pop();
                continue;
            }
            let until = upcoming
                .peek()
                .map_or(to, |(_, ((next, _), _))| to.min(*next));
            if until > now {
                let span = self.audio_span(clip, (from, to), (now, until));
                match (spans.last_mut(), span) {
                    (Some(last), Some(span)) if last.continues_with(&span) => last.extend(&span),
                    (_, span) => spans.extend(span),
                }
            }
            now = until;
        }
    }

    /// The part of one pass of a clip between two times.
    fn audio_span(
        &self,
        clip: &Clip,
        pass: (Ticks, Ticks),
        (start, end): (Ticks, Ticks),
    ) -> Option<AudioSpan> {
        let recording = self.recording(clip.source)?;
        let per_tick = recording.bpm.samples_per_tick(SAMPLE_RATE);
        let frame = |tick: Ticks| {
            // A whole pass has a known right edge. Converting its rounded
            // timeline length back to the file can miss that edge by frames.
            let source_tick = if tick == pass.0 + clip.length {
                clip.source_end as f64
            } else {
                clip.source_start as f64 + (tick - pass.0) as f64 / clip.ratio
            };
            let frame = recording.beat_zero as f64 + source_tick * per_tick;
            (frame.round().max(0.0) as u64).min(recording.frames)
        };
        let first_frame = frame(start);
        let fade = |is_edge, ms| if is_edge { ms } else { 0.0 };
        let speed = match clip.follow_tempo {
            true => self.bpm().get() / recording.bpm.get(),
            false => 1.0,
        };
        let track = self.track(clip.track)?;
        Some(AudioSpan {
            clip: clip.id,
            file: recording.file,
            start,
            end,
            first_frame,
            frames: frame(end) - first_frame,
            gain_db: clip.gain_db,
            fade_in_ms: fade(start == pass.0, clip.fade_in_ms),
            fade_out_ms: fade(end == pass.0 + clip.length, clip.fade_out_ms),
            speed,
            flex: track.bend(&self.flex(clip.source), speed),
        })
    }
}

impl AudioSpan {
    /// Whether `next` is the same sound going on, so that no seam may be heard.
    fn continues_with(&self, next: &Self) -> bool {
        let end = self.first_frame + self.frames;
        self.file == next.file
            && self.end == next.start
            // The rounding allowance must not swallow a one-frame repeat.
            && (end == next.first_frame
                || (next.first_frame > self.first_frame && end.abs_diff(next.first_frame) == 1))
            && (self.gain_db, self.speed) == (next.gain_db, next.speed)
            && self.flex == next.flex
            && (self.fade_out_ms, next.fade_in_ms) == (0.0, 0.0)
    }

    fn extend(&mut self, next: &Self) {
        self.end = next.end;
        self.frames = next.first_frame + next.frames - self.first_frame;
        self.fade_out_ms = next.fade_out_ms;
    }
}

impl ControlKind {
    /// Whether it would go on sounding after its region if nobody let go.
    fn is_held(self) -> bool {
        match self {
            Self::PitchBend | Self::Pressure => true,
            // Modulation wheel and pedals.
            Self::Controller(number) => number == 1 || (64..=69).contains(&number),
        }
    }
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
                before.end = before.end.max(note.end);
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
