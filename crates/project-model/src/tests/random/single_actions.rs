//! An agent takes back one action of a step. It has to go, or to stay for the same reason, as
//! if each action had been a step of its own.

use super::partial_undo::{act, state};
use super::*;
use crate::{Field, ObjectId, Value};

fn agent(task: u64) -> Agent {
    Agent {
        name: "Band".into(),
        task,
    }
}

/// What the agent has done: one change for each action, or a single one for all.
struct Work {
    session: Session,
    changes: Vec<ChangeId>,
}

const ACTIONS: usize = 4;
/// The first number of the undos.
const UNDOS: u64 = 100;

fn work(seed: u64, is_apart: bool) -> Work {
    let mut s = Session::with_people(seed, SplitMix64(seed), 2);
    for _ in 0..10 + s.below(20) {
        let who = s.below(2);
        act(&mut s, seed, who);
        s.exchange_now();
    }
    let mut anna = std::mem::replace(&mut s.editors[0], editor(3));
    let start = anna.history_len();
    // The session works in the editor that is within the gesture.
    let mut one = |e: &mut Editor| {
        std::mem::swap(e, &mut s.editors[0]);
        act(&mut s, seed, 0);
        std::mem::swap(e, &mut s.editors[0]);
        Ok(())
    };
    let mut changes = Vec::new();
    if is_apart {
        for i in 0..ACTIONS {
            anna.set_agent(Some(agent(i as u64 + 1)));
            let len = anna.history_len();
            anna.group("Mixed", &mut one).unwrap();
            let made = anna.changes_since(len).last().map(|change| change.id);
            changes.push(made.unwrap_or(ChangeId::NOBODY));
        }
    } else {
        anna.set_agent(Some(agent(1)));
        let all = |e: &mut Editor| {
            (0..ACTIONS).try_for_each(|i| {
                e.begin_action(&format!("act_{i}"));
                one(e)
            })
        };
        anna.group("Mixed", all).unwrap();
        changes.extend(anna.changes_since(start).map(|change| change.id));
    }
    anna.set_agent(None);
    s.editors[0] = anna;
    s.exchange_now();
    let mut later = SplitMix64(!seed);
    for _ in 0..later.below(3) {
        // How much is sent decides how far that has drawn random numbers.
        s.rng = SplitMix64(later.next());
        let who = s.below(2);
        act(&mut s, seed, who);
        s.exchange_now();
    }
    Work {
        session: s,
        changes,
    }
}

/// All that is there, without who wrote it.
fn song(e: &Editor) -> BTreeMap<ObjectId, BTreeMap<Field, Value>> {
    let objects = e.document().objects().map(|(id, _)| id);
    let signature = |id, field| (field, e.document().value(id, field).clone());
    let signatures =
        |id| [Field::SIGNATURE, Field::KEY_SIGNATURE].map(|field| signature(id, field));
    let states = objects.map(|id| match id.as_signature() {
        // They have no birth.
        Some(_) => (id, signatures(id).into()),
        None => (id, state(e.document(), id)),
    });
    states.filter(|(_, fields)| !fields.is_empty()).collect()
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    NothingDone,
    /// Within one gesture an edit can choose another way or another id.
    OtherSong,
    Gone,
    Refused,
    /// The value before is not known any more.
    WroteTheSame,
    /// Another action has put back what this one or a later one had changed.
    NothingLeft,
}

fn round(seed: u64) -> Vec<Outcome> {
    let mut together = work(seed, false);
    let mut apart = work(seed, true);
    let [whole] = together.changes[..] else {
        return vec![Outcome::NothingDone];
    };
    if song(&together.session.editors[0]) != song(&apart.session.editors[0]) {
        return vec![Outcome::OtherSong];
    }
    let mut rng = SplitMix64(seed ^ 0x5eed);
    let mut outcomes = Vec::new();
    for nth in 0..3 {
        let i = rng.below(ACTIONS as u64) as usize;
        let (a, b) = (
            &mut together.session.editors[0],
            &mut apart.session.editors[0],
        );
        let is_there = |e: &Editor, id| e.history().iter().any(|h| h.id == id && !h.is_undone);
        if !is_there(a, whole) || !is_there(b, apart.changes[i]) {
            outcomes.push(Outcome::NothingDone);
            continue;
        }
        let before = song(a);
        let (task, len) = (UNDOS + 2 * nth, a.history_len());
        let actions = a.history.step(whole).unwrap().change.actions();
        let has_put_back = actions.iter().any(|action| !action.put_back.is_empty());
        let ok = |_: &_| Ok(());
        let undone = a.undo_agent_actions(&[whole], agent(task), &[1], &[i + 1], ok);
        let as_step = b.undo_agent_changes(&[apart.changes[i]], agent(task), i as u64 + 1);
        match (undone, as_step) {
            (Ok(_), Ok(())) => {
                check(a);
                assert_eq!(a.history_len(), len + 1);
                assert_eq!(song(a), song(b), "action {i}");
                outcomes.push(Outcome::Gone);
                if rng.below(2) == 0 {
                    let last = |e: &Editor| e.history().last().unwrap().id;
                    let (one, other) = (last(a), last(b));
                    let again = a.undo_agent_changes(&[one], agent(task + 1), task);
                    let as_step = b.undo_agent_changes(&[other], agent(task + 1), task);
                    check(a);
                    // Somebody can have deleted where it would go.
                    assert_eq!(again.is_ok(), as_step.is_ok(), "{again:?} {as_step:?}");
                    if again.is_ok() {
                        assert_eq!(song(a), before, "action {i} did not come back");
                    }
                }
            }
            (Err(EditError::UndoBlocked { who, what, .. }), as_step) => {
                assert_eq!(song(a), before);
                assert_eq!(a.history_len(), len);
                if what.contains("changed nothing") {
                    outcomes.push(Outcome::NothingLeft);
                    break;
                }
                if let Ok(()) = as_step {
                    let is_same =
                        who.starts_with("action ") && what.contains("changed the same value");
                    assert!(is_same, "action {i}: {who} {what}");
                    // From here on the two are not the same any more.
                    outcomes.push(Outcome::WroteTheSame);
                    break;
                }
                outcomes.push(Outcome::Refused);
            }
            // What two later actions have put back is in nobody's way.
            (Ok(_), Err(_)) if has_put_back => {
                outcomes.push(Outcome::NothingLeft);
                break;
            }
            (undone, as_step) => panic!("action {i}: {undone:?}, but as a step {as_step:?}"),
        }
        let s = &mut together.session;
        s.exchange_now();
        assert_eq!(s.editors[0].document(), s.editors[1].document());
        assert_eq!(s.editors[0].project(), s.editors[1].project());
        apart.session.exchange_now();
    }
    outcomes
}

#[test]
fn an_action_goes_as_if_it_had_been_a_step() {
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    let seeds: u64 = seeds.unwrap_or(5) * 200;
    let (mut outcomes, mut failed) = (BTreeMap::new(), Vec::new());
    for seed in seed_range(seeds) {
        match std::panic::catch_unwind(|| round(seed)) {
            Ok(round) => {
                for outcome in round {
                    *outcomes.entry(outcome).or_insert(0) += 1;
                }
            }
            Err(_) => failed.push(seed),
        }
    }
    println!("{outcomes:?}");
    assert!(failed.is_empty(), "seeds {failed:?}");
    assert!(outcomes[&Outcome::Gone] > 50 && outcomes[&Outcome::Refused] > 10);
}
