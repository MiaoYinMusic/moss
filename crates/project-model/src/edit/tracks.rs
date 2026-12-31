//! Add, reorder and edit tracks.

use std::collections::{BTreeMap, HashMap};

use super::{finite, keys_between, title};
use crate::project::value::Birth;
use crate::{
    Automated, ChangeKind, Device, EditError, Editor, Field, MAX_VOLUME_DB, MIN_VOLUME_DB, SlotId,
    TrackId, TrackKind, Value,
};

impl Editor {
    /// Adds a track below `after`, or at the bottom. Without a name it gets one
    /// as Logic Pro would give it.
    pub fn add_track(
        &mut self,
        kind: TrackKind,
        name: &str,
        after: Option<TrackId>,
    ) -> Result<TrackId, EditError> {
        let label = match kind {
            TrackKind::Audio => "New Audio Track",
            TrackKind::Instrument => "New Software Instrument Track",
            TrackKind::Folder => "New Folder Stack",
            TrackKind::Bus => "New Bus",
            TrackKind::Output => {
                return Err(EditError::Impossible("a project has one main output"));
            }
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            let name = match name.trim() {
                "" => editor.automatic_name(kind),
                name => name.to_owned(),
            };
            let below = match after {
                Some(after) => editor.track_below(editor.find_track(after)?.id),
                None => None,
            };
            let track = TrackId(editor.new_id());
            editor.put(track, Field::BIRTH, Birth::Track(kind));
            editor.put(track, Field::NAME, name.as_str());
            let parent = after.and_then(|id| editor.project.track(id)?.stack);
            editor.place_in(track, parent);
            editor.order_tracks(&[track], parent, below);
            Ok(track)
        })
    }

    /// What a new track is called if nobody gives it a name.
    pub fn automatic_name(&self, kind: TrackKind) -> String {
        self.unused_name(match kind {
            TrackKind::Folder => "Folder",
            TrackKind::Audio => "Audio",
            TrackKind::Instrument => "Inst",
            TrackKind::Bus | TrackKind::Output => "Bus",
        })
    }

    /// `word` with the lowest number that no track has yet.
    pub fn unused_name(&self, word: &str) -> String {
        let tracks = self.project.strips_in_order();
        let mut names = (1..).map(|number| format!("{word} {number}"));
        names
            .find(|name| tracks.iter().all(|track| track.name != *name))
            .expect("there are more numbers than tracks")
    }

    /// Next sibling in arrangement order, including hidden buses.
    pub fn track_below(&self, track: TrackId) -> Option<TrackId> {
        let siblings = self.project.siblings(self.project.track(track)?.stack);
        siblings
            .get(siblings.iter().position(|&id| id == track)? + 1)
            .copied()
    }

    /// Puts tracks above `below`, or at the bottom, in the given order.
    pub(super) fn order_tracks(
        &mut self,
        moving: &[TrackId],
        stack: Option<TrackId>,
        below: Option<TrackId>,
    ) {
        let tracks: Vec<_> = self
            .project
            .siblings(stack)
            .iter()
            .filter_map(|&id| self.project.track(id))
            .collect();
        let still: Vec<_> = (tracks.iter())
            .filter(|track| !moving.contains(&track.id))
            .map(|track| (track.id, track.order))
            .collect();
        // `below` may be moving itself, when tracks are dropped where they were.
        let place = tracks.iter().position(|track| Some(track.id) == below);
        let above = &tracks[..place.unwrap_or(tracks.len())];
        let place = (above.iter())
            .filter(|track| !moving.contains(&track.id))
            .count();
        let above = place.checked_sub(1).map(|i| still[i].1);
        let keys = keys_between(above, still.get(place).map(|t| t.1), moving.len());
        // A surviving child of a deleted stack still has an order key local
        // to that stack. Re-key the visible level together on its next edit.
        let one_level = still.iter().all(|(id, _)| {
            self.document
                .record(id.0)
                .and_then(|r| r.object(Field::STACK))
                .map(TrackId)
                == stack
        });
        if one_level && let Some(keys) = keys {
            for (track, key) in moving.iter().zip(keys) {
                self.put(*track, Field::ORDER, key);
            }
            return;
        }

        let mut all: Vec<_> = still.iter().map(|(id, _)| *id).collect();
        all.splice(place..place, moving.iter().copied());
        let keys = keys_between(None, None, all.len()).unwrap_or_default();
        for (track, key) in all.into_iter().zip(keys) {
            self.place_in(track, stack);
            self.put(track, Field::ORDER, key);
        }
    }

    /// Puts tracks above `below`, or at the bottom, in the order of `tracks`.
    pub fn move_tracks(
        &mut self,
        tracks: &[TrackId],
        below: Option<TrackId>,
    ) -> Result<(), EditError> {
        let stack = below.and_then(|id| self.project.track(id)?.stack);
        self.move_tracks_to(tracks, stack, below)
    }

    pub fn rename_track(&mut self, track: TrackId, name: &str) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Rename Track", |editor| {
            editor.find_track(track)?;
            editor.put(track, Field::NAME, name);
            Ok(())
        })
    }

    /// `None` goes back to the colour that the app chooses.
    pub fn set_track_colour(
        &mut self,
        track: TrackId,
        colour: Option<u32>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Track Color", |editor| {
            editor.find_track(track)?;
            editor.put(track, Field::COLOUR, colour.map(i64::from));
            Ok(())
        })
    }

    /// Its clips are hidden with it, and come back with it. What went into a bus
    /// follows its home then.
    pub fn delete_tracks(&mut self, tracks: &[TrackId]) -> Result<(), EditError> {
        for &track in tracks {
            self.find_track(track)?;
        }
        self.delete_named_tracks(&self.project.with_subtracks(tracks), tracks.len())
    }

    /// The confirmation dialog already included the subtracks. Leave later
    /// arrivals to the same parent and output fallback as a concurrent move.
    pub fn delete_tracks_exact(&mut self, tracks: &[TrackId]) -> Result<(), EditError> {
        self.delete_named_tracks(tracks, tracks.len())
    }

    fn delete_named_tracks(&mut self, tracks: &[TrackId], count: usize) -> Result<(), EditError> {
        let label = title(count, "Delete Track", "Delete {n} Tracks");
        self.edit(ChangeKind::Edit, &label, |editor| {
            for track in tracks {
                if editor.find_track(*track)?.kind == TrackKind::Output {
                    return Err(EditError::Impossible("the main output cannot be deleted"));
                }
                editor.put(*track, Field::DELETED, true);
            }
            Ok(())
        })
    }

    /// Adds a track with the same settings and plug-ins below, without clips:
    /// "New Track with Duplicate Settings". The plug-ins of the new track are
    /// mine, so those that `can_run` denies are left out.
    pub fn duplicate_track(
        &mut self,
        track: TrackId,
        can_run: impl Fn(&Device) -> bool,
    ) -> Result<TrackId, EditError> {
        self.duplicate_track_with_slots(track, |_, s| can_run(&s.device))
    }

    /// Two instances of the same plug-in can have different owners.
    pub fn duplicate_track_with_slots(
        &mut self,
        track: TrackId,
        can_run: impl Fn(&Editor, &crate::Slot) -> bool,
    ) -> Result<TrackId, EditError> {
        self.edit(ChangeKind::Edit, "Duplicate Track", |editor| {
            editor.find_track(track)?;
            let all = editor.project.with_subtracks(&[track]);
            let copies: BTreeMap<_, _> = all
                .iter()
                .map(|&id| (id, TrackId(editor.new_id())))
                .collect();
            let mut instruments = BTreeMap::new();
            for id in all {
                editor.copy_track(id, track, &copies, &mut instruments, &can_run)?;
            }
            // A bus may precede its instrument. Reconnect only pairs for
            // which both the bus and the playing instrument were copied.
            for (&id, &copy) in &copies {
                if let Some((from, pair)) = editor.find_track(id)?.input
                    && let Some(&slot) = instruments.get(&from)
                {
                    editor.put(
                        copy,
                        Field::INPUT,
                        Value::Strip(copies[&from], i64::from(pair)),
                    );
                    editor.put(copy, Field::INPUT_SLOT, Value::Object(slot.0));
                }
            }
            Ok(copies[&track])
        })
    }

    fn copy_track(
        &mut self,
        track: TrackId,
        root: TrackId,
        copies: &BTreeMap<TrackId, TrackId>,
        instruments: &mut BTreeMap<TrackId, SlotId>,
        can_run: &impl Fn(&Editor, &crate::Slot) -> bool,
    ) -> Result<(), EditError> {
        let editor = self;
        let old = editor.find_track(track)?.clone();
        if old.kind == TrackKind::Output {
            return Err(EditError::Impossible("a project has one main output"));
        }
        let new = copies[&track];
        editor.put(new, Field::BIRTH, Birth::Track(old.kind));
        editor.copy_values(
            track.0,
            new.0,
            &[Field::BIRTH, Field::ORDER, Field::INPUT, Field::INPUT_SLOT],
        );
        editor.place_in(new, old.stack.map(|p| copies.get(&p).copied().unwrap_or(p)));
        if root == track {
            editor.order_tracks(&[new], old.stack, editor.track_below(track));
        } else {
            editor.put(new, Field::ORDER, old.order);
        }
        if let Some(target) = old.wanted_output.and_then(|(_, id)| copies.get(&id)) {
            editor.put(new, Field::OUTPUT, Value::Object(target.0));
        }
        let slots: Vec<_> = editor
            .project
            .slots(track)
            .iter()
            .chain(editor.project.midi_slots(track))
            .cloned()
            .collect();
        for slot in slots {
            if slot.device.needs_update()
                || slot.device.midi_effect().is_none() && !can_run(editor, &slot)
            {
                continue;
            }
            let copy = SlotId(editor.new_id());
            editor.remember_unset(copy, &slot);
            if slot.device.is_instrument() {
                instruments.insert(track, copy);
            }
            editor.put(copy, Field::BIRTH, Birth::Slot(Box::new(slot.device)));
            let skipped = [Field::BIRTH, Field::STRIP, Field::OWNER];
            editor.copy_values(slot.id.0, copy.0, &skipped);
            editor.put(copy, Field::STRIP, Value::Strip(new, slot.position));
            if let Some(source) = slot.side_chain.and_then(|id| copies.get(&id)) {
                editor.put(copy, Field::SIDE_CHAIN, Value::Object(source.0));
            }
            if slot.owner.is_some() {
                editor.put(copy, Field::OWNER, Value::Object(editor.me.0));
            }
            editor.copy_slot_curves(slot.id, copy, old.kind)?;
            let sounds: Vec<_> = editor.project.sounds(slot.id).collect();
            let news: HashMap<_, _> = (sounds.iter())
                .map(|sound| (sound.id, editor.new_id()))
                .collect();
            for sound in sounds {
                let new = news[&sound.id];
                editor.put(new, Field::BIRTH, Birth::Zone(copy));
                let skipped = [Field::BIRTH, Field::DELETED, Field::TURN_OF];
                editor.copy_values(sound.id.0, new, &skipped);
                if let Some(of) = sound.turn_of {
                    editor.put(new, Field::TURN_OF, Value::Object(news[&of]));
                }
            }
        }
        editor.copy_sends(track, new, copies)?;
        for of in [Automated::Volume, Automated::Pan, Automated::Mute] {
            editor.copy_points(of(track), of(new))?;
        }
        Ok(())
    }

    // ---- mixer -----------------------------------------------------------

    fn mix(
        &mut self,
        track: TrackId,
        label: &str,
        field: Field,
        value: impl Into<Value>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Mixer, label, |editor| {
            editor.find_track(track)?;
            editor.put(track, field, value);
            Ok(())
        })
    }

    /// From [`MIN_VOLUME_DB`], which is silence, to [`MAX_VOLUME_DB`].
    pub fn set_volume(&mut self, track: TrackId, decibels: f64) -> Result<(), EditError> {
        let decibels = match decibels {
            f64::NEG_INFINITY => MIN_VOLUME_DB,
            decibels => finite(decibels)?.clamp(MIN_VOLUME_DB, MAX_VOLUME_DB),
        };
        self.mix(track, "Change Volume", Field::VOLUME, decibels)
    }

    /// From -1, left, to 1, right.
    pub fn set_pan(&mut self, track: TrackId, pan: f64) -> Result<(), EditError> {
        self.audio_path(track)?;
        let pan = finite(pan)?.clamp(-1.0, 1.0);
        self.mix(track, "Change Pan", Field::PAN, pan)
    }

    /// What the history calls it.
    pub fn mute_label(tracks: usize, muted: bool) -> String {
        match muted {
            true => title(tracks, "Mute Track", "Mute {n} Tracks"),
            false => title(tracks, "Unmute Track", "Unmute {n} Tracks"),
        }
    }

    pub fn mute_tracks(&mut self, tracks: &[TrackId], muted: bool) -> Result<(), EditError> {
        let label = Self::mute_label(tracks.len(), muted);
        self.edit(ChangeKind::Mixer, &label, |editor| {
            for track in tracks {
                editor.find_track(*track)?;
                editor.put(*track, Field::MUTED, muted);
            }
            Ok(())
        })
    }
}
