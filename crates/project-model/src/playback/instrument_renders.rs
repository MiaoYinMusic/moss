//! Which rendered file stands for which notes, and who has to render.
//!
//! The channel strip of a track is cut into segments: neighbouring plug-ins of
//! one owner. Only the first segment is dealt with here, the instrument and the
//! effects right behind it with the same owner. `track_renders.rs` has the later ones.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    Automated, Clip, ControlKind, Device, FileHash, MidiEffect, PersonId, PlayNote, Project,
    RenderFingerprint, Slot, SlotId, SourceId, SourceKind, Ticks, TrackId, TrackKind, Version,
    VersionId,
};

/// Why a version is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Somebody has chosen it for the clip.
    Pinned,
    /// It is what the notes and the plug-ins say now.
    Exact,
    /// Only the tempo is different. Stretch it.
    OtherTempo,
    /// The whole source as it is now, but an edge of the region cuts through its
    /// notes, see [`Project::cut`]. Right up to this edge, and silent after it.
    Uncut,
    /// Made from older notes or settings; the right one is not there yet.
    Outdated,
}

impl Fit {
    /// Whether it is what the region plays now, perhaps without the release of a note
    /// that is cut. Moss 0.2.3 makes no file with that.
    pub fn is_right(self) -> bool {
        matches!(self, Self::Exact | Self::Pinned | Self::Uncut)
    }
}

/// A part of a source, in its ticks.
pub type SourcePart = (Ticks, Ticks);

/// A source that has to be rendered through the first plug-ins of a track.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderJob {
    /// Where it was found, so that what is near the playhead comes first. It can move
    /// meanwhile.
    pub start: Ticks,
    /// Only this part of the source, see [`Project::cut`].
    pub cut: Option<SourcePart>,
    /// Processed in song time, then shifted into this file's source time.
    pub midi_notes: Option<Vec<PlayNote>>,
    pub tempo: crate::TempoMap,
    pub source: SourceId,
    /// The track whose plug-ins play it.
    pub sound_from: TrackId,
    /// Set if the region lies on this main track, see [`Clip::above`].
    pub above: Option<TrackId>,
    pub slots: Vec<SlotId>,
    pub recipe: RenderFingerprint,
    /// Lanes absent from this source that have already played on the instrument.
    pub initial: BTreeMap<ControlKind, f64>,
    /// Where the notes end in the source. The tail comes after it.
    pub length: Ticks,
}

impl Project {
    /// The instrument of a track and the effects behind it that belong to the
    /// same person, without those that are bypassed. Nothing if there is no
    /// instrument.
    ///
    /// Built-in effects between two of them are in it, too, unless they move by
    /// themselves. Those at the end stay live on every computer.
    pub fn first_segment(&self, track: TrackId) -> Vec<&Slot> {
        let mut slots = self.slots(track).iter();
        let instrument = match slots.next() {
            Some(slot)
                if slot.device.is_instrument() && !slot.device.has_knobs() && !slot.bypassed =>
            {
                slot
            }
            _ => return Vec::new(),
        };
        let is_still = |slot: &Slot| {
            let mut knobs = self.automated_knobs(slot.id);
            !knobs.any(|knob| self.heard_curve(knob).is_some())
        };
        let effects = slots.filter(|slot| !slot.bypassed);
        let effects = effects.take_while(|slot| {
            // Also one that an EQ does not listen to. Moss 0.2.13 ends the segment there, too, and
            // would play what is in the file once more.
            slot.side_chain.is_none()
                && match &slot.device {
                    Device::Plugin(_) => slot.owner == instrument.owner,
                    Device::BuiltIn(_) => is_still(slot),
                    Device::Unknown | Device::MidiFx(_) | Device::Instrument { .. } => false,
                }
        });
        let mut segment: Vec<_> = std::iter::once(instrument).chain(effects).collect();
        while let Some(Device::BuiltIn(_)) = segment.last().map(|slot| &slot.device) {
            segment.pop();
        }
        segment
    }

    /// The plug-ins that have to change hands together with this one. Effects
    /// right behind an instrument of the same person are rendered with it: with
    /// two owners, the others would not hear them any more. The instrument comes
    /// first. Any other effect is alone.
    pub fn taken_with(&self, slot: SlotId) -> Vec<&Slot> {
        let Some(found) = self.slot(slot) else {
            return Vec::new();
        };
        let mut slots = self.slots(found.track).iter();
        if let Some(instrument) = slots.next().filter(|slot| slot.device.is_instrument()) {
            let is_same =
                |slot: &&Slot| slot.device.plugin().is_some() && slot.owner == instrument.owner;
            let is_passed = |slot: &Slot| slot.bypassed || slot.device.built_in().is_some();
            let effects = slots.take_while(|slot| is_passed(slot) || is_same(slot));
            let together: Vec<_> = std::iter::once(instrument)
                .chain(effects.filter(is_same))
                .collect();
            // MIDI effects have no owner field. Their lock belongs to the
            // instrument, so taking just the effect would change nothing.
            if found.device.midi_effect().is_some() || together.iter().any(|it| it.id == slot) {
                return together;
            }
        }
        vec![found]
    }

    /// Everything that decides how the notes of `source` sound through the first
    /// segment of `sound_from`, as a hash. `None` without an instrument.
    ///
    /// Uses the earliest placement. For a particular placement use [`Self::recipe_for`].
    /// It reads all notes, so do not ask in every frame.
    pub fn recipe(&self, source: SourceId, sound_from: TrackId) -> Option<RenderFingerprint> {
        let start = self
            .all_played()
            .filter(|c| c.source == source && c.sound_from == sound_from)
            .min_by_key(|c| (c.start, c.id));
        if let Some(clip) = start {
            return self.recipe_for(clip);
        }
        self.recipe_at(source, (sound_from, false), 0, 0, None, None)
            .map(|(recipe, _)| recipe)
    }

    /// The part of its source that a pass of a region plays, if it cuts through the
    /// notes. There the instrument lets go of a note at the right edge, and strikes it
    /// again at the left one. No part of the file of the whole source sounds like
    /// that, so this part gets a file of its own. So does one in which more than the
    /// notes sounds on behind the source.
    pub fn cut(&self, clip: &Clip, pass: Ticks) -> Option<SourcePart> {
        self.cut_with_notes(clip, pass, || self.midi_part(clip, pass))
    }

    fn cut_with_notes<N: AsRef<[PlayNote]>>(
        &self,
        clip: &Clip,
        pass: Ticks,
        midi_notes: impl FnOnce() -> Option<N>,
    ) -> Option<SourcePart> {
        if clip.kind != TrackKind::Instrument || clip.pinned.is_some() {
            return None;
        }
        let zero = pass - clip.source_start;
        let end = (pass + clip.length).min(clip.repeats_until) - zero;
        let is_whole = |part| self.is_whole(clip.source, part, clip.above.is_some());
        // The halves of a split region need the same file, so the first one has to know what
        // sounds in the second. To look for that one takes long on a track with many regions.
        let may_sound_on = || {
            self.has_midi_fx(clip.sound_from)
                || self.sounds_behind(clip.source, player(clip), zero, None, Ticks::MAX)
        };
        if is_whole((clip.source_start, end)) && !may_sound_on() {
            return None;
        }
        let (from, to) = self.unbroken(clip, pass);
        // Rendering starts at source zero even when the region includes a silent lead-in.
        let part = ((from - zero).max(0), to - zero);
        let is_longer = || self.source(clip.source).is_some_and(|s| s.end < part.1);
        let sounds_behind = || {
            let midi_notes = midi_notes();
            let midi_notes = midi_notes.as_ref().map(AsRef::as_ref);
            self.sounds_behind(clip.source, player(clip), zero, midi_notes, part.1)
        };
        let is_whole = is_whole(part) && !(is_longer() && sounds_behind());
        (part.0 < part.1 && !is_whole).then_some(part)
    }

    /// Whether more than a tail is heard between the end of the source and this tick of it. The
    /// file of the whole source ends with the last bar that has notes and lets go of everything
    /// there. In a longer region the pedal stays down, controllers move on, and MIDI effects go
    /// on playing.
    fn sounds_behind(
        &self,
        source: SourceId,
        (sound_from, rests): (TrackId, bool),
        zero: Ticks,
        midi_notes: Option<&[PlayNote]>,
        to: Ticks,
    ) -> bool {
        let end = self.source(source).map(|source| source.end);
        let Some(end) = end.filter(|end| *end < to) else {
            return false;
        };
        let ignored = rests || self.track(sound_from).is_some_and(|t| t.ignores_automation);
        let controls = self.controls(source);
        let behind = controls.partition_point(|c| c.tick <= end);
        let mut last = (controls.iter().enumerate().rev()).take_while(|(_, c)| c.tick >= end);
        let before = |i: usize, kind| controls[..i].iter().rfind(|b| b.kind == kind);
        is_any_held(&controls[..behind])
            || last.any(|(i, c)| match c.kind {
                // The line to it can begin before the end, and lead out of the region.
                kind if kind.is_parameter() => {
                    let moves =
                        || before(i, kind).is_some_and(|b| b.tick < to && b.amount != c.amount);
                    !ignored && c.tick > end && moves()
                }
                // Nothing is held at the end, so whatever goes up behind it is up already.
                kind if kind.is_held() => c.tick > end && c.tick < to && c.amount != 0.0,
                // The same amount again does something here: a value for the parameter that was
                // chosen before it, one more step up or down, or a reset.
                ControlKind::Controller(6 | 38 | 96..=101 | 120..) => c.tick < to,
                // Many keyboards send the same amount again and again. What an instrument does
                // before the first one is not known.
                kind => c.tick < to && before(i, kind).is_none_or(|b| b.amount != c.amount),
            })
            || midi_notes.is_some_and(|notes| notes.iter().any(|note| note.end - zero > end))
    }

    /// Where a render of the source ends, or of this part of it. That is the end of the source
    /// if nothing sounds behind it, so that recipes stay as they are.
    fn render_end(
        &self,
        source: SourceId,
        player: (TrackId, bool),
        zero: Ticks,
        midi_notes: Option<&[PlayNote]>,
        cut: Option<SourcePart>,
    ) -> Option<Ticks> {
        let end = self.source(source)?.end;
        Some(match cut {
            Some((_, to)) if self.sounds_behind(source, player, zero, midi_notes, to) => to,
            _ => end,
        })
    }

    /// Whether nothing of the source sounds before or after this part.
    fn is_whole(&self, source: SourceId, (from, to): SourcePart, rests: bool) -> bool {
        let (notes, controls) = (self.notes(source), self.controls(source));
        let is_left_whole = notes.first().is_none_or(|note| note.start >= from);
        let last = || controls.iter().rfind(|c| !rests || !c.kind.is_parameter());
        is_left_whole
            && (self.source(source).is_none_or(|s| s.end <= to)
                || (notes.iter().all(|note| note.start + note.length <= to)
                    && last().is_none_or(|control| control.tick < to)
                    && !is_any_held(&controls)))
    }

    /// Whether the file of a pass sounds on at its end, where nothing plays on.
    pub fn rings(&self, clip: &Clip, pass: Ticks, fit: Fit) -> bool {
        let end = (pass + clip.length).min(clip.repeats_until);
        matches!(fit, Fit::Exact | Fit::OtherTempo) && self.unbroken(clip, pass).1 == end
    }

    /// Includes the values left by earlier regions at this placement.
    pub fn recipe_for(&self, clip: &Clip) -> Option<RenderFingerprint> {
        self.recipe_at(
            clip.source,
            player(clip),
            clip.start,
            clip.source_start,
            self.midi_part(clip, clip.start).as_deref(),
            None,
        )
        .map(|(recipe, _)| recipe)
    }

    fn initial_values(
        &self,
        source: SourceId,
        (track, rests): (TrackId, bool),
        start: Ticks,
    ) -> BTreeMap<ControlKind, f64> {
        let mut values = BTreeMap::new();
        if let Some(lanes) = self.region_points.get(&track) {
            for &of in lanes.keys() {
                let Automated::Parameter(slot, parameter) = of else {
                    continue;
                };
                if let Some(curve) = self.heard_curve(of)
                    && curve.points()[0].0 < start
                    && let Some(kind) = self.parameter_kind(slot, parameter)
                {
                    values.insert(kind, curve.at(start as f64));
                }
            }
        }
        if let Some(lanes) = self.controllers.get(&track) {
            for (&kind, curve) in lanes {
                if curve.points()[0].0 < start {
                    values.insert(kind, curve.at(start as f64));
                }
            }
        }
        if !values.is_empty() {
            // A knob whose curve rests stays where an earlier region of the track has left it.
            let is_heard = |event: &&crate::Control| !rests || !event.kind.is_parameter();
            for event in self.controls(source).iter().filter(is_heard) {
                values.remove(&event.kind);
            }
        }
        values
    }

    fn recipe_at(
        &self,
        source: SourceId,
        (sound_from, rests): (TrackId, bool),
        start: Ticks,
        offset: Ticks,
        midi_notes: Option<&[PlayNote]>,
        cut: Option<SourcePart>,
    ) -> Option<(RenderFingerprint, BTreeMap<ControlKind, f64>)> {
        let SourceKind::Midi { signature, .. } = self.source(source)?.kind else {
            return None;
        };
        let segment = self.first_segment(sound_from);
        if segment.is_empty() {
            return None;
        }
        let initial = self.initial_values(source, (sound_from, rests), start);
        let ignored = rests || self.track(sound_from).is_some_and(|t| t.ignores_automation);
        let (notes, controls) = (self.notes(source), self.controls(source));
        // What is not heard stays out of it, so that it can change.
        let (from, to) = cut.unwrap_or((Ticks::MIN, Ticks::MAX));
        // The ids stay out of it: an independent copy can use the same file.
        let mut notes: Vec<_> = (notes.iter())
            .filter(|note| note.start < to && note.start + note.length > from)
            .map(|note| {
                let start = note.start.max(from);
                let length = (note.start + note.length).min(to) - start;
                (start, note.key, length, note.velocity)
            })
            .collect();
        notes.sort_unstable();
        let mut controls: Vec<_> = (controls.iter())
            .filter(|c| !ignored || !c.kind.is_parameter())
            .filter(|c| c.tick < to || c.kind.is_parameter())
            .map(|c| (c.tick, c.kind, c.amount.to_bits(), c.bend))
            .collect();
        // At a simultaneous parameter edit the last event wins. Keep their
        // source order (by id) without hashing the ids of independent copies.
        controls.sort_by_key(|&(tick, kind, bits, _)| {
            let order = if kind.is_parameter() { 0 } else { bits };
            (tick, kind, order)
        });
        // Bypassed instances count for addressing but are absent from the
        // render. Include the binding without changing recipes of older songs.
        let has_parameters = controls.iter().any(|(_, kind, ..)| kind.is_parameter())
            || initial.keys().any(|kind| kind.is_parameter());
        // Which of them have a bent line behind them, and how far it is bent.
        let bends: Vec<_> = (controls.iter().enumerate())
            .filter(|(_, c)| !c.3.is_straight())
            .map(|(i, c)| (i, c.3.get()))
            .collect();
        let ingredients = Ingredients {
            notes,
            controls: controls.into_iter().map(|c| (c.0, c.1, c.2)).collect(),
            signature: (signature.beats(), signature.unit()),
            plugins: (segment.iter())
                .map(|slot| match &slot.device {
                    Device::Plugin(plugin) => (plugin.class_id, slot.state),
                    Device::Unknown | Device::MidiFx(_) | Device::Instrument { .. } => {
                        unreachable!("only plug-ins have versions")
                    }
                    Device::BuiltIn(effect) => {
                        let mut id = *b"Moss effect     ";
                        id[14..].copy_from_slice(&effect.effect.to_le_bytes());
                        if let Some(number) = self.algorithm(slot) {
                            id[13] = number;
                        }
                        (id, Some(hash_of(&slot.knobs)))
                    }
                })
                .collect(),
        };
        let music = postcard::to_stdvec(&ingredients).ok()?;
        let carried = if initial.is_empty() {
            Vec::new()
        } else {
            postcard::to_stdvec(&initial).ok()?
        };
        let zero = start - offset;
        let end = self.render_end(source, (sound_from, rests), zero, midi_notes, cut)?;
        let clock = self.tempo().from(zero, zero + end);
        let outputs = self.output_mask(sound_from);
        let has_arp = midi_notes.is_some()
            && self.midi_slots(sound_from).iter().any(|slot| {
                !slot.bypassed && slot.device.midi_effect() == Some(MidiEffect::Arpeggiator)
            });
        let hash = |tempo: Option<f64>| {
            let mut hash = Sha256::new();
            // Another number if renders become better, and everything is rendered again.
            // Number 1 did not wait for the sounds of a plug-in, and could be silent.
            hash.update(b"moss recipe 2\0");
            hash.update(&music);
            for (i, slot) in segment.iter().enumerate() {
                if let Some(build) = slot.plugin_build {
                    hash.update(b"build");
                    hash.update((i as u32).to_le_bytes());
                    hash.update(build);
                }
            }
            // Leave existing recipes untouched, even when a VST3 class looks like an AU.
            let au = |slot: &&Slot| {
                matches!(
                    slot.device.plugin_key(),
                    Some(crate::PluginKey::AudioUnit(_))
                )
            };
            if segment.iter().any(au) {
                hash.update(b"Audio Units\0");
                for slot in &segment {
                    hash.update([u8::from(au(slot))]);
                }
            }
            for (index, slot) in segment.iter().enumerate() {
                if let Some(identity) = slot.device.plugin().and_then(crate::Plugin::text_identity)
                {
                    hash.update(b"plug-in\0");
                    hash.update(postcard::to_stdvec(&(index, identity)).expect("plug-in identity"));
                }
            }
            if outputs != 0 {
                hash.update(b"output pairs");
                hash.update(outputs.to_le_bytes());
            }
            // Not how the effects are set or where the region is: what they make of
            // the notes says all of it, so a copy at a similar place needs no file.
            if let Some(notes) = midi_notes {
                hash.update(b"MIDI effects\0");
                hash.update([u8::from(has_arp)]);
                for note in notes {
                    hash.update((note.start - zero).to_le_bytes());
                    hash.update((note.end - zero).to_le_bytes());
                    hash.update([note.key, note.velocity]);
                }
            }
            if let Some((from, to)) = cut {
                hash.update(b"cut");
                hash.update(from.to_le_bytes());
                hash.update(to.to_le_bytes());
            }
            if has_parameters {
                hash.update(b"region parameters");
                hash.update([0]);
                for slot in &segment {
                    let nth = self.parameter_device(slot.id).map(|(_, nth)| nth);
                    hash.update(nth.map_or(u16::MAX, u16::from).to_le_bytes());
                }
            }
            if !initial.is_empty() {
                hash.update(b"initial values");
                hash.update(&carried);
            }
            if !bends.is_empty() {
                hash.update(b"bent lines");
                hash.update(postcard::to_stdvec(&bends).expect("numbers"));
            }
            hash.update(tempo.map_or([0; 8], |bpm| bpm.to_bits().to_le_bytes()));
            if tempo.is_some() {
                clock.hash_changes(&mut hash);
            }
            hash.finalize().into()
        };
        Some((
            RenderFingerprint {
                full: hash(Some(clock.bpm_at(0.).get())),
                without_tempo: hash(None),
            },
            initial,
        ))
    }

    /// Only the first pass needs a lookup in a constant song, and the first of those
    /// that are cut in another way, as the last one of a loop can be. This also
    /// keeps the original choice of initial controller values for its loops.
    pub fn render_passes(&self, clip: &Clip) -> Vec<Ticks> {
        let passes = clip.passes().map(|(start, _)| start);
        if self.has_one_clock(clip) {
            let mut cuts = HashSet::new();
            passes
                .filter(|pass| cuts.insert(self.cut(clip, *pass)))
                .collect()
        } else {
            passes.collect()
        }
    }

    /// Whether all passes of a region sound the same, unless they are cut.
    pub fn has_one_clock(&self, clip: &Clip) -> bool {
        self.tempo.constant().is_some() && !self.has_midi_fx(clip.sound_from)
    }

    /// The version that a region of notes plays when its instrument does not run
    /// live, and how well it fits. `None` if there is none, so that nothing can
    /// be heard yet, or if the track has no instrument.
    pub fn version_for(&self, clip: &Clip) -> Option<(&Version, Fit)> {
        self.version_at(clip, clip.start)
    }

    pub fn version_at(&self, clip: &Clip, pass: Ticks) -> Option<(&Version, Fit)> {
        if let Some(version) = clip.pinned.and_then(|id| self.version(id)) {
            return Some((version, Fit::Pinned));
        }
        let midi_notes = self.midi_part(clip, pass);
        let Some(cut) = self.cut_with_notes(clip, pass, || midi_notes.as_deref()) else {
            return self.whole_version_at(clip, pass, midi_notes.as_deref());
        };
        let recipe = self.recipe_at(
            clip.source,
            player(clip),
            pass,
            clip.source_start,
            midi_notes.as_deref(),
            Some(cut),
        );
        let part = self.by_recipe(&recipe?.0);
        if let Some((_, Fit::Exact)) = part {
            return part;
        }
        let zero = pass - clip.source_start;
        let midi_notes = midi_notes.as_deref();
        let lacks_more = self.sounds_behind(clip.source, player(clip), zero, midi_notes, cut.1);
        match self.whole_version_at(clip, pass, midi_notes) {
            Some((whole, Fit::Exact)) if !lacks_more => Some((whole, Fit::Uncut)),
            whole => part.or_else(|| {
                let (version, _) = whole?;
                Some((version, Fit::Outdated))
            }),
        }
    }

    /// The version of the whole source, where [`Self::version_at`] can be a part.
    pub fn whole_version(&self, clip: &Clip, pass: Ticks) -> Option<(&Version, Fit)> {
        self.cut(clip, pass)?;
        let midi_notes = self.midi_part(clip, pass);
        self.whole_version_at(clip, pass, midi_notes.as_deref())
    }

    /// All versions that have the name of this region, also parts of its source.
    pub fn versions_played_by(&self, clip: &Clip) -> impl Iterator<Item = &Version> {
        let parts = { self.render_passes(clip).into_iter() }
            .filter_map(|pass| Some(self.version_at(clip, pass)?.0));
        self.versions_of(clip.source).chain(parts)
    }

    /// Any part of it can be played, but it does not ring on where a note is cut.
    fn whole_version_at(
        &self,
        clip: &Clip,
        pass: Ticks,
        midi_notes: Option<&[PlayNote]>,
    ) -> Option<(&Version, Fit)> {
        // Never the old notes of a source while there are right ones anywhere.
        // Each step looks at the source that the one before was copied from.
        let mut source = clip.source;
        for _ in 0..20 {
            let (recipe, _) = self.recipe_at(
                source,
                player(clip),
                pass,
                clip.source_start,
                midi_notes,
                None,
            )?;
            let is_original = source == clip.source;
            if let Some(version) = self.by_recipe(&recipe) {
                let fit = if is_original {
                    version.1
                } else {
                    Fit::Outdated
                };
                return Some((version.0, fit));
            }
            let slots: Vec<_> = self.first_segment(clip.sound_from);
            let slots: Vec<_> = slots.iter().map(|slot| slot.id).collect();
            let same_slots = self.versions_of(source).rfind(|v| v.slots == slots);
            // Several instruments play a layer. Never the file of another one of them.
            let outdated = same_slots.or_else(|| {
                let mut all = self.versions_of(source);
                all.rfind(|v| self.can_stand_in(v, clip))
            });
            if let Some(version) = outdated {
                return Some((version, Fit::Outdated));
            }
            match self.source(source)?.kind {
                SourceKind::Midi {
                    copied_from: Some(original),
                    ..
                } => source = original,
                _ => return None,
            }
        }
        None
    }

    /// Whether this file can stand in for what the region plays now.
    /// A main track can feed different instruments, so another player's old file can sound wrong.
    pub fn can_stand_in(&self, version: &Version, clip: &Clip) -> bool {
        let place = |slot: &SlotId| {
            let now = self.slot(*slot).map(|slot| slot.track);
            now.or_else(|| self.removed.0.get(slot).copied())
        };
        clip.above.is_none() || version.slots.first().and_then(place) == Some(clip.track)
    }

    /// The newest version in the whole project with this recipe, or else with
    /// one that differs only in tempo.
    fn by_recipe(&self, recipe: &RenderFingerprint) -> Option<(&Version, Fit)> {
        let find = |id: Option<&VersionId>| self.version(*id?);
        let exact = find(self.versions.by_recipe.get(&recipe.full));
        let similar = || find(self.versions.by_music.get(&recipe.without_tempo));
        (exact.map(|version| (version, Fit::Exact)))
            .or_else(|| similar().map(|version| (version, Fit::OtherTempo)))
    }

    /// What the computer of `me` should render now, the first sounding region
    /// first. Publish the result with
    /// [`Editor::publish_version`](crate::Editor::publish_version).
    ///
    /// These are my own instruments, and those of people who are offline if
    /// `can_run` says that all plug-ins are installed here. Two computers may
    /// render the same; the later one wins and nothing is lost.
    pub fn render_jobs(
        &self,
        me: PersonId,
        can_run: impl Fn(&Device) -> bool,
        is_online: impl Fn(PersonId) -> bool,
    ) -> Vec<RenderJob> {
        let is_mine = |track: TrackId| {
            let segment = self.first_segment(track);
            let owner = segment.first().and_then(|slot| slot.owner);
            !segment.is_empty()
                && owner.is_none_or(|owner| owner == me || !is_online(owner))
                && segment
                    .iter()
                    .all(|slot| !slot.device.needs_update() && can_run(&slot.device))
        };
        let mut midi_clips = HashMap::<_, Vec<_>>::new();
        let mut clips: Vec<_> = (self.all_played())
            .inspect(|&clip| {
                if !clip.muted && clip.pinned.is_none() && self.has_midi_fx(clip.sound_from) {
                    midi_clips
                        .entry((clip.track, clip.sound_from))
                        .or_default()
                        .push(clip);
                }
            })
            .filter(|clip| clip.kind == TrackKind::Instrument && clip.pinned.is_none())
            .filter(|clip| is_mine(clip.sound_from))
            .collect();
        clips.sort_by_key(|clip| (clip.muted, clip.start, clip.id));

        let mut jobs = Vec::new();
        let mut midi_parts = HashMap::new();
        let (mut done, mut planned) = (HashSet::new(), HashSet::new());
        for clip in clips {
            let track = (clip.track, clip.sound_from);
            let group = midi_clips.get(&track).filter(|_| !clip.muted);
            let parts = if let Some(group) = group {
                midi_parts
                    .entry(track)
                    .or_insert_with(|| self.midi_parts(track, || group.iter().copied()))
                    .as_deref()
            } else {
                None
            };
            let has_midi_fx = self.has_midi_fx(clip.sound_from);
            for pass in self.render_passes(clip) {
                let midi_notes = if clip.muted && has_midi_fx {
                    self.midi_part(clip, pass).map(Cow::Owned)
                } else {
                    parts.map(|parts| Cow::Borrowed(Self::midi_notes_at(parts, clip, pass)))
                };
                // Copies that begin with the same values sound the same. A recipe reads
                // all notes, and a loop can have hundreds of copies.
                let initial = self.initial_values(clip.source, player(clip), pass);
                let initial: Vec<_> = (initial.iter())
                    .map(|(kind, value)| (*kind, value.to_bits()))
                    .collect();
                let zero = pass - clip.source_start;
                let cut = self.cut_with_notes(clip, pass, || midi_notes.as_deref());
                let end = self.source(clip.source).map_or(0, |s| s.end);
                let end = zero + end.max(cut.map_or(0, |(_, to)| to));
                let tempo = self.tempo.steady(zero, end).map(|b| b.get().to_bits());
                if tempo.is_some()
                    && !has_midi_fx
                    && !done.insert((clip.source, player(clip), initial, tempo, cut))
                {
                    continue;
                }
                for job in self.render_jobs_for_pass(clip, pass, cut, midi_notes) {
                    if !self.versions.by_recipe.contains_key(&job.recipe.full)
                        && planned.insert(job.recipe.full)
                    {
                        jobs.push(job);
                    }
                }
            }
        }
        jobs
    }

    /// The whole source, as the first pass needs it.
    pub fn render_job(&self, clip: &Clip) -> Option<RenderJob> {
        let midi_notes = self.midi_part(clip, clip.start).map(Cow::Owned);
        self.render_job_at(clip, clip.start, None, midi_notes)
    }

    /// Also used when the musician explicitly asks for a new render. Where the region
    /// is cut, the whole source is still needed: until the part is there, when
    /// somebody drags the edge, and for Moss 0.2.3, which knows no parts.
    pub fn render_jobs_at(&self, clip: &Clip, pass: Ticks) -> impl Iterator<Item = RenderJob> {
        let midi_notes = self.midi_part(clip, pass).map(Cow::Owned);
        let cut = self.cut_with_notes(clip, pass, || midi_notes.as_deref());
        self.render_jobs_for_pass(clip, pass, cut, midi_notes)
    }

    fn render_jobs_for_pass(
        &self,
        clip: &Clip,
        pass: Ticks,
        cut: Option<SourcePart>,
        midi_notes: Option<Cow<'_, [PlayNote]>>,
    ) -> impl Iterator<Item = RenderJob> + use<> {
        let part = cut.and_then(|cut| {
            let notes = midi_notes.as_deref().map(Cow::Borrowed);
            self.render_job_at(clip, pass, Some(cut), notes)
        });
        part.into_iter()
            .chain(self.render_job_at(clip, pass, None, midi_notes))
    }

    fn render_job_at(
        &self,
        clip: &Clip,
        pass: Ticks,
        cut: Option<SourcePart>,
        midi_notes: Option<Cow<'_, [PlayNote]>>,
    ) -> Option<RenderJob> {
        let (recipe, initial) = self.recipe_at(
            clip.source,
            player(clip),
            pass,
            clip.source_start,
            midi_notes.as_deref(),
            cut,
        )?;
        let zero = pass - clip.source_start;
        let end = self.render_end(clip.source, player(clip), zero, midi_notes.as_deref(), cut)?;
        let midi_notes = midi_notes.map(|notes| {
            let mut notes = notes.into_owned();
            for note in &mut notes {
                note.start -= zero;
                note.end -= zero;
            }
            notes
        });
        Some(RenderJob {
            start: pass,
            cut,
            midi_notes,
            tempo: self.tempo.from(zero, zero + end),
            source: clip.source,
            sound_from: clip.sound_from,
            above: clip.above,
            slots: self
                .first_segment(clip.sound_from)
                .iter()
                .map(|slot| slot.id)
                .collect(),
            recipe,
            initial,
            length: match cut {
                Some((_, to)) => to,
                None => self.source(clip.source)?.end,
            },
        })
    }
}

/// Who plays a region, and whether the plug-in curves in it rest because it lies above.
fn player(clip: &Clip) -> (TrackId, bool) {
    (clip.sound_from, clip.above.is_some())
}

/// Whether a pedal, a wheel or the like is not at rest after these.
fn is_any_held(controls: &[crate::Control]) -> bool {
    // Only the last of each kind counts. There are few kinds, and there can be many events.
    let mut known = Vec::new();
    let mut pedals = controls.iter().rev().filter(|c| c.kind.is_held());
    pedals.any(|c| {
        let is_last = !known.contains(&c.kind);
        if is_last {
            known.push(c.kind);
        }
        is_last && c.amount != 0.0
    })
}

pub(crate) fn hash_of(knobs: &BTreeMap<u16, f64>) -> FileHash {
    let mut hash = Sha256::new();
    for (knob, value) in knobs {
        hash.update(knob.to_le_bytes());
        hash.update(value.to_bits().to_le_bytes());
    }
    FileHash(hash.finalize().into())
}

/// What is hashed. Adding something changes all recipes, and everything would be
/// rendered again.
#[derive(Serialize)]
struct Ingredients {
    notes: Vec<(Ticks, u8, Ticks, u8)>,
    controls: Vec<(Ticks, ControlKind, u32)>,
    signature: (u8, u8),
    plugins: Vec<([u8; 16], Option<FileHash>)>,
}
