//! Buses, sends and automation: where the sound of a track goes, and what moves by
//! itself.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::table::Record;
use crate::value::Birth;
use crate::{
    Automated, ChangeId, Clip, ControlKind, Curve, Document, Field, MIN_VOLUME_DB, ObjectId,
    PointId, Project, SendId, SlotId, Tap, Ticks, Track, TrackId, TrackKind, Value,
};

impl ObjectId {
    /// SHA-256 of the two little-endian ids, truncated to the size of an id.
    pub fn membership(group: ObjectId, track: TrackId) -> Self {
        use sha2::{Digest, Sha256};
        let digest = Sha256::new()
            .chain_update(group.raw().to_le_bytes())
            .chain_update(track.raw().to_le_bytes())
            .finalize();
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        Self::from_raw(u128::from_le_bytes(bytes))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: ObjectId,
    pub name: String,
    /// 0xRRGGBB, as for a track.
    pub colour: u32,
    switches: BTreeMap<Field, bool>,
}

impl Group {
    pub fn links(&self, setting: Field) -> bool {
        self.switches.get(&setting).copied().unwrap_or({
            matches!(
                setting,
                Field::GROUP_VOLUME | Field::GROUP_MUTE | Field::GROUP_REGION_SELECTION
            )
        })
    }

    pub(crate) fn read(id: ObjectId, record: &Record) -> Self {
        let switches = record
            .entries()
            .filter_map(|(field, entry)| match entry.value {
                Value::Flag(on) => Some((field, on)),
                _ => None,
            })
            .collect();
        Self {
            id,
            name: record.text(Field::NAME).to_owned(),
            colour: record.colour().unwrap_or_default(),
            switches,
        }
    }
}

impl Project {
    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.main_output.1.groups.values()
    }

    pub fn group(&self, id: ObjectId) -> Option<&Group> {
        self.main_output.1.groups.get(&id)
    }

    pub fn groups_of(&self, track: TrackId) -> impl Iterator<Item = &Group> {
        self.groups().filter(move |g| {
            self.main_output.1.memberships.contains(&(g.id, track)) && self.track(track).is_some()
        })
    }

    pub fn group_members(&self, id: ObjectId) -> impl Iterator<Item = TrackId> + '_ {
        self.main_output
            .1
            .memberships
            .range((id, TrackId::from_raw(0))..=(id, TrackId::from_raw(u128::MAX)))
            .filter_map(move |&(_, track)| {
                (self.main_output.1.groups.contains_key(&id) && self.track(track).is_some())
                    .then_some(track)
            })
    }

    /// Direct memberships only. A shared member must not relay the gesture into
    /// a second group that the strip under the pointer does not belong to.
    pub fn linked_tracks(&self, track: TrackId, setting: Field) -> BTreeSet<TrackId> {
        self.groups_of(track)
            .filter(|g| g.links(setting))
            .flat_map(|g| self.group_members(g.id))
            .chain([track])
            .collect()
    }
}

/// A copy of the signal of a track that goes into a bus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BusSend {
    pub id: SendId,
    pub track: TrackId,
    pub to: TrackId,
    /// [`MIN_VOLUME_DB`] is silence.
    pub level_db: f64,
    pub tap: Tap,
    pub bypassed: bool,
    pub(crate) created: ChangeId,
    /// When its bus was chosen. Undo and redo do not count as that.
    connected: ChangeId,
}

/// A point on a curve of automation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub id: PointId,
    /// On the timeline.
    pub tick: Ticks,
    /// See [`Automated`] for what it means.
    pub value: f64,
}

/// The points of one curve, sorted by time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Points {
    pub list: Arc<Vec<Point>>,
    pub curve: Curve,
}

/// Mixer-wide state survives removal of every individual strip.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Groups {
    pub groups: BTreeMap<ObjectId, Group>,
    pub gesture: Option<GroupGesture>,
    pub memberships: BTreeSet<(ObjectId, TrackId)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupGesture {
    pub active: bool,
    pub selection: BTreeSet<TrackId>,
    /// While applying a selection, only use the first set of hits per pass.
    pub done: BTreeSet<crate::ClipId>,
}

/// The main output and the shared group index.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MainOutput(pub Track, pub Groups);

impl Default for MainOutput {
    fn default() -> Self {
        Self(crate::refresh::main_output(None), Groups::default())
    }
}

impl Project {
    /// Tracks with clips, then the buses, then the main output: the order in the
    /// mixer.
    pub fn strips_in_order(&self) -> Vec<&Track> {
        let mut strips: Vec<_> = self.tracks.values().collect();
        strips.sort_by_key(|t| (t.kind == TrackKind::Bus, t.order, t.id));
        strips.push(&self.main_output.0);
        strips
    }

    pub fn buses(&self) -> Vec<&Track> {
        let mut strips = self.strips_in_order();
        strips.retain(|track| track.kind == TrackKind::Bus);
        strips
    }

    /// The sends of a track that go somewhere, in the order in which they were
    /// added.
    pub fn sends(&self, track: TrackId) -> &[BusSend] {
        self.routes.get(&track).map_or(&[], Vec::as_slice)
    }

    pub fn send(&self, id: SendId) -> Option<&BusSend> {
        let sends = self.sends(self.sends.get(&id)?.track);
        sends.iter().find(|send| send.id == id)
    }

    pub fn output_buses(&self, track: TrackId) -> impl Iterator<Item = (u8, TrackId)> + '_ {
        self.tracks.values().filter_map(move |t| {
            let (from, pair) = t.input?;
            (from == track).then_some((pair, t.id))
        })
    }

    /// Bit zero is implicit. The remaining bits name the connected buses.
    pub fn output_mask(&self, track: TrackId) -> u16 {
        self.output_buses(track)
            .fold(0, |mask, (i, _)| mask | (1 << i))
    }

    /// Whether the sound of `from` arrives at `to`, through any number of buses.
    pub fn reaches(&self, from: TrackId, to: TrackId) -> bool {
        self.path(from, to, false)
    }

    /// Side chains impose an order without carrying sound to the mix.
    pub fn would_cycle(&self, from: TrackId, to: TrackId) -> bool {
        self.path(to, from, true)
    }

    fn path(&self, from: TrackId, to: TrackId, detectors: bool) -> bool {
        let mut seen = BTreeSet::new();
        let mut ahead = vec![from];
        while let Some(track) = ahead.pop() {
            if track == to {
                return true;
            }
            if seen.insert(track) {
                ahead.extend(self.track(track).and_then(|track| track.output));
                ahead.extend(self.output_buses(track).map(|(_, id)| id));
                if detectors {
                    ahead.extend(
                        self.slots
                            .values()
                            .filter(|s| s.side_chain == Some(track))
                            .map(|s| s.track),
                    );
                }
                ahead.extend(self.sends(track).iter().map(|send| send.to));
            }
        }
        false
    }

    /// Everything needed to run a strip, even when its output isn't heard.
    pub fn upstream(&self, roots: impl IntoIterator<Item = TrackId>) -> BTreeSet<TrackId> {
        let mut needed = BTreeSet::new();
        let mut pending: Vec<_> = roots.into_iter().collect();
        while let Some(id) = pending.pop() {
            if !needed.insert(id) {
                continue;
            }
            pending.extend(
                self.slots(id)
                    .iter()
                    .filter(|s| !s.bypassed)
                    .filter_map(|s| s.side_chain),
            );
            pending.extend(self.track(id).and_then(|t| t.input).map(|(id, _)| id));
            if self.track(id).is_some_and(|t| !t.kind.has_clips()) {
                pending.extend(
                    self.tracks
                        .values()
                        .filter(|t| {
                            t.output == Some(id)
                                || self.sends(t.id).iter().any(|s| s.to == id && !s.bypassed)
                        })
                        .map(|t| t.id),
                );
            }
        }
        needed
    }

    fn lanes(&self, slot: SlotId) -> Option<&BTreeMap<Automated, Points>> {
        let found = self.slot(slot)?;
        found.device.vst3()?;
        let track = found.track;
        if self.track(track)?.kind == TrackKind::Instrument {
            self.region_points.get(&track)
        } else {
            Some(&self.points)
        }
    }

    fn lane(&self, of: Automated) -> Option<&Points> {
        match of {
            Automated::Tempo => self.points.get(&of),
            Automated::Parameter(slot, _) => self.lanes(slot)?.get(&of),
            Automated::Knob(slot, _) => {
                self.slot(slot)?.device.built_in()?;
                self.points.get(&of)
            }
            _ => {
                self.track_of(of).and_then(|track| self.track(track))?;
                self.points.get(&of)
            }
        }
    }

    pub(crate) fn parameter_region(&self, track: TrackId, tick: Ticks) -> Option<&Clip> {
        self.clips_on(track)
            .filter(|c| {
                !c.muted && c.pinned.is_none() && (c.start..c.repeats_until).contains(&tick)
            })
            .max_by_key(|c| c.height())
    }

    /// Where a new curve begins that somebody asks for at `tick`: with the song, or
    /// with the region there if its points are in regions.
    pub fn curve_start(&self, of: Automated, tick: Ticks) -> Ticks {
        let track = self.track_of(of).and_then(|id| self.track(id));
        match (of, track) {
            (Automated::Parameter(..), Some(track)) if track.kind == TrackKind::Instrument => {
                let region = self.parameter_region(track.id, tick);
                region.map_or(tick, |clip| clip.start.max(clip.to_timeline(0)))
            }
            _ => 0,
        }
    }

    /// Where a latched ride must stop. Write starts only on existing lanes,
    /// even if a previous region still holds its last value.
    pub fn automation_end(&self, of: Automated, tick: Ticks, existing_only: bool) -> Option<Ticks> {
        let track = self.track(self.track_of(of)?)?;
        if track.ignores_automation || (existing_only && self.curve(of).is_none()) {
            return None;
        }
        if let Automated::Parameter(slot, parameter) = of
            && track.kind == TrackKind::Instrument
        {
            let clip = self.parameter_region(track.id, tick)?;
            if existing_only {
                let (device, nth) = self.parameter_device(slot)?;
                let kind = ControlKind::Parameter {
                    device,
                    nth,
                    parameter,
                };
                if clip.sound_from != track.id
                    || !self.controls(clip.source).iter().any(|c| c.kind == kind)
                {
                    return None;
                }
            }
            return Some(clip.repeats_until);
        }
        Some(crate::MAX_TIME)
    }

    /// Editable points in timeline order. An instrument lane shows the first
    /// pass of each region. Aliases share the event id. Copies share the list.
    pub fn points(&self, of: Automated) -> Arc<Vec<Point>> {
        let points = self.lane(of);
        points.map(|points| points.list.clone()).unwrap_or_default()
    }

    /// The played course including loops and slopes across trimmed edges.
    /// A region can have a curve with no points in its visible window.
    pub fn curve(&self, of: Automated) -> Option<&Curve> {
        self.lane(of).map(|points| &points.curve)
    }

    /// The same, if it is heard: not while the track ignores its automation.
    pub fn heard_curve(&self, of: Automated) -> Option<&Curve> {
        if of == Automated::Tempo {
            return self.curve(of);
        }
        let track = self.track(self.track_of(of)?)?;
        self.curve(of).filter(|_| !track.ignores_automation)
    }

    /// The track to which a curve belongs.
    pub fn track_of(&self, of: Automated) -> Option<TrackId> {
        match of {
            Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => {
                Some(track)
            }
            Automated::Tempo => None,
            Automated::Level(send) => self.sends.get(&send).map(|send| send.track),
            Automated::Knob(slot, _) | Automated::Parameter(slot, _) => {
                self.slots.get(&slot).map(|slot| slot.track)
            }
        }
    }

    /// Everything on a track that has a curve.
    pub fn automated(&self, track: TrackId) -> Vec<Automated> {
        let strip = [Automated::Volume, Automated::Pan, Automated::Mute].map(|of| of(track));
        let levels = self.sends(track).iter();
        let levels = levels.map(|send| Automated::Level(send.id));
        let has_points = |of: &Automated| self.points.contains_key(of);
        let mut all: Vec<_> = strip.into_iter().chain(levels).filter(has_points).collect();
        for slot in self.slots(track) {
            all.extend(self.automated_knobs(slot.id));
        }
        all
    }

    pub(crate) fn automated_knobs(&self, slot: SlotId) -> impl Iterator<Item = Automated> {
        let knobs = Automated::Knob(slot, 0)..=Automated::Knob(slot, u16::MAX);
        let parameters = Automated::Parameter(slot, 0)..=Automated::Parameter(slot, u32::MAX);
        let lanes = self
            .lanes(slot)
            .into_iter()
            .flat_map(move |map| map.range(parameters.clone()));
        let built_in = self
            .slot(slot)
            .is_some_and(|s| s.device.built_in().is_some());
        self.points
            .range(knobs)
            .filter(move |_| built_in)
            .chain(lanes)
            .map(|(of, _)| *of)
    }

    /// Where a fader or switch stands without automation. `None` for the knobs of
    /// effects, which `moss-effects` knows, and for what is not there.
    pub fn fixed_value(&self, of: Automated) -> Option<f64> {
        match of {
            Automated::Tempo => Some(self.bpm.get()),
            Automated::Volume(track) => Some(self.track(track)?.volume_db),
            Automated::Pan(track) => Some(self.track(track)?.pan),
            Automated::Mute(track) => Some(f64::from(self.track(track)?.muted)),
            Automated::Level(send) => Some(self.sends.get(&send)?.level_db),
            Automated::Knob(..) | Automated::Parameter(..) => None,
        }
    }

    /// Works out where everything goes. Returns the tracks for which that is
    /// different now.
    ///
    /// What points to something that is not a bus, or is deleted, goes to the main
    /// output, and a send is not heard. If two people have each made a half of a
    /// circle, the connection that was made later counts as not made.
    pub(crate) fn refresh_routes(&mut self) -> BTreeSet<TrackId> {
        enum Way {
            Output,
            Send(BusSend),
            Detector(SlotId),
            Pair(u8),
        }
        let is_bus = |id: &TrackId| {
            let track = self.tracks.get(id);
            track.is_some_and(|track| track.kind == TrackKind::Bus)
        };
        let outputs = self.tracks.values().filter_map(|track| {
            let (since, to) = track.wanted_output?;
            Some((since, track.id.0, track.id, to, Way::Output))
        });
        let sends = self.sends.values().map(|send| {
            let way = Way::Send(*send);
            (send.connected, send.id.0, send.track, send.to, way)
        });
        let mut ways: Vec<_> = (outputs.chain(sends))
            .filter(|(_, _, from, to, _)| is_bus(to) && self.tracks.contains_key(from))
            .collect();
        ways.extend(self.slots.values().filter_map(|slot| {
            let (since, from) = slot.wanted_side_chain?;
            (self.tracks.contains_key(&from)
                && self.track(slot.track).is_some()
                && !slot.device.is_instrument())
            .then_some((since, slot.id.0, from, slot.track, Way::Detector(slot.id)))
        }));
        ways.extend(self.tracks.values().filter_map(|bus| {
            let (since, from, slot, pair) = bus.wanted_input?;
            let instrument = self.instrument(from)?;
            (self.tracks.contains_key(&from)
                && instrument.id == slot
                && usize::from(pair) < instrument.output_names.len())
            .then_some((since, bus.id.0, from, bus.id, Way::Pair(pair)))
        }));
        let mut taken = BTreeSet::new();
        let mut inputs = BTreeMap::new();
        let mut detectors = BTreeMap::new();
        ways.sort_by_key(|(since, id, ..)| (*since, *id));

        let mut onward: BTreeMap<TrackId, Vec<TrackId>> = BTreeMap::new();
        let mut outputs = BTreeMap::new();
        let mut routes: BTreeMap<TrackId, Vec<BusSend>> = BTreeMap::new();
        for (_, _, from, to, way) in ways {
            // Offline edits may compete for the last send. A send that cannot
            // play must not close a circle and silence a different route.
            if matches!(way, Way::Send(_))
                && routes
                    .get(&from)
                    .is_some_and(|s| s.len() >= crate::MAX_SENDS)
            {
                continue;
            }
            if leads_to(&onward, to, from) {
                continue;
            }
            if let Way::Pair(i) = way
                && !taken.insert((from, i))
            {
                continue;
            }
            onward.entry(from).or_default().push(to);
            match way {
                Way::Pair(i) => {
                    inputs.insert(to, (from, i));
                }
                Way::Detector(id) => {
                    detectors.insert(id, from);
                }
                Way::Output => drop(outputs.insert(from, to)),
                Way::Send(send) => routes.entry(from).or_default().push(send),
            }
        }
        let mut changed = BTreeSet::new();
        for sends in routes.values_mut() {
            sends.sort_by_key(|send| (send.created, send.id));
        }
        for track in self.tracks.values_mut() {
            let input = inputs.get(&track.id).copied();
            if track.input != input {
                changed.insert(track.id);
                changed.extend(track.input.map(|(id, _)| id));
                track.input = input;
            }
            let output = outputs.get(&track.id).copied().unwrap_or(TrackId::OUTPUT);
            let output = (!track.no_output).then_some(output);
            if std::mem::replace(&mut track.output, output) != output
                || self.routes.get(&track.id) != routes.get(&track.id)
            {
                changed.insert(track.id);
            }
        }
        for slot in self.slots.values_mut() {
            let source = detectors.get(&slot.id).copied();
            if slot.side_chain != source {
                slot.side_chain = source;
                changed.insert(slot.track);
            }
        }
        for slot in self.strips.values_mut().flatten() {
            slot.side_chain = detectors.get(&slot.id).copied();
        }
        self.routes = routes;
        changed
    }

    pub(crate) fn refresh_region_points(&mut self, track: TrackId) {
        self.region_points.remove(&track);
        self.controllers.remove(&track);
        if self
            .track(track)
            .is_none_or(|t| t.kind != TrackKind::Instrument)
            || !self.slots(track).iter().any(|s| s.device.vst3().is_some())
        {
            return;
        }
        let clips = || {
            self.clips_on(track)
                .filter(|c| !c.muted && c.sound_from == track)
        };
        // The lanes of a pinned region go on: they also move effects behind its file,
        // and the next region begins where they end. Its notes and controllers never
        // get to the instrument.
        let controllers = self.persistent_controllers(clips().filter(|c| c.pinned.is_none()));
        let mut visible = BTreeMap::<_, Vec<_>>::new();
        for clip in clips() {
            for c in self.controls(clip.source).iter() {
                if matches!(c.kind, ControlKind::Parameter { .. })
                    && (clip.source_start..clip.source_end).contains(&c.tick)
                {
                    visible.entry(c.kind).or_default().push(Point {
                        id: PointId(c.id.0),
                        tick: clip.to_timeline(c.tick),
                        value: c.amount.into(),
                    });
                }
            }
        }
        let mut lanes = BTreeMap::new();
        for (kind, curve) in self.parameters_of(clips()) {
            let ControlKind::Parameter {
                device,
                nth,
                parameter,
            } = kind
            else {
                continue;
            };
            let Some(slot) = self.parameter_slot(track, device, nth) else {
                continue;
            };
            // A trimmed window can have a slope without a single visible point.
            let mut list = visible.remove(&kind).unwrap_or_default();
            list.sort_by_key(|p| (p.tick, p.id));
            lanes.insert(
                Automated::Parameter(slot, parameter),
                Points {
                    list: Arc::new(list),
                    curve,
                },
            );
        }
        if !controllers.is_empty() {
            self.controllers.insert(track, controllers);
        }
        if !lanes.is_empty() {
            self.region_points.insert(track, lanes);
        }
    }

    pub(crate) fn refresh_points(
        &mut self,
        of: Automated,
        mut ids: Vec<PointId>,
        document: &Document,
    ) {
        ids.sort_unstable();
        ids.dedup();
        let old = self.points.remove(&of);
        let mut list = old.map(|points| points.list).unwrap_or_default();
        let points = Arc::make_mut(&mut list);
        points.retain(|point| ids.binary_search(&point.id).is_err());
        points.extend(ids.iter().filter_map(|id| point(*id, of, document)));
        points.sort_by_key(|point| (point.tick, point.id));
        let curve = points.iter().map(|point| (point.tick, point.value));
        if let Some(curve) = Curve::new(of.motion(), curve) {
            self.points.insert(of, Points { list, curve });
        }
    }
}

fn leads_to(onward: &BTreeMap<TrackId, Vec<TrackId>>, from: TrackId, to: TrackId) -> bool {
    let mut seen = BTreeSet::new();
    let mut ahead = vec![from];
    while let Some(track) = ahead.pop() {
        if track == to {
            return true;
        }
        if seen.insert(track) {
            ahead.extend(onward.get(&track).into_iter().flatten());
        }
    }
    false
}

pub(crate) fn send(
    id: SendId,
    track: TrackId,
    born_to: TrackId,
    record: &Record,
) -> Option<BusSend> {
    if record.is_deleted() {
        return None;
    }
    let chosen = record.entry(Field::SEND_TO);
    let (to, connected) = match chosen.map(|entry| (&entry.value, entry.origin)) {
        Some((Value::Object(to), since)) => (TrackId(*to), since),
        _ => (born_to, record.created()),
    };
    let level = record.number(Field::LEVEL).unwrap_or(MIN_VOLUME_DB);
    Some(BusSend {
        id,
        track,
        to,
        level_db: Automated::Level(id).limit(level),
        tap: Tap::from_number(record.integer(Field::TAP).unwrap_or(0)),
        bypassed: record.flag(Field::BYPASSED),
        created: record.created(),
        connected,
    })
}

pub(crate) fn point(id: PointId, of: Automated, document: &Document) -> Option<Point> {
    let record = document.record(id.0)?;
    let Birth::Point {
        tick,
        value,
        of: lane,
    } = record.birth()?
    else {
        return None;
    };
    if record.is_deleted() || *lane != of {
        return None;
    }
    let value = record.number(Field::AMOUNT).unwrap_or(*value);
    let tick = record.integer(Field::START).unwrap_or(*tick);
    Some(Point {
        id,
        tick: tick.clamp(0, crate::MAX_TIME),
        value: of.limit(if value.is_finite() { value } else { 0.0 }),
    })
}

/// The object that a curve belongs to.
impl From<Automated> for ObjectId {
    fn from(of: Automated) -> Self {
        match of {
            Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => track.0,
            Automated::Tempo => ObjectId::PROJECT,
            Automated::Level(send) => send.0,
            Automated::Knob(slot, _) | Automated::Parameter(slot, _) => slot.0,
        }
    }
}
