//! People make, open, rename and delete alternatives of a song while they edit it, are
//! offline, restart Moss, save the song as another one and go to another server. What belongs to
//! an alternative is known here from what everybody had at that moment, not from what the
//! changes say.

use std::collections::VecDeque;
use std::path::PathBuf;

use super::super::closed_alternatives::{settle_a_copy, settle_beside};
use super::super::project_folder::Scratch;
use super::*;
use crate::alternatives::with_largest;
use crate::change::LATEST;
use crate::project_folder::ProjectFolder;
use crate::{AllSongs, Document, Look};

struct Versions {
    s: Session,
    _scratch: Scratch,
    paths: Vec<PathBuf>,
    /// A real server gives everybody the changes in its order, and says that it has got one.
    /// Otherwise they come in any order and more than once, see [`Self::deliver`].
    is_server: bool,
    /// What each has made and not sent yet.
    waiting: Vec<Vec<Change>>,
    /// In which alternative each change was made.
    made_in: HashMap<ChangeId, ChangeId>,
    /// What is too large for the server, so that only its author has it.
    withheld: HashSet<ChangeId>,
    /// The parent of each alternative, and what its maker had of that.
    begins: BTreeMap<ChangeId, (ChangeId, HashSet<ChangeId>)>,
    restarts: u64,
    /// Whoever looks at what has come also settles the closed ones.
    settles_all: bool,
    /// What each remembers of the closed ones when Moss looks only at those that need it.
    looks: Vec<BTreeMap<ChangeId, Look>>,
    visits: Visits,
    /// Everybody also finds out whose Moss is about to make something.
    expects: bool,
    expected: Expected,
}

/// How often somebody's Moss was about to make something, for each of the others.
#[derive(Clone, Copy, Debug, Default)]
struct Expected {
    known: usize,
    missed: usize,
    /// Nothing came of one who was awaited.
    in_vain: usize,
}

/// How often a closed alternative was settled, and what came of it, so that nobody believes a test
/// in which nothing happens.
#[derive(Clone, Copy, Debug, Default)]
struct Visits {
    count: usize,
    /// Those that Moss would have left out.
    spared: usize,
    made: usize,
    told: usize,
}

fn members(e: &Editor) -> HashSet<ChangeId> {
    e.history.steps.iter().map(|step| step.change.id).collect()
}

fn documents(e: &Editor) -> BTreeMap<ChangeId, Document> {
    let all = e.alternatives().into_iter();
    all.map(|it| (it.id, e.look_into(it.id).unwrap().document().clone()))
        .collect()
}

/// Whether both show the same, and would go on in the same way.
fn assert_same(e: &Editor, other: &Editor) {
    assert_eq!(e.alternative(), other.alternative());
    assert_eq!(e.alternatives(), other.alternatives());
    assert_eq!(members(e), members(other));
    assert_eq!(e.document(), other.document());
    assert_eq!(e.project(), other.project());
    assert_eq!(e.history(), other.history());
    assert_eq!(e.history.undo_and_redo(), other.history.undo_and_redo());
    assert_eq!(e.seen(), other.seen());
    assert!(e.unsent().eq(other.unsent()));
}

impl Versions {
    fn new(seed: u64, is_server: bool) -> Self {
        let mut s = Session::new(seed);
        let count = s.editors.len();
        // Several tests use the same seeds.
        let test = std::thread::current().id();
        let scratch = Scratch::new(&format!("versions-{seed}-{test:?}"));
        let path = |who| scratch.0.join(who).join("Song.moss");
        let paths: Vec<_> = NAMES[..count].iter().map(path).collect();
        for (e, path) in s.editors.iter_mut().zip(&paths) {
            std::fs::create_dir(path.parent().unwrap()).unwrap();
            e.save_as(path).unwrap();
        }
        let mut all = Self {
            s,
            _scratch: scratch,
            paths,
            is_server,
            waiting: vec![Vec::new(); count],
            made_in: HashMap::new(),
            withheld: HashSet::new(),
            begins: BTreeMap::new(),
            restarts: 0,
            settles_all: false,
            looks: vec![BTreeMap::new(); count],
            visits: Visits::default(),
            expects: false,
            expected: Expected::default(),
        };
        all.go_to_a_new_server();
        let first = all.s.changes.iter().map(|it| (it.id, ChangeId::MAIN));
        all.made_in = first.collect();
        all
    }

    /// Everybody has everything after this.
    fn go_to_a_new_server(&mut self) {
        if self.s.is_struck {
            // Nobody has made it, so it goes there only with somebody who has got it.
            (0..self.s.editors.len()).for_each(|who| self.get(who, true));
        }
        self.looks.iter_mut().for_each(BTreeMap::clear);
        self.s.changes.clear();
        self.waiting.iter_mut().for_each(Vec::clear);
        let mut there = HashSet::new();
        for e in &mut self.s.editors {
            e.leave_server().unwrap();
            let new = e.unsent().filter(|change| there.insert(change.id));
            self.s.changes.extend(new.cloned());
        }
        for (e, missing) in self.s.editors.iter_mut().zip(&mut self.s.missing) {
            missing.clear();
            let all = (1..).zip(self.s.changes.iter().cloned());
            e.receive(all).unwrap();
            assert!(e.unsent().next().is_none() && !e.awaits_numbers());
        }
    }

    /// Looks at what somebody has just done.
    fn note(&mut self, who: usize) {
        self.note_in(who, self.s.editors[who].alternative());
    }

    fn note_in(&mut self, who: usize, alternative: ChangeId) {
        let e = &mut self.s.editors[who];
        for change in e.take_outgoing() {
            let made_in = match change.is_of_list() {
                true => ChangeId::MAIN,
                false => alternative,
            };
            let is_open = e.history.step(change.id).is_some();
            assert!(change.is_of_list() || is_open == (e.alternative() == alternative));
            let twice = self.made_in.insert(change.id, made_in);
            assert_eq!(twice, None, "an id was given twice");
            match change.is_too_large() {
                true => drop(self.withheld.insert(change.id)),
                false => self.waiting[who].push(change),
            }
        }
        if self.is_server {
            let can_go = |change: &&Change| !self.withheld.contains(&change.id);
            let unsent = e.unsent().filter(can_go);
            assert!(unsent.eq(&self.waiting[who]), "not all is sent");
        }
    }

    fn meet(&mut self, who: usize, all: bool) {
        self.get(who, all);
        if self.is_server && (all || self.s.below(3) > 0) {
            self.settle(who);
        }
    }

    /// Sends what is new, and gets some of what is missing or all of it, without a look at it.
    fn get(&mut self, who: usize, all: bool) {
        let changes = std::mem::take(&mut self.waiting[who]);
        if !self.is_server {
            self.s.publish(who, changes);
            return self.deliver(who, all);
        }
        let first = self.s.changes.len();
        self.s.publish(who, changes);
        for (number, change) in (first as u64 + 1..).zip(&self.s.changes[first..]) {
            self.s.editors[who].acknowledged(change.id, number).unwrap();
        }
        let missing = self.s.missing[who].len();
        let count = match all {
            true => missing,
            false => self.s.below(missing + 1),
        };
        let come = self.s.missing[who].drain(..count);
        let come = come.map(|index| (index as u64 + 1, self.s.changes[index].clone()));
        let come: Vec<_> = come.collect();
        self.s.editors[who].receive(come).unwrap();
    }

    /// Some of what is missing, in any order, and some of it twice. But those of one writing
    /// session come in their order, see rule 4 in `alternatives.rs`.
    fn deliver(&mut self, who: usize, all: bool) {
        let mut sessions = BTreeMap::<u64, VecDeque<usize>>::new();
        for index in std::mem::take(&mut self.s.missing[who]) {
            let session = self.s.changes[index].writing_session();
            sessions.entry(session).or_default().push_back(index);
        }
        let mut sessions: Vec<_> = sessions.into_values().collect();
        if !all {
            for session in &mut sessions {
                let count = self.s.below(session.len() + 1);
                self.s.missing[who].extend(session.split_off(count));
            }
            self.s.missing[who].sort_unstable();
        }
        let mut arriving = Vec::new();
        sessions.retain(|session| !session.is_empty());
        while !sessions.is_empty() {
            let next = self.s.below(sessions.len());
            arriving.extend(sessions[next].pop_front());
            if self.s.below(5) == 0 {
                arriving.extend(self.s.pick(&arriving));
            }
            sessions.retain(|session| !session.is_empty());
        }
        let arriving = arriving.into_iter();
        let changes = arriving.map(|index| (index as u64 + 1, self.s.changes[index].clone()));
        self.s.editors[who].receive(changes).unwrap();
    }

    fn settle(&mut self, who: usize) {
        self.s.editors[who].settle_crossings().unwrap();
        self.note(who);
        if self.settles_all {
            self.settle_elsewhere(who);
        }
    }

    /// Settles each closed alternative, also those that need no look: nothing comes of them. The
    /// open song stays as it was.
    fn settle_elsewhere(&mut self, who: usize) {
        let of = |e: &Editor| {
            let steps = e.history.steps.iter().map(|step| step.change.clone());
            (
                (e.alternatives(), e.seen(), e.knows_until()),
                (e.document().clone(), e.project().clone(), e.history()),
                (steps.collect::<Vec<_>>(), e.history.undo_and_redo()),
                (e.awaited(), e.is_settled()),
            )
        };
        let e = &self.s.editors[who];
        let before = of(e);
        let open = e.alternative();
        for it in e.alternatives().iter().filter(|it| it.id != open) {
            let sent = |all: &Self| all.waiting[who].len() + all.withheld.len();
            let count = sent(self);
            let e = &mut self.s.editors[who];
            let needs_look = e.to_settle(&self.looks[who], false).contains(&it.id);
            let look = e.plan_settling(it.id).unwrap().look;
            let settled = settle_beside(e, it.id).unwrap();
            self.note_in(who, it.id);
            let made = sent(self) - count;
            match needs_look {
                true => drop(self.looks[who].insert(it.id, look)),
                false => assert_eq!((made, &settled.told), (0, &vec![]), "it needed a look"),
            }
            self.visits.count += 1;
            self.visits.spared += usize::from(!needs_look);
            self.visits.made += made;
            self.visits.told += settled.told.len();
        }
        assert!(
            before == of(&self.s.editors[who]),
            "the open song has changed"
        );
    }

    /// Everybody gets everything, and before anybody looks at it, all of them compare what they
    /// expect of the others with what those would do.
    fn compare_what_all_expect(&mut self) {
        let count = self.s.editors.len();
        for who in (0..count).chain(0..count) {
            self.get(who, true);
        }
        let ids = self.s.editors[0].alternatives().into_iter();
        let ids: Vec<_> = ids.map(|it| it.id).collect();
        for id in ids {
            let is_to_make = |e: &Editor| {
                let mut there = e.look_into(id).unwrap();
                let before = there.history.steps.len();
                there.settle_crossings().unwrap();
                let mut new = there.history.steps.iter().skip(before);
                new.any(|step| !matches!(step.change.kind, ChangeKind::Kept(_)))
            };
            for e in &self.s.editors {
                let awaited = settle_a_copy(e, id).unwrap().kept.awaited;
                for other in self.s.editors.iter().filter(|other| other.me() != e.me()) {
                    match (is_to_make(other), awaited.contains(&other.me())) {
                        (true, true) => self.expected.known += 1,
                        (true, false) => self.expected.missed += 1,
                        (false, true) => self.expected.in_vain += 1,
                        (false, false) => {}
                    }
                }
            }
        }
    }

    /// Until nobody has anything to add.
    fn exchange(&mut self) {
        let mut quiet = 0;
        for _ in 0..60 {
            let before = self.s.changes.len();
            for who in 0..self.s.editors.len() {
                self.meet(who, true);
            }
            let is_sent = self.waiting.iter().all(Vec::is_empty);
            let mut editors = self.s.editors.iter();
            let is_settled = !self.is_server || editors.all(Editor::is_settled);
            let is_quiet = is_sent && is_settled && before == self.s.changes.len();
            quiet = if is_quiet { quiet + 1 } else { 0 };
            if quiet == 2 {
                return;
            }
        }
        panic!("they never come to an end");
    }

    /// Whoever opens the project again in any alternative has nothing to do and hears nothing. The
    /// second time there is not even anything to write down, so nothing is looked at again.
    fn assert_settled(&mut self) {
        for e in &mut self.s.editors {
            for id in e.alternatives().into_iter().map(|it| it.id) {
                for is_again in [false, true] {
                    let there = e.read_alternative(id).unwrap();
                    e.go_to(there).unwrap();
                    let (count, length) = (e.history.steps.len(), e.folder().unwrap().log_length());
                    assert_eq!(e.settle_crossings().unwrap(), []);
                    let made = e.history.steps[count..].iter();
                    assert_eq!(made.map(|step| &step.change.label).next(), None);
                    assert!(!is_again || e.folder().unwrap().log_length() == length);
                }
            }
        }
    }

    /// What belongs to an alternative.
    fn expected(&self, of: ChangeId) -> HashSet<ChangeId> {
        let made = self.made_in.iter().filter(|(_, made_in)| **made_in == of);
        let made = made.map(|(id, _)| *id);
        let Some((parent, had)) = self.begins.get(&of) else {
            return made.collect();
        };
        let mut before = self.expected(*parent);
        before.retain(|id| had.contains(id));
        before.extend(made);
        before
    }

    /// Whether somebody who only looks sees in each what opens there.
    fn look_at_all(&self, e: &Editor) {
        let all = AllSongs::read(e.folder().unwrap().path()).unwrap();
        let ids = e.alternatives().into_iter().map(|it| it.id);
        assert!(all.last_changes().eq(ids.map(|id| (id, e.last_change(id)))));
        for (id, _) in all.last_changes() {
            let there = e.look_into(id).unwrap();
            assert_eq!(all.song(id).as_ref(), Some(there.project()));
        }
    }

    /// Whether Moss shows the same after it is started again.
    fn restart(&mut self, who: usize) {
        self.looks[who].clear();
        self.restarts += 1;
        // Far from the others, see `editor`.
        let session = (100 + 10 * self.restarts + who as u64) << 40;
        let clock = Clock::fixed(1_000_000 + self.restarts % 3);
        let old = std::mem::replace(&mut self.s.editors[who], editor(who));
        let path = &self.paths[who];
        let log = old.folder().unwrap().read_again().unwrap();
        let read = Editor::read(old.me(), 1, clock.clone(), log, old.alternative()).unwrap();
        assert_same(&old, &read);
        self.look_at_all(&old);
        drop(old);
        let (new, repaired) = Editor::open_with(path, person(who), session, clock).unwrap();
        assert_eq!(repaired, None);
        assert_same(&new, &read);
        self.s.editors[who] = new;
    }

    /// Whether this is the same as closing the project and opening it with the other one.
    fn switch(&mut self, who: usize, id: ChangeId) {
        self.restarts += 1;
        let copy = self.paths[who].with_file_name("Again.moss");
        std::fs::create_dir(&copy).unwrap();
        for name in ["changes.log", "local"] {
            std::fs::copy(self.paths[who].join(name), copy.join(name)).unwrap();
        }
        let (mut folder, _) = ProjectFolder::open(&copy, person(who).id).unwrap();
        folder.append_open(id).unwrap();
        drop(folder);
        // Only the session that has undone a deletion brings back what two have deleted, and a
        // switch goes on in it.
        let (session, clock) = (self.s.editors[who].session(), Clock::fixed(1_000_000));
        let (mut again, _) = Editor::open_with(&copy, person(who), session, clock).unwrap();
        // But it counts what it makes from the start again, and the song has the first ones already.
        for _ in 0..10_000 {
            again.new_id();
        }

        let e = &mut self.s.editors[who];
        let is_new_there = id != e.alternative() && {
            let there = e.look_into(id).unwrap();
            there.project().person(there.me()).is_none()
        };
        let is_other = id != e.alternative();
        e.open_alternative(id).unwrap();
        // Each has said its name there with a change of its own.
        if !is_new_there {
            assert_same(e, &again);
        }
        if is_other && self.is_server && self.s.below(2) == 0 {
            let [a, b] = [&mut self.s.editors[who], &mut again].map(|e| {
                let before = e.history.steps.len();
                let told = e.settle_crossings().unwrap();
                let made = e.history.steps[before..].iter().map(|step| &step.change);
                let made = made.map(|it| (it.label.clone(), it.seen, it.writes.len()));
                let regions = e.project().clips().map(|it| (it.start, it.end(), it.track));
                let regions: BTreeSet<_> = regions.collect();
                (told, made.collect::<Vec<_>>(), regions)
            });
            assert_eq!(a, b, "a switch is not like a restart");
        }
        drop(again);
        std::fs::remove_dir_all(copy).unwrap();
    }

    /// Goes on in a copy with another name, and everybody with it on a new server.
    fn save_as(&mut self, who: usize) {
        self.restarts += 1;
        let name = format!("Copy {}", self.restarts);
        let path = self.paths[who].with_file_name(format!("{name}.moss"));
        let e = &mut self.s.editors[who];
        let ids: Vec<_> = e.alternatives().iter().map(|it| it.id).collect();
        let had: Vec<_> = ids.iter().map(|id| e.look_into(*id).unwrap()).collect();
        e.save_as(&path).unwrap();
        for (id, had) in ids.into_iter().zip(&had) {
            let there = e.look_into(id).unwrap();
            assert_eq!(there.project().name(), name);
            let (now, had) = (members(&there), members(had));
            assert!(had.is_subset(&now) && now.len() == had.len() + 1);
            let new = now.difference(&had).map(|change| (*change, id));
            self.made_in.extend(new);
        }
        self.paths[who] = path;
        self.go_to_a_new_server();
    }

    /// A change from about the end of time, which writes over a part of the song that somebody
    /// has open: what was there, or what is there in another object.
    fn strike(&mut self) {
        let who = self.s.below(self.s.editors.len());
        let (end, ahead) = (Clock::END, Clock::MOST_AHEAD);
        let times = [LATEST - 3, end + 3 * ahead, end + ahead, end];
        let time = times[self.s.below(4)] + self.s.below(4) as u64;
        let e = &self.s.editors[who];
        let mut all = BTreeMap::new();
        // Without the name of the song, or nobody could give a copy another one.
        let parts = e.document().objects();
        for (object, record) in parts.filter(|(object, _)| *object != crate::ObjectId::PROJECT) {
            let values = record.entries();
            all.extend(values.map(|(field, entry)| ((field, object), entry.value.clone())));
        }
        let made_in = e.alternative();
        let mut change = e.history.steps[0].change.clone();
        change.id = ChangeId {
            time,
            session: (900 << 40) + self.s.changes.len() as u64,
        };
        change.author.person = PersonId::from_raw(0xBAD);
        change.writes.clear();
        let all: Vec<_> = all.into_iter().collect();
        let step = 1 + self.s.below(6);
        for (place, ((field, object), value)) in all.iter().enumerate().step_by(step) {
            let other = &all[(place + 1 + self.s.below(3)) % all.len()];
            // Nothing becomes another kind of thing.
            let is_like = other.0.0 == *field && *field != crate::Field::BIRTH;
            let value = if is_like { &other.1 } else { value };
            change.writes.push(crate::change::Write {
                object: *object,
                field: *field,
                value: value.clone(),
                origin: None,
            });
        }
        self.made_in.insert(change.id, made_in);
        let change = match made_in {
            ChangeId::MAIN => change,
            _ => change.pack(made_in),
        };
        self.s.publish(usize::MAX, vec![change]);
    }

    fn act(&mut self, who: usize) {
        let e = &self.s.editors[who];
        let ids: Vec<_> = e.alternatives().iter().map(|it| it.id).collect();
        let id = self.s.pick(&ids).unwrap();
        let name = NAMES[self.s.below(4)];
        let action = self.s.below(30);
        // Main is the only one that nobody can rename or delete.
        let is_main = id == ChangeId::MAIN;
        let refused = |result: Result<(), EditError>| assert_eq!(result.is_err(), is_main);
        let e = &mut self.s.editors[who];
        match action {
            0 | 1 => return self.s.is_online[who] ^= true,
            2..=4 => self.s.undo(who),
            5 => {
                let history: Vec<_> = e.history().iter().map(|line| line.id).collect();
                let to = self.s.pick(&history).unwrap();
                self.s.editors[who].go_back_to(to).unwrap();
            }
            6 | 7 if ids.len() < 6 => {
                let (parent, had) = (e.alternative(), members(e));
                let document = e.document().clone();
                let is_withheld = |change: &Change| self.withheld.contains(&change.id);
                let is_struck = self.s.is_struck;
                let id = match e.new_alternative(name) {
                    Ok(id) => id,
                    Err(error) => {
                        let why = error.to_string();
                        let is_long = why.contains("history of this project");
                        // This one was made after such a change, so it has a time like that.
                        let is_late = is_struck && why.contains("a time that no clock shows");
                        let is_refused = is_long || is_late || e.unsent().any(is_withheld);
                        assert!(is_refused, "{error}");
                        return;
                    }
                };
                assert_eq!(e.document(), &document, "it begins with something else");
                self.begins.insert(id, (parent, had));
            }
            6..=10 => self.switch(who, id),
            11 => refused(e.rename_alternative(id, name)),
            12 => refused(e.delete_alternative(id)),
            13 => refused(e.restore_alternative(id)),
            14 => self.restart(who),
            15 => e.save().unwrap(),
            16 if self.is_server && self.withheld.is_empty() && self.s.below(3) == 0 => {
                self.save_as(who);
            }
            _ => drop(self.s.act(who)),
        }
        self.note(who);
    }

    /// Everybody has the same in every alternative, and that is what was done there.
    fn compare(&mut self) {
        self.exchange();
        let mut ids: Vec<_> = self.s.editors[0].alternatives();
        for e in &self.s.editors {
            assert_eq!(e.alternatives(), ids);
        }
        assert_eq!(ids.len(), self.begins.len() + 1);
        let start = self.s.below(ids.len());
        ids.rotate_left(start);
        let mut seen: BTreeMap<ChangeId, Document> = BTreeMap::new();
        for id in ids.into_iter().map(|it| it.id) {
            for who in 0..self.s.editors.len() {
                self.s.editors[who].open_alternative(id).unwrap();
                self.note(who);
            }
            self.exchange();
            let first = &self.s.editors[0];
            assert_eq!(members(first), self.expected(id));
            for e in &self.s.editors {
                assert_eq!(e.document(), first.document());
                assert_eq!(e.project(), first.project());
                assert!(!self.is_server || e.history() == first.history());
                check(e);
                for (id, document) in &seen {
                    assert_eq!(e.look_into(*id).unwrap().document(), document);
                }
            }
            let document = first.document().clone();
            seen.insert(id, document);
            // Without a server, somebody can have begun with a copy of a region, but not with
            // what it was copied from.
            let is_whole = self.is_server || id == ChangeId::MAIN;
            // Undo cannot take a region away that such a change has written, only what is in it.
            if is_whole && !self.s.is_struck {
                self.s.check_result();
            }
        }
        if self.is_server {
            self.assert_settled();
        }
        // What an older Moss makes of the same changes.
        let mut old = Editor::empty(person(3).id, 1, Clock::fixed(1_000_000));
        for change in &self.s.changes {
            old.merge(change.clone(), &mut Vec::new());
        }
        assert_eq!(old.document(), &seen[&ChangeId::MAIN]);
    }

    /// The same if some edits never leave the computer of their author. Then the songs can be
    /// different, but not because of what belongs to an alternative.
    fn compare_what_is_shared(&mut self) {
        self.exchange();
        for (who, e) in self.s.editors.iter().enumerate() {
            let ids: Vec<_> = e.alternatives().iter().map(|it| it.id).collect();
            assert_eq!(ids.len(), self.begins.len() + 1);
            let own: HashSet<_> = e.unsent().map(|change| change.id).collect();
            assert!(own.iter().all(|id| self.withheld.contains(id)), "{who}");
            for id in ids {
                let mut expected = self.expected(id);
                expected.retain(|id| own.contains(id) || !self.withheld.contains(id));
                assert_eq!(
                    members(&e.look_into(id).unwrap()),
                    expected,
                    "{who} in {id:?}"
                );
            }
        }
    }

    fn run_on_a_small_server(&mut self) {
        for _ in 0..60 + self.s.below(80) {
            let who = self.s.below(self.s.editors.len());
            self.act(who);
            if self.s.is_online[who] {
                self.meet(who, false);
            }
        }
        self.compare_what_is_shared();
        (0..self.s.editors.len()).for_each(|who| self.restart(who));
        self.compare_what_is_shared();
    }

    fn run(&mut self) {
        for step in 0..60 + self.s.below(80) {
            let who = self.s.below(self.s.editors.len());
            if self.expects {
                // As in every tick of Moss, so nobody edits what they have not looked at.
                self.settle(who);
            }
            let others = (self.s.below(12) == 0).then(|| documents(&self.s.editors[who]));
            let path = self.paths[who].clone();
            self.act(who);
            if self.s.is_struck && self.s.below(20) == 0 {
                self.strike();
            }
            check_lists(self.s.editors[who].project());
            // A copy has a new name in each.
            let others = others.filter(|_| self.paths[who] == path);
            if let Some(mut others) = others {
                let now = documents(&self.s.editors[who]);
                others.remove(&self.s.editors[who].alternative());
                for (id, document) in &others {
                    assert_eq!(
                        &now[id], document,
                        "an edit has changed another alternative"
                    );
                }
            }
            if self.s.is_online[who] {
                self.meet(who, false);
                check_lists(self.s.editors[who].project());
            }
            if self.expects && self.s.below(20) == 0 {
                self.compare_what_all_expect();
            }
            if step % 40 == 39 && self.is_server && self.s.below(4) == 0 {
                self.go_to_a_new_server();
            }
        }
        self.compare();
        for who in 0..self.s.editors.len() {
            self.restart(who);
        }
        self.compare();
    }
}

fn seeds(count: u64, run: impl Fn(u64) + std::panic::RefUnwindSafe) {
    let seeds = std::env::var("MOSS_SEEDS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(count);
    for seed in seed_range(seeds) {
        let result = std::panic::catch_unwind(|| run(seed));
        assert!(result.is_ok(), "seed {seed}");
    }
}

#[test]
fn everybody_ends_with_the_same_in_each_alternative() {
    seeds(40, |seed| Versions::new(seed, true).run());
}

/// What such a change has written stays, but in the same way for everybody, and Moss comes to an
/// end with what it does about that by itself.
#[test]
fn everybody_ends_with_the_same_after_changes_from_the_end_of_time() {
    seeds(40, |seed| {
        let mut all = Versions::new(seed, seed % 3 > 0);
        all.s.is_struck = true;
        all.settles_all = all.is_server && seed % 2 == 0;
        all.run();
    });
}

#[test]
fn closed_alternatives_are_settled_beside_the_open_song() {
    let sum = std::sync::Mutex::new(Visits::default());
    seeds(40, |seed| {
        let mut all = Versions::new(seed, true);
        all.settles_all = true;
        all.run();
        let mut sum = sum.lock().unwrap();
        sum.count += all.visits.count;
        sum.spared += all.visits.spared;
        sum.made += all.visits.made;
        sum.told += all.visits.told;
    });
    let sum = sum.into_inner().unwrap();
    println!("{sum:?}");
    assert!(sum.made > 0 && sum.told > 0, "{sum:?}");
    // Most of them, or Moss would read a long log after each edit in the open one.
    assert!(sum.spared > sum.count / 2, "{sum:?}");
}

/// Otherwise a song would leave its server without that.
#[test]
fn everybody_knows_whose_moss_is_about_to_make_something() {
    let sum = std::sync::Mutex::new(Expected::default());
    seeds(60, |seed| {
        let mut all = Versions::new(seed, true);
        all.settles_all = seed % 2 == 0;
        all.expects = true;
        all.run();
        println!("seed {seed}: {:?}", all.expected);
        let mut sum = sum.lock().unwrap();
        sum.known += all.expected.known;
        sum.missed += all.expected.missed;
        sum.in_vain += all.expected.in_vain;
    });
    let sum = sum.into_inner().unwrap();
    println!("{sum:?}");
    assert_eq!(sum.missed, 0, "{sum:?}");
    // With other seeds, others were right from a fifth as often as in vain to five times as often.
    assert!(sum.known > sum.in_vain / 10, "{sum:?}");
}

#[test]
fn the_same_if_changes_come_in_any_order() {
    seeds(20, |seed| Versions::new(seed, false).run());
}

/// Nobody else gets what is too large, but they get what its author does later.
#[test]
fn what_nobody_else_gets_belongs_to_no_alternative_of_theirs() {
    seeds(20, |seed| {
        let mut all = Versions::new(seed, true);
        let bytes = 200 + 100 * (seed as usize % 8);
        with_largest(bytes, || all.run_on_a_small_server());
    });
}
