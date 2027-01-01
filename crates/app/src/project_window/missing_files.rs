//! In a shared song, a copy waits for the files that the others still have to send. Some of them
//! may never come, so Moss asks.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{AsyncWindowContext, WeakEntity};
use moss_project_model::FileHash;

use super::*;
use crate::application::{self, FILES_EVERY};

/// When so many looks have found nothing new, Moss asks whether to go on. That is half a minute.
const LOOKS: u32 = 60;

#[derive(Clone, Copy)]
enum Question {
    Nobody,
    OnTheirWay,
    NotComing,
}

/// How long to wait without a word.
pub(crate) struct Patience {
    /// So many looks have found that nothing comes.
    looks: u32,
    most_looks: u32,
    coming: BTreeSet<FileHash>,
    received: BTreeMap<FileHash, u64>,
}

impl Patience {
    pub(crate) fn new() -> Self {
        Self {
            looks: 0,
            most_looks: LOOKS,
            coming: BTreeSet::new(),
            received: BTreeMap::new(),
        }
    }

    /// Returns whether it is at an end. One more file that is missing does not begin the half
    /// minute again, nor does one that breaks off again and again: both could go on for ever.
    pub(crate) fn ends(
        &mut self,
        coming: &BTreeSet<FileHash>,
        received: impl IntoIterator<Item = (FileHash, u64)>,
    ) -> bool {
        let has_arrived = !self.coming.is_subset(coming);
        self.received.retain(|file, _| coming.contains(file));
        let mut advanced = false;
        for (file, bytes) in received {
            if coming.contains(&file) {
                let most = self.received.entry(file).or_default();
                advanced |= bytes > *most;
                *most = (*most).max(bytes);
            }
        }
        if has_arrived || advanced {
            self.looks = 0;
        } else {
            self.looks += 1;
        }
        self.coming.clone_from(coming);
        self.looks >= self.most_looks
    }

    fn begin_again(&mut self, most_looks: u32) {
        (self.looks, self.most_looks) = (0, most_looks);
    }

    pub(crate) fn wait_longer(&mut self) {
        self.begin_again(self.most_looks * 2);
    }
}

/// Returns the files that the copy goes without, or `None` if the person wants no copy.
pub(super) async fn wait(
    window: &WeakEntity<ProjectWindow>,
    cx: &mut AsyncWindowContext,
) -> Option<BTreeSet<FileHash>> {
    let mut without = BTreeSet::new();
    let mut awaited = BTreeSet::new();
    // Until the person has chosen to wait, they take the copy for made after each answer. So
    // Moss asks at once about what has gone missing while the question was open.
    let mut waits = false;
    let mut patience = Patience::new();
    loop {
        let look = |this: &ProjectWindow, cx: &App| {
            let w = this.document.read(cx);
            // Nobody saves a project that is closed.
            (!w.is_closed()).then(|| {
                let session = w.session();
                let mut missing = session.missing_files();
                if session.sharing().invite.is_none() {
                    // Somebody has chosen Stop Sharing, and nobody sends anything any more.
                    missing.nobody = session.missing_of(&awaited);
                }
                let is_recording = session.transport().recording;
                (missing, is_recording, application::is_asking(cx))
            })
        };
        let (mut missing, is_recording, is_asking) = window.read_with(cx, look).ok()??;
        if is_asking {
            // Whether to close the project, for example. The copy is made after Cancel.
            cx.background_executor().timer(FILES_EVERY).await;
            continue;
        }
        awaited.extend(missing.coming.union(&missing.nobody).copied());
        missing.coming.retain(|file| !without.contains(file));
        missing.nobody.retain(|file| !without.contains(file));
        let MissingFiles {
            coming,
            nobody,
            received,
        } = &missing;
        if coming.is_empty() && nobody.is_empty() {
            return Some(without);
        }
        let ends = patience.ends(coming, received.iter().map(|(&file, &bytes)| (file, bytes)));
        let question = match () {
            // Nobody answers now, and the recording must not stop for this.
            () if waits && is_recording => None,
            () if !nobody.is_empty() => Some(Question::Nobody),
            () if !waits => Some(Question::OnTheirWay),
            () => ends.then_some(Question::NotComing),
        };
        let Some(question) = question else {
            cx.background_executor().timer(FILES_EVERY).await;
            continue;
        };
        let ask = |window: &mut Window, cx: &mut App| question.ask(&missing, window, cx);
        let answer = cx.update(ask).ok()?.await?;
        match (question, answer) {
            // They go on waiting only for the rest.
            (Question::Nobody, 0) => {
                waits &= !coming.is_empty();
                without.extend(nobody);
            }
            (Question::OnTheirWay, 0) => {
                waits = true;
                patience.begin_again(LOOKS);
            }
            (Question::NotComing, 0) => patience.wait_longer(),
            (Question::OnTheirWay | Question::NotComing, 1) => {
                without.extend(coming);
                waits = false;
            }
            _ => return None,
        }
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
            Self::NotComing => return ask_again(coming, &silent(coming), window, cx),
        };
        let buttons: &'static [_] = if nobody == 1 {
            &[n!("Save Without It"), n!("Cancel")]
        } else {
            &[n!("Save Without Them"), n!("Cancel")]
        };
        file_dialogs::ask(&question, Some(&detail), buttons, window, cx)
    }
}

pub(crate) fn ask_again(
    files: usize,
    detail: &str,
    window: &mut Window,
    cx: &mut App,
) -> Task<Option<usize>> {
    let question = t!(
        files,
        "1 file of this song has not come. Perhaps nobody who is here has it."
            | "{n} files of this song have not come. Perhaps nobody who is here has them."
    );
    let buttons: &'static [_] = if files == 1 {
        &[n!("Wait"), n!("Save Without It"), n!("Cancel")]
    } else {
        &[n!("Wait"), n!("Save Without Them"), n!("Cancel")]
    };
    file_dialogs::ask(&question, Some(detail), buttons, window, cx)
}

pub(crate) fn template_detail() -> &'static str {
    t!(
        "Without them, their regions stay silent in the template for good. \
         Moss can wait, and then save the template by itself."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_file_that_is_making_progress_keeps_save_as_waiting() {
        let [take, small] = [1, 2].map(|n| FileHash([n; 32]));
        let mut patience = Patience::new();
        patience.begin_again(2);
        let coming = BTreeSet::from([take, small]);
        assert!(!patience.ends(&coming, [(take, 80)]));
        for done in [10, 20, 30] {
            assert!(!patience.ends(&coming, [(take, 80), (small, done)]));
            assert_eq!(patience.looks, 0);
        }
        assert!(!patience.ends(&coming, [(take, 80)]));
        assert!(patience.ends(&coming, [(take, 80), (small, 10)]));
    }

    #[test]
    fn only_what_comes_begins_the_half_minute_again() {
        let mut patience = Patience::new();
        let mut looks = |files: &[u8], received: Option<(u8, u64)>| {
            let coming = files.iter().map(|&file| FileHash([file; 32])).collect();
            let received = received.map(|(file, bytes)| (FileHash([file; 32]), bytes));
            patience.ends(&coming, received);
            patience.looks
        };
        assert_eq!(looks(&[1], None), 1);
        // Somebody records one after the other.
        assert_eq!(looks(&[1, 2], None), 2);
        assert_eq!(looks(&[1, 2, 3], Some((3, 0))), 3);
        // A large one comes slowly.
        assert_eq!(looks(&[1, 2, 3], Some((3, 1))), 0);
        assert_eq!(looks(&[1, 2, 3], Some((3, 2))), 0);
        // It breaks off and begins again.
        assert_eq!(looks(&[1, 2, 3], None), 1);
        assert_eq!(looks(&[1, 2, 3], Some((3, 1))), 2);
        assert_eq!(looks(&[1, 2, 3], Some((3, 3))), 0);
        // It is here, and the next one begins.
        assert_eq!(looks(&[1, 2], Some((2, 1))), 0);
        assert_eq!(looks(&[1, 2], Some((2, 1))), 1);
    }

    #[test]
    fn a_different_file_can_make_progress_after_a_failed_transfer() {
        let mut patience = Patience::new();
        let [first, second, unrelated] = [1, 2, 3].map(|file| FileHash([file; 32]));
        let coming = BTreeSet::from([first, second]);
        assert!(!patience.ends(&coming, [(first, 80)]));
        for _ in 1..LOOKS {
            assert!(!patience.ends(&coming, [(unrelated, 90)]));
        }
        assert!(!patience.ends(&coming, [(second, 10)]));
        for _ in 1..LOOKS {
            assert!(!patience.ends(&coming, [(first, 70)]));
        }
        assert!(patience.ends(&coming, [(second, 10)]));
    }
}
