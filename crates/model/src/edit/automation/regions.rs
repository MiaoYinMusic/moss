//! A parameter lane on an instrument track edits the same events as the piano roll.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::{finite, passed_points};
use crate::value::Birth;
use crate::{
    Clip, Control, ControlId, ControlKind, Curve, EditError, Editor, MAX_TIME, NewControl,
    PersonId, Point, PointId, SlotId, SourceId, Ticks, TrackId, TrackKind,
};

#[derive(Clone, Copy)]
pub(super) struct RegionLane {
    track: TrackId,
    pub kind: ControlKind,
}

fn no_region() -> EditError {
    EditError::Impossible("there is no region here. Add a MIDI region or choose a time inside one")
}

impl RegionLane {
    pub fn of(editor: &Editor, slot: SlotId, parameter: u32) -> Result<Option<Self>, EditError> {
        let found = editor.find_slot(slot)?;
        if found.device.vst3().is_none() {
            return Err(EditError::WrongKind(
                "choose a knob of this built-in effect. Parameters belong to VST3 plug-ins",
            ));
        }
        let track = found.track;
        if editor.find_track(track)?.kind != TrackKind::Instrument {
            return Ok(None);
        }
        let (device, nth) = editor
            .project
            .parameter_device(slot)
            .ok_or(EditError::NoSuchSlot(slot))?;
        Ok(Some(Self {
            track,
            kind: ControlKind::Parameter {
                device,
                nth,
                parameter,
            },
        }))
    }

    pub fn sources(self, editor: &Editor) -> BTreeSet<SourceId> {
        editor
            .project
            .clips_on(self.track)
            .filter(|c| {
                c.sound_from == self.track
                    && editor
                        .project
                        .controls(c.source)
                        .iter()
                        .any(|c| c.kind == self.kind)
            })
            .map(|c| c.source)
            .collect()
    }

    fn at(self, editor: &Editor, tick: Ticks) -> Result<(&Clip, Ticks), EditError> {
        let clip = editor
            .project
            .parameter_region(self.track, tick)
            .ok_or_else(no_region)?;
        editor.check_notes(clip.source)?;
        let time = clip.source_start + (tick - clip.start) % clip.length;
        if clip.sound_from != self.track || time < 0 {
            return Err(no_region());
        }
        Ok((clip, time))
    }

    pub fn write_stopped(
        self,
        editor: &mut Editor,
        tick: Ticks,
        value: f64,
    ) -> Result<(), EditError> {
        let (clip, time) = match self.at(editor, tick) {
            Ok(place) => place,
            Err(EditError::Impossible(_)) => return Ok(()),
            Err(error) => return Err(error),
        };
        let source = clip.source;
        let controls = editor.project.controls(source);
        let mut lane = controls.iter().filter(|c| c.kind == self.kind).peekable();
        if lane.peek().is_none() {
            return Ok(());
        }
        if let Some(old) = lane.rfind(|c| c.tick == time) {
            let amount = finite(value)?.clamp(0.0, 1.0) as f32;
            editor.change_controls(source, &[Control { amount, ..*old }], "Write Automation")
        } else {
            self.add(editor, tick, value).map(drop)
        }
    }

    pub fn add(self, editor: &mut Editor, tick: Ticks, value: f64) -> Result<PointId, EditError> {
        let (clip, tick) = self.at(editor, tick)?;
        let source = clip.source;
        let amount = finite(value)?.clamp(0.0, 1.0) as f32;
        let id = editor.put_control(
            source,
            &NewControl {
                tick,
                kind: self.kind,
                amount,
            },
        )?;
        Ok(PointId(id.0))
    }

    // An alias can show one id several times. Use the occurrence nearest the
    // destination and change each event only once.
    fn original<'a>(self, editor: &'a Editor, point: &Point) -> Option<(&'a Clip, Ticks)> {
        let Birth::Control { source, kind, .. } = editor.birth(point.id.0)? else {
            return None;
        };
        if *kind != self.kind {
            return None;
        }
        let old = crate::refresh::control(ControlId(point.id.0), &editor.document)?;
        editor
            .project
            .clips_on(self.track)
            .filter(|c| {
                !c.muted
                    && c.sound_from == self.track
                    && c.source == *source
                    && (c.source_start..c.source_end).contains(&old.tick)
            })
            .min_by_key(|c| c.to_timeline(old.tick).abs_diff(point.tick))
            .map(|clip| (clip, old.tick))
    }

    fn drag(self, editor: &Editor, points: &[Point]) -> BTreeMap<SourceId, Vec<Point>> {
        let mut grouped = BTreeMap::<_, Vec<_>>::new();
        let mut seen = BTreeSet::new();
        for point in points {
            if !seen.insert(point.id) {
                continue;
            }
            let Some((clip, _)) = self.original(editor, point) else {
                continue;
            };
            let tick = point.tick.clamp(clip.start, clip.repeats_until - 1);
            let tick = (clip.source_start + (tick - clip.start) % clip.length).max(0);
            grouped
                .entry(clip.source)
                .or_default()
                .push(Point { tick, ..*point });
        }
        grouped
    }

    pub fn passed(self, editor: &Editor, moved: &[Point]) -> BTreeSet<PointId> {
        let mut passed = BTreeSet::new();
        for (source, points) in self.drag(editor, moved) {
            let all = editor.project.controls(source);
            let list: Vec<_> = all
                .iter()
                .filter(|c| c.kind == self.kind)
                .map(|c| Point {
                    id: PointId(c.id.0),
                    tick: c.tick,
                    value: c.amount.into(),
                })
                .collect();
            passed.extend(passed_points(&list, &points));
        }
        passed
    }

    pub fn change(
        self,
        editor: &mut Editor,
        points: &[Point],
        drag: bool,
        label: &str,
    ) -> Result<(), EditError> {
        let mut grouped = BTreeMap::<_, Vec<_>>::new();
        if drag {
            grouped = self.drag(editor, points);
            let passed = self.passed(editor, points);
            self.delete(editor, &passed.into_iter().collect::<Vec<_>>())?;
        } else {
            let mut seen = BTreeSet::new();
            for point in points {
                if !seen.insert(point.id) {
                    continue;
                }
                let Some((clip, old)) = self.original(editor, point) else {
                    continue;
                };
                // A region on top must not take ownership of an existing
                // event when only its value changes.
                let (destination, tick) =
                    if clip.pinned.is_none() && clip.to_timeline(old) == point.tick {
                        (clip, old)
                    } else {
                        self.at(editor, point.tick)?
                    };
                let source = destination.source;
                if source != clip.source {
                    // A control's source is part of its birth.
                    editor.delete_controls(clip.source, &[ControlId(point.id.0)])?;
                    self.add(editor, point.tick, point.value)?;
                    continue;
                }
                grouped
                    .entry(source)
                    .or_default()
                    .push(Point { tick, ..*point });
            }
        }
        for (source, group) in grouped {
            let mut events = Vec::new();
            for p in group {
                events.push(Control {
                    id: ControlId(p.id.0),
                    tick: p.tick,
                    kind: self.kind,
                    amount: finite(p.value)?.clamp(0.0, 1.0) as f32,
                });
            }
            editor.change_controls(source, &events, label)?;
        }
        Ok(())
    }

    pub fn delete(self, editor: &mut Editor, ids: &[PointId]) -> Result<(), EditError> {
        let ids: BTreeSet<_> = ids.iter().copied().collect();
        for source in self.sources(editor) {
            let controls = editor.project.controls(source);
            let events: Vec<_> = controls
                .iter()
                .filter(|c| c.kind == self.kind && ids.contains(&PointId(c.id.0)))
                .map(|c| c.id)
                .collect();
            if !events.is_empty() {
                editor.delete_controls(source, &events)?;
            }
        }
        Ok(())
    }

    pub fn write(
        self,
        editor: &mut Editor,
        pass: super::AutomationPass,
        range: Range<Ticks>,
        new: Vec<(Ticks, f64)>,
        fixed: f64,
        release: Option<Ticks>,
    ) -> Result<Option<PersonId>, EditError> {
        let last = release.unwrap_or(range.end - 1);
        let mut locked = None;
        let windows = windows(editor, self.track, range.start..last + 1, &mut locked);
        if windows.is_empty() && release.is_none() {
            if let Some(source) = locked {
                editor.check_notes(source)?;
            }
            return Err(no_region());
        }
        let curve = Curve::new(self.kind.motion(), new);
        for window in windows {
            let points = curve.as_ref().map_or_else(Vec::new, |c| window.points(c));
            let after = range.end.min(window.end);
            let span = window.first - window.zero..after - window.zero;
            editor.write_controls_since(pass, window.source, self.kind, span, &points, fixed)?;
        }
        Ok(locked.and_then(|source| editor.notes_locked_by(source)))
    }
}

/// The intersection of one ride and one pass of a region. The two samples
/// belong to this pass. Only the return ramp can extend past the last one.
struct Window {
    source: SourceId,
    zero: Ticks,
    first: Ticks,
    last: Ticks,
    end: Ticks,
}

impl Window {
    fn points(&self, curve: &Curve) -> Vec<(Ticks, f64)> {
        let sample = |tick: Ticks| (tick - self.zero, curve.at(tick as f64));
        let mut points = vec![sample(self.first)];
        if self.last > self.first {
            let all = curve.points();
            let first = all.partition_point(|p| p.0 <= self.first);
            let last = all.partition_point(|p| p.0 < self.last);
            points.extend(all[first..last].iter().map(|p| (p.0 - self.zero, p.1)));
            points.push(sample(self.last));
        }
        points
    }
}

fn windows(
    editor: &Editor,
    track: TrackId,
    range: Range<Ticks>,
    locked: &mut Option<SourceId>,
) -> Vec<Window> {
    let mut played = Vec::new();
    let last = range.end - 1;
    for clip in editor.project().clips_on(track) {
        if clip.muted
            || clip.pinned.is_some()
            || clip.repeats_until <= range.start
            || clip.start > last
        {
            continue;
        }
        for (start, end) in clip.passes().take_while(|(start, _)| *start <= last) {
            if end > range.start {
                played.push((start, clip, end));
            }
        }
    }
    played.sort_by_key(|(start, clip, _)| (*start, clip.height()));
    let mut windows = Vec::new();
    for (i, &(start, clip, end)) in played.iter().enumerate() {
        let end = played.get(i + 1).map_or(end, |w| end.min(w.0));
        let zero = start - clip.source_start;
        let first = start.max(range.start).max(zero);
        let end = end.min(zero + MAX_TIME);
        if first >= end || first > last {
            continue;
        }
        if editor.notes_locked_by(clip.source).is_some() {
            locked.get_or_insert(clip.source);
            continue;
        }
        if clip.sound_from == track {
            windows.push(Window {
                source: clip.source,
                zero,
                first,
                last: last.min(end - 1),
                end,
            });
        }
    }
    // Thousands of short repeats need at most the last full pass and
    // the partial one that follows it for each source window.
    let mut covered = BTreeSet::new();
    windows.reverse();
    windows.retain(|w| covered.insert((w.source, w.first - w.zero, w.last - w.zero)));
    windows.reverse();
    windows
}
