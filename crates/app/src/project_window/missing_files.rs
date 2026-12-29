//! In a shared song, a copy waits for the files that the others still have to send. Some of them
//! may never come, so Moss asks.

use std::collections::BTreeSet;

use gpui::{AsyncWindowContext, WeakEntity};
use moss_project_model::FileHash;

use super::*;

/// How often it looks whether they are here.
const EVERY: Duration = Duration::from_millis(500);
/// When so many looks have found nothing new, Moss asks whether to go on. That is half a minute.
const PATIENCE: u32 = 60;

enum Question {
    Nobody,
    OnTheirWay,
    NotComing,
}

/// Returns the files that the copy goes without, or `None` if the person wants no copy.
pub(super) async fn wait(
    window: &WeakEntity<ProjectWindow>,
    cx: &mut AsyncWindowContext,
) -> Option<BTreeSet<FileHash>> {
    let mut without = BTreeSet::new();
    let mut before = None;
    let (mut looks, mut patience) = (0, PATIENCE);
    loop {
        let look = |this: &ProjectWindow, cx: &App| {
            let w = this.document.read(cx);
            // Nobody saves a project that is closed.
            (!w.is_closed()).then(|| {
                (
                    w.session().missing_files(),
                    w.session().transport().recording,
                )
            })
        };
        let (mut missing, is_recording) = window.read_with(cx, look).ok()??;
        missing.coming.retain(|file| !without.contains(file));
        missing.nobody.retain(|file| !without.contains(file));
        let MissingFiles { coming, nobody, .. } = &missing;
        if coming.is_empty() && nobody.is_empty() {
            return Some(without);
        }
        let is_first = before.is_none();
        looks = match before.as_ref() == Some(&missing) {
            true => looks + 1,
            false => 0,
        };
        let question = match () {
            // Nobody answers now, and the recording must not stop for this.
            () if is_recording && !is_first => None,
            () if !nobody.is_empty() => Some(Question::Nobody),
            () if is_first => Some(Question::OnTheirWay),
            () => (looks >= patience).then_some(Question::NotComing),
        };
        if let Some(question) = question {
            let ask = |window: &mut Window, cx: &mut App| question.ask(&missing, window, cx);
            let answer = cx.update(ask).ok()?.await?;
            match (question, answer) {
                // Only for the rest.
                (Question::Nobody, 0) => without.extend(nobody),
                (Question::OnTheirWay, 0) => {}
                (Question::NotComing, 0) => (looks, patience) = (0, patience * 2),
                (Question::OnTheirWay | Question::NotComing, 1) => without.extend(coming),
                _ => return None,
            }
        }
        before = Some(missing);
        cx.background_executor().timer(EVERY).await;
    }
}

impl Question {
    fn ask(
        &self,
        missing: &MissingFiles,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Option<usize>> {
        let (coming, nobody) = (missing.coming.len(), missing.nobody.len());
        let silent = |files: usize| {
            t!(
                files,
                "Without it, its regions stay silent in the copy for good."
                    | "Without them, their regions stay silent in the copy for good."
            )
        };
        let (question, detail) = match self {
            Self::Nobody => (
                t!(
                    nobody,
                    "Nobody who is here has 1 file of this song."
                        | "Nobody who is here has {n} files of this song."
                ),
                silent(nobody),
            ),
            Self::OnTheirWay => {
                let detail = t!(
                    "Without them, their regions stay silent in the copy for good. \
                     Moss can wait, and then save the copy by itself."
                );
                return ask_to_wait(coming, detail, window, cx);
            }
            Self::NotComing => (
                t!(
                    coming,
                    "1 file of this song has not come. Perhaps nobody who is here has it."
                        | "{n} files of this song have not come. Perhaps nobody who is here has them."
                ),
                silent(coming),
            ),
        };
        let buttons: &'static [_] = match self {
            Self::Nobody if nobody == 1 => &[n!("Save Without It"), n!("Cancel")],
            Self::Nobody => &[n!("Save Without Them"), n!("Cancel")],
            _ if coming == 1 => &[n!("Wait"), n!("Save Without It"), n!("Cancel")],
            _ => &[n!("Wait"), n!("Save Without Them"), n!("Cancel")],
        };
        file_dialogs::ask(&question, Some(&detail), buttons, window, cx)
    }
}
