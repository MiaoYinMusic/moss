//! Edit plugin slots and their settings.

use super::keys_between;
use crate::project::value::Birth;
use crate::{
    Automated, ChangeId, ChangeKind, Device, EditError, Editor, Field, FileHash, MidiEffect,
    PersonId, Slot, SlotId, TrackId, TrackKind, Value,
};
use std::collections::{BTreeMap, BTreeSet};

/// The label of [`Editor::set_first_state`], by which the history knows it.
pub(crate) const FIRST_STATE: &str = "Plug-in Settings";

/// An event of a region on this track, and the parameter that it moves.
type RegionParameter = (TrackId, crate::SourceId, crate::Control, SlotId, u32);

fn is_wave_synth(slot: &Slot) -> bool {
    matches!(slot.device, Device::Instrument { number: 3, .. })
}

impl Device {
    fn for_insert(mut self) -> Result<Self, EditError> {
        self.check_supported()?;
        if let Self::Plugin(p) = &mut self {
            p.normalize().map_err(EditError::Impossible)?;
        }
        Ok(self)
    }

    pub(super) fn check_supported(&self) -> Result<(), EditError> {
        if self.needs_update() {
            return Err(EditError::Impossible("this slot needs a newer Moss"));
        }
        Ok(())
    }
}
impl Editor {
    /// `None` if it plays from an ordinary installation.
    pub fn set_plugin_build(
        &mut self,
        slot: SlotId,
        build: Option<[u8; 16]>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Automatic, "Plug-in Build", |editor| {
            let s = editor.find_slot(slot)?;
            editor.check_slot(&s)?;
            if s.device.plugin().is_none() {
                return Err(EditError::WrongKind("choose a plug-in"));
            }
            let build = build.map_or(Value::Unset, Value::PluginBuild);
            editor.put(slot, Field::PLUGIN_BUILD, build);
            Ok(())
        })
    }

    /// Audio inserts behind the optional instrument.
    pub const MAX_AUDIO_EFFECTS: usize = 8;

    /// Adds a plug-in, which then belongs to me. An instrument takes the place
    /// of the one that is there; an effect goes to `index` among the effects, or
    /// to the end.
    pub fn add_slot(
        &mut self,
        track: TrackId,
        device: Device,
        index: Option<usize>,
        state: Option<FileHash>,
    ) -> Result<SlotId, EditError> {
        let device = device.for_insert()?;
        let label = format!("Add {}", device.name());
        self.edit(ChangeKind::Plugin, &label, |editor| {
            let kind = editor.audio_path(track)?.kind;
            if device.midi_effect().is_some() {
                editor.midi_room(track)?;
            }
            if device.is_instrument() {
                if kind != TrackKind::Instrument {
                    return Err(EditError::WrongKind(
                        "instruments need a software instrument track; this is another kind of track",
                    ));
                }
                if let Some(old) = editor.project.instrument(track).cloned() {
                    editor.check_slot(&old)?;
                    editor.put(old.id, Field::DELETED, true);
                }
            }
            let slot = SlotId(editor.new_id());
            editor.put(slot, Field::BIRTH, Birth::Slot(Box::new(device.clone())));
            if device.plugin().is_some() {
                editor.put(slot, Field::OWNER, Value::Object(editor.me.0));
            }
            editor.put(slot, Field::STATE, state);
            match device.is_instrument() {
                true => editor.put(slot, Field::STRIP, Value::Strip(track, 0)),
                false => editor.place_effect(slot, track, index, &device)?,
            }
            Ok(slot)
        })
    }

    /// Puts an effect at `index` among the other effects of the track.
    fn place_effect(
        &mut self,
        slot: SlotId,
        track: TrackId,
        index: Option<usize>,
        device: &Device,
    ) -> Result<(), EditError> {
        if device.plugin_key().is_none() {
            return self.order_effect(slot, track, index, device.midi_effect().is_some());
        }
        let from = self.project.slot(slot).map(|old| old.track);
        let crossing = from.is_some_and(|old| old != track);
        let destination = self.find_track(track)?.kind;
        let stranded = EditError::Impossible(
            "this plug-in has parameter automation. Delete its curves first or move it within the same strip",
        );
        if crossing
            && destination == TrackKind::Instrument
            && self.project.automated_knobs(slot).next().is_some()
        {
            return Err(stranded);
        }

        let tracks = from.into_iter().chain([track]).collect::<BTreeSet<_>>();
        let events = self.region_parameters(tracks);
        if crossing && events.iter().any(|(.., id, _)| *id == slot) {
            return Err(stranded);
        }
        self.order_effect(slot, track, index, false)?;
        self.restore_parameters(events)
    }

    fn region_parameters(&self, tracks: impl IntoIterator<Item = TrackId>) -> Vec<RegionParameter> {
        // Regions address the nth instance of a class. Resolve before changing
        // the order, including events hidden by a trim or a muted placement.
        let mut events = Vec::new();
        for t in tracks {
            if self
                .project
                .track(t)
                .is_none_or(|t| t.kind != TrackKind::Instrument)
                || !self
                    .project
                    .slots(t)
                    .iter()
                    .any(|s| s.device.plugin_key().is_some())
            {
                continue;
            }
            let sources: BTreeSet<_> = self
                .project
                .clips()
                .filter(|c| c.sound_from == t)
                .flat_map(|c| self.project.sources_of(c))
                .collect();
            for source in sources {
                for c in self.project.controls(source).iter() {
                    if let Some((id, p)) = self.project.resolve_parameter(t, c.kind) {
                        events.push((t, source, *c, id, p));
                    }
                }
            }
        }
        events
    }

    fn restore_parameters(&mut self, events: Vec<RegionParameter>) -> Result<(), EditError> {
        if events.is_empty() {
            return Ok(());
        }
        self.settle();
        let mut checked = BTreeMap::new();
        for (track, source, c, id, p) in events {
            let kind = self.project.parameter_kind(id, p);
            if kind == Some(c.kind) {
                continue;
            }
            let is_free = *checked
                .entry(source)
                .or_insert_with(|| self.check_region_parameters(source).is_ok());
            if !is_free {
                // Nothing plays an event of a removed instance that has no heir.
                // It can stay in a region that is not mine to change.
                if kind.is_none() && self.project.resolve_parameter(track, c.kind).is_none() {
                    continue;
                }
                return self.check_region_parameters(source);
            }
            self.put(c.id, Field::DELETED, true);
            // A removed instance has no destination. Do not leave its
            // events for the next instance to inherit.
            let Some(kind) = kind else { continue };
            let control = crate::NewControl::from(&c);
            self.put_control(source, &crate::NewControl { kind, ..control })?;
        }
        Ok(())
    }

    /// Whether I can change these events without changing another instrument.
    fn check_region_parameters(&self, source: crate::SourceId) -> Result<(), EditError> {
        self.check_notes(source)?;
        // On a main track they rest and belong to no instrument.
        let clips = self.project.clips();
        let clips = clips.filter(|c| c.source == source && !self.is_main_track(c.track));
        if clips.map(|c| c.sound_from).collect::<BTreeSet<_>>().len() > 1 {
            return Err(EditError::Impossible(
                "make aliases on other instruments independent before changing these plug-ins",
            ));
        }
        Ok(())
    }

    fn order_effect(
        &mut self,
        slot: SlotId,
        track: TrackId,
        index: Option<usize>,
        midi: bool,
    ) -> Result<(), EditError> {
        let rack = if midi {
            self.project.midi_slots(track)
        } else {
            self.project.slots(track)
        };
        let effects: Vec<_> = (rack.iter())
            .filter(|other| !other.device.is_instrument() && other.id != slot)
            .map(|other| (other.id, other.position))
            .collect();
        let index = index.unwrap_or(effects.len()).min(effects.len());
        let before = index.checked_sub(1).map(|i| effects[i].1);
        let after = effects.get(index).map(|effect| effect.1);
        if let Some(keys) = keys_between(before, after, 1) {
            self.put(slot, Field::STRIP, Value::Strip(track, keys[0]));
            return Ok(());
        }
        // Renumber only between the nearest slots that must not move.
        let fixed = |(id, _): &(SlotId, i64)| {
            self.project
                .slot(*id)
                .is_some_and(|s| s.device.needs_update())
        };
        let left = effects[..index].iter().rposition(fixed);
        let right = effects[index..].iter().position(fixed).map(|n| index + n);
        let range = left.map_or(0, |i| i + 1)..right.unwrap_or(effects.len());
        let mut all: Vec<_> = effects[range.clone()].iter().map(|e| e.0).collect();
        all.insert(index - range.start, slot);
        let keys = keys_between(
            left.map(|i| effects[i].1),
            right.map(|i| effects[i].1),
            all.len(),
        )
        .ok_or(EditError::Impossible(
            "there is no space between these slots",
        ))?;
        for (slot, key) in all.into_iter().zip(keys) {
            self.put(slot, Field::STRIP, Value::Strip(track, key));
        }
        Ok(())
    }

    /// Puts another plug-in in the place of one that is mine. An instrument
    /// takes the place of an instrument, an effect that of an effect.
    pub fn replace_slot(
        &mut self,
        slot: SlotId,
        device: Device,
        state: Option<FileHash>,
    ) -> Result<SlotId, EditError> {
        let device = device.for_insert()?;
        let label = format!("Replace with {}", device.name());
        let kind = if device.is_instrument()
            && (device.has_knobs() || self.find_slot(slot)?.device.has_knobs())
        {
            ChangeKind::Edit
        } else {
            ChangeKind::Plugin
        };
        self.edit(kind, &label, |editor| {
            let old = editor.find_slot(slot)?;
            editor.check_slot(&old)?;
            if old.device.midi_effect().is_some() != device.midi_effect().is_some() {
                return Err(EditError::WrongKind(
                    "choose another effect of the same kind",
                ));
            }
            if old.device.is_instrument() != device.is_instrument() {
                return Err(EditError::WrongKind(
                    "an instrument and an effect cannot take each other's place",
                ));
            }
            // Replacing an insert can renumber both its old class and its new one.
            let events =
                if !device.is_instrument() && device.plugin_key() != old.device.plugin_key() {
                    editor.region_parameters([old.track])
                } else {
                    Vec::new()
                };
            editor.put(slot, Field::DELETED, true);
            let new = SlotId(editor.new_id());
            if device.plugin().is_some() {
                editor.put(new, Field::OWNER, Value::Object(editor.me.0));
            }
            if device.accepts_side_chain()
                && let Some(from) = old.side_chain
            {
                editor.put(new, Field::SIDE_CHAIN, Value::Object(from.0));
            }
            editor.put(new, Field::BIRTH, Birth::Slot(Box::new(device)));
            editor.put(new, Field::STATE, state);
            editor.put(new, Field::STRIP, Value::Strip(old.track, old.position));
            editor.restore_parameters(events)?;
            Ok(new)
        })
    }

    /// Copies an effect and its track automation. Instrument parameters stay
    /// with their regions, even when copied to another instrument track.
    pub fn duplicate_slot(
        &mut self,
        slot: SlotId,
        track: TrackId,
        index: usize,
    ) -> Result<SlotId, EditError> {
        self.edit(ChangeKind::Plugin, "Duplicate Plug-in", |editor| {
            let old = editor.find_slot(slot)?;
            editor.check_slot(&old)?;
            let kind = editor.audio_path(track)?.kind;
            if old
                .side_chain
                .is_some_and(|from| editor.project.would_cycle(from, track))
            {
                return Err(EditError::Impossible(
                    "disconnect the side chain first to avoid a feedback loop",
                ));
            }
            if old.device.is_instrument() {
                return Err(EditError::Impossible(
                    "duplicate the track to copy its instrument",
                ));
            }
            let copy = editor.add_slot(track, old.device.clone(), Some(index), old.state)?;
            editor.remember_unset(copy, &old);
            editor.copy_values(slot.0, copy.0, &[Field::BIRTH, Field::STRIP, Field::OWNER]);
            editor.copy_slot_curves(slot, copy, kind)?;
            Ok(copy)
        })
    }

    pub(super) fn copy_slot_curves(
        &mut self,
        from: SlotId,
        to: SlotId,
        target: TrackKind,
    ) -> Result<(), EditError> {
        let source = self.find_track(self.find_slot(from)?.track)?.kind;
        let lanes: Vec<_> = self.project.automated_knobs(from).collect();
        for lane in lanes {
            let copy = match lane {
                Automated::Knob(_, id) => Automated::Knob(to, id),
                Automated::Parameter(_, id)
                    if source != TrackKind::Instrument && target != TrackKind::Instrument =>
                {
                    Automated::Parameter(to, id)
                }
                _ => continue,
            };
            self.copy_points(lane, copy)?;
        }
        Ok(())
    }

    /// Moves an effect that is mine to `index` among the effects of a track.
    pub fn move_slot(
        &mut self,
        slot: SlotId,
        track: TrackId,
        index: usize,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Plugin, "Move Plug-in", |editor| {
            let old = editor.find_slot(slot)?;
            editor.audio_path(track)?;
            editor.check_slot(&old)?;
            if old.side_chain.is_some_and(|from| editor.project.would_cycle(from, track)) {
                return Err(EditError::Impossible(
                    "disconnect the side chain first to avoid a feedback loop",
                ));
            }
            if old.device.is_instrument() {
                return Err(EditError::Impossible(
                    "an instrument always comes first. Add it to the other track instead",
                ));
            }
            let midi = old.device.midi_effect().is_some();
            if track != old.track {
                if midi {
                    editor.midi_room(track)?;
                } else if editor.project.slots(track).iter()
                    .filter(|s|!s.device.is_instrument()).count() >= Self::MAX_AUDIO_EFFECTS {
                    return Err(EditError::Impossible(
                        "the destination is full. Remove an audio effect first or choose another strip",
                    ));
                }
            }
            editor.place_effect(slot, track, Some(index), &old.device)
        })
    }

    /// Only the owner may remove an instrument or a slot this version cannot read.
    pub fn remove_slot(&mut self, slot: SlotId) -> Result<(), EditError> {
        let old = self.find_slot(slot)?;
        let label = format!("Remove {}", old.device.name());
        self.edit(ChangeKind::Plugin, &label, |editor| {
            editor.check_slot_removal(&old)?;
            let tracks = old
                .device
                .plugin_key()
                .filter(|_| !old.device.is_instrument())
                .map(|_| old.track);
            let events = editor.region_parameters(tracks);
            editor.put(slot, Field::DELETED, true);
            editor.restore_parameters(events)
        })
    }

    /// Everybody may bypass a known audio effect.
    pub fn bypass_slot(&mut self, slot: SlotId, bypassed: bool) -> Result<(), EditError> {
        let old = self.find_slot(slot)?;
        old.device.check_supported()?;
        let name = old.device.name();
        let label = match bypassed {
            true => format!("Bypass {name}"),
            false => format!("Turn On {name}"),
        };
        self.edit(ChangeKind::Plugin, &label, |editor| {
            editor.check_slot_removal(&old)?;
            editor.put(slot, Field::BYPASSED, bypassed);
            Ok(())
        })
    }

    /// The last write to the slot's state, including undo and redo.
    pub fn slot_state_revision(&self, slot: SlotId) -> Option<ChangeId> {
        self.document
            .entry(slot.0, Field::STATE)
            .map(|entry| entry.stamp)
    }

    /// The settings have changed and are now in the file `state`. Call it only
    /// when the plug-in reported a change or its window was closed: some give
    /// different bytes every time they are asked.
    pub fn set_slot_state(&mut self, slot: SlotId, state: FileHash) -> Result<(), EditError> {
        let old = self.find_slot(slot)?;
        let label = format!("Change {}", old.device.name());
        self.edit(ChangeKind::Plugin, &label, |editor| {
            editor.check_slot(&old)?;
            editor.put(slot, Field::STATE, state);
            Ok(())
        })
    }

    /// Labels for computers without the plug-in. Older readers ignore this text field.
    pub fn parameter_names(&self, slot: SlotId) -> impl Iterator<Item = (u32, &str)> {
        self.document
            .record(slot.0)
            .into_iter()
            .flat_map(|record| record.text(Field::PARAMETER_NAMES).lines())
            .filter_map(|line| {
                let (id, name) = line.split_once('\t')?;
                Some((id.parse().ok()?, name))
            })
    }

    /// For the parameters that move by themselves. One that has a name keeps it: two
    /// computers whose versions of the plug-in do not agree would change it for ever.
    pub fn set_parameter_names(
        &mut self,
        slot: SlotId,
        name: impl Fn(u32) -> Option<String>,
    ) -> Result<(), EditError> {
        let found = self.find_slot(slot)?;
        self.check_slot(&found)?;
        let known: BTreeMap<_, _> = self.parameter_names(slot).collect();
        let mut lines = String::new();
        for lane in self.project.automated_knobs(slot) {
            if let Automated::Parameter(_, id) = lane
                && !known.contains_key(&id)
                && let Some(label) = name(id)
            {
                let label: String = label
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect();
                if !label.is_empty() {
                    lines.push_str(&format!("{id}\t{label}\n"));
                }
            }
        }
        if lines.is_empty() {
            return Ok(());
        }
        for (id, label) in known {
            lines.push_str(&format!("{id}\t{label}\n"));
        }
        self.edit(ChangeKind::Automatic, "Parameter Names", |editor| {
            editor.put(slot, Field::PARAMETER_NAMES, lines.as_str());
            Ok(())
        })
    }

    /// What a plug-in that was just added has started with. Some choose another
    /// sound every time, so each instance has to load this one. Nobody has done
    /// anything, so there is nothing to undo.
    pub fn set_first_state(&mut self, slot: SlotId, state: FileHash) -> Result<(), EditError> {
        let Some(found) = self.project.slot(slot) else {
            return Ok(());
        };
        found.device.check_supported()?;
        if found.state.is_some() || self.is_foreign(found) || found.device.plugin().is_none() {
            return Ok(());
        }
        self.edit(ChangeKind::Automatic, FIRST_STATE, |editor| {
            for slot in editor.same_start(slot) {
                // An undone copy still needs the original sound when it comes back.
                let Some(record) = editor.document.record(slot.0) else {
                    continue;
                };
                if record.file(Field::STATE).is_none()
                    && record.object(Field::OWNER) == Some(editor.me.0)
                {
                    editor.put(slot, Field::STATE, state);
                }
            }
            Ok(())
        })?;
        let known: BTreeSet<_> = self.same_start(slot).into_iter().collect();
        self.unset_copies.retain(|(copy, _)| !known.contains(copy));
        Ok(())
    }

    /// The plug-in of which this one is a copy, if the settings were not known then
    /// and are not yet.
    pub fn unset_original(&self, slot: SlotId) -> Option<SlotId> {
        let mut found = slot;
        let is_unset = |slot: SlotId| self.project.slot(slot).is_some_and(|s| s.state.is_none());
        // An original is older than its copy, so this ends.
        while let Some((_, original)) = { self.unset_copies.iter() }
            .find(|(copy, original)| *copy == found && is_unset(*original))
        {
            found = *original;
        }
        (found != slot).then_some(found)
    }

    /// This plug-in and its copies from before its settings were known. They have
    /// to sound the same.
    fn same_start(&self, slot: SlotId) -> Vec<SlotId> {
        let mut same = vec![slot];
        let mut next = 0;
        while let Some(&slot) = same.get(next) {
            for &(copy, original) in &self.unset_copies {
                for (one, other) in [(copy, original), (original, copy)] {
                    if one == slot && !same.contains(&other) {
                        same.push(other);
                    }
                }
            }
            next += 1;
        }
        same
    }

    /// Call it for every copy of a plug-in.
    pub(super) fn remember_unset(&mut self, copy: SlotId, of: &Slot) {
        if of.state.is_none() && of.device.plugin().is_some() {
            self.unset_copies.push((copy, of.id));
        }
    }

    /// Turns knobs of a built-in effect. What they mean, and in which range they
    /// are, is in `moss-effects`. `None` puts a knob back where it was at first.
    pub fn turn_knobs(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, Option<f64>)],
    ) -> Result<(), EditError> {
        self.change_knobs(slot, knobs, false)
    }

    /// The same, and it writes values that are there already, too. Of two people who set the
    /// same knobs at the same time, one has it their way, and nobody gets a mixture.
    pub fn set_knobs(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, Option<f64>)],
    ) -> Result<(), EditError> {
        self.change_knobs(slot, knobs, true)
    }

    fn change_knobs(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, Option<f64>)],
        is_whole: bool,
    ) -> Result<(), EditError> {
        let old = self.find_slot(slot)?;
        if let Some(fx) = old.device.midi_effect() {
            self.check_slot(&old)?;
            for (id, value) in knobs {
                let range = (fx.range(*id))
                    .ok_or(EditError::OutOfRange("choose a knob of this MIDI effect"))?;
                let range = f64::from(*range.start())..=f64::from(*range.end());
                if value.is_some_and(|v| !range.contains(&v)) {
                    return Err(EditError::OutOfRange(
                        "choose a value inside the MIDI knob’s range",
                    ));
                }
            }
        }
        if !old.device.has_knobs() {
            return Err(EditError::WrongKind(
                "this plug-in keeps its settings itself; change them in its window",
            ));
        }
        let label = format!("Change {}", old.device.name());
        self.edit(ChangeKind::Plugin, &label, |editor| {
            for (knob, value) in knobs {
                let field = Field::parameter(*knob);
                let field = field.ok_or(EditError::OutOfRange("there is no such knob"))?;
                let mut value = value.map(super::finite).transpose()?;
                if old.device.midi_effect().is_some() {
                    value = value.map(f64::round);
                }
                if is_whole {
                    // This value also counts if it is where the knob stood before the draft.
                    editor.put_again(slot.into(), field, value.into());
                } else if value != old.knobs.get(knob).copied() {
                    editor.put(slot, field, value);
                }
            }
            let (scale, more) = MidiEffect::SCALES;
            let sets = |id| knobs.iter().any(|(knob, _)| *knob == id);
            if old.device.midi_effect() == Some(MidiEffect::Transposer)
                && sets(scale)
                && !sets(more)
                && let Some(field) = Field::parameter(more)
            {
                // Unsetting a field that was never written would lose to a concurrent preset.
                let off = match editor.document.entry(slot.0, field) {
                    Some(_) => Value::Unset,
                    None => Value::Number(0.),
                };
                editor.put_again(slot.0, field, off);
            }
            Ok(())
        })
    }

    /// Names one of the four macros of a Wave Synth, counted from 0. Without a text it has the
    /// name that it had at first.
    pub fn name_macro(&mut self, slot: SlotId, index: usize, name: &str) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Name Macro", |editor| {
            let old = editor.find_slot(slot)?;
            let field = Field::MACRO_NAMES.get(index);
            let Some(field) = field.filter(|_| is_wave_synth(&old)) else {
                return Err(EditError::OutOfRange("there is no such macro"));
            };
            let name = super::clean_name(name);
            if name != old.macro_names[index] {
                editor.put(slot, *field, name.as_str());
            }
            Ok(())
        })
    }

    /// Writes all four names even when they match, so they go with the knobs of a concurrent load.
    pub fn set_macro_names(&mut self, slot: SlotId, names: &[String; 4]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Name Macro", |editor| {
            if !is_wave_synth(&editor.find_slot(slot)?) {
                return Err(EditError::OutOfRange("there is no such macro"));
            }
            for (field, name) in Field::MACRO_NAMES.into_iter().zip(names) {
                let name = super::clean_name(name);
                editor.put_again(slot.into(), field, name.as_str().into());
            }
            Ok(())
        })
    }

    /// Remembers which preset a device has. Cmd-Z leaves the name alone unless it is part
    /// of a larger edit, such as loading the preset.
    pub fn name_preset(&mut self, slot: SlotId, name: &str) -> Result<(), EditError> {
        self.change_preset_name(slot, name, false)
    }

    /// Writes the name even when it matches, so it goes with the knobs of a concurrent load.
    pub fn set_preset_name(&mut self, slot: SlotId, name: &str) -> Result<(), EditError> {
        self.change_preset_name(slot, name, true)
    }

    /// Check before saving a preset file, since a failed song edit cannot undo that write.
    pub fn check_preset_slot(&self, slot: SlotId) -> Result<(), EditError> {
        let old = self.find_slot(slot)?;
        if !old.device.has_knobs() {
            return Err(EditError::WrongKind(
                "choose an instrument or an effect of Moss",
            ));
        }
        self.check_slot(&old)?;
        self.check_not_frozen([old.track])
    }

    fn change_preset_name(
        &mut self,
        slot: SlotId,
        name: &str,
        is_whole: bool,
    ) -> Result<(), EditError> {
        self.check_preset_slot(slot)?;
        let old = self.find_slot(slot)?;
        self.edit(ChangeKind::Plugin, "Name Preset", |editor| {
            let name = super::clean_name(name);
            if is_whole {
                editor.put_again(slot.into(), Field::PRESET, name.as_str().into());
            } else if name != old.preset {
                editor.put(slot, Field::PRESET, name.as_str());
            }
            Ok(())
        })
    }

    /// Makes these plug-ins mine. Check first that they are installed here, and
    /// see [`Project::taken_with`].
    ///
    /// Cmd-Z undoes it, unlike a change of their settings: it decides who can edit
    /// the notes.
    pub fn take_over_slots(&mut self, slots: &[SlotId]) -> Result<(), EditError> {
        let slots = slots.iter().map(|id| self.find_slot(*id));
        let mut slots = slots.collect::<Result<Vec<_>, _>>()?;
        for slot in &slots {
            slot.device.check_supported()?;
        }
        slots.retain(|slot| self.is_foreign(slot));
        let is_instrument = |slot: &&Slot| slot.device.is_instrument();
        let Some(first) = slots.iter().find(is_instrument).or(slots.first()) else {
            return Ok(());
        };
        let label = match slots.iter().filter(is_instrument).count() {
            0 | 1 => format!("Take Over {}", first.device.name()),
            n => format!("Take Over {n} Instruments"),
        };
        self.edit(ChangeKind::Edit, &label, |editor| {
            for slot in &slots {
                editor.put(slot.id, Field::OWNER, Value::Object(editor.me.0));
            }
            Ok(())
        })
    }

    /// Gives a plug-in of mine to somebody who has it, too.
    pub fn hand_over_slot(&mut self, slot: SlotId, to: PersonId) -> Result<(), EditError> {
        let old = self.find_slot(slot)?;
        self.check_slot(&old)?;
        if old.owner.is_none() {
            return Ok(());
        }
        let label = format!("Hand Over {}", old.device.name());
        self.edit(ChangeKind::Plugin, &label, |editor| {
            editor.put(slot, Field::OWNER, Value::Object(to.0));
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Person, Plugin};

    fn editor() -> Editor {
        Editor::with_session(
            Person {
                id: PersonId::from_raw(1),
                name: "Anna".into(),
                colour: None,
            },
            1,
            crate::Clock::fixed(1000),
        )
    }
    fn echo() -> Device {
        Device::Plugin(Plugin {
            format: crate::PluginFormat::AudioUnit,
            id: String::new(),
            class_id: [2; 16],
            vendor: "Maker".into(),
            name: "Echo".into(),
            version: "1".into(),
            is_instrument: false,
        })
    }
    fn twins() -> (Editor, TrackId, SlotId, SlotId) {
        let mut e = editor();
        let t = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        e.add_midi_clip(t, 0, 100, "").unwrap();
        let [a, b] = [0, 1].map(|_| e.add_slot(t, echo(), None, None).unwrap());
        let lane = |s| Automated::Parameter(s, 7);
        e.add_points(lane(a), &[(1, 0.25)]).unwrap();
        e.add_points(lane(b), &[(1, 0.75)]).unwrap();
        (e, t, a, b)
    }

    #[test]
    fn reordering_twins_preserves_each_instances_curve() {
        let (mut e, t, a, b) = twins();
        let lane = |s| Automated::Parameter(s, 7);
        e.move_slot(a, t, 1).unwrap();
        assert_eq!(e.project().slots(t)[0].id, b);
        assert_eq!(e.project().curve(lane(a)).unwrap().at(1.), 0.25);
        assert_eq!(e.project().curve(lane(b)).unwrap().at(1.), 0.75);
    }
    #[test]
    fn reordering_twins_keeps_their_lines_bent() {
        let (mut e, t, a, _) = twins();
        let lane = Automated::Parameter(a, 7);
        let ends = [(1, 0.25), (99, 0.75)].map(|(t, v)| (t, v, crate::Bend::new(0.5).unwrap()));
        e.add_course(lane, &ends).unwrap();
        let before = e.project().curve(lane).cloned();
        e.move_slot(a, t, 1).unwrap();
        assert_eq!(e.project().curve(lane).cloned(), before);
    }
    #[test]
    fn removing_the_first_twin_keeps_the_second_curve() {
        let (mut e, t, a, b) = twins();
        let lane = |s| Automated::Parameter(s, 7);
        e.remove_slot(a).unwrap();
        assert_eq!(e.project().curve(lane(b)).unwrap().at(1.), 0.75);
        let next = e.add_slot(t, echo(), None, None).unwrap();
        assert!(e.project().curve(lane(next)).is_none());
    }

    #[test]
    fn the_last_instance_goes_although_its_curve_is_in_a_region_of_somebody_else() {
        let (mut e, t, a, b) = twins();
        let organ = Device::Plugin(Plugin {
            format: crate::PluginFormat::AudioUnit,
            id: String::new(),
            class_id: [4; 16],
            vendor: "Maker".into(),
            name: "Organ".into(),
            version: "1".into(),
            is_instrument: true,
        });
        let organ = e.add_slot(t, organ, None, None).unwrap();
        let ben = Person {
            id: PersonId::from_raw(2),
            name: "Ben".into(),
            colour: None,
        };
        e.introduce(&ben).unwrap();
        e.hand_over_slot(organ, ben.id).unwrap();
        // The events of the second one would have to change in Ben's region.
        assert!(matches!(e.remove_slot(a), Err(EditError::Locked { .. })));
        e.remove_slot(b).unwrap();
        e.remove_slot(a).unwrap();
        assert_eq!(e.project().slots(t).len(), 1);
    }

    #[test]
    fn replacing_the_first_twin_preserves_the_other_curve() {
        let (mut e, _, a, b) = twins();
        let lane = |s| Automated::Parameter(s, 7);
        let Device::Plugin(mut other) = echo() else {
            unreachable!()
        };
        other.class_id = [3; 16];
        e.replace_slot(a, Device::Plugin(other), None).unwrap();
        assert_eq!(e.project().curve(lane(b)).unwrap().at(1.), 0.75);
    }

    #[test]
    fn a_move_cannot_orphan_parameter_points() {
        let mut e = editor();
        let t = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let v = e.add_track(TrackKind::Audio, "Voice", None).unwrap();
        e.add_midi_clip(t, 0, 100, "").unwrap();
        for (from, to) in [(v, t), (t, v)] {
            let slot = e.add_slot(from, echo(), None, None).unwrap();
            let lane = Automated::Parameter(slot, 7);
            e.add_points(lane, &[(1, 0.5)]).unwrap();
            let before = e.document().clone();
            assert!(e.move_slot(slot, to, 0).is_err());
            assert_eq!(&before, e.document());
            e.delete_automation(&[lane]).unwrap();
            e.move_slot(slot, to, 0).unwrap();
        }
    }
}
