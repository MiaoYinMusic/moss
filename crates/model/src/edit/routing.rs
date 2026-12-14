//! Where the sound of tracks goes: outputs, buses and sends.

use super::{finite, title};
use crate::value::Birth;
use crate::{
    Automated, BusSend, ChangeKind, EditError, Editor, Field, SendId, Tap, TrackId, TrackKind,
    Value,
};

/// A track can have this many sends. The engine plays no more.
pub const MAX_SENDS: usize = 8;

impl Editor {
    /// Sends tracks into a bus, or with [`TrackId::OUTPUT`] to the main output.
    pub fn set_output(&mut self, tracks: &[TrackId], to: TrackId) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Output", |editor| {
            for track in tracks {
                if editor.find_track(*track)?.output.is_none() {
                    return Err(EditError::WrongKind(
                        "the main output goes to the sound card, and nowhere else",
                    ));
                }
                editor.check_way(*track, to)?;
                let value = (to != TrackId::OUTPUT).then_some(Value::Object(to.0));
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
            editor.check_way(track, to)?;
            let send = SendId(editor.new_id());
            editor.put(send, Field::BIRTH, Birth::Send { track, to });
            Ok(send)
        })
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
            let old = editor.find_send(send)?;
            if to == TrackId::OUTPUT {
                return Err(EditError::WrongKind("a send goes to a bus"));
            }
            editor.check_way(old.track, to)?;
            editor.put(send, Field::SEND_TO, Value::Object(to.0));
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
            editor.find_send(send)?;
            let value = (tap != Tap::PostPan).then(|| tap.number());
            editor.put(send, Field::TAP, value);
            Ok(())
        })
    }

    pub fn bypass_send(&mut self, send: SendId, bypassed: bool) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Bypass Send", |editor| {
            editor.find_send(send)?;
            editor.put(send, Field::BYPASSED, bypassed);
            Ok(())
        })
    }

    pub fn remove_send(&mut self, send: SendId) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Remove Send", |editor| {
            editor.find_send(send)?;
            editor.put(send, Field::DELETED, true);
            Ok(())
        })
    }

    /// Gives buses or the main output a row in the tracks area, or takes it away.
    /// Their curves of automation are there.
    pub fn show_in_tracks(&mut self, tracks: &[TrackId], shown: bool) -> Result<(), EditError> {
        let verb = if shown { "Show" } else { "Hide" };
        let label = title(verb, tracks.len(), "Track");
        self.edit(ChangeKind::Edit, &label, |editor| {
            for track in tracks {
                if editor.find_track(*track)?.kind.has_clips() {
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
        if !matches!(
            self.find_track(to)?.kind,
            TrackKind::Bus | TrackKind::Output
        ) {
            return Err(EditError::WrongKind(
                "sound can go into a bus or the main output, not into another track",
            ));
        }
        if self.project.reaches(to, from) {
            return Err(EditError::Impossible(
                "the sound would go round in a circle, because that bus already leads here",
            ));
        }
        Ok(())
    }

    /// Gives a new track the sends of another one, with their automation.
    pub(super) fn copy_sends(&mut self, from: TrackId, to: TrackId) -> Result<(), EditError> {
        for send in self.project.sends(from).to_vec() {
            let copy = SendId(self.new_id());
            let birth = Birth::Send {
                track: to,
                to: send.to,
            };
            self.put(copy, Field::BIRTH, birth);
            self.copy_values(send.id.0, copy.0, &[Field::BIRTH, Field::SEND_TO]);
            self.copy_points(Automated::Level(send.id), Automated::Level(copy))?;
        }
        Ok(())
    }
}
