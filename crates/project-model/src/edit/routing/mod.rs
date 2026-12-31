//! Where the sound of tracks goes: outputs, buses and sends.

pub(super) mod stacks;

mod groups;

use super::{finite, title};
use crate::project::value::Birth;
use crate::{
    Automated, BusSend, ChangeKind, EditError, Editor, Field, SendId, Tap, TrackId, TrackKind,
    Value,
};

/// A track can have this many sends. The engine plays no more.
pub const MAX_SENDS: usize = 8;

impl Editor {
    /// Publish the plug-in's output layout so collaborators can add buses too.
    pub fn set_output_names(
        &mut self,
        slot: crate::SlotId,
        names: &[String],
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Automatic, "Instrument Outputs", |editor| {
            let s = editor.find_slot(slot)?;
            editor.check_slot(&s)?;
            if !s.device.is_instrument() {
                return Err(EditError::WrongKind("choose a software instrument"));
            }
            let names: Vec<_> = names
                .iter()
                .take(16)
                .enumerate()
                .map(|(i, n)| {
                    let name = super::clean_name(n);
                    if name.is_empty() {
                        format!("Output {}", i + 1)
                    } else {
                        name
                    }
                })
                .collect();
            editor.put(slot, Field::OUTPUT_NAMES, names.join("\n").as_str());
            Ok(())
        })
    }

    pub fn add_output_bus(&mut self, track: TrackId) -> Result<TrackId, EditError> {
        self.add_output_pair(track, None)
    }

    /// Pair zero stays on the instrument. None picks the first free pair.
    pub fn add_output_pair(
        &mut self,
        track: TrackId,
        wanted: Option<u8>,
    ) -> Result<TrackId, EditError> {
        self.edit(ChangeKind::Edit, "Add Instrument Output", |editor| {
            editor.find_track(track)?;
            let instrument = editor
                .project
                .instrument(track)
                .ok_or(EditError::WrongKind("insert a software instrument first"))?;
            let mask = editor.project.output_mask(track);
            let pair = (1..instrument.output_names.len())
                .find(|i| wanted.is_none_or(|n| usize::from(n) == *i) && mask & (1 << i) == 0)
                .ok_or(EditError::Impossible(
                    "choose an instrument with another output",
                ))?;
            let name = instrument.output_names[pair].clone();
            let slot = instrument.id;
            let after = editor
                .project
                .output_buses(track)
                .filter(|(i, _)| usize::from(*i) < pair)
                .max()
                .map_or(track, |(_, id)| id);
            let bus = editor.add_track(TrackKind::Bus, &name, Some(after))?;
            editor.put(bus, Field::INPUT, Value::Strip(track, pair as i64));
            editor.put(bus, Field::INPUT_SLOT, Value::Object(slot.0));
            Ok(bus)
        })
    }

    pub fn remove_output_bus(&mut self, track: TrackId) -> Result<(), EditError> {
        self.remove_output_pairs(track, None, false).map(drop)
    }

    /// Remove the requested zero-based pair, the highest pair, or all pairs.
    pub fn remove_output_pairs(
        &mut self,
        track: TrackId,
        pair: Option<u8>,
        all: bool,
    ) -> Result<Vec<TrackId>, EditError> {
        self.edit(ChangeKind::Edit, "Remove Instrument Output", |editor| {
            let mut buses: Vec<_> = editor
                .project
                .output_buses(track)
                .filter(|(i, _)| pair.is_none_or(|p| p == *i))
                .collect();
            buses.sort_unstable_by_key(|v| std::cmp::Reverse(v.0));
            if !all {
                buses.truncate(1);
            }
            if buses.is_empty() {
                return Err(EditError::Impossible(
                    "choose a connected instrument output after the first",
                ));
            }
            let ids: Vec<_> = buses.into_iter().map(|(_, id)| id).collect();
            if ids
                .iter()
                .any(|&id| !editor.project.subtracks(id).is_empty())
            {
                return Err(EditError::Impossible(
                    "flatten the summing stack before removing this output",
                ));
            }
            editor.delete_tracks(&ids)?;
            Ok(ids)
        })
    }

    pub fn set_side_chain(
        &mut self,
        slots: &[crate::SlotId],
        source: Option<TrackId>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Side Chain", |editor| {
            if let Some(id) = source {
                editor.audio_path(id)?;
                if id == TrackId::OUTPUT {
                    return Err(EditError::WrongKind(
                        "choose a track or bus for the side chain",
                    ));
                }
            }
            for &id in slots {
                let slot = editor.find_slot(id)?;
                editor.check_slot(&slot)?;
                if slot.device.is_instrument() {
                    return Err(EditError::WrongKind("choose an effect for the side chain"));
                }
                if source.is_some_and(|from| editor.project.would_cycle(from, slot.track)) {
                    return Err(EditError::Impossible(
                        "choose another side chain to avoid a feedback loop",
                    ));
                }
                editor.put(
                    id,
                    Field::SIDE_CHAIN,
                    source.map_or(Value::Unset, |s| Value::Object(s.0)),
                );
            }
            Ok(())
        })
    }

    /// None disconnects just the output. Sends and detectors keep running.
    /// Sends tracks into a bus, or with [`TrackId::OUTPUT`] to the main output.
    pub fn set_output(
        &mut self,
        tracks: &[TrackId],
        to: impl Into<Option<TrackId>>,
    ) -> Result<(), EditError> {
        let to = to.into();
        self.edit(ChangeKind::Edit, "Change Output", |editor| {
            for track in tracks {
                if editor.audio_path(*track)?.kind == TrackKind::Output {
                    return Err(EditError::WrongKind(
                        "the main output goes to the sound card, and nowhere else",
                    ));
                }
                let Some(to) = to else {
                    editor.put(*track, Field::OUTPUT, true);
                    continue;
                };
                editor.check_way(*track, to)?;
                let value = (to != editor.project.home(*track)).then_some(Value::Object(to.0));
                editor.put(*track, Field::OUTPUT, value.unwrap_or(Value::Unset));
            }
            Ok(())
        })
    }

    /// Sends tracks into a new bus, for an effect or a fader that they share.
    pub fn group_into_bus(&mut self, tracks: &[TrackId], name: &str) -> Result<TrackId, EditError> {
        self.edit(ChangeKind::Edit, "New Bus", |editor| {
            let bus = editor.add_track(TrackKind::Bus, name, None)?;
            editor.set_output(tracks, bus)?;
            Ok(bus)
        })
    }

    // Link the same numbered slot, even when it feeds a different bus.
    // A missing slot is left alone. Adding a send can fill the next free
    // slot on another strip, but must never overwrite an existing send.
    fn send_partners(&self, track: TrackId, slot: usize) -> Vec<TrackId> {
        let Some(&field) = Field::GROUP_SENDS.get(slot) else {
            return Vec::new();
        };
        let Some(gesture) = &self.gesture else {
            return Vec::new();
        };
        let mut tracks = if gesture.active {
            self.project.linked_tracks(track, field)
        } else {
            Default::default()
        };
        if gesture.selection.contains(&track) {
            tracks.extend(&gesture.selection);
        }
        tracks.remove(&track);
        tracks.remove(&TrackId::OUTPUT);
        tracks
            .into_iter()
            .filter(|&t| self.audio_path(t).is_ok())
            .collect()
    }

    /// The lead send and the same slot on the strips linked for this gesture.
    pub fn linked_sends(&self, id: SendId) -> Result<Vec<BusSend>, EditError> {
        let send = self.find_send(id)?;
        let mut sends = vec![send];
        if let Some(slot) = self
            .project
            .sends(send.track)
            .iter()
            .position(|s| s.id == id)
        {
            sends.extend(
                self.send_partners(send.track, slot)
                    .into_iter()
                    .filter_map(|t| self.project.sends(t).get(slot).copied()),
            );
        }
        Ok(sends)
    }

    /// Adds a send to a bus, which is silent until somebody turns it up, as in
    /// Logic Pro.
    pub fn add_send(&mut self, track: TrackId, to: TrackId) -> Result<SendId, EditError> {
        self.edit(ChangeKind::Edit, "Add Send", |editor| {
            editor.find_track(track)?;
            if track == TrackId::OUTPUT {
                return Err(EditError::WrongKind("the main output has no sends"));
            }
            if editor.project.sends(track).len() >= MAX_SENDS {
                return Err(EditError::Impossible(
                    "this track has as many sends as it can have; remove one first",
                ));
            }
            if to == TrackId::OUTPUT {
                return Err(EditError::WrongKind("a send goes to a bus"));
            }
            let slot = editor.project.sends(track).len();
            editor.check_way(track, to)?;
            let send = editor.add_one_send(track, to);
            for other in editor.send_partners(track, slot) {
                if editor.project.sends(other).len() == slot && editor.check_way(other, to).is_ok()
                {
                    editor.add_one_send(other, to);
                }
            }
            Ok(send)
        })
    }

    fn add_one_send(&mut self, track: TrackId, to: TrackId) -> SendId {
        let send = SendId(self.new_id());
        self.put(send, Field::BIRTH, Birth::Send { track, to });
        send
    }

    /// The same, to a bus that does not exist yet.
    pub fn add_send_to_new_bus(
        &mut self,
        track: TrackId,
        name: &str,
    ) -> Result<(SendId, TrackId), EditError> {
        self.edit(ChangeKind::Edit, "Add Send", |editor| {
            let bus = editor.add_track(TrackKind::Bus, name, None)?;
            Ok((editor.add_send(track, bus)?, bus))
        })
    }

    pub fn set_send_target(&mut self, send: SendId, to: TrackId) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Send", |editor| {
            if to == TrackId::OUTPUT {
                return Err(EditError::WrongKind("a send goes to a bus"));
            }
            for old in editor.linked_sends(send)? {
                if let Err(error) = editor.check_way(old.track, to) {
                    if old.id == send {
                        return Err(error);
                    }
                    continue;
                }
                if old.to != to {
                    editor.put(old.id, Field::SEND_TO, Value::Object(to.0));
                }
            }
            Ok(())
        })
    }

    /// In the range of [`Self::set_volume`]. Undo takes it back, as everything else
    /// about a send.
    pub fn set_send_level(&mut self, send: SendId, decibels: f64) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Send Level", |editor| {
            editor.find_send(send)?;
            let level = match decibels {
                f64::NEG_INFINITY => crate::MIN_VOLUME_DB,
                decibels => Automated::Level(send).limit(finite(decibels)?),
            };
            editor.put(send, Field::LEVEL, level);
            Ok(())
        })
    }

    pub fn set_send_tap(&mut self, send: SendId, tap: Tap) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Send", |editor| {
            let value = (tap != Tap::PostPan).then(|| tap.number());
            for old in editor.linked_sends(send)? {
                editor.put(old.id, Field::TAP, value);
            }
            Ok(())
        })
    }

    pub fn bypass_send(&mut self, send: SendId, bypassed: bool) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Bypass Send", |editor| {
            for old in editor.linked_sends(send)? {
                editor.put(old.id, Field::BYPASSED, bypassed);
            }
            Ok(())
        })
    }

    pub fn remove_send(&mut self, send: SendId) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Remove Send", |editor| {
            for old in editor.linked_sends(send)? {
                editor.put(old.id, Field::DELETED, true);
            }
            Ok(())
        })
    }

    /// Gives buses or the main output a row in the tracks area, or takes it away.
    /// Their curves of automation are there.
    pub fn show_in_tracks(&mut self, tracks: &[TrackId], shown: bool) -> Result<(), EditError> {
        let label = match shown {
            true => title(tracks.len(), "Show Track", "Show {n} Tracks"),
            false => title(tracks.len(), "Hide Track", "Hide {n} Tracks"),
        };
        self.edit(ChangeKind::Edit, &label, |editor| {
            for track in tracks {
                if editor.find_track(*track)?.kind.has_clips()
                    || editor.project.stack_kind(*track).is_some()
                    || editor.find_track(*track)?.stack.is_some()
                {
                    return Err(EditError::WrongKind("this track is always shown"));
                }
                editor.put(*track, Field::SHOWN, shown);
            }
            Ok(())
        })
    }

    pub(super) fn find_send(&self, id: SendId) -> Result<BusSend, EditError> {
        let send = self.project.sends.get(&id);
        send.copied().ok_or(EditError::NoSuchSend(id))
    }

    /// Fails if the sound cannot go this way.
    fn check_way(&self, from: TrackId, to: TrackId) -> Result<(), EditError> {
        self.audio_path(from)?;
        if !matches!(
            self.find_track(to)?.kind,
            TrackKind::Bus | TrackKind::Output
        ) {
            return Err(EditError::WrongKind(
                "sound can go into a bus or the main output, not into another track",
            ));
        }
        if self.project.would_cycle(from, to) {
            return Err(EditError::Impossible(
                "the sound would go round in a circle, because that bus already leads here",
            ));
        }
        Ok(())
    }

    /// Gives a new track the sends of another one, with their automation.
    pub(super) fn copy_sends(
        &mut self,
        from: TrackId,
        to: TrackId,
        copies: &std::collections::BTreeMap<TrackId, TrackId>,
    ) -> Result<(), EditError> {
        for send in self.project.sends(from).to_vec() {
            let copy = SendId(self.new_id());
            let birth = Birth::Send {
                track: to,
                to: copies.get(&send.to).copied().unwrap_or(send.to),
            };
            self.put(copy, Field::BIRTH, birth);
            self.copy_values(send.id.0, copy.0, &[Field::BIRTH, Field::SEND_TO]);
            self.copy_points(Automated::Level(send.id), Automated::Level(copy))?;
        }
        Ok(())
    }
}
