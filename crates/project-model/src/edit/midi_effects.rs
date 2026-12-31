//! Configure and apply MIDI effects.

use crate::{
    ChangeKind, Clip, ClipId, Device, DrawnSteps, EditError, Editor, Field, Hold, Loop,
    MAX_MIDI_FX, MidiChain, MidiEffect, NewNote, Performance, PlayNote, SlotId, Ticks, TrackId,
    TrackKind, Value,
};
use std::collections::{BTreeMap, BTreeSet};

type Placement = (Clip, Vec<ClipId>);
const JOIN: EditError = EditError::Impossible("join the regions to fit the generated notes");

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
        let effect = self.find_slot(slot)?.device.midi_effect();
        let effect = effect.ok_or(EditError::WrongKind("choose a MIDI effect"))?;
        let knobs = effect.preset(index);
        let knobs = knobs.ok_or(EditError::OutOfRange("choose a preset in the list"))?;
        let knobs: Vec<_> = (knobs.into_iter())
            .map(|(id, value)| (id, Some(value)))
            .collect();
        self.write_midi_preset(slot, &knobs)
    }

    /// The knobs of a preset, some of them perhaps where somebody wants them instead. `None` is
    /// where a new effect has it. Of two people who load two presets at once, all hear one of the
    /// two whole. What stands where it does in a new effect goes from the song. The same preset
    /// again is no step for Cmd-Z.
    pub fn write_midi_preset(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, Option<f64>)],
    ) -> Result<(), EditError> {
        let there = self.find_slot(slot)?;
        let effect = there.device.midi_effect();
        let effect = effect.ok_or(EditError::WrongKind("choose a MIDI effect"))?;
        let usual = |id| effect.usual(id).map(f64::from);
        let stands = |id| there.knobs.get(&id).copied().or_else(|| usual(id));
        let is_there = |&(id, value): &(u16, Option<f64>)| {
            let wanted = value.or_else(|| usual(id));
            stands(id) == wanted
        };
        if knobs.iter().all(is_there) {
            return Ok(());
        }
        let stored = |&(id, value): &(u16, Option<f64>)| {
            (id, value.filter(|value| usual(id) != Some(*value)))
        };
        let knobs: Vec<_> = knobs.iter().map(stored).collect();
        self.group("Load MIDI FX Preset", |e| e.set_knobs(slot, &knobs))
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

    /// Draws steps of an arpeggiator, all in one step of the history. They count again even
    /// where nothing changes: of two people who draw over the same steps at once, one has
    /// drawn all of them.
    pub fn set_midi_steps(&mut self, drawn: &DrawnSteps) -> Result<(), EditError> {
        let slot = self.find_slot(drawn.slot)?;
        if slot.device.midi_effect() != Some(MidiEffect::Arpeggiator) {
            return Err(EditError::WrongKind("choose an Arpeggiator slot"));
        }
        self.check_slot(&slot)?;
        let range = drawn.lane.range();
        let is_step =
            |(step, value): (&usize, &i32)| *step < crate::MIDI_STEPS && range.contains(value);
        if !drawn.values.iter().all(is_step) {
            return Err(EditError::OutOfRange(
                "choose steps from 1 to 32 and values inside the range of their lane",
            ));
        }
        let label = format!("Change {}", slot.device.name());
        self.edit(ChangeKind::Plugin, &label, |e| {
            for (id, value) in drawn.fields() {
                let field = Field::parameter(id);
                let field = field.ok_or(EditError::OutOfRange("there is no such knob"))?;
                // To unset what was never set says nothing, and would not win over a step that
                // somebody else draws meanwhile.
                let nothing = match e.document.entry(slot.id.0, field) {
                    Some(_) => Value::Unset,
                    None => Value::Number(drawn.lane.neutral().into()),
                };
                e.put_again(slot.id.0, field, value.map_or(nothing, Value::Number));
            }
            Ok(())
        })
    }

    /// Bake only the named placements. Give aliases independent data first,
    /// because even identical source notes can land on different steps.
    pub fn apply_midi_effects(&mut self, ids: &[ClipId]) -> Result<(), EditError> {
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        for id in ids.iter().copied().collect::<BTreeSet<_>>() {
            let c = self.find_clip(id)?;
            // The MIDI effects of the track are off afterwards, also for these.
            let layers = self.project.layers.get(&c.track);
            if let Some(main) = layers.and_then(|clips| clips.first()?.above) {
                return Err(EditError::MidiFromAbove {
                    track: self.find_track(c.track)?.name.clone(),
                    stack: self.find_track(main)?.name.clone(),
                });
            }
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
                let chain = e.project.midi_chain(track).unwrap();
                let live = { e.project.clips_on(track) }
                    .filter(|c| !c.muted && c.sound_from == track && c.pinned.is_none());
                let joined = e.project.performance_of(live).joined;
                for clips in clips.chunk_by(|a, b| a.muted == b.muted) {
                    let mut windows = placements(clips);
                    windows.sort_by_key(|(c, _)| (c.start, c.id));
                    if chain.has_arp() {
                        e.bake_windows(&chain, windows, &joined)?;
                    } else {
                        for group in e.held_groups(windows) {
                            e.bake_windows(&chain, group, &joined)?;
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

    // Follow held keys and pedals across a cut, keeping stacked layers apart.
    fn held_groups(&self, windows: Vec<Placement>) -> Vec<Vec<Placement>> {
        let mut groups: Vec<Vec<Placement>> = Vec::new();
        let mut ending = BTreeMap::<_, BTreeSet<usize>>::new();
        for window in windows {
            let c = &window.0;
            let candidates = ending.entry(c.start).or_default();
            let group = candidates.iter().copied().find(|&i| {
                let last = &groups[i].last().unwrap().0;
                self.project
                    .performance_of([last, c])
                    .joined
                    .contains(&c.start)
            });
            let i = group.unwrap_or_else(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            candidates.remove(&i);
            ending.entry(c.repeats_until).or_default().insert(i);
            groups[i].push(window);
        }
        groups
    }

    /// `joined` are the edges of the track over which something held goes on.
    fn bake_windows(
        &mut self,
        chain: &MidiChain,
        windows: Vec<Placement>,
        joined: &BTreeSet<Ticks>,
    ) -> Result<(), EditError> {
        let (clips, ids): (Vec<_>, Vec<_>) = windows.into_iter().unzip();
        let mut pairs = Vec::new();
        let music = self.project.music_to_join(&clips, &mut pairs);
        let cut = joined.difference(&music.joined);
        let cut: BTreeSet<_> = cut.filter(|_| !clips[0].muted).copied().collect();
        let mut rests = BTreeMap::new();
        for (head, rest) in pairs {
            // As in `one_per_key`, the latest strike goes on to the furthest end.
            let last = rests
                .entry((rest.start, rest.key))
                .or_insert((head.start, rest));
            if (head.start, rest.end) > (last.0, last.1.end) {
                *last = (head.start, rest);
            }
        }
        let mut parts = vec![Vec::new(); clips.len()];
        let mut first = 0;
        for (n, input) in mapped_notes(chain, music, &clips, &cut)? {
            while first < clips.len() && clips[first].repeats_until <= n.start {
                first += 1;
            }
            // A generated step needs one home for its entire gate.
            let (i, _) = clips
                .iter()
                .enumerate()
                .skip(first)
                .take_while(|(_, c)| c.start <= n.start)
                .filter(|(_, c)| !chain.has_arp() || c.repeats_until >= n.end)
                .max_by_key(|(_, c)| c.repeats_until)
                .ok_or(JOIN)?;
            let mut from = input
                .filter(|w| w.start == n.start)
                .and_then(|w| w.hold.from);
            let mut velocity = n.velocity;
            for (i, clip) in clips.iter().enumerate().skip(i) {
                let start = n.start.max(clip.start);
                let end = n.end.min(clip.repeats_until);
                let (to, next_velocity) = if end == n.end {
                    (input.filter(|w| w.end == end).and_then(|w| w.hold.to), 0)
                } else if let Some(w) = input.filter(|w| w.start < end && end < w.end) {
                    let (_, rest) = rests.get(&(end, w.key)).ok_or(JOIN)?;
                    (
                        rest.hold.from,
                        if rest.velocity == 0 { 0 } else { n.velocity },
                    )
                } else {
                    // Only an echo or delay crossed here. It has no attack of its own behind the cut.
                    (Some(self.new_id()), 0)
                };
                parts[i].push(NewNote {
                    start: start - clip.start + clip.source_start,
                    length: end - start,
                    key: n.key,
                    velocity,
                    hold: Hold { from, to },
                });
                if end == n.end {
                    break;
                }
                from = to;
                velocity = next_velocity;
            }
        }
        for ((clip, ids), notes) in clips.iter().zip(ids).zip(parts) {
            if self
                .project
                .clips()
                .filter(|c| c.source == clip.source)
                .count()
                > ids.len()
            {
                self.make_independent(&ids)?;
            }
            self.write_midi_notes(clip, notes)?;
            if chain.has_arp() {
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
                    let mut hold = n.hold;
                    if start != n.start {
                        // Keep a hidden release silent without tying it to the old attack.
                        hold.from = (n.velocity == 0).then(|| self.new_id());
                    }
                    if end != n.end() {
                        hold.to = None;
                    }
                    notes.push(NewNote {
                        start,
                        length: end - start,
                        hold,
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

// What these regions play through the effects, each note with the strike that it
// comes from. Over the edges in `cut`, something held goes on, maybe between two other regions.
fn mapped_notes(
    chain: &MidiChain,
    mut music: Performance,
    clips: &[Clip],
    cut: &BTreeSet<Ticks>,
) -> Result<Vec<(PlayNote, Option<PlayNote>)>, EditError> {
    let held = |id: Option<_>, tick| id.is_some() && cut.contains(&tick);
    let (mut notes, mut controls) = (music.notes.iter(), music.controls.iter());
    if chain.has_arp()
        && (notes.any(|n| held(n.hold.from, n.start) || held(n.hold.to, n.end))
            || controls.any(|c| held(c.hold.from.or(c.hold.to), c.tick)))
    {
        return Err(JOIN);
    }
    let ends = music.midi_ends(clips);
    let input = music.notes.clone();
    music.notes.retain(|n| n.velocity != 0);
    chain.clone().process(&mut music, ends.iter().copied());
    // No step of an arpeggio is the key that is held.
    if chain.has_arp() || clips.len() == 1 && input.iter().all(|n| n.hold == Hold::default()) {
        return Ok(music.notes.into_iter().map(|n| (n, None)).collect());
    }
    let alone = input.into_iter().map(|w| {
        let velocity = w.velocity.max(1);
        let mut one = Performance {
            notes: vec![PlayNote { velocity, ..w }],
            ..Default::default()
        };
        chain.clone().process(&mut one, ends.iter().copied());
        (w, one.notes)
    });
    let alone: Vec<_> = alone.collect();
    // The last strike on a pitch wins.
    let strikes = alone.iter().filter(|(w, _)| w.velocity != 0);
    let strikes = strikes.flat_map(|(w, own)| own.iter().map(|n| ((n.start, n.key), *w)));
    let mut strikes: BTreeMap<_, _> = strikes.collect();
    let mut notes: Vec<_> = { music.notes.into_iter() }
        .map(|n| (n, strikes.remove(&(n.start, n.key))))
        .collect();
    let mut silent = Vec::new();
    for (w, own) in alone {
        let comes = held(w.hold.from, w.start);
        let goes = held(w.hold.to, w.end);
        let is_cut = comes || goes;
        // Its part in the other region would get other notes, or strike them again.
        if is_cut && !chain.is_steady() {
            return Err(JOIN);
        }
        for mut n in own {
            let is_it = |(o, by): &(PlayNote, Option<PlayNote>)| {
                (o.start, o.key, *by) == (n.start, n.key, Some(w)) && (!goes || o.end == n.end)
            };
            if w.velocity != 0 {
                // With two keys on one pitch, nobody knows here which one goes on there.
                if is_cut && !notes.iter().any(is_it) {
                    return Err(JOIN);
                }
            } else if n.start == w.start {
                // It lengthens a strike outside of these regions, up to the next one here.
                let next = |(s, _): &&(PlayNote, Option<PlayNote>)| {
                    s.key == n.key && s.start < n.end && n.start < s.end
                };
                if let Some((s, by)) = notes.iter().find(next) {
                    if comes && s.start == n.start && by.is_some_and(|w| w.hold.from.is_some()) {
                        return Err(JOIN);
                    }
                    n.end = s.start;
                }
                if n.start < n.end {
                    n.velocity = 0;
                    silent.push((n, Some(w)));
                }
            }
        }
    }
    notes.append(&mut silent);
    notes.sort_by_key(|(n, _)| (n.start, n.key));
    Ok(notes)
}

// Playback joins contiguous views of the same source at the same offset.
// Keep those views on one source when detaching them from other aliases.
fn placements(clips: &[Clip]) -> Vec<Placement> {
    let mut result: Vec<Placement> = Vec::new();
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
    use crate::TICKS_PER_QUARTER as BEAT;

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

    fn held_key(velocity: u8) -> (Editor, TrackId, [ClipId; 2]) {
        let mut e = crate::demo::editor(0, 7);
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let edge = Some(e.new_id());
        let head = NewNote {
            start: BEAT - 1000,
            length: 1000,
            key: 60,
            velocity: 88,
            hold: Hold {
                from: None,
                to: edge,
            },
        };
        let rest = NewNote {
            start: BEAT,
            length: if velocity == 0 { 500 } else { 4000 },
            velocity,
            hold: Hold {
                from: edge,
                to: None,
            },
            ..head
        };
        let ids = [(0, head), (BEAT, rest)].map(|(start, note)| {
            let id = e.add_midi_clip(track, start, BEAT, "").unwrap();
            let take = crate::NewMidiTake {
                start,
                end: start + BEAT,
                notes: vec![note],
                ..Default::default()
            };
            e.record_midi_takes(track, Some(id), &[take], Some(0))
                .unwrap()
        });
        (e, track, ids)
    }

    fn heard(e: &Editor, t: TrackId) -> Vec<(Ticks, Ticks, u8, u8)> {
        e.project()
            .performance(t)
            .notes
            .iter()
            .map(|n| (n.start, n.end, n.key, n.velocity))
            .collect()
    }

    #[test]
    fn applying_a_transposer_keeps_one_strike_and_the_late_release_in_the_chosen_takes() {
        let results = [88, 0].map(|velocity| {
            let (mut e, t, ids) = held_key(velocity);
            let slot = e
                .insert_midi_effect(t, MidiEffect::Transposer, None)
                .unwrap();
            e.turn_knobs(slot, &[(3020, Some(12.))]).unwrap();
            let before = heard(&e, t);
            e.apply_midi_effects(&ids).unwrap();
            (before, heard(&e, t))
        });
        assert_eq!(
            results.each_ref().map(|r| &r.1),
            results.each_ref().map(|r| &r.0)
        );
    }

    #[test]
    fn applying_to_either_side_keeps_the_original_key_connected_to_its_neighbour() {
        for velocity in [88, 0] {
            for side in 0..2 {
                for effect in [
                    MidiEffect::Velocity,
                    MidiEffect::Chord,
                    MidiEffect::Transposer,
                ] {
                    let (mut e, t, ids) = held_key(velocity);
                    let slot = e.insert_midi_effect(t, effect, None).unwrap();
                    match effect {
                        MidiEffect::Velocity => e.turn_knobs(slot, &[(3031, Some(50.))]).unwrap(),
                        MidiEffect::Transposer => e.turn_knobs(slot, &[(3020, Some(12.))]).unwrap(),
                        _ => (),
                    }
                    let before = heard(&e, t);
                    e.apply_midi_effects(&[ids[side]]).unwrap();
                    if effect == MidiEffect::Transposer {
                        e.bypass_slot(slot, false).unwrap();
                        e.apply_midi_effects(&[ids[1 - side]]).unwrap();
                        assert_eq!(heard(&e, t), before);
                    } else {
                        let original = |notes: &[(Ticks, Ticks, u8, u8)]| {
                            notes
                                .iter()
                                .filter(|n| n.2 == 60)
                                .map(|n| (n.0, n.1))
                                .collect::<Vec<_>>()
                        };
                        assert_eq!(
                            original(&heard(&e, t)),
                            original(&before),
                            "{effect:?}, side {side}, velocity {velocity}"
                        );
                    }
                }
            }
        }
    }

    fn refused(e: &mut Editor, ids: &[ClipId]) {
        let before = e.project().clone();
        e.take_outgoing();
        let result = e.apply_midi_effects(ids);
        assert!(matches!(
            result,
            Err(EditError::Impossible(
                "join the regions to fit the generated notes"
            ))
        ));
        assert!(e.take_outgoing().is_empty());
        assert!(*e.project() == before);
    }

    #[test]
    fn steps_echoes_and_chance_are_refused_for_half_a_held_key_unless_one_side_is_muted() {
        for effect in [
            MidiEffect::Arpeggiator,
            MidiEffect::NoteRepeater,
            MidiEffect::Randomizer,
        ] {
            for side in 0..2 {
                let (mut e, t, ids) = held_key(88);
                e.insert_midi_effect(t, effect, None).unwrap();
                refused(&mut e, &[ids[side]]);
                e.mute_clips(&[ids[0]], true).unwrap();
                e.apply_midi_effects(&[ids[side]]).unwrap();
            }
        }
    }

    #[test]
    fn an_arpeggiator_needs_both_sides_only_if_the_chosen_regions_hold_a_key_or_pedal() {
        let (mut e, t, ids) = held_key(88);
        let top = e.add_midi_clip(t, BEAT, BEAT, "").unwrap();
        let source = e.project().clip(top).unwrap().source;
        let note = NewNote {
            start: BEAT,
            length: BEAT,
            key: 72,
            velocity: 90,
            hold: Hold::default(),
        };
        e.add_notes(source, &[note]).unwrap();
        e.insert_midi_effect(t, MidiEffect::Arpeggiator, None)
            .unwrap();
        for id in ids {
            refused(&mut e, &[id]);
        }
        let notes =
            |e: &Editor| ids.map(|id| e.project().notes(e.project().clip(id).unwrap().source));
        let before = notes(&e);
        e.apply_midi_effects(&[top]).unwrap();
        assert!(e.project().notes(source).len() > 1);
        assert_eq!(notes(&e), before);

        let mut e = crate::demo::editor(0, 7);
        let t = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let edge = Some(e.new_id());
        let ids = [0, BEAT].map(|tick| {
            let id = e.add_midi_clip(t, tick, BEAT, "").unwrap();
            let source = e.project().clip(id).unwrap().source;
            let mut pedal = crate::NewControl::new(tick, crate::ControlKind::Controller(64), 1.);
            if tick == 0 {
                pedal.hold.to = edge;
            } else {
                pedal.hold.from = edge;
            }
            e.add_controls(source, &[pedal]).unwrap();
            id
        });
        e.insert_midi_effect(t, MidiEffect::Arpeggiator, None)
            .unwrap();
        for id in ids {
            refused(&mut e, &[id]);
        }
    }

    #[test]
    fn applying_to_a_held_key_leaves_an_alias_alone_and_undo_restores_the_original_notes() {
        let (mut e, track, [a, b]) = held_key(0);
        let target = crate::ClipTarget {
            clip: a,
            track,
            start: 4 * BEAT,
        };
        let alias = e.copy_clips(&[target], true).unwrap()[0];
        let notes = |e: &Editor, id| e.project().notes(e.project().clip(id).unwrap().source);
        let original = [a, b].map(|id| notes(&e, id));
        e.insert_midi_effect(track, MidiEffect::Chord, None)
            .unwrap();
        let before = heard(&e, track);
        e.apply_midi_effects(&[a, b]).unwrap();
        assert_eq!(notes(&e, alias), original[0]);
        assert_eq!(&heard(&e, track)[..3], &before[..3]);
        e.undo(crate::UndoScope::Edits).unwrap();
        assert_eq!(heard(&e, track), before);
        assert_eq!([a, b].map(|id| notes(&e, id)), original);
    }

    #[test]
    fn applying_to_two_or_three_trimmed_regions_maps_each_held_key_only_at_its_strike() {
        let mut seed = 12345u64;
        let mut dice = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as Ticks
        };
        for round in 0..180 {
            let effect = MidiEffect::ALL[round % MidiEffect::ALL.len()];
            let mut e = crate::demo::editor(0, 7);
            let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let mut ids = Vec::new();
            let mut from = [None; 2];
            let last = 1 + dice(2);
            let mut at = 5 * BEAT;
            for i in 0..=last {
                let length = BEAT + dice(BEAT as u64);
                let clip = e.add_midi_clip(track, 0, length + BEAT, "").unwrap();
                let source = e.project().clip(clip).unwrap().source;
                let notes = [61, 62].map(|key| {
                    let start = if i == 0 { dice(4) * BEAT / 8 } else { 0 };
                    let end = if i == last {
                        1 + dice(length as u64)
                    } else {
                        length
                    };
                    let to = (i < last).then(|| e.new_id());
                    let velocity = if i == last && dice(2) == 0 {
                        0
                    } else {
                        60 + dice(40) as u8
                    };
                    let from = std::mem::replace(&mut from[key as usize - 61], to);
                    NewNote {
                        start: start + BEAT,
                        length: end - start,
                        key,
                        velocity,
                        hold: Hold { from, to },
                    }
                });
                e.add_notes(source, &notes).unwrap();
                e.trim_left(&[(clip, BEAT)]).unwrap();
                e.move_clips(&[crate::ClipTarget {
                    clip,
                    track,
                    start: at,
                }])
                .unwrap();
                ids.push(clip);
                at += length;
            }
            let slot = e.insert_midi_effect(track, effect, None).unwrap();
            match effect {
                MidiEffect::Transposer => {
                    e.turn_knobs(slot, &[(3021, Some(1.))]).unwrap();
                    if dice(2) == 0 {
                        e.add_points(
                            crate::Automated::Knob(slot, 3020),
                            &[(5 * BEAT, 0.5), (6 * BEAT, 0.75)],
                        )
                        .unwrap();
                    }
                }
                MidiEffect::Randomizer => e
                    .turn_knobs(slot, &[(3050, Some(5.)), (3052, Some(480.))])
                    .unwrap(),
                MidiEffect::NoteRepeater => e.turn_knobs(slot, &[(3043, Some(3.))]).unwrap(),
                _ => (),
            }
            let before = heard(&e, track);
            e.take_outgoing();
            if let Err(err) = e.apply_midi_effects(&ids) {
                assert_eq!(effect, MidiEffect::Arpeggiator, "{err:?}");
                assert!(matches!(
                    err,
                    EditError::Impossible("join the regions to fit the generated notes")
                ));
                assert!(e.take_outgoing().is_empty());
            }
            assert_eq!(heard(&e, track), before, "round {round}, {effect:?}");
        }
    }

    #[test]
    fn applying_inside_a_trim_keeps_only_the_original_outer_ends_on_hidden_notes() {
        let (mut e, t, a) = pad();
        let source = e.project().clip(a).unwrap().source;
        let hold = Hold {
            from: Some(e.new_id()),
            to: Some(e.new_id()),
        };
        let original = NewNote {
            key: 62,
            hold,
            ..NewNote::from(&e.project().notes(source)[0])
        };
        e.add_notes(
            source,
            &[
                original,
                NewNote {
                    key: 63,
                    velocity: 0,
                    ..original
                },
            ],
        )
        .unwrap();
        e.trim_left(&[(a, BEAT)]).unwrap();
        e.trim_right(&[(a, 3 * BEAT)]).unwrap();
        e.apply_midi_effects(&[a]).unwrap();
        let notes = e.project().notes(source);
        let hidden: Vec<_> = notes
            .iter()
            .filter(|n| n.key == 62)
            .map(|n| n.hold)
            .collect();
        assert_eq!(
            hidden,
            [Hold { to: None, ..hold }, Hold { from: None, ..hold }]
        );
        assert!(
            notes
                .iter()
                .all(|n| n.velocity > 0 || n.hold.from.is_some())
        );
        assert_eq!(heard(&e, t).len(), 2);
    }

    #[test]
    fn a_pedal_keeps_the_echoes_going_but_only_their_starts_sound_on_their_own() {
        let mut e = crate::demo::editor(0, 7);
        let t = e.add_track(TrackKind::Instrument, "Pad", None).unwrap();
        let edge = Some(e.new_id());
        let [a, b] = [0, BEAT].map(|tick| {
            let id = e.add_midi_clip(t, tick, BEAT, "").unwrap();
            let source = e.project().clip(id).unwrap().source;
            let mut pedal = crate::NewControl::new(tick, crate::ControlKind::Controller(64), 1.);
            if tick == 0 {
                pedal.hold.to = edge;
                e.add_notes(
                    source,
                    &[NewNote {
                        start: BEAT / 4,
                        length: BEAT / 2,
                        key: 60,
                        velocity: 90,
                        hold: Default::default(),
                    }],
                )
                .unwrap();
            } else {
                pedal.hold.from = edge;
            }
            e.add_controls(source, &[pedal]).unwrap();
            id
        });
        e.insert_midi_effect(t, MidiEffect::NoteRepeater, None)
            .unwrap();
        let before = heard(&e, t);
        e.apply_midi_effects(&[a, b]).unwrap();
        assert_eq!(heard(&e, t), before);
        let notes = e.project().notes(e.project().clip(b).unwrap().source);
        assert_eq!(notes[0].velocity, 0);
        assert_ne!(notes[0].hold.from, edge);
        e.mute_clips(&[a], true).unwrap();
        assert_eq!(heard(&e, t), before[2..]);
    }

    #[test]
    fn of_two_held_keys_on_one_pitch_the_later_one_goes_on_and_one_region_alone_is_refused() {
        let (mut e, t, [a, b]) = held_key(88);
        let edge = Some(e.new_id());
        for id in [a, b] {
            let source = e.project().clip(id).unwrap().source;
            let mut note = NewNote::from(&e.project().notes(source)[0]);
            note.key = 61;
            if id == a {
                note.hold.to = edge;
            } else {
                note.hold.from = edge;
                note.velocity = 0;
            }
            e.add_notes(source, &[note]).unwrap();
        }
        let slot = e
            .insert_midi_effect(t, MidiEffect::Transposer, None)
            .unwrap();
        // Notes outside the scale go up, so both keys become a D.
        e.turn_knobs(
            slot,
            &[(3020, Some(1.)), (3021, Some(1.)), (4288, Some(1.))],
        )
        .unwrap();
        refused(&mut e, &[a]);
        refused(&mut e, &[b]);
        let before = heard(&e, t);
        e.apply_midi_effects(&[a, b]).unwrap();
        let notes = e.project().notes(e.project().clip(b).unwrap().source);
        assert_eq!(notes[0].hold.from, edge);
        assert_eq!(notes[0].velocity, 0);
        assert_eq!(heard(&e, t), before);
    }

    #[test]
    fn only_the_matching_release_at_a_trim_can_supply_the_hold_of_a_chord() {
        let (mut e, t, [a, b]) = held_key(88);
        let source = e.project().clip(b).unwrap().source;
        let rest = NewNote::from(&e.project().notes(source)[0]);
        let mut other = NewNote {
            start: rest.start - 1,
            velocity: 0,
            ..rest
        };
        other.hold.from = Some(e.new_id());
        e.add_notes(source, &[other]).unwrap();
        e.insert_midi_effect(t, MidiEffect::Chord, None).unwrap();
        let before = heard(&e, t);
        e.apply_midi_effects(&[a, b]).unwrap();
        assert_eq!(heard(&e, t), before);
        let notes = e.project().notes(source);
        let shown = notes.iter().filter(|n| n.start == rest.start);
        assert_eq!(
            shown.map(|n| (n.hold.from, n.velocity)).collect::<Vec<_>>(),
            [(rest.hold.from, 88); 3]
        );
    }

    #[test]
    fn a_retrigger_before_the_edge_keeps_the_second_keys_release_when_both_were_held() {
        let (mut e, t, [a, b]) = held_key(88);
        let other = Some(e.new_id());
        for id in [a, b] {
            let source = e.project().clip(id).unwrap().source;
            let mut n = NewNote::from(&e.project().notes(source)[0]);
            if id == a {
                n.start -= 1000;
                n.length += 1000;
                n.hold.to = other;
            } else {
                n.velocity = 0;
                n.hold.from = other;
            }
            e.add_notes(source, &[n]).unwrap();
        }
        let source = e.project().clip(b).unwrap().source;
        let rest = e.project().notes(source)[0];
        e.insert_midi_effect(t, MidiEffect::Velocity, None).unwrap();
        let before = heard(&e, t);
        e.apply_midi_effects(&[a, b]).unwrap();
        assert_eq!(heard(&e, t), before);
        let saved = e.project().notes(source)[0];
        assert_eq!((saved.hold, saved.velocity), (rest.hold, rest.velocity));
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
