//! What the Moss of somebody else is about to do in an alternative. It takes back what they have
//! done, or makes it again, and nobody else can. So before the song leaves its server, the others
//! have to know whether something still comes. The only way to find out is to do the same here: to
//! read the song as they have it, and to settle that.
//!
//! How far they have looked shows only in their edits. Whoever edits during a recording has not
//! looked, and nobody else can know that. And whoever has looked and had nothing to do has left no
//! trace, so sometimes nothing comes of one who is named.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::project_folder::Logged;
use crate::{Change, ChangeId, ChangeKind, Editor, PersonId};

/// What a change in this alternative says about its author.
struct Made {
    by: PersonId,
    session: u64,
    /// They had everything up to this number when they made it.
    seen: u64,
    /// Then their Moss had looked at that, as it does in every tick.
    is_sign: bool,
    /// What comes after this one is only looked at when this one has a number.
    is_waited_for: bool,
    /// It says that this one stays, although it does not fit together with the second one.
    keeps: Option<(ChangeId, ChangeId)>,
}

impl Made {
    fn of(number: u64, change: &Change) -> Self {
        Self {
            by: change.author.person,
            session: change.writing_session(),
            // One of the list says that it has seen everything.
            seen: change.seen.min(number.saturating_sub(1)),
            is_sign: change.is_work() && !change.is_recording() && !change.is_of_list(),
            is_waited_for: change.is_looked_after(),
            keeps: match &change.kind {
                ChangeKind::Kept(about) => about.first().copied().zip(about.get(1).copied()),
                _ => None,
            },
        }
    }
}

impl Editor {
    /// Whose Moss will make something here when it looks at all that the server has now. This reads
    /// the whole song again for everybody who could be meant, but most of the time that is nobody.
    pub(super) fn who_has_more_to_do(self) -> BTreeSet<PersonId> {
        let steps = self.history.steps.iter();
        let made = steps.filter_map(|step| {
            let number = step.number?;
            Some((number, Made::of(number, &step.change)))
        });
        let made: BTreeMap<_, _> = made.collect();
        let mut people = who_has_crossed(&made);
        people.remove(&self.me);
        if people.is_empty() {
            return people;
        }
        let changes = self.stored();
        let changes = changes.filter_map(|it| Some((it.number?, it.change.clone())));
        let changes: BTreeMap<_, _> = changes.collect();
        let (open, clock) = (self.alternatives.open, self.clock.clone());
        // Each needs as much memory as an open song.
        drop(self);
        people.retain(|person| {
            let (session, log) = log_of(*person, open, &made, &changes);
            let theirs = Self::read(*person, session, clock.clone(), log, open);
            theirs.is_ok_and(|mut theirs| {
                let count = theirs.history.steps.len();
                let is_settled = theirs.settle_crossings().is_ok();
                let mut new = theirs.history.steps.iter().skip(count);
                // On another server, nobody needs to know that something stays.
                is_settled && new.any(|it| !matches!(it.change.kind, ChangeKind::Kept(_)))
            })
        });
        people
    }
}

/// Everybody with a change here that has met one of somebody else, if neither knew the other and
/// they have done nothing here since they know both.
fn who_has_crossed(made: &BTreeMap<u64, Made>) -> BTreeSet<PersonId> {
    // A song that was private first has thousands of changes in a row that have seen nothing.
    let mut own: HashMap<PersonId, [Vec<u64>; 2]> = HashMap::new();
    for (number, it) in made {
        let [all, waited_for] = own.entry(it.by).or_default();
        all.push(*number);
        waited_for.extend(it.is_waited_for.then_some(*number));
    }
    let first = |numbers: &[u64], after: u64| {
        let place = numbers.partition_point(|number| *number <= after);
        numbers.get(place).copied()
    };
    let mut looked = HashMap::new();
    for (number, it) in made.iter().filter(|(_, it)| it.is_sign) {
        let open = first(&own[&it.by][1], it.seen).filter(|open| open <= number);
        let looked = looked.entry(it.by).or_default();
        *looked = open.map_or(it.seen, |open| made[&open].seen).max(*looked);
    }
    let mut people = BTreeSet::new();
    for (number, it) in made {
        let others = own.iter().filter(|(other, _)| **other != it.by);
        let met = others.filter(|(_, [all, _])| first(all, it.seen).is_some_and(|at| at < *number));
        for (other, _) in met {
            let has_not_looked = |who: &PersonId| looked.get(who).is_none_or(|last| last < number);
            people.extend([it.by, *other].into_iter().filter(has_not_looked));
        }
    }
    people
}

/// The log of somebody who has got all these changes, and the session in which they have written
/// last.
fn log_of(
    person: PersonId,
    open: ChangeId,
    made: &BTreeMap<u64, Made>,
    changes: &BTreeMap<u64, Change>,
) -> (u64, Vec<Logged>) {
    let own = |number: &u64| made.get(number).filter(|it| it.by == person);
    // Their own was there before the first one that they did not know. One of the list does not say
    // what they knew, but it was there before all that they have made after it.
    let mut known = u64::MAX;
    let places = made.iter().rev().filter(|(_, it)| it.by == person);
    let places = places.map(|(number, it)| {
        known = known.min(it.seen);
        (*number, known)
    });
    let places: HashMap<_, _> = places.collect();
    let mut order: Vec<_> = changes.iter().collect();
    order.sort_by_key(|(number, _)| match places.get(number) {
        Some(known) => (*known, true),
        None => (**number, false),
    });
    let is_sign = |(number, _): &(&u64, &Change)| own(number).is_some_and(|it| it.is_sign);
    let looked = order.iter().rposition(is_sign).map_or(0, |last| {
        let seen = own(order[last].0).map_or(0, |it| it.seen);
        let is_open =
            |number: &u64| *number > seen && own(number).is_some_and(|it| it.is_waited_for);
        let first = order.iter().position(|(number, _)| is_open(number));
        first.map_or(last, |first| first.min(last))
    });
    // Without any, the log would say that they had looked before each change of their own.
    let told = order
        .get(looked.saturating_sub(1))
        .map(|(_, change)| change.id);

    // Until then, they have expected it to go.
    let news = order[looked..]
        .iter()
        .filter_map(|(number, _)| made.get(number));
    let going: Vec<_> = news
        .filter(|it| it.by != person)
        .filter_map(|it| it.keeps)
        .collect();

    let mut session = 0;
    let (mut log, mut numbers) = (Vec::new(), Vec::new());
    for (number, change) in order {
        let numbered = Logged::Number(change.id, *number);
        match own(number) {
            Some(it) => {
                session = it.session;
                log.push(Logged::Here(change.id.session));
                log.push(Logged::Change(change.clone()));
                numbers.push(numbered);
            }
            None => log.extend([Logged::Change(change.clone()), numbered]),
        }
    }
    log.extend(numbers);
    log.extend(told.map(|id| Logged::Told(open, id)));
    log.push(Logged::Going(open, going));
    (session, log)
}
