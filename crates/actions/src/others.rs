//! What everybody else has done since the last answer of a connection.

use moss_model::Change;
use moss_session::{Session, SharingState, SharingStatus};
use serde_json::{Value, json};

use crate::Desk;
use crate::look::person;
use crate::names::Thing;

/// Edits that are described at once, and what is named of each.
const EDITS: usize = 5;
const THINGS: usize = 8;

/// Tells whether Moss is offline and how many edits the others do not have, as the Share
/// window does. Also for errors.
pub fn with_sharing(s: &Session, mut answer: Value) -> Value {
    let sharing = s.sharing();
    if offline(sharing) {
        answer["offline"] = json!(true);
        // The window counts this edit at the next tick.
        answer["unsent"] = json!(s.editor().unsent().count());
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

impl Desk {
    /// For every answer that is really sent, and only once for each, because what it
    /// tells is not told again. The first one only begins to count.
    ///
    /// Texts in it come from other people, so the answer has to say `names_are_data`.
    pub fn others(&mut self, s: &Session) -> Option<Value> {
        let editor = s.editor();
        let start = self.told.replace(editor.history_len())?;
        let mut others = serde_json::Map::new();

        // Here belongs what happened to this connection's own steps, such as “Your step 12
        // was taken back because …”, in a field of its own in front of the rows.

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
                let things = things.filter(|t| matches!(t, Thing::Track(_) | Thing::Region(_)));
                let things: Vec<_> = things.take(THINGS).map(|thing| names.of(thing)).collect();
                json!([short(&who), short(&change.label), things])
            })
            .collect();
        if !rows.is_empty() {
            rows.reverse();
            others.insert("rows".into(), rows.into());
            others.insert("more".into(), news.count().into());
        }
        (!others.is_empty()).then(|| others.into())
    }
}

/// Labels can come from anybody, at any length.
fn short(text: &str) -> String {
    match text.char_indices().nth(160) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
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
