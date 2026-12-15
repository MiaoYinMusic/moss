use crate::{
    Clip, ClipId, Device, EditError, Editor, Field, Loop, MAX_MIDI_FX, MidiEffect, NewNote, SlotId,
    TrackId, TrackKind,
};
use std::collections::{BTreeMap, BTreeSet};

impl Editor {
    pub(super) fn check_midi_track(&self, track: TrackId) -> Result<(), EditError> {
        if self.find_track(track)?.kind != TrackKind::Instrument {
            return Err(EditError::WrongKind(
                "choose a software instrument track for MIDI FX",
            ));
        }
        if let Some(slot) = self.project.instrument(track)
            && self.is_foreign(slot)
        {
            return Err(self.notes_locked(slot));
        }
        Ok(())
    }

    pub(super) fn midi_room(&self, track: TrackId) -> Result<(), EditError> {
        self.check_midi_track(track)?;
        if self.project.midi_slots(track).len() >= MAX_MIDI_FX {
            return Err(EditError::Impossible(
                "remove a MIDI effect first. A track has room for eight",
            ));
        }
        Ok(())
    }

    pub fn insert_midi_effect(
        &mut self,
        track: TrackId,
        effect: MidiEffect,
        index: Option<usize>,
    ) -> Result<SlotId, EditError> {
        self.add_slot(track, Device::MidiFx(effect), index, None)
    }

    pub fn load_midi_preset(&mut self, slot: SlotId, index: usize) -> Result<(), EditError> {
        let effect = self
            .find_slot(slot)?
            .device
            .midi_effect()
            .ok_or(EditError::WrongKind("choose a MIDI effect"))?;
        let knobs = effect
            .preset(index)
            .ok_or(EditError::OutOfRange("choose a preset in the list"))?;
        self.group("Load MIDI FX Preset", |e| e.turn_knobs(slot, &knobs))
    }

    /// Absolute pitches for one input key in Chord's Per Key mode.
    pub fn set_midi_chord(&mut self, slot: SlotId, key: u8, notes: &[u8]) -> Result<(), EditError> {
        if self.find_slot(slot)?.device.midi_effect() != Some(MidiEffect::Chord) {
            return Err(EditError::WrongKind("choose a Chord slot"));
        }
        if key > 127 || notes.len() > 6 || notes.iter().any(|n| *n > 127) {
            return Err(EditError::OutOfRange(
                "choose up to six pitches from 0 to 127",
            ));
        }
        let first = crate::midifx::chord_start(key);
        let mut knobs = vec![(3010, Some(1.))];
        knobs.extend((0..6).map(|i| (first + i, notes.get(i as usize).map(|&v| v.into()))));
        self.turn_knobs(slot, &knobs)
    }

    /// Bake only the named placements. Give aliases independent data first,
    /// because even identical source notes can land on different steps.
    pub fn apply_midi_effects(&mut self, ids: &[ClipId]) -> Result<(), EditError> {
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        for id in ids.iter().copied().collect::<BTreeSet<_>>() {
            let c = self.find_clip(id)?;
            self.check_notes(c.source)?;
            self.check_midi_track(c.track)?;
            if c.track != c.sound_from || c.pinned.is_some() {
                return Err(EditError::Impossible(
                    "choose an unpinned region on its instrument track",
                ));
            }
            if c.looped != Loop::Off && c.repeats_until > c.start + c.length {
                return Err(EditError::Impossible(
                    "turn off the region loop or make its repeats independent first",
                ));
            }
            if !self.project.has_midi_fx(c.track) {
                return Err(EditError::Impossible(
                    "turn on a MIDI effect on the region’s track first",
                ));
            }
            tracks.entry(c.track).or_default().push(c);
        }
        if tracks.is_empty() {
            return Err(EditError::Impossible("choose a MIDI region first"));
        }
        self.group("Apply MIDI Effects to Region", |e| {
            for (track, mut clips) in tracks {
                // Muted placements must neither feed an audible arpeggio
                // nor receive notes that were audible before the edit.
                clips.sort_by_key(|c| (c.muted, c.start, c.id));
                let consumes_pedal = e
                    .project
                    .midi_chain(track)
                    .is_some_and(|chain| chain.has_arp());
                for clips in clips.chunk_by(|a, b| a.muted == b.muted) {
                    let mut music = e.project.performance_of(clips);
                    e.project.process_midi(track, &mut music, clips);
                    let mut parts = vec![Vec::new(); clips.len()];
                    // One generated attack belongs to one region even when the
                    // selected regions overlap. Prefer a window that fits its gate.
                    let mut first = 0;
                    for n in music.notes {
                        while first < clips.len() && clips[first].repeats_until <= n.start {
                            first += 1;
                        }
                        let mut at = n.start;
                        while at < n.end {
                            let (i, clip) = clips
                                .iter()
                                .enumerate()
                                .skip(first)
                                .take_while(|(_, c)| c.start <= at)
                                .filter(|(_, c)| at < c.repeats_until)
                                .max_by_key(|(_, c)| c.repeats_until)
                                .ok_or(EditError::Impossible(
                                    "join the regions to fit the generated notes",
                                ))?;
                            let end = n.end.min(clip.repeats_until);
                            parts[i].push(NewNote {
                                start: at - clip.start + clip.source_start,
                                length: end - at,
                                key: n.key,
                                velocity: n.velocity,
                            });
                            at = end;
                        }
                    }
                    for (clip, notes) in clips.iter().zip(parts) {
                        e.write_midi_notes(clip, notes)?;
                        if consumes_pedal {
                            e.remove_midi_pedal(clip)?;
                        }
                    }
                }
                for slot in e.project.midi_slots(track).to_vec() {
                    if !slot.bypassed {
                        e.bypass_slot(slot.id, true)?;
                    }
                }
            }
            Ok(())
        })
    }

    fn remove_midi_pedal(&mut self, clip: &Clip) -> Result<(), EditError> {
        // write_midi_notes may have given an alias its own source.
        let source = self.find_clip(clip.id)?.source;
        let kind = crate::ControlKind::Controller(64);
        let controls = self.project.controls(source);
        let pedal = controls.iter().filter(|c| c.kind == kind);
        let carried = pedal
            .clone()
            .take_while(|c| c.tick < clip.source_start)
            .last();
        let remove: Vec<_> = pedal
            .filter(|c| (clip.source_start..clip.source_end).contains(&c.tick))
            .map(|c| c.id)
            .collect();
        self.delete_controls(source, &remove)?;
        // A trimmed region chases the pedal from its hidden beginning.
        if carried.is_some_and(|c| c.amount != 0.) {
            self.add_controls(
                source,
                &[crate::NewControl {
                    tick: clip.source_start,
                    kind,
                    amount: 0.,
                }],
            )?;
        }
        Ok(())
    }

    fn write_midi_notes(&mut self, c: &Clip, mut notes: Vec<NewNote>) -> Result<(), EditError> {
        if self
            .project
            .clips()
            .filter(|other| other.source == c.source)
            .count()
            > 1
        {
            self.make_independent(&[c.id])?;
        }
        let source = self.find_clip(c.id)?.source;
        let old = self.project.notes(source);
        let remove: Vec<_> = old
            .iter()
            .filter(|n| n.start < c.source_end && n.end() > c.source_start)
            .map(|n| n.id)
            .collect();
        // Trimming is reversible. Preserve the hidden halves of
        // strikes that cross the visible edges.
        for n in old
            .iter()
            .filter(|n| n.start < c.source_end && n.end() > c.source_start)
        {
            for (start, end) in [(n.start, c.source_start), (c.source_end, n.end())] {
                if start < end {
                    notes.push(NewNote {
                        start,
                        length: end - start,
                        key: n.key,
                        velocity: n.velocity,
                    });
                }
            }
        }
        let length = self.find_source(source)?.end;
        self.put(source, Field::LENGTH, length);
        self.delete_notes(source, &remove)?;
        self.add_notes(source, &notes)?;

        Ok(())
    }
}
