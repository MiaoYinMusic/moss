//! What everybody else has done since the last answer of a connection.

use moss_project_model::{Change, Outcome};
use moss_project_session::{Session, SharingState, SharingStatus};
use serde_json::{Value, json};

use crate::ActionRunner;
use crate::queries::person;
use crate::short_ids::Thing;

/// Edits that are described at once, and what is named of each.
const EDITS: usize = 5;
const THINGS: usize = 8;
const YOURS: usize = 10;

/// The longest label, and the longest text that names some.
const LABEL: usize = 160;
const TEXT: usize = 1000;

/// JSON escapes some characters to six bytes. The rest is for keys, IDs and the envelope.
pub(crate) const ANSWER_OVERHEAD_BYTES: usize = 6 * (2 * EDITS * LABEL + YOURS * TEXT) + 4096;

/// Tells whether Moss is offline and how many edits the others do not have, as the Share
/// window does. Also for errors.
pub fn with_sharing(s: &Session, answer: Value) -> Value {
    add_sharing(s.sharing(), || s.editor().unsent().count(), answer)
}

fn add_sharing(sharing: &SharingState, unsent: impl Fn() -> usize, mut answer: Value) -> Value {
    if offline(sharing) {
        answer["offline"] = json!(true);
        // The window counts this edit at the next tick.
        answer["unsent"] = json!(unsent());
        if let SharingStatus::Refused(why) = &sharing.status {
            answer["refused"] = json!(why);
        }
    } else if sharing.unsent > 0 {
        // A slow line, or a server that takes no more.
        answer["unsent"] = json!(sharing.unsent);
    }
    answer
}

fn offline(sharing: &SharingState) -> bool {
    match sharing.status {
        SharingStatus::NotShared | SharingStatus::Connected => false,
        SharingStatus::Offline(_) => true,
        // The first attempt to share can be pending or refused before a project exists.
        SharingStatus::Connecting | SharingStatus::Refused(_) => sharing.invite.is_some(),
    }
}

impl ActionRunner {
    /// For every answer that is really sent, and only once for each, because what it
    /// tells is not told again. The first one in each alternative only begins to count.
    ///
    /// Texts in it come from other people, so the answer has to say `names_are_data`.
    pub fn others(&mut self, s: &mut Session) -> Option<Value> {
        let mut others = serde_json::Map::new();
        let (yours, left) = self.crossed(s);
        if !yours.is_empty() {
            others.insert("yours".into(), yours.into());
        }
        if left > 0 {
            others.insert("yours_more".into(), left.into());
        }
        let open = s.editor().alternative();
        if let Some(start) = self.told.insert(open, s.editor().history_len()) {
            self.news(s, start, &mut others);
        }
        (!others.is_empty()).then(|| others.into())
    }

    /// What has become of steps of this agent that somebody else's edit has crossed, such
    /// as that one was taken back. The rest of a long list comes with the next answers.
    fn crossed(&self, s: &mut Session) -> (Vec<Value>, usize) {
        let live = self.shared.live.borrow();
        let (crossings, left) = s.take_crossings(YOURS, |agent| {
            let is_free = || !live.contains(&agent.task);
            agent.name == self.agent && (self.steps.contains(&agent.task) || is_free())
        });
        let crossings = crossings.into_iter().map(|crossing| {
            let outcome = match crossing.outcome {
                Outcome::TakenBack => "taken_back",
                Outcome::Both => "both_stay",
                Outcome::Lost => "not_in_the_song",
                Outcome::Recovered => "recording_brought_back",
                Outcome::Moved => "other_place",
                Outcome::MadeAgain => "made_again",
            };
            let step = crossing.author.agent.map(|agent| agent.task);
            json!({"step": step, "outcome": outcome, "text": short(&crossing.text, TEXT)})
        });
        (crossings.collect(), left)
    }

    /// What was done after the first `start` changes.
    fn news(&self, s: &Session, start: usize, others: &mut serde_json::Map<String, Value>) {
        let editor = s.editor();
        // Two connections of one person are as much two agents as those of two people.
        let is_own = |change: &Change| {
            let agent = change.author.agent.as_ref();
            agent.is_some_and(|agent| self.steps.contains(&agent.task))
                && editor.is_from_here(change)
        };
        let mut news = editor.changes_since(start).rev().filter(|c| !is_own(c));
        let mut names = self.shared.names.borrow_mut();
        let mut rows: Vec<_> = (news.by_ref().take(EDITS))
            .map(|change| {
                let mut who = person(s, change.author.person);
                if let Some(agent) = &change.author.agent {
                    who = format!("{}, for {who}", agent.name);
                }
                let things = editor.touched_by(change).into_iter();
                let things = things.filter_map(|thing| Thing::history_object(thing).1);
                let mut things = things.filter(|t| matches!(t, Thing::Track(_) | Thing::Region(_)));
                let listed = things.by_ref().take(THINGS);
                let listed: Vec<_> = listed.map(|thing| names.of(thing)).collect();
                let mut row = vec![
                    json!(short(&who, LABEL)),
                    json!(short(&change.label, LABEL)),
                    json!(listed),
                ];
                match things.count() {
                    0 => {}
                    more => row.push(json!(format!("and {more} more"))),
                }
                json!(row)
            })
            .collect();
        if !rows.is_empty() {
            rows.reverse();
            others.insert("rows".into(), rows.into());
            others.insert("more".into(), news.count().into());
        }
    }
}

/// Labels can come from anybody, at any length.
fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[test]
fn the_reply_budget_covers_escaped_collaborator_text() {
    let label = format!("{}…", "\0".repeat(LABEL));
    let conflict = format!("{}…", "\0".repeat(TEXT));
    let rows = vec![json!([label, label, ["t1"]]); EDITS];
    let yours = vec![json!({"step": 1, "outcome": "taken_back", "text": conflict}); YOURS];
    let answer = json!({"others": {"rows": rows, "yours": yours}});
    assert!(answer.to_string().len() < ANSWER_OVERHEAD_BYTES);
}

#[test]
fn offline_is_about_the_connection_not_the_backlog() {
    use SharingStatus::*;
    let mut state = SharingState {
        unsent: 12,
        ..Default::default()
    };
    assert!(!offline(&state));
    state.status = Connecting;
    assert!(!offline(&state));
    state.invite = Some("shared".into());
    for status in [Connecting, Refused("key".into()), Offline("away".into())] {
        state.status = status;
        assert!(offline(&state));
    }
    state.status = Connected;
    assert!(!offline(&state));
}

#[cfg(test)]
#[test]
fn a_refusal_comes_with_its_reason() {
    let mut sharing = SharingState {
        status: SharingStatus::Refused("Update Moss to go on together.".into()),
        invite: Some("shared".into()),
        ..Default::default()
    };
    let told = |sharing: &SharingState| add_sharing(sharing, || 2, json!({}));
    let expected = json!({
        "offline": true, "unsent": 2, "refused": "Update Moss to go on together."
    });
    assert_eq!(told(&sharing), expected);
    sharing.status = SharingStatus::Offline("No network".into());
    assert_eq!(told(&sharing), json!({ "offline": true, "unsent": 2 }));
}
