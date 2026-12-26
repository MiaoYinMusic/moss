//! Track automation travelling with regions, also after their originals are gone.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use super::{Stretch, differs};
use crate::change::MixEdit;
use crate::project::mixing::Points;
use crate::{
    Automated, ClipId, ClipTarget, ControlKind, Curve, Device, EditError, Editor, MAX_TIME,
    Project, SlotId, Ticks, TrackId,
};

/// Where a control without a curve stands, as a point would say it. The model
/// does not know that of knobs and plug-ins. `None` if nobody does.
pub type Standing<'a> = dyn Fn(&Project, Automated) -> Option<f64> + 'a;

/// The parts of track automation under a selection, read before placing any region.
#[derive(Clone, Debug, Default)]
pub struct RegionAutomation {
    regions: BTreeMap<ClipId, Region>,
    lanes: Vec<Lane>,
}

#[derive(Clone, Debug)]
struct Region {
    track: TrackId,
    span: Range<Ticks>,
}

#[derive(Clone, Debug)]
struct Lane {
    track: TrackId,
    of: Automated,
    points: Points,
    control: Control,
}

/// Remember the position among like controls while the strip still exists.
#[derive(Clone, Debug)]
enum Control {
    Volume,
    Pan,
    Mute,
    Send(TrackId, usize),
    Knob(Device, usize, u16),
    Parameter(ControlKind),
}

fn like<'a>(
    p: &'a Project,
    track: TrackId,
    device: &'a Device,
) -> impl Iterator<Item = SlotId> + 'a {
    p.slots(track)
        .iter()
        .chain(p.midi_slots(track))
        .filter_map(move |s| {
            let same = match (device, &s.device) {
                (Device::BuiltIn(a), Device::BuiltIn(b)) => a.effect == b.effect,
                (Device::Instrument { number: a, .. }, Device::Instrument { number: b, .. }) => {
                    a == b
                }
                _ => device == &s.device,
            };
            same.then_some(s.id)
        })
}

impl Control {
    fn read(p: &Project, track: TrackId, of: Automated) -> Option<Self> {
        Some(match of {
            Automated::Volume(_) => Self::Volume,
            Automated::Pan(_) => Self::Pan,
            Automated::Mute(_) => Self::Mute,
            Automated::Level(id) => {
                let bus = p.send(id)?.to;
                let nth = p
                    .sends(track)
                    .iter()
                    .filter(|s| s.to == bus)
                    .position(|s| s.id == id)?;
                Self::Send(bus, nth)
            }
            Automated::Knob(slot, knob) => {
                let device = &p.slot(slot)?.device;
                let nth = like(p, track, device).position(|id| id == slot)?;
                Self::Knob(device.clone(), nth, knob)
            }
            Automated::Parameter(slot, id) => Self::Parameter(p.parameter_kind(slot, id)?),
            Automated::Tempo => return None,
        })
    }

    /// The same control on this track, or the one like `was` on another.
    fn on(&self, p: &Project, track: TrackId, was: Automated) -> Option<Automated> {
        // Only a send can be pointed elsewhere and keep its id.
        let is_same = match (self, was) {
            (Self::Send(bus, _), Automated::Level(id)) => p.send(id).is_some_and(|s| s.to == *bus),
            _ => true,
        };
        if is_same && p.track_of(was) == Some(track) {
            return Some(was);
        }
        Some(match *self {
            Self::Volume => Automated::Volume(track),
            Self::Pan => Automated::Pan(track),
            Self::Mute => Automated::Mute(track),
            Self::Send(bus, nth) => {
                let send = p.sends(track).iter().filter(|s| s.to == bus).nth(nth)?;
                Automated::Level(send.id)
            }
            Self::Knob(ref device, nth, knob) => {
                Automated::Knob(like(p, track, device).nth(nth)?, knob)
            }
            Self::Parameter(kind) => {
                let (slot, id) = p.resolve_parameter(track, kind)?;
                Automated::Parameter(slot, id)
            }
        })
    }
}

fn under(points: &Points, span: &Range<Ticks>) -> bool {
    let i = points.list.partition_point(|p| p.tick < span.start);
    points.list.get(i).is_some_and(|p| p.tick < span.end)
        || differs(
            points.curve.at(span.start as f64),
            points.curve.before(span.end),
        )
}

impl Project {
    pub fn region_automation(&self, clips: &[ClipId]) -> RegionAutomation {
        let mut saved = RegionAutomation::default();
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        for c in clips.iter().filter_map(|&id| self.clip(id)) {
            let span = c.start..c.repeats_until;
            tracks.entry(c.track).or_default().push(span.clone());
            saved.regions.insert(
                c.id,
                Region {
                    track: c.track,
                    span,
                },
            );
        }
        for (track, spans) in tracks {
            for of in self.automated(track) {
                // Instrument parameters live in the regions themselves.
                let Some(points) = self.points.get(&of) else {
                    continue;
                };
                if spans.iter().any(|span| under(points, span))
                    && let Some(control) = Control::read(self, track, of)
                {
                    saved.lanes.push(Lane {
                        track,
                        of,
                        points: points.clone(),
                        control,
                    });
                }
            }
        }
        saved
    }
}

struct Place {
    old: Range<Ticks>,
    target: Option<(TrackId, Range<Ticks>)>,
    order: usize,
}

#[derive(Default)]
struct Plan {
    lanes: BTreeMap<Automated, Course>,
    skipped: Vec<Automated>,
}

impl RegionAutomation {
    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty()
    }

    /// Whether something would change if it went along to these places, so
    /// that there is something to ask. For Cut there are none. The ids in the
    /// targets are the originals. A loop that ends earlier there is not
    /// foreseen: at worst one question too many.
    pub fn goes_along(
        &self,
        editor: &Editor,
        targets: &[ClipTarget],
        leaves: bool,
        standing: &Standing,
    ) -> bool {
        let placed: Vec<_> = targets.iter().map(|&t| (t, MAX_TIME)).collect();
        let plan = self.plan(editor, &placed, leaves, standing);
        !plan.lanes.is_empty()
    }

    /// By the track that they come from, in the order in which they are put down.
    fn places(
        &self,
        placed: &[(ClipTarget, Ticks)],
        leaves: bool,
    ) -> BTreeMap<TrackId, Vec<Place>> {
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        if leaves && placed.is_empty() {
            for r in self.regions.values() {
                tracks.entry(r.track).or_default().push(Place {
                    old: r.span.clone(),
                    target: None,
                    order: 0,
                });
            }
        }
        for (order, &(t, end)) in placed.iter().enumerate() {
            let Some(r) = self.regions.get(&t.clip) else {
                continue;
            };
            if leaves && t.track == r.track && t.start == r.span.start {
                continue;
            }
            let end = end.min(t.start.saturating_add(r.span.end - r.span.start));
            if t.start < 0 || end <= t.start {
                continue;
            }
            tracks.entry(r.track).or_default().push(Place {
                old: r.span.clone(),
                target: Some((t.track, t.start..end)),
                order,
            });
        }
        tracks
    }

    fn plan(
        &self,
        editor: &Editor,
        placed: &[(ClipTarget, Ticks)],
        leaves: bool,
        standing: &Standing,
    ) -> Plan {
        let tracks = self.places(placed, leaves);
        let mut plan = Plan::default();
        for lane in &self.lanes {
            let Some(places) = tracks.get(&lane.track) else {
                continue;
            };
            if !places.iter().any(|p| under(&lane.points, &p.old)) {
                continue;
            }
            if leaves && !matches!(editor.check_automated(lane.of), Ok(None)) {
                plan.skipped.push(lane.of);
                continue;
            }
            let mut skipped = false;
            for place in places {
                if let Some((track, span)) = &place.target {
                    let Some((of, course)) = plan.destination(editor, lane, *track, standing)
                    else {
                        skipped = true;
                        continue;
                    };
                    let by = span.start - place.old.start;
                    let stretch = Stretch {
                        lane: lane.points.clone(),
                        from: place.old.start,
                        to: span.end - by,
                        by,
                        copy: !leaves || of != lane.of,
                    };
                    course.moved.push((place.order, stretch));
                }
                if leaves {
                    plan.lanes
                        .entry(lane.of)
                        .or_insert_with(|| Course::new(lane.points.clone()))
                        .empty
                        .push(place.old.clone());
                }
            }
            if skipped {
                plan.skipped.push(lane.of);
            }
        }
        for course in plan.lanes.values_mut() {
            course.finish();
        }
        if plan.lanes.values().all(|course| course.put.is_empty()) {
            plan.lanes.clear();
        }
        plan
    }
}

impl Plan {
    fn destination(
        &mut self,
        editor: &Editor,
        lane: &Lane,
        track: TrackId,
        standing: &Standing,
    ) -> Option<(Automated, &mut Course)> {
        let p = editor.project();
        let of = lane.control.on(p, track, lane.of)?;
        if !matches!(editor.check_automated(of), Ok(None)) {
            return None;
        }
        let course = match self.lanes.entry(of) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Course::new(current(p, of, standing)?)),
        };
        Some((of, course))
    }
}

fn current(p: &Project, of: Automated, standing: &Standing) -> Option<Points> {
    if let Some(lane) = p.points.get(&of) {
        return Some(lane.clone());
    }
    let value = p.fixed_value(of).or_else(|| standing(p, of))?;
    value.is_finite().then(|| {
        line(
            of.motion(),
            (0, of.limit(value)),
            (MAX_TIME, of.limit(value)),
        )
    })
}

fn line(motion: crate::Motion, a: (Ticks, f64), b: (Ticks, f64)) -> Points {
    Points {
        list: Default::default(),
        curve: Curve::new(motion, [a, b]).unwrap(),
    }
}

impl Editor {
    /// Empty the old places if `leaves`, then lay down the courses in order.
    /// Each pair is the saved region and the region now in place. For Cut
    /// pass no pairs. Return the original lanes that could not go along.
    pub fn carry_automation(
        &mut self,
        saved: &RegionAutomation,
        placed: &[(ClipId, ClipId)],
        leaves: bool,
        standing: &Standing,
    ) -> Result<Vec<Automated>, EditError> {
        self.group("Move Automation", |e| {
            e.settle();
            let mut targets = Vec::new();
            for &(clip, id) in placed {
                let c = e.project.clip(id).ok_or(EditError::NoSuchClip(id))?;
                let target = ClipTarget {
                    clip,
                    track: c.track,
                    start: c.start,
                };
                targets.push((target, c.repeats_until));
            }
            let plan = saved.plan(e, &targets, leaves, standing);
            let mut rides = Vec::new();
            for (of, mut course) in plan.lanes {
                if !course.put.is_empty() {
                    course.fill_gaps();
                    e.write_stretches(of, &course.put)?;
                    e.require_one_change(
                        "This is too much automation to move at once. Choose fewer regions.",
                    );
                }
                rides.extend(course.rides.into_iter().map(|span| MixEdit::Ride(of, span)));
            }
            e.note_mixes(&rides);
            Ok(plan.skipped)
        })
    }
}

/// What becomes of one lane.
struct Course {
    old: Points,
    empty: Vec<Range<Ticks>>,
    /// With the place in the order of the targets.
    moved: Vec<(usize, Stretch)>,
    /// Only the writer needs the unchanged stretches.
    put: Vec<Stretch>,
    rides: Vec<Range<Ticks>>,
}

impl Course {
    fn new(old: Points) -> Self {
        Self {
            old,
            empty: Vec::new(),
            moved: Vec::new(),
            put: Vec::new(),
            rides: Vec::new(),
        }
    }

    fn finish(&mut self) {
        let mut layers = self.bridges();
        let bridges = layers.len();
        self.moved.sort_by_key(|(order, _)| *order);
        layers.extend(self.moved.drain(..).map(|(_, s)| s));
        self.overlay(&layers, bridges);
    }

    fn bridges(&mut self) -> Vec<Stretch> {
        let mut layers = Vec::new();
        self.empty.sort_by_key(|r| r.start);
        let mut holes = Vec::new();
        for span in self.empty.drain(..) {
            unite(&mut holes, span);
        }
        let old = &self.old.curve;
        for span in holes {
            let right = old.at(span.end as f64);
            let left = if span.start == 0 {
                right
            } else {
                old.before(span.start)
            };
            layers.push(Stretch {
                lane: line(old.motion(), (span.start, left), (span.end, right)),
                from: span.start,
                to: span.end,
                by: 0,
                copy: true,
            });
        }
        layers
    }

    fn overlay(&mut self, layers: &[Stretch], bridges: usize) {
        let old = &self.old.curve;
        // At each edge the last placement still playing wins. A shorter
        // repeat can uncover part of an earlier one again.
        let mut edges = Vec::new();
        for (i, s) in layers.iter().enumerate() {
            edges.push((s.from + s.by, i, true));
            edges.push((s.to + s.by, i, false));
        }
        edges.sort_unstable();
        let mut playing = BTreeSet::<usize>::new();
        let mut at = 0;
        for (tick, i, start) in edges {
            if at < tick
                && let Some(&top) = playing.last()
            {
                let s = &layers[top];
                let changed = changes(old, s, at..tick);
                // Two moves compete for the same source even on a straight line.
                if changed || playing.first().is_some_and(|&i| i < bridges) {
                    unite(&mut self.rides, at..tick);
                }
                if changed {
                    self.put.push(Stretch {
                        from: at - s.by,
                        to: tick - s.by,
                        ..s.clone()
                    });
                }
            }
            if start {
                playing.insert(i);
            } else {
                playing.remove(&i);
            }
            at = tick;
        }
    }

    fn fill_gaps(&mut self) {
        let mut at = 0;
        let mut all = Vec::new();
        for s in std::mem::take(&mut self.put) {
            if at < s.from + s.by {
                all.push(self.stays(at, s.from + s.by));
            }
            at = s.to + s.by;
            // Overlapping neighbours with the same translation are one cut.
            if let Some(last) = all.last_mut()
                && last.to == s.from
                && last.by == s.by
                && last.copy == s.copy
                && Arc::ptr_eq(&last.lane.list, &s.lane.list)
            {
                last.to = s.to;
            } else {
                all.push(s);
            }
        }
        all.push(self.stays(at, MAX_TIME + 1));
        self.put = all;
    }

    fn stays(&self, from: Ticks, to: Ticks) -> Stretch {
        Stretch {
            lane: self.old.clone(),
            from,
            to,
            by: 0,
            copy: false,
        }
    }
}

fn unite(spans: &mut Vec<Range<Ticks>>, span: Range<Ticks>) {
    if let Some(last) = spans.last_mut()
        && last.end >= span.start
    {
        last.end = last.end.max(span.end);
    } else {
        spans.push(span);
    }
}

/// Between two successive points of either course both travel in one line in the same
/// scale. If its ends and its middle are the same, all of it is. Compare both sides of
/// every jump inside the span.
fn changes(old: &Curve, s: &Stretch, span: Range<Ticks>) -> bool {
    let new = &s.lane.curve;
    let after = |t: f64| differs(old.at(t), new.at(t - s.by as f64));
    let before = |t| differs(old.before(t), new.before(t - s.by));
    let mut ticks = vec![span.start, span.end];
    for (curve, by) in [(old, 0), (new, s.by)] {
        let points = curve.points();
        let start = points.partition_point(|p| p.0 + by <= span.start);
        let inside = points[start..].iter().map(|p| p.0 + by);
        ticks.extend(inside.take_while(|tick| *tick < span.end));
    }
    ticks.sort_unstable();
    ticks.windows(2).any(|line| {
        let middle = (line[0] + line[1]) as f64 / 2.0;
        after(line[0] as f64) || after(middle) || before(line[1])
    })
}
