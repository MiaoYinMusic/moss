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
struct Patience {
    /// So many looks have found that nothing comes.
    looks: u32,
    most_looks: u32,
    coming: BTreeSet<FileHash>,
    received: BTreeMap<FileHash, u64>,
}

impl Patience {
    /// Returns whether it is at an end. One more file that is missing does not begin the half
    /// minute again, nor does one that breaks off again and again: both could go on for ever.
    fn ends(&mut self, missing: &MissingFiles) -> bool {
        let has_arrived = !self.coming.is_subset(&missing.coming);
        self.received
            .retain(|file, _| missing.coming.contains(file));
        let mut advanced = false;
        for (&file, &bytes) in &missing.received {
            if missing.coming.contains(&file) {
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
        self.coming.clone_from(&missing.coming);
        self.looks >= self.most_looks
    }

    fn begin_again(&mut self, most_looks: u32) {
        (self.looks, self.most_looks) = (0, most_looks);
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
    let mut patience = Patience {
        looks: 0,
        most_looks: LOOKS,
        coming: BTreeSet::new(),
        received: BTreeMap::new(),
    };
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
        let MissingFiles { coming, nobody, .. } = &missing;
        if coming.is_empty() && nobody.is_empty() {
            return Some(without);
        }
        let ends = patience.ends(&missing);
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
            (Question::NotComing, 0) => patience.begin_again(patience.most_looks * 2),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_file_that_is_making_progress_keeps_save_as_waiting() {
        let [take, small] = [1, 2].map(|n| FileHash([n; 32]));
        let mut patience = Patience {
            looks: 0,
            most_looks: 2,
            coming: BTreeSet::new(),
            received: BTreeMap::new(),
        };
        let mut missing = MissingFiles {
            coming: [take, small].into(),
            received: [(take, 80)].into(),
            ..MissingFiles::default()
        };
        assert!(!patience.ends(&missing));
        for done in [10, 20, 30] {
            missing.received.insert(small, done);
            assert!(!patience.ends(&missing));
            assert_eq!(patience.looks, 0);
        }
        missing.received.remove(&small);
        assert!(!patience.ends(&missing));
        missing.received.insert(small, 10);
        assert!(patience.ends(&missing));
    }

    #[test]
    fn only_what_comes_begins_the_half_minute_again() {
        let mut patience = Patience {
            looks: 0,
            most_looks: LOOKS,
            coming: BTreeSet::new(),
            received: BTreeMap::new(),
        };
        let mut looks = |files: &[u8], received: Option<(u8, u64)>| {
            let coming = files.iter().map(|&file| FileHash([file; 32])).collect();
            let missing = MissingFiles {
                coming,
                received: received
                    .into_iter()
                    .map(|(file, done)| (FileHash([file; 32]), done))
                    .collect(),
                ..Default::default()
            };
            patience.ends(&missing);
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
}
