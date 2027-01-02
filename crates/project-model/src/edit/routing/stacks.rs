//! Create, move and flatten track stacks.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Automated, Bend, Clip, ClipId, ClipTarget, Curve, EditError, Editor, Field, Loop,
    MAX_VOLUME_DB, MIN_VOLUME_DB, Motion, PersonId, SourceId, StackKind, Ticks, TrackId, TrackKind,
    Value,
};

impl Editor {
    pub(in crate::edit) fn place_in(&mut self, track: TrackId, stack: Option<TrackId>) {
        self.put(
            track,
            Field::STACK,
            stack.map_or(Value::Unset, |p| Value::Object(p.0)),
        );
    }

    // A cut edge must not spring back when the user separates the stacks.
    fn detach_cut_parent(&mut self, id: TrackId) {
        let outer = self.project.ancestors(id).last().unwrap_or(id);
        if let Some(parent) = self
            .document
            .record(outer.0)
            .and_then(|r| r.object(Field::STACK))
            && self.project.ancestors(TrackId(parent)).any(|p| p == outer)
        {
            self.place_in(outer, None);
        }
    }

    fn reparent(&mut self, id: TrackId, stack: Option<TrackId>) -> Result<(), EditError> {
        if self.find_track(id)?.stack != stack {
            self.detach_cut_parent(id);
            let into_bus = stack.is_some_and(|p| {
                self.project
                    .track(p)
                    .is_some_and(|t| t.kind == TrackKind::Bus)
            });
            let old_home = self.project.home(id);
            // Older stack edits could store the home explicitly. Leave other
            // choices alone, except on a strip dropped straight into a bus.
            for strip in self.project.controlled_strips(id) {
                if (strip == id && into_bus)
                    || self
                        .find_track(strip)?
                        .wanted_output
                        .is_some_and(|(_, to)| to == old_home)
                {
                    self.put(strip, Field::OUTPUT, Value::Unset);
                }
            }
        }
        self.place_in(id, stack);
        Ok(())
    }

    fn roots(&self, ids: &[TrackId]) -> Result<Vec<TrackId>, EditError> {
        for &id in ids {
            if self.find_track(id)?.kind == TrackKind::Output {
                return Err(EditError::WrongKind("leave Stereo Out outside the stack"));
            }
        }
        Ok(self.project.track_roots(ids))
    }

    /// What a new stack is called if nobody gives it a name.
    pub fn automatic_stack_name(&self, kind: StackKind) -> String {
        match kind {
            StackKind::Folder => self.automatic_name(TrackKind::Folder),
            // As a main track it is more than a bus.
            StackKind::Summing => self.unused_name("Sum"),
        }
    }

    pub fn create_track_stack(
        &mut self,
        tracks: &[TrackId],
        kind: StackKind,
        name: &str,
    ) -> Result<TrackId, EditError> {
        self.group("Create Track Stack", |e| {
            let roots = e.roots(tracks)?;
            let &first = roots
                .first()
                .ok_or(EditError::Impossible("select tracks to put in a stack"))?;
            let parent = e.find_track(first)?.stack;
            let name = match name.trim() {
                "" => e.automatic_stack_name(kind),
                name => name.to_owned(),
            };
            let track = match kind {
                StackKind::Folder => TrackKind::Folder,
                StackKind::Summing => TrackKind::Bus,
            };
            let id = e.add_track(track, &name, None)?;
            e.place_in(id, parent);
            e.order_tracks(&[id], parent, Some(first));
            for &track in &roots {
                e.reparent(track, Some(id))?;
            }
            e.order_tracks(&roots, Some(id), None);
            Ok(id)
        })
    }

    /// A drop specifies both the parent and the sibling immediately below it.
    pub fn move_tracks_to(
        &mut self,
        tracks: &[TrackId],
        stack: Option<TrackId>,
        below: Option<TrackId>,
    ) -> Result<(), EditError> {
        let label = crate::edit::title(tracks.len(), "Move Track", "Move {n} Tracks");
        self.group(&label, |e| {
            let mut roots = e.roots(tracks)?;
            roots.sort_by_key(|id| tracks.iter().position(|t| t == id));
            if let Some(parent) = stack {
                if !matches!(
                    e.find_track(parent)?.kind,
                    TrackKind::Bus | TrackKind::Folder
                ) {
                    return Err(EditError::WrongKind("drop into a folder or a bus"));
                }
                if roots.contains(&parent)
                    || e.project.ancestors(parent).any(|id| roots.contains(&id))
                {
                    return Err(EditError::Impossible(
                        "move the stack outside its own subtracks",
                    ));
                }
            }
            if let Some(id) = below
                && e.find_track(id)?.stack != stack
            {
                return Err(EditError::Impossible(
                    "choose a position in the destination stack",
                ));
            }
            for &id in &roots {
                e.reparent(id, stack)?;
            }
            e.order_tracks(&roots, stack, below);
            Ok(())
        })
    }

    pub fn convert_folder_stack(&mut self, folder: TrackId) -> Result<TrackId, EditError> {
        self.group("Convert Folder Stack to Summing Stack", |e| {
            if e.find_track(folder)?.kind != TrackKind::Folder {
                return Err(EditError::WrongKind("choose a folder stack to convert"));
            }
            let old = e.find_track(folder)?.clone();
            let children = e.project.subtracks(folder).to_vec();
            let groups: Vec<_> = e.project.groups_of(folder).map(|g| g.id).collect();
            // A bus fader has no control over its inputs' sends. In
            // that case move the remote controls down as in Flatten.
            let strips = e.project.controlled_strips(folder);
            let split = strips.iter().any(|&id| !e.project.sends(id).is_empty());
            let bus = e.add_track(TrackKind::Bus, &old.name, None)?;
            e.detach_cut_parent(folder);
            if split {
                e.copy_values(
                    folder.0,
                    bus.0,
                    &[Field::BIRTH, Field::STACK, Field::VOLUME, Field::MUTED],
                );
                for id in strips {
                    e.merge_faders(folder, id)?;
                }
            } else {
                e.copy_values(folder.0, bus.0, &[Field::BIRTH, Field::STACK]);
                for of in [Automated::Volume, Automated::Mute] {
                    e.copy_points(of(folder), of(bus))?;
                }
            }
            e.place_in(bus, old.stack);
            for child in children {
                // A send-only return must not acquire a dry output.
                if split && e.find_track(child)?.output != Some(e.project.home(child)) {
                    e.place_in(child, Some(bus));
                } else {
                    e.reparent(child, Some(bus))?;
                }
            }
            e.put(folder, Field::DELETED, true);
            e.settle();
            for group in groups {
                e.set_group_membership(group, &[bus], true)?;
            }
            Ok(bus)
        })
    }

    /// Returns the promoted tracks. Keep a used or processed summing bus intact.
    pub fn flatten_track_stack(&mut self, id: TrackId) -> Result<Vec<TrackId>, EditError> {
        self.group("Flatten Track Stack", |e| {
            let track = e.find_track(id)?.clone();
            let children = e.project.subtracks(id).to_vec();
            let remove = match e.project.stack_kind(id) {
                Some(StackKind::Folder) => {
                    for child in e.project.controlled_strips(id) {
                        e.merge_faders(id, child)?;
                    }
                    true
                }
                Some(StackKind::Summing) => {
                    e.hand_down(id)?;
                    let home = e.project.home(id);
                    let members: BTreeSet<_> = e.project.descendants(id).collect();
                    let mut clean = track.volume_db == 0.
                        && track.pan == 0.
                        && !track.muted
                        && track.output == Some(home)
                        && track.input.is_none()
                        && e.project.slots(id).is_empty()
                        && e.project.sends(id).is_empty()
                        && e.project.automated(id).is_empty();
                    for t in e.project.strips_in_order() {
                        if t.output == Some(id) {
                            clean &= members.contains(&t.id);
                        }
                        clean &= !e.project.sends(t.id).iter().any(|s| s.to == id)
                            && !e
                                .project
                                .slots(t.id)
                                .iter()
                                .any(|s| s.side_chain == Some(id));
                    }
                    for source in members {
                        let t = e.find_track(source)?;
                        if !clean && t.output == Some(id) {
                            // The retained bus no longer encloses this source.
                            e.put(source, Field::OUTPUT, Value::Object(id.0));
                        } else if clean && t.wanted_output.is_some_and(|(_, to)| to == id) {
                            // A missing destination may come back on undo.
                            // Only clear an explicit choice of this bus.
                            e.put(source, Field::OUTPUT, Value::Unset);
                        }
                    }
                    clean
                }
                None => return Err(EditError::WrongKind("choose a track stack to flatten")),
            };
            e.detach_cut_parent(id);
            for &child in &children {
                e.place_in(child, track.stack);
            }
            e.order_tracks(&children, track.stack, Some(id));
            if remove {
                e.put(id, Field::DELETED, true);
            } else {
                e.put(id, Field::SHOWN, true);
            }
            Ok(children)
        })
    }

    /// Gives the regions on a main track to whatever plays them one level down, which can be
    /// another main track. The tracks of one owner share their notes. The original notes go to
    /// tracks where everybody can edit them, or else to mine: a note that somebody adds to them
    /// at the same time is still heard there.
    fn hand_down(&mut self, main: TrackId) -> Result<(), EditError> {
        let placed = self.project.placed_on(main).iter();
        let regions: Vec<_> = placed
            .filter_map(|place| self.project.clip(place.id).cloned())
            .collect();
        if regions.is_empty() {
            return Ok(());
        }
        let mut owners = BTreeMap::<_, Vec<_>>::new();
        for &child in self.project.subtracks(main) {
            for strip in self.project.controlled_strips(child) {
                let is_player = self.find_track(strip)?.kind == TrackKind::Instrument;
                if is_player || self.project.players(strip).next().is_some() {
                    let owner = self.project.instrument(strip).and_then(|slot| slot.owner);
                    owners.entry(owner).or_default().push(strip);
                }
            }
        }
        let heir = [None, Some(self.me)]
            .into_iter()
            .find(|owner| owners.contains_key(owner));
        if owners.is_empty() {
            let name = self.find_track(main)?.name.clone();
            return Err(EditError::NoStackPlayer(name));
        }

        let ends = self.loops_with_new_neighbours(&regions, owners.values().flatten());
        self.loop_each("Loop Region", &ends)?;
        for (owner, strips) in owners {
            // Without the main track, an instrument with an owner can lock the notes again.
            let locked = self.played_by_others(&regions, owner);
            let (mut aliases, mut copies) = (Vec::new(), Vec::new());
            for track in strips {
                let other_parts = self.sources_besides(main, track);
                for clip in &regions {
                    let is_heir = heir == Some(owner) && !locked.contains(&clip.id);
                    let to = match is_heir || other_parts.contains(&clip.source) {
                        true => &mut aliases,
                        false => &mut copies,
                    };
                    to.push(ClipTarget {
                        clip: clip.id,
                        track,
                        start: clip.start,
                    });
                }
            }
            self.copy_clips(&aliases, true)?;
            self.copy_clips(&copies, false)?;
        }
        let ids: Vec<_> = regions.iter().map(|clip| clip.id).collect();
        self.delete_clips(&ids)
    }

    /// The present ends of all loops that go on until the next region and would find another one
    /// once `regions`, in time order, also lie on these tracks.
    fn loops_with_new_neighbours<'a>(
        &self,
        regions: &[Clip],
        tracks: impl Iterator<Item = &'a TrackId>,
    ) -> Vec<(ClipId, Loop)> {
        let below = tracks.flat_map(|&track| self.project.placed_on(track));
        let below = below.filter_map(|place| self.project.clip(place.id));
        let below = below.filter(|clip| {
            let next = regions.partition_point(|region| region.start <= clip.start);
            let next = regions.get(next);
            clip.looped == Loop::UntilNext
                && clip.repeats_until > clip.end()
                && next.is_some_and(|region| region.start < clip.repeats_until)
        });
        let own = regions.iter().filter(|clip| clip.looped == Loop::UntilNext);
        own.chain(below)
            .map(|clip| (clip.id, Loop::Until(clip.repeats_until)))
            .collect()
    }

    /// The notes that the instruments of a track play from other regions than those of this main
    /// track. One can be the other half of a split region, and only the same notes sound on from
    /// half to half. A region that borrows its instrument is no such half.
    fn sources_besides(&self, main: TrackId, track: TrackId) -> BTreeSet<SourceId> {
        let players = std::iter::once(track).chain(self.project.players(track));
        let played = players.flat_map(|id| self.project.played_on(id));
        let played = played.filter(|c| c.above != Some(main) && c.sound_from == c.track);
        played.map(|clip| clip.source).collect()
    }

    /// Those of the regions with notes that an instrument of somebody else, or of Moss, plays
    /// elsewhere. If this owner played them, too, one would lock the notes for the other.
    fn played_by_others(&self, regions: &[Clip], owner: Option<PersonId>) -> BTreeSet<ClipId> {
        let elsewhere = self.project.clips().filter(|clip| {
            let instrument = self.project.instrument(clip.sound_from);
            instrument.is_some_and(|slot| slot.owner != owner)
        });
        let theirs: BTreeSet<_> = elsewhere.map(|clip| clip.source).collect();
        regions
            .iter()
            .filter(|clip| { self.project.sources_of(clip) }.any(|s| theirs.contains(&s)))
            .map(|clip| clip.id)
            .collect()
    }

    fn merge_faders(&mut self, folder: TrackId, id: TrackId) -> Result<(), EditError> {
        let a = self.find_track(folder)?.clone();
        let b = self.find_track(id)?.clone();
        let combine = |x: f64, y: f64| {
            if x <= MIN_VOLUME_DB || y <= MIN_VOLUME_DB {
                Ok(MIN_VOLUME_DB)
            } else if x + y > MAX_VOLUME_DB + 1e-9 {
                Err(EditError::LowerFader(b.name.clone()))
            } else {
                Ok((x + y).clamp(MIN_VOLUME_DB, MAX_VOLUME_DB))
            }
        };
        let volume_here = !self.project.volume_downstream(b.output, folder);
        let fixed = if !volume_here {
            b.volume_db
        } else if [folder, id]
            .iter()
            .any(|&t| self.project.heard_curve(Automated::Volume(t)).is_some())
        {
            // Only the curve is heard. Limit the fallback for when it is removed.
            combine(a.volume_db, b.volume_db).unwrap_or(MAX_VOLUME_DB)
        } else {
            combine(a.volume_db, b.volume_db)?
        };
        for of in [Automated::Volume, Automated::Mute] {
            let volume = matches!(of(id), Automated::Volume(_));
            if volume && !volume_here {
                continue;
            }
            let remote = self.project.heard_curve(of(folder));
            let own = self.project.curve(of(id));
            if remote.is_none()
                && (own.is_none() || (volume && a.volume_db == 0.) || (!volume && !a.muted))
            {
                continue;
            }
            if b.ignores_automation && remote.is_some() {
                return Err(EditError::Impossible(
                    "turn on subtrack automation before flattening an automated folder",
                ));
            }
            let ticks: BTreeSet<_> = remote
                .into_iter()
                .chain(own)
                .flat_map(|c| c.points().iter().map(|p| p.0))
                .collect();
            let together = |x, y| {
                if volume {
                    combine(x, y)
                } else {
                    Ok(f64::from(
                        remote.map_or(a.muted, |_| x >= 0.5) || own.map_or(b.muted, |_| y >= 0.5),
                    ))
                }
            };
            let at = |tick: Ticks| {
                together(
                    remote.map_or(a.volume_db, |c| c.at(tick as f64)),
                    own.map_or(b.volume_db, |c| c.at(tick as f64)),
                )
            };
            // Where only one of the two moves, its line stays one that people can bend.
            let bend = |from: Ticks, to: Ticks| {
                let moves = |curve: &&Curve| curve.at(from as f64) != curve.before(to);
                let mut moving = remote.into_iter().chain(own).filter(moves);
                match (moving.next(), moving.next()) {
                    (Some(curve), None) => curve.bend_at(from, to),
                    _ => Bend::STRAIGHT,
                }
            };
            let mut merged = Vec::new();
            for tick in ticks {
                let value = if volume {
                    let last_at = |curve: &Curve| {
                        let points = curve.points();
                        let after = points.partition_point(|p| p.0 <= tick);
                        match points[..after].last() {
                            Some(&(at, value, _)) if at == tick => value,
                            _ => curve.at(tick as f64),
                        }
                    };
                    let value = together(
                        remote.map_or(a.volume_db, last_at),
                        own.map_or(b.volume_db, last_at),
                    )?;
                    let before = together(
                        remote.map_or(a.volume_db, |c| c.before(tick)),
                        own.map_or(b.volume_db, |c| c.before(tick)),
                    )?;
                    refine(&mut merged, (tick, before), &at, &bend)?;
                    if before != value {
                        merged.push((tick, before, Bend::STRAIGHT));
                    }
                    value
                } else {
                    at(tick)?
                };
                merged.push((tick, value, Bend::STRAIGHT));
            }
            self.drop_points(of(id), |_| true);
            for (tick, value, bend) in merged {
                self.put_line(of(id), tick, value, bend)?;
            }
        }
        self.put(id, Field::VOLUME, fixed);
        self.put(id, Field::MUTED, a.muted || b.muted);
        Ok(())
    }
}

// Below -20 dB, straight fader travel isn't straight in decibels. Subdivide
// where the line from the last point would audibly deviate from the two faders.
fn refine(
    points: &mut Vec<(Ticks, f64, Bend)>,
    (end, y): (Ticks, f64),
    at: &impl Fn(Ticks) -> Result<f64, EditError>,
    bend: &impl Fn(Ticks, Ticks) -> Bend,
) -> Result<(), EditError> {
    let Some(last) = points.last_mut() else {
        return Ok(());
    };
    last.2 = bend(last.0, end);
    let (start, x, bent) = *last;
    if end - start <= 1 {
        return Ok(());
    }
    let length = (end - start) as f64;
    // On its way, because a bent line can go most of it in a moment.
    for way in [0.5, 0.25, 0.75] {
        let tick = start + (length * bent.time(way)) as Ticks;
        let tick = tick.clamp(start + 1, end - 1);
        let db = at(tick)?;
        let share = (tick - start) as f64 / length;
        let line = Motion::Fader.between(x, y, bent.way(share));
        if (line - db).abs() > 0.01 {
            refine(points, (tick, db), at, bend)?;
            points.push((tick, db, Bend::STRAIGHT));
            return refine(points, (end, y), at, bend);
        }
    }
    Ok(())
}
