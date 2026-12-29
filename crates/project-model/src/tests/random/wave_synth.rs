//! Songs with Wave Synths: they have the most knobs of all devices, amounts of modulations with
//! ids behind those of the knobs, and four names.

use super::*;

const TABLE: u16 = 4101;
/// LFO 1 to a target.
const AMOUNTS: u16 = 16384 + 4096;

fn synth(s: &mut Session, who: usize) -> Result<(), EditError> {
    if s.below(2) == 0 {
        return s.act(who);
    }
    let number = s.below(1000);
    let value = (number % 11) as f64 / 10.0;
    let tick = number as Ticks * BEAT / 8;
    let project = s.editors[who].project();
    let is_synth = |slot: &&crate::Slot| matches!(slot.device, Device::Instrument { .. });
    let slots: Vec<_> = (project.tracks_in_order().iter())
        .flat_map(|track| project.slots(track.id))
        .filter(is_synth)
        .map(|slot| (slot.id, slot.track))
        .collect();
    let action = s.below(12);
    let slot = s.pick(&slots).filter(|_| action > 0);
    let e = &mut s.editors[who];
    let Some((slot, track)) = slot else {
        let track = e.add_track(TrackKind::Instrument, "Synth", None)?;
        let name = "Wave Synth".into();
        let device = Device::Instrument { number: 3, name };
        return e.add_slot(track, device, None, None).map(drop);
    };
    let pair = AMOUNTS + 4 * (number % 3) as u16;
    let amount = Automated::Knob(slot, pair);
    match action {
        1 | 2 => e.turn_knobs(slot, &[(TABLE + (number % 3) as u16, Some(value))]),
        3 | 4 => e.group("Assign", |e| {
            let knobs = [(pair, value), (pair + 1, 1.0), (pair + 2, 0.0)];
            e.turn_knobs(slot, &knobs.map(|(id, value)| (id, Some(value))))
        }),
        5 if number.is_multiple_of(2) => {
            let id = pair + (number % 3) as u16;
            e.turn_knobs(slot, &[(id, Some(value))])
        }
        5 => e.group("Remove", |e| {
            e.turn_knobs(slot, &[pair, pair + 1, pair + 2].map(|id| (id, None)))?;
            e.delete_automation(&[amount])
        }),
        6 => e.add_points(amount, &[(tick, value)]).map(drop),
        7 => e
            .add_points(Automated::Knob(slot, TABLE), &[(tick, value)])
            .map(drop),
        8 | 9 => {
            let name = ["", "Bright", "Wobble"][number % 3];
            match number % 5 {
                4 => e.name_preset(slot, name),
                place => e.name_macro(slot, place, name),
            }
        }
        10 => e.duplicate_track(track, |_| true).map(drop),
        _ => e.remove_slot(slot),
    }
}

#[test]
fn everybody_ends_with_the_same_wave_synths() {
    let [mut named, mut loaded] = [0; 2];
    for seed in seed_range(200) {
        let mut session = Session::new(seed);
        session.run_with(synth);
        let editor = &session.editors[0];
        let project = editor.project();
        let slots = project.tracks_in_order().into_iter();
        let mut slots = slots.flat_map(|track| project.slots(track.id));
        // Nobody gets half of a modulation: its three values are those of one edit.
        for slot in slots.clone() {
            for pair in (0..3).map(|n| AMOUNTS + 4 * n) {
                let entry = |id| {
                    let field = crate::Field::parameter(id).unwrap();
                    editor.document().entry(slot.id.into(), field)
                };
                let mut edits: Vec<_> = (pair..pair + 3).filter_map(entry).collect();
                edits.dedup_by_key(|entry| entry.stamp);
                assert!(edits.len() < 2, "seed {seed}: {edits:?}");
            }
        }
        loaded += usize::from(slots.clone().any(|slot| !slot.preset.is_empty()));
        named += usize::from(slots.any(|slot| slot.macro_names.iter().any(|it| !it.is_empty())));
    }
    assert!(named > 100 && loaded > 40, "{named} and {loaded} of 200");
}
