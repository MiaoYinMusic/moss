//! Whose Moss still has to take back a step that does not fit together with one of somebody
//! else. Nobody can do it for them, and until then everybody has both steps.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use moss_project_model::{ChangeId, PersonId};

use super::{Sharing, SharingStatus};
use crate::state::Core;

/// Whoever is there takes it back at once. A warning about that would only flicker.
pub(super) const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct TakeBacks {
    /// The steps that wait. `None` until the song is here as the others have left it.
    pub steps: Option<BTreeMap<ChangeId, Wait>>,
    /// What the window shows.
    pub people: BTreeSet<PersonId>,
}

pub(super) struct Wait {
    /// Its author is offline, records or has another alternative open.
    pub is_away: bool,
    pub since: Instant,
    /// It has come since the song was opened, and nobody has read about it yet.
    is_news: bool,
    /// Its author has been there with nothing to do, so their Moss keeps it.
    stays: bool,
}

impl Sharing {
    /// Another alternative is open now.
    pub fn forget_take_backs(&mut self, core: &mut Core) {
        let shown = std::mem::take(&mut self.take_backs).people;
        core.changed.sharing |= !shown.is_empty();
    }

    /// Sees who is waited for now, and tells it once when that begins.
    pub fn look_at_take_backs(&mut self, core: &mut Core) {
        let Some(waiting) = self.find_take_backs(core) else {
            return;
        };
        let shown = std::mem::take(&mut self.take_backs.people);
        for (person, is_news) in &waiting {
            if *is_news && !shown.contains(person) {
                let who = core.editor.name_of(*person);
                core.notice(format!(
                    "One of {who}’s steps hasn’t been taken back yet. It does not fit together \
                     with a step of somebody else. {who}’s Moss takes it back as soon as it is \
                     connected and not recording. Until then, regions can be in the wrong place \
                     or play twice."
                ));
            }
        }
        let people: BTreeSet<_> = waiting.into_keys().collect();
        core.changed.sharing |= people != shown;
        self.take_backs.people = people;
    }

    /// Who is waited for, and whether that is news. `None` if it cannot be said now, so what is
    /// shown stays.
    fn find_take_backs(&mut self, core: &Core) -> Option<BTreeMap<PersonId, bool>> {
        let mut waiting = BTreeMap::new();
        if !self.is_shared() {
            // Nobody takes anything back here any more.
            self.take_backs.steps = None;
            return Some(waiting);
        }
        if !core.editor.is_settled() {
            return None;
        }
        // What takes a step back can arrive some seconds after the step.
        let has_all = match self.state.status {
            SharingStatus::Offline(_) | SharingStatus::Refused(_) => true,
            _ => self.is_quiet(),
        };
        let is_news = self.take_backs.steps.is_some();
        if !is_news && !has_all {
            return None;
        }
        let mut awaited = core.editor.awaited_steps();
        awaited.retain(|_, person| *person != core.editor.me());
        let steps = self.take_backs.steps.get_or_insert_default();
        steps.retain(|id, _| awaited.contains_key(id));
        for (id, person) in awaited {
            let is_away = !self
                .people
                .here(core.editor.alternative())
                .contains(&person)
                || self.people.is_recording(person);
            let now = Instant::now();
            let wait = steps.entry(id).or_insert(Wait {
                is_away,
                since: now,
                is_news,
                stays: false,
            });
            if wait.is_away != is_away {
                (wait.is_away, wait.since) = (is_away, now);
            }
            let is_long = now.duration_since(wait.since) >= PATIENCE;
            wait.stays |= is_long && !is_away;
            let can_begin = has_all || self.take_backs.people.contains(&person);
            if is_long && is_away && !wait.stays && can_begin {
                *waiting.entry(person).or_insert(false) |= std::mem::take(&mut wait.is_news);
            }
        }
        Some(waiting)
    }
}
