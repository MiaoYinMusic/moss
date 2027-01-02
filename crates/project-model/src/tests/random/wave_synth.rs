//! Songs with Wave Synths: they have the most knobs of all devices, amounts of modulations with
//! ids behind those of the knobs, and four names.

use super::super::project_folder::Scratch;
use super::*;
use crate::Clock;
use crate::project_folder::read_log;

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

/// The three values of each modulation are those of one edit.
fn assert_no_half_modulation(editor: &Editor, seed: u64) {
    let project = editor.project();
    let slots = project.tracks_in_order().into_iter();
    for slot in slots.flat_map(|track| project.slots(track.id)) {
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
        assert_no_half_modulation(editor, seed);
        loaded += usize::from(slots.clone().any(|slot| !slot.preset.is_empty()));
        named += usize::from(slots.any(|slot| slot.macro_names.iter().any(|it| !it.is_empty())));
    }
    // About a half and a quarter of them, so far fewer than that is no chance.
    assert!(named > 60 && loaded > 15, "{named} and {loaded} of 200");
}

/// Moss stops while it writes what the others have sent, at any byte.
#[test]
fn a_cut_log_ends_with_the_same_wave_synths() {
    let mut torn = 0;
    for seed in seed_range(50) {
        let mut session = Session::new(seed);
        session.run_with(synth);
        let mut rng = SplitMix64(seed);
        let scratch = Scratch::new(&format!("wave-{seed}"));
        let (path, clock) = (scratch.project(), Clock::fixed(1_000_000));
        let mut e = Editor::create_with(&path, person(3), 500 << 40, clock.clone()).unwrap();
        session.publish(3, e.take_outgoing());
        session.deliver(0, true);
        let whole = &session.editors[0];
        let sent = || (1..).zip(session.changes.iter().cloned());
        let read = || fs::read(path.join("changes.log")).unwrap();
        let start = read().len();
        let mut coming = sent().peekable();
        while coming.peek().is_some() {
            let count = 1 + rng.below(100) as usize;
            e.receive(coming.by_ref().take(count)).unwrap();
        }
        drop(e);
        let log = read();
        for _ in 0..4 {
            let cut = start + rng.below((log.len() - start + 1) as u64) as usize;
            torn += usize::from(read_log(&log[..cut]).unwrap().length < cut);
            fs::write(path.join("changes.log"), &log[..cut]).unwrap();
            let opened = Editor::open_with(&path, person(3), 600 << 40, clock.clone());
            let mut e = opened.unwrap().0;
            // Nothing of the others counts as made here.
            let mut unsent = e.unsent();
            assert!(
                unsent.all(|it| it.id.session == 500 << 40),
                "seed {seed}, {cut}"
            );
            drop(unsent);
            assert_no_half_modulation(&e, seed);
            e.receive(sent().skip(e.seen() as usize)).unwrap();
            assert_eq!(e.document(), whole.document(), "seed {seed}, {cut}");
            assert_eq!(e.project(), whole.project(), "seed {seed}, {cut}");
        }
    }
    assert!(torn > 100, "{torn} of 200");
}
