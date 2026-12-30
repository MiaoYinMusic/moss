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

/// In these cases one step with several actions ends in another way than several steps.
/// Nothing is lost in either way, and a rule for any of them would only be there for a
/// single case. Each is told by what it is, so any other difference is a fault.
///
/// The request has changed the sections in two of its actions. What comes back follows the
/// step as a whole in the one song and each action in the other, as in seed 20883.
const ANOTHER_PLACE: &str = "another place";
/// One action has moved the edge of a region and a later one has put it back, so the step does
/// not know that the edge was its own when somebody has moved it since, as in seed 60687. It
/// has nothing to bring back either when only the later one is undone, as in seed 523098, or
/// says that somebody has replaced it, as in seed 537277, and it is not in the way of an
/// earlier step, as in seed 556336.
const PUT_BACK: &str = "put back";
/// One step can be undone but for a part that somebody works with. Four steps are refused
/// together, as in seed 71872.
const IN_PARTS: &str = "in parts";
/// All that the action had made was away before, so to bring back what was undone partly
/// writes nothing for it, and it goes on to count as undone, as in seed 22686. Or one action
/// has deleted what another one had made, and undoing a part has deleted it once more. Then
/// it does not come back when the first deletion is undone, as in seed 501274.
const AWAY_ANYWAY: &str = "away anyway";
/// The refusal says that the song still uses the step, but not what is in the way, and to undo
/// all of its actions is refused in the same words, as in seed 72996.
const NO_NAME: &str = "no name";
/// Undoing a part has brought a region back from a track that somebody has deleted. To redo that
/// is refused, because the region would be gone again, as in seed 58531.
const WOULD_LOSE: &str = "would lose";

/// The examples that the reasons name.
const KNOWN: [(u64, &str); 10] = [
    (20_883, ANOTHER_PLACE),
    (60_687, PUT_BACK),
    (523_098, PUT_BACK),
    (537_277, PUT_BACK),
    (556_336, PUT_BACK),
    (71_872, IN_PARTS),
    (22_686, AWAY_ANYWAY),
    (501_274, AWAY_ANYWAY),
    (72_996, NO_NAME),
    (58_531, WOULD_LOSE),
];

/// The same request in the two histories.
struct Request {
    who: usize,
    task: u64,
    whole: ChangeId,
    steps: Vec<ChangeId>,
    /// Its undos, and what has undone those.
    receipts: Vec<(ChangeId, ChangeId)>,
}

/// Everybody has everything in the order of a server, which also tells whoever has sent
/// something its number. What comes out of order seems unknown to the later steps of its author.
fn exchange(s: &mut Session) {
    let first = s.changes.len();
    for who in 0..s.editors.len() {
        s.send(who);
    }
    let sent = (first as u64 + 1..).zip(s.changes[first..].iter().cloned());
    let sent: Vec<_> = sent.collect();
    for e in &mut s.editors {
        e.receive(sent.clone()).unwrap();
    }
    // Brings nothing new, but draws the numbers that make a seed the same song as before.
    s.exchange_now();
}

fn session(seed: u64) -> Session {
    let mut s = Session::with_people(seed, SplitMix64(seed), 2);
    for _ in 0..10 + s.below(20) {
        let who = s.below(2);
        act(&mut s, seed, who);
        exchange(&mut s);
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
    exchange(s);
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

/// Why the two songs may differ after the same undo, if it is one of the known reasons.
fn excuse(e: &Editor, f: &Editor, requests: &[Request]) -> Option<&'static str> {
    let [one, other] = [e, f].map(|e| -> BTreeMap<_, _> {
        let all = song(e).into_iter();
        let fields = all.flat_map(|(id, it)| it.into_iter().map(move |(f, v)| ((id, f), v)));
        fields.collect()
    });
    let keys = one.keys().chain(other.keys());
    let differs: BTreeSet<_> = keys.filter(|key| one.get(key) != other.get(key)).collect();
    let is_time = |key: &&(ObjectId, Field)| match (one.get(key), other.get(key)) {
        (Some(Value::Placement(one)), Some(Value::Placement(other))) => {
            crate::Placement {
                at: other.at,
                ..*one
            } == *other
        }
        (Some(Value::Loop(Loop::Until(_))), Some(Value::Loop(Loop::Until(_)))) => true,
        _ => key.1 == Field::START,
    };
    let steps = requests
        .iter()
        .map(|it| &e.history.step(it.whole).unwrap().change);
    let steps: Vec<_> = steps.map(|step| (step, step.actions())).collect();
    let changes_sections_again = steps.iter().any(|(step, actions)| {
        let is_one = |w: &Write| e.is_section(w.object);
        let changes = actions.iter().filter(|it| it.writes(step).any(is_one));
        changes.count() > 1
    });
    if changes_sections_again && differs.iter().all(is_time) {
        return Some(ANOTHER_PLACE);
    }
    let puts_back = |key: &(ObjectId, Field)| {
        let is_it = |w: &Write| (w.object, w.field) == *key;
        steps.iter().any(|(step, actions)| {
            let writes = actions.iter().filter(|it| it.writes(step).any(is_it));
            writes.count() > 1 && !step.writes.iter().any(is_it)
        })
    };
    if !differs.is_empty() && differs.iter().all(|key| puts_back(key)) {
        return Some(PUT_BACK);
    }
    let is_made_and_deleted = |id: ObjectId| {
        steps.iter().any(|(step, _)| {
            let writes = |field| {
                step.writes
                    .iter()
                    .any(|w| (w.object, w.field) == (id, field))
            };
            writes(Field::BIRTH) && writes(Field::DELETED)
        })
    };
    let is_only_there = |key: &(ObjectId, Field)| !one.contains_key(key);
    let stays_away = |key: &&(ObjectId, Field)| is_only_there(key) && is_made_and_deleted(key.0);
    (!differs.is_empty() && differs.iter().all(stays_away)).then_some(AWAY_ANYWAY)
}

/// Whoever is told what has to go as well can do that, or hears what is in the way. False if
/// the answer does not say whose step that is.
fn follow_advice(e: &mut Editor, step: ChangeId, task: u64, mut why: String) -> bool {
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
            return true;
        }
        (why, before) = (tried.unwrap_err().to_string(), actions);
    }
    if why.contains("Undo the related edits together") {
        return false;
    }
    let is_told = ["Undo step ", "Only they can", "Undo that change", "Redo it"];
    assert!(is_told.iter().any(|told| why.contains(told)), "{why}");
    true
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
        // The next step does not have what it has changed and put back. So that is not in the
        // way of an earlier one, as separate steps would be. It can be all that they have done.
        let is_nothing = made.is_empty() && steps.iter().any(|id| *id != ChangeId::NOBODY);
        if is_nothing || task > 1 && made.iter().any(|id| puts_back(&a.editors[who], *id)) {
            return;
        }
        if let [whole] = made[..] {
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
    let has_put_back = (requests.iter()).any(|it| puts_back(&a.editors[0], it.whole));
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
                        let has_name = follow_advice(e, whole, of, why.to_string());
                        if !has_name {
                            *count.entry(NO_NAME).or_insert(0) += 1;
                        }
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
                    let regions = e.project().clips().count();
                    let part = e.undo_agent_partly(&[whole], agent(task), of, ok);
                    assert_eq!(part.is_ok(), can_go, "{part:?}");
                    if part.is_ok() {
                        check(e);
                        let receipt = e.history().last().unwrap().id;
                        let redone = e.undo_agent_changes(&[receipt], agent(task + 1), task);
                        if let Err(why) = redone {
                            let is_more = e.project().clips().count() > regions;
                            let is_told = why.to_string().contains("has deleted the track of");
                            assert!(is_more && is_told, "{why}");
                            *count.entry(WOULD_LOSE).or_insert(0) += 1;
                            return;
                        }
                        task += 1;
                        assert_eq!(song(e), before, "what was undone partly has not come back");
                        *count.entry("partly").or_insert(0) += 1;
                        let again = e.actions_of(whole).into_iter().map(|it| it.is_undone);
                        let step = &e.history.step(whole).unwrap().change;
                        let actions = step.actions().into_iter().zip(again.zip(is_gone));
                        let mut marked = actions.filter(|(_, (again, was))| again != was);
                        let is_there = |w: &Write| before.contains_key(&w.object);
                        if let Some((action, _)) = marked.next() {
                            let mut others = marked.map(|(action, _)| action);
                            assert!(!action.writes(step).any(is_there), "partly");
                            assert!(others.all(|it| !it.writes(step).any(is_there)), "partly");
                            *count.entry(AWAY_ANYWAY).or_insert(0) += 1;
                            return;
                        }
                        exchange(&mut a);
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
                        exchange(side);
                    }
                    if song(&a.editors[0]) != song(&b.editors[0]) {
                        return;
                    }
                    continue;
                }
            }
        };
        let at = format!("{what} {task} of {of} after {is_gone:?}: {one:?} {other:?}");
        // One step can leave a part of it out, and four steps do not go together then.
        if let (Ok(left), Err(_)) | (Err(_), Ok(left)) = (&one, &other)
            && !left.is_empty()
        {
            *count.entry(IN_PARTS).or_insert(0) += 1;
            return;
        }
        if has_put_back && (what, one.is_ok(), other.is_ok()) == ("key", true, false) {
            *count.entry(PUT_BACK).or_insert(0) += 1;
            return;
        }
        assert_eq!(one.is_ok(), other.is_ok(), "{at}");
        let mut is_told_the_same = true;
        let outcome = count.entry(if one.is_ok() { what } else { "refused" });
        *outcome.or_insert(0) += 1;
        if let (Ok(left), Ok(as_step)) = (&one, &other) {
            let others = |left: &crate::LeftOut| {
                let is_place = |why: &str| why.starts_with("Restored at its old position");
                left.iter().filter(|(_, why)| !is_place(why)).count()
            };
            if has_put_back && others(left) > others(as_step) {
                *count.entry(PUT_BACK).or_insert(0) += 1;
                return;
            }
            assert_eq!(others(left), others(as_step), "{at}");
            is_told_the_same = left.len() == as_step.len();
            if matches!(what, "actions" | "receipt" | "rest") {
                let last = |s: &Session| s.editors[author].history().last().unwrap().id;
                request.receipts.push((last(&a), last(&b)));
            }
        } else {
            let e = &a.editors[author];
            assert_eq!((&song(e), e.history_len()), (&before, len), "{at}");
        }
        for side in [&mut a, &mut b] {
            exchange(side);
            let [anna, ben] = &side.editors[..] else {
                unreachable!()
            };
            assert_eq!(anna.document(), ben.document());
            assert_eq!(anna.project(), ben.project());
            check(anna);
        }
        for who in 0..2 {
            let (e, f) = (&a.editors[who], &b.editors[who]);
            if (song(e) != song(f) || !is_told_the_same)
                && let Some(why) = excuse(e, f, &requests)
            {
                *count.entry(why).or_insert(0) += 1;
                return;
            }
            assert_eq!(song(e), song(f), "{at}");
            assert!(is_told_the_same, "{at}");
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

/// Of the 120,000 seeds from 20,000 on, 21 differ, each for one of the reasons above. Of 240,000
/// from 1,000,000 and 2,000,000 on, 1112371 and 2033427 do so in a way that has no name yet.
#[test]
fn an_action_goes_as_if_it_had_been_a_step() {
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    let seeds: u64 = seeds.unwrap_or(5) * 200;
    let mut failed = Vec::new();
    let mut run = |seed, how_many, count: &mut _| {
        let one = std::panic::AssertUnwindSafe(|| round(seed, how_many, count));
        if std::panic::catch_unwind(one).is_err() {
            failed.push(seed);
        }
    };
    let mut count = BTreeMap::new();
    seed_range(seeds).for_each(|seed| run(seed, 2, &mut count));
    // With one request a redo after `partly` once brought back what had gone before.
    run(55_612, 1, &mut count);
    for (seed, reason) in KNOWN {
        let mut one = BTreeMap::new();
        run(seed, 2, &mut one);
        assert!(one.contains_key(reason), "{seed} is no {reason}: {one:?}");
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
    // A fault must not hide behind a reason that is meant for rare songs.
    for (_, what) in KNOWN {
        let count = count.get(what).copied().unwrap_or(0);
        assert!(count <= 1 + seeds as usize / 1000, "{what}: {count}");
    }
}
