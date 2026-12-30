//! Steps in the mixer, as the history shows them: which track, from where to where, and one
//! line for several moves of the same control.

use std::collections::{HashMap, HashSet};

use moss_project_model::{
    Automated, ChangeId, ChangeKind, Editor, HistoryEntry, MIN_VOLUME_DB, MixerEdit,
};
use moss_ui_kit::words;

use crate::mixer::channel_strip::{db_text, pan_text};
use crate::project_window::history_panel::Detail;

/// After a longer pause, the next move is something new.
const PAUSE_MS: u64 = 2 * 60 * 1000;

/// Moves of the same controls, one soon after the other.
pub struct Fold {
    /// The oldest first.
    pub steps: Vec<ChangeId>,
    /// From where the first one began to where the last one ended.
    pub edits: Vec<MixerEdit>,
    is_undone: bool,
}

#[derive(Default)]
pub struct Folds {
    /// By the newest step. Each has at least two.
    pub folded: HashMap<ChangeId, Fold>,
    /// Tracks that somebody has muted and soon unmuted again, or the other way round.
    pub hidden: HashSet<ChangeId>,
}

impl Folds {
    fn add(&mut self, fold: Fold) {
        let [_, .., newest] = fold.steps[..] else {
            return;
        };
        let is_as_before =
            |edit: &MixerEdit| matches!(edit.of, Automated::Mute(_)) && edit.from == edit.to;
        if !fold.is_undone && fold.edits.iter().all(is_as_before) {
            self.hidden.extend(fold.steps);
        } else {
            self.folded.insert(newest, fold);
        }
    }
}

/// Which steps can share a line. `history` is in its own order, the oldest first.
///
/// Moves of several controls can alternate, as when somebody mutes one track after the other
/// to listen. But whatever else happens in between ends all folds: an edit, a save, a conflict,
/// or a step of anybody else. So nothing is left out that could matter between two moves.
pub fn fold(
    history: &[HistoryEntry],
    edits: &HashMap<ChangeId, Vec<MixerEdit>>,
    conflicts: &HashSet<ChangeId>,
) -> Folds {
    let mut folds = Folds::default();
    let mut open: Vec<Fold> = Vec::new();
    let mut last: Option<&HistoryEntry> = None;
    for entry in history {
        let is_move = matches!(entry.kind, ChangeKind::Mixer | ChangeKind::Edit)
            && entry.author.agent.is_none()
            && !conflicts.contains(&entry.id);
        let Some(moved) = edits.get(&entry.id).filter(|_| is_move) else {
            open.drain(..).for_each(|fold| folds.add(fold));
            last = None;
            continue;
        };
        let goes_on = last.is_some_and(|last| {
            last.author == entry.author && last.unix_ms.abs_diff(entry.unix_ms) <= PAUSE_MS
        });
        if !goes_on {
            open.drain(..).for_each(|fold| folds.add(fold));
        }
        last = Some(entry);
        let is_same = |fold: &Fold| {
            fold.is_undone == entry.is_undone
                && fold.edits.len() == moved.len()
                && (moved.iter()).all(|edit| fold.edits.iter().any(|it| it.of == edit.of))
        };
        if let Some(fold) = open.iter_mut().find(|fold| is_same(fold)) {
            fold.steps.push(entry.id);
            for edit in &mut fold.edits {
                if let Some(now) = moved.iter().find(|it| it.of == edit.of) {
                    edit.to = now.to;
                }
            }
            continue;
        }
        // Another one that moves only some of the same controls would no longer be right.
        let touches = |fold: &mut Fold| {
            (moved.iter()).any(|edit| fold.edits.iter().any(|it| it.of == edit.of))
        };
        open.extract_if(.., touches)
            .for_each(|fold| folds.add(fold));
        open.push(Fold {
            steps: vec![entry.id],
            edits: moved.clone(),
            is_undone: entry.is_undone,
        });
    }
    open.into_iter().for_each(|fold| folds.add(fold));
    folds
}

pub fn detail(editor: &Editor, edits: &[MixerEdit]) -> Detail {
    let mut names: Vec<String> = Vec::new();
    for edit in edits {
        let name = match editor.names_of_control(edit.of)[..] {
            [track, bus] => t!("{track}, send to {bus}", track, bus),
            [track] => track.to_owned(),
            _ => continue,
        };
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    let value = match edits {
        [edit] => value(edit),
        _ => String::new(),
    };
    Detail {
        of: words::listed(&names),
        value,
    }
}

fn value(edit: &MixerEdit) -> String {
    let change = |text: fn(f64) -> String| match (text(edit.from), text(edit.to)) {
        (from, to) if from == to => to,
        (from, to) => format!("{from} → {to}"),
    };
    match edit.of {
        Automated::Volume(_) | Automated::Level(_) => t!("{db} dB", db = change(decibels)),
        Automated::Pan(_) => change(|pan| pan_text(pan as f32)),
        // The label says whether it is on.
        _ => String::new(),
    }
}

fn decibels(value: f64) -> String {
    db_text(match value <= MIN_VOLUME_DB {
        true => f32::NEG_INFINITY,
        false => value as f32,
    })
}
