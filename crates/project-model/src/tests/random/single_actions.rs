//! Agents take back some actions of their steps, and others go on. All that is undone
//! and redone then has to end as if each action had been a step of its own.

use std::collections::BTreeSet;

use super::partial_undo::{act, state};
use super::*;
use crate::change::Write;
use crate::{Field, ObjectId, Value};

fn agent(task: u64) -> Agent {
    Agent {
        name: "Band".into(),
        task,
    }
}

const ACTIONS: usize = 4;

/// The same request in the two histories.
struct Request {
    who: usize,
    task: u64,
    whole: ChangeId,
    steps: Vec<ChangeId>,
    /// Its undos, and what has undone those.
    receipts: Vec<(ChangeId, ChangeId)>,
}

fn session(seed: u64) -> Session {
    let mut s = Session::with_people(seed, SplitMix64(seed), 2);
    for _ in 0..10 + s.below(20) {
        let who = s.below(2);
        act(&mut s, seed, who);
        s.exchange_now();
    }
    s
}

fn work(s: &mut Session, seed: u64, who: usize, task: u64, is_apart: bool) -> Vec<ChangeId> {
    let mut author = std::mem::replace(&mut s.editors[who], editor(3));
    let start = author.history_len();
    // The session works in the editor that is within the gesture.
    let mut one = |e: &mut Editor| {
        std::mem::swap(e, &mut s.editors[who]);
        act(s, seed, who);
        std::mem::swap(e, &mut s.editors[who]);
        Ok(())
    };
    let mut changes = Vec::new();
    if is_apart {
        for i in 0..ACTIONS {
            author.set_agent(Some(agent(task + i as u64)));
            let len = author.history_len();
            author.group("Mixed", &mut one).unwrap();
            let made = author.changes_since(len).last().map(|change| change.id);
            changes.push(made.unwrap_or(ChangeId::NOBODY));
        }
    } else {
        author.set_agent(Some(agent(task)));
        let all = |e: &mut Editor| {
            (0..ACTIONS).try_for_each(|i| {
                e.begin_action(&format!("act_{i}"));
                one(e)
            })
        };
        author.group("Mixed", all).unwrap();
        changes.extend(author.changes_since(start).map(|change| change.id));
    }
    author.set_agent(None);
    s.editors[who] = author;
    s.exchange_now();
    changes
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

fn is_active(e: &Editor, id: ChangeId) -> bool {
    e.history().iter().any(|h| h.id == id && !h.is_undone)
}

fn puts_back(e: &Editor, step: ChangeId) -> bool {
    let step = &e.history.step(step).unwrap().change;
    let key = |w: &Write| (w.object, w.field);
    let left: BTreeSet<_> = step.writes.iter().map(key).collect();
    let actions = step.actions();
    let mut written = actions.iter().flat_map(|action| action.writes(step));
    written.any(|w| !left.contains(&key(w)))
}

/// Whoever is told what has to go as well can do that, or hears what is in the way.
fn follow_advice(e: &mut Editor, step: ChangeId, task: u64, mut why: String) {
    let mut before = Vec::new();
    while let Some((_, list)) = why.split_once("Use actions:[") {
        let list = list.split_once(']').unwrap().0;
        let actions: Vec<usize> = list.split(", ").map(|n| n.parse().unwrap()).collect();
        assert!(actions.len() > before.len(), "{why}");
        let mut can_go = false;
        let tried = e.undo_agent_actions(&[step], agent(99), &[task], &actions, |_| {
            can_go = true;
            Err(EditError::NothingToUndo)
        });
        if can_go {
            return;
        }
        (why, before) = (tried.unwrap_err().to_string(), actions);
    }
    let is_told = ["Undo step ", "Only they can", "Undo that change", "Redo it"];
    assert!(is_told.iter().any(|told| why.contains(told)), "{why}");
}

fn round(seed: u64, how_many: usize, count: &mut BTreeMap<&str, usize>) {
    let (mut a, mut b) = (session(seed), session(seed));
    let mut requests = Vec::new();
    let authors = [(0, 1), (seed as usize % 2, 1 + ACTIONS as u64)];
    for &(who, task) in &authors[..how_many] {
        // Exchanging more changes has drawn more random numbers.
        b.rng = SplitMix64(a.rng.0);
        let made = work(&mut a, seed, who, task, false);
        let steps = work(&mut b, seed, who, task, true);
        // Within one gesture an edit can choose another way or another id.
        if song(&a.editors[0]) != song(&b.editors[0]) {
            return;
        }
        if let [whole] = made[..] {
            // The next step does not have what it has changed and put back. So that is not in
            // the way of an earlier one, as separate steps would be.
            if task > 1 && puts_back(&a.editors[who], whole) {
                return;
            }
            requests.push(Request {
                who,
                task,
                whole,
                steps,
                receipts: Vec::new(),
            });
        }
    }
    if requests.is_empty() {
        return;
    }
    let mut task = 100;
    let mut rng = SplitMix64(seed ^ 0x5eed);
    for _ in 0..7 {
        let (wanted, next, who) = (rng.below(8), rng.next(), rng.below(2) as usize);
        let nth = rng.below(100) as usize;
        let index = (next >> 32) as usize % requests.len();
        let request = &mut requests[index];
        let (author, of, whole) = (request.who, request.task, request.whole);
        let steps = &request.steps;
        let is_empty = |i: &usize| steps[*i] == ChangeId::NOBODY;
        task += 1;
        let before = song(&a.editors[author]);
        let len = a.editors[author].history_len();
        let is_gone: Vec<_> = (a.editors[author].actions_of(whole).iter())
            .map(|action| action.is_undone)
            .collect();
        let is_in_parts = is_gone.contains(&true) && is_active(&a.editors[author], whole);
        let ok = |_: &_| Ok(());
        let (one, other, what) = {
            let (e, f) = (&mut a.editors[author], &mut b.editors[author]);
            match wanted {
                0..=3 => {
                    let chosen = BTreeSet::from([next as usize % ACTIONS, nth % ACTIONS]);
                    let actions: Vec<_> = chosen.iter().map(|i| i + 1).collect();
                    let one = e.undo_agent_actions(&[whole], agent(task), &[of], &actions, ok);
                    if chosen.iter().any(|i| is_gone[*i]) || chosen.iter().all(is_empty) {
                        let why = one.unwrap_err().to_string();
                        assert!(why.contains("already undone") || why.contains("changed nothing"));
                        continue;
                    }
                    let chosen = chosen.iter().filter(|i| !is_empty(i));
                    let (ids, tasks): (Vec<_>, Vec<_>) =
                        chosen.map(|i| (steps[*i], of + *i as u64)).unzip();
                    let other = f.undo_agent_changes_checked(&ids, agent(task), &tasks, ok);
                    if let Err(why) = &one {
                        follow_advice(e, whole, of, why.to_string());
                    }
                    (one, other, "actions")
                }
                4 if !request.receipts.is_empty() => {
                    let nth = nth % request.receipts.len();
                    let undo = |e: &mut Editor, id| {
                        let of = &e.history.step(id).unwrap().change.author.agent;
                        let of = of.as_ref().unwrap().task;
                        e.undo_agent_changes_checked(&[id], agent(task), &[of], ok)
                    };
                    let (id, as_step) = request.receipts[nth];
                    assert_eq!(is_active(e, id), is_active(f, as_step), "receipt {nth}");
                    if !is_active(e, id) {
                        continue;
                    }
                    (undo(e, id), undo(f, as_step), "receipt")
                }
                5 if is_in_parts => {
                    let left = (0..ACTIONS).filter(|i| !is_empty(i) && !is_gone[*i]);
                    let (ids, tasks): (Vec<_>, Vec<_>) =
                        left.map(|i| (steps[i], of + i as u64)).unzip();
                    if who == 0 {
                        let none = |_| Vec::new();
                        let one = e.undo_changes(&[whole]).map(none);
                        (one, f.undo_changes(&ids).map(none), "rest by hand")
                    } else {
                        let one = e.undo_agent_changes_checked(&[whole], agent(task), &[of], ok);
                        let other = f.undo_agent_changes_checked(&ids, agent(task), &tasks, ok);
                        (one, other, "rest")
                    }
                }
                6 if is_in_parts => {
                    let [e, f] = [&mut a, &mut b].map(|side| &mut side.editors[who]);
                    let key = |e: &mut Editor| match nth % 3 {
                        0 => e.redo(UndoScope::Edits).map(|_| Vec::new()),
                        _ => e.undo(UndoScope::Edits).map(|_| Vec::new()),
                    };
                    (key(e), key(f), "key")
                }
                7 if is_in_parts && who == 0 => {
                    // This goes by the values, so there are no steps to compare it with.
                    let can_go = e.can_undo_partly(&[whole], agent(task), of);
                    let part = e.undo_agent_partly(&[whole], agent(task), of, ok);
                    assert_eq!(part.is_ok(), can_go, "{part:?}");
                    if part.is_ok() {
                        check(e);
                        let receipt = e.history().last().unwrap().id;
                        e.undo_agent_changes(&[receipt], agent(task + 1), task)
                            .unwrap();
                        task += 1;
                        assert_eq!(song(e), before, "what was undone partly has not come back");
                        let again = e.actions_of(whole).into_iter().map(|it| it.is_undone);
                        assert!(again.eq(is_gone), "partly");
                        *count.entry("partly").or_insert(0) += 1;
                        a.exchange_now();
                    }
                    continue;
                }
                _ => {
                    // Somebody goes on.
                    for side in [&mut a, &mut b] {
                        let agent = (who == 0 && next.is_multiple_of(2)).then(|| agent(task));
                        side.rng = SplitMix64(next);
                        side.editors[0].set_agent(agent);
                        act(side, seed, who);
                        side.editors[0].set_agent(None);
                        side.exchange_now();
                    }
                    if song(&a.editors[0]) != song(&b.editors[0]) {
                        return;
                    }
                    continue;
                }
            }
        };
        let at = format!("{what} {task} of {of} after {is_gone:?}: {one:?} {other:?}");
        assert_eq!(one.is_ok(), other.is_ok(), "{at}");
        let outcome = count.entry(if one.is_ok() { what } else { "refused" });
        *outcome.or_insert(0) += 1;
        if let (Ok(left), Ok(as_step)) = (&one, &other) {
            assert_eq!(left.len(), as_step.len(), "{at}");
            if matches!(what, "actions" | "receipt" | "rest") {
                let last = |s: &Session| s.editors[author].history().last().unwrap().id;
                request.receipts.push((last(&a), last(&b)));
            }
        } else {
            let e = &a.editors[author];
            assert_eq!((&song(e), e.history_len()), (&before, len), "{at}");
        }
        for side in [&mut a, &mut b] {
            side.exchange_now();
            let [anna, ben] = &side.editors[..] else {
                unreachable!()
            };
            assert_eq!(anna.document(), ben.document());
            assert_eq!(anna.project(), ben.project());
            check(anna);
        }
        for who in 0..2 {
            let (e, f) = (&a.editors[who], &b.editors[who]);
            assert_eq!(song(e), song(f), "{at}");
            for request in &requests {
                let steps = &request.steps;
                let whole = request.whole;
                for (i, action) in e.actions_of(whole).iter().enumerate() {
                    let is_undone = steps[i] == ChangeId::NOBODY || action.is_undone;
                    assert_eq!(is_undone, !is_active(f, steps[i]), "action {i}, {at}");
                }
                let is_left = steps.iter().any(|id| is_active(f, *id));
                assert_eq!(is_active(e, whole), is_left, "{at}");
            }
        }
    }
}

/// Of 60,000 seeds twelve differ, without any loss. Most of them bring something back in
/// another place, because the other request had changed several sections and counts as one step.
#[test]
fn an_action_goes_as_if_it_had_been_a_step() {
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    let seeds: u64 = seeds.unwrap_or(5) * 200;
    let (mut count, mut failed) = (BTreeMap::new(), Vec::new());
    let pairs = seed_range(seeds).map(|seed| (seed, 2));
    // With one request a redo after `partly` once brought back what had gone before.
    for (seed, how_many) in pairs.chain([(55_612, 1)]) {
        let one = std::panic::AssertUnwindSafe(|| round(seed, how_many, &mut count));
        if std::panic::catch_unwind(one).is_err() {
            failed.push(seed);
        }
    }
    println!("{count:?}");
    assert!(failed.is_empty(), "seeds {failed:?}");
    let least = [("actions", 500), ("receipt", 50), ("refused", 100)];
    let rest = [
        ("rest", 20),
        ("rest by hand", 20),
        ("key", 50),
        ("partly", 20),
    ];
    for (what, least) in least.into_iter().chain(rest) {
        assert!(count[what] > least, "{what}: {count:?}");
    }
}
