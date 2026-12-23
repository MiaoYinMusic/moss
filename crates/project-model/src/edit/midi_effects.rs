//! Configure and apply MIDI effects.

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
            return Err(self.locked(
                slot,
                format!("“{}”, the instrument of this track,", slot.device.name()),
                "put MIDI effects on an instrument track of your own, or choose Take Over if \
                 you have the plug-in",
            ));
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
        let first = crate::midi_effects::chord_start(key);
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
                clips.sort_by_key(|c| (c.muted, c.source, c.start - c.source_start, c.start));
                let arp = e
                    .project
                    .midi_chain(track)
                    .is_some_and(|chain| chain.has_arp());
                for clips in clips.chunk_by(|a, b| a.muted == b.muted) {
                    let mut windows = placements(clips);
                    // Only an arpeggiator needs the whole chord. Other effects
                    // transform the notes of each placement independently.
                    windows.sort_by_key(|(c, _)| (c.start, c.id));
                    for group in windows.chunk_by(|_, _| arp) {
                        e.bake_windows(track, group, arp)?;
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

    fn bake_windows(
        &mut self,
        track: TrackId,
        windows: &[(Clip, Vec<ClipId>)],
        arp: bool,
    ) -> Result<(), EditError> {
        let clips = windows.iter().map(|(c, _)| c);
        let mut music = self.project.performance_of(clips.clone());
        self.project.process_midi(track, &mut music, clips);
        let mut parts = vec![Vec::new(); windows.len()];
        let mut first = 0;
        for n in music.notes {
            while first < windows.len() && windows[first].0.repeats_until <= n.start {
                first += 1;
            }
            // A generated step needs one home for its entire gate.
            let (i, (clip, _)) = windows
                .iter()
                .enumerate()
                .skip(first)
                .take_while(|(_, (c, _))| c.start <= n.start)
                .filter(|(_, (c, _))| c.repeats_until >= n.end)
                .max_by_key(|(_, (c, _))| c.repeats_until)
                .ok_or(EditError::Impossible(
                    "join the regions to fit the generated notes",
                ))?;
            parts[i].push(NewNote {
                start: n.start - clip.start + clip.source_start,
                length: n.end - n.start,
                key: n.key,
                velocity: n.velocity,
                hold: n.hold,
            });
        }
        for ((clip, ids), notes) in windows.iter().zip(parts) {
            if self
                .project
                .clips()
                .filter(|c| c.source == clip.source)
                .count()
                > ids.len()
            {
                self.make_independent(ids)?;
            }
            self.write_midi_notes(clip, notes)?;
            if arp {
                self.remove_midi_pedal(clip)?;
            }
        }
        Ok(())
    }

    fn remove_midi_pedal(&mut self, clip: &Clip) -> Result<(), EditError> {
        // A selected alias may now have its own source.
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
                &[crate::NewControl::new(clip.source_start, kind, 0.)],
            )?;
        }
        Ok(())
    }

    fn write_midi_notes(&mut self, c: &Clip, mut notes: Vec<NewNote>) -> Result<(), EditError> {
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
                        ..NewNote::from(n)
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

// Playback joins contiguous views of the same source at the same offset.
// Keep those views on one source when detaching them from other aliases.
fn placements(clips: &[Clip]) -> Vec<(Clip, Vec<ClipId>)> {
    let mut result: Vec<(Clip, Vec<ClipId>)> = Vec::new();
    for c in clips {
        if let Some((last, ids)) = result.last_mut()
            && c.source == last.source
            && c.start - c.source_start == last.start - last.source_start
            && c.start <= last.repeats_until
        {
            last.source_end = last.source_end.max(c.source_end);
            last.repeats_until = last.repeats_until.max(c.repeats_until);
            last.length = last.repeats_until - last.start;
            ids.push(c.id);
        } else {
            result.push((c.clone(), vec![c.id]));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TICKS_PER_QUARTER as BEAT, Ticks};

    fn pad() -> (Editor, TrackId, ClipId) {
        let mut e = crate::demo::editor(0, 7);
        let track = e.add_track(TrackKind::Instrument, "Pad", None).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * BEAT, "Pad").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(
            source,
            &[NewNote {
                hold: Default::default(),
                start: 0,
                length: 4 * BEAT,
                key: 60,
                velocity: 90,
            }],
        )
        .unwrap();
        let slot = e
            .insert_midi_effect(track, MidiEffect::Transposer, None)
            .unwrap();
        e.turn_knobs(slot, &[(3020, Some(12.))]).unwrap();
        (e, track, clip)
    }

    #[test]
    fn applying_keeps_one_gate_across_a_split() {
        let (mut e, t, a) = pad();
        let b = e.split_clips(&[a], 2 * BEAT).unwrap()[0];
        let before = e.project().performance(t);
        assert_eq!(before.notes.len(), 1);
        e.apply_midi_effects(&[a, b]).unwrap();
        assert_eq!(e.project().performance(t), before);
    }

    #[test]
    fn applying_keeps_a_shorter_layers_notes_on_that_layer() {
        let (mut e, t, a) = pad();
        let b = e.add_midi_clip(t, BEAT, BEAT, "Upper").unwrap();
        let source = e.project().clip(b).unwrap().source;
        e.add_notes(
            source,
            &[NewNote {
                hold: Default::default(),
                start: BEAT,
                length: BEAT,
                key: 64,
                velocity: 90,
            }],
        )
        .unwrap();
        assert_eq!(e.project().performance(t).notes.len(), 2);
        e.apply_midi_effects(&[a, b]).unwrap();
        e.mute_clips(&[b], true).unwrap();
        let notes = e.project().performance(t).notes;
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].key, 72);
    }

    #[test]
    fn applying_to_regions_side_by_side_never_changes_what_plays() {
        let mut seed = 12345u64;
        let mut dice = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as Ticks
        };
        for round in 0..600 {
            let effect = MidiEffect::ALL[round % MidiEffect::ALL.len()];
            let mut e = crate::demo::editor(0, 7);
            let track = e.add_track(TrackKind::Instrument, "Pad", None).unwrap();
            let mut ids = Vec::new();
            let mut at = 0;
            for _ in 0..=dice(3) {
                let length = (1 + dice(4)) * BEAT;
                let clip = e.add_midi_clip(track, at, length, "Pad").unwrap();
                let source = e.project().clip(clip).unwrap().source;
                let notes: Vec<_> = (0..=dice(5))
                    .map(|_| {
                        let start = dice(8) * BEAT / 2 % length;
                        NewNote {
                            hold: Default::default(),
                            start,
                            length: ((1 + dice(6)) * BEAT / 2).min(length - start),
                            key: 60 + dice(6) as u8,
                            velocity: 60 + dice(40) as u8,
                        }
                    })
                    .collect();
                e.add_notes(source, &notes).unwrap();
                ids.push(clip);
                if length > BEAT && dice(3) == 0 {
                    ids.extend(e.split_clips(&[clip], at + BEAT).unwrap());
                }
                at += length;
            }
            let slot = e.insert_midi_effect(track, effect, None).unwrap();
            let knobs: &[_] = match effect {
                MidiEffect::Transposer => &[(3020, Some(3.)), (3021, Some(1.))],
                MidiEffect::Randomizer => &[(3050, Some(5.))],
                _ => &[],
            };
            e.turn_knobs(slot, knobs).unwrap();
            let before = e.project().performance(track).notes;
            e.apply_midi_effects(&ids).unwrap();
            let after = e.project().performance(track).notes;
            assert_eq!(after, before, "round {round}, {effect:?}");
        }
    }
}
