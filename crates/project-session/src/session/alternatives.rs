//! Going from one alternative of the song to another.
//!
//! A switch is an opening that keeps the window, the engine, the transport and the plug-ins
//! that both songs have:
//!
//! 1. Refuse while something could still land in the wrong song.
//! 2. Read the other one, see whether the disk has room, and fetch the last settings of the
//!    plug-ins. Until here, a reason to refuse changes nothing.
//! 3. End what belongs to the song that is left, and write it there. If a ride does not fit on
//!    the disk, it goes on, and so does the song.
//! 4. Go to the other one. The log says so, and there is no way back.
//! 5. Begin with it as after opening, and go on at the same bar.

use std::collections::BTreeSet;

use moss_project_model::{
    Alternative, Bars, ChangeId, ControlKind, EditError, Editor, Project, SlotId, Ticks,
};

use super::{DISK_FULL, Session};
use crate::SessionError;
use crate::sounds::freeze;

/// Why a shared song has no alternatives, and what to do about it.
const IS_SHARED: &str = "A shared song cannot have alternatives yet. A later version of Moss \
     will do this. To try something now, choose Save As and work in the copy.";

/// The same for a song that has them.
pub(crate) const CANNOT_BE_SHARED: &str = "This song has alternatives, and Moss cannot share \
     those yet. A later version will. To share what is open now, choose Save as Template, and \
     begin a new song with it.";

/// The same while one of somebody else is open. Until Moss can share alternatives, everybody in
/// a shared song is in Main.
pub(crate) const ONLY_MAIN: &str =
    "For now, Moss can share only Main. Open Main, and then share the song.";

impl Session {
    /// Those to which somebody can go here, the deleted ones among them. In a shared song that is
    /// only Main, also if somebody else has made some. Another version of Moss can have left it
    /// with one of them open. Then that one is there, too.
    pub fn alternatives(&self) -> Vec<Alternative> {
        let mut all = self.core.editor.alternatives();
        if all.len() > 1 && (self.core.only_main || self.keeps_to_main()) {
            let open = self.core.editor.alternative();
            all.retain(|it| it.id == ChangeId::MAIN || it.id == open);
        }
        all
    }

    /// Also after Stop Sharing, as long as nobody has made one here: work in one of somebody else
    /// could not be sent, and then this song could never be shared again.
    fn keeps_to_main(&self) -> bool {
        #[cfg(test)]
        if self.core.shares_alternatives {
            return false;
        }
        !self.can_have_alternatives()
            || self.sharing.was_shared() && !self.core.editor.has_own_alternatives()
    }

    /// Makes an alternative that begins with the song as it is now, and opens it.
    pub fn new_alternative(&mut self, name: &str) -> Result<ChangeId, SessionError> {
        if !self.can_have_alternatives() {
            return Err(SessionError::say(IS_SHARED));
        }
        self.check_leaving()?;
        let name = self.core.editor.check_new_alternative(name)?;
        self.check_name(&name, None)?;
        self.fetch_settings()?;
        self.leave_song()?;
        let frozen = self.core.freeze_folder();
        let id = self.core.editor.new_alternative(&name)?;
        if let Some((from, to)) = frozen.zip(self.core.freeze_folder())
            && let Err(error) = freeze::copy(&from, &to)
        {
            self.core.notice(format!(
                "Some tracks are not frozen in the new alternative, because their files could not \
                 be copied: {error}."
            ));
        }
        self.sounds.go_on_frozen(&mut self.core);
        self.forget_song();
        // The song is the same, and so is all that was made of it.
        self.core.changed.project.other = true;
        self.core.changed = self.tick();
        Ok(id)
    }

    /// Opens another alternative, as if the song had been closed in between, but goes on
    /// playing. If it fails, the old one is still open.
    pub fn open_alternative(&mut self, id: ChangeId) -> Result<(), SessionError> {
        if id == self.core.editor.alternative() {
            return Ok(());
        }
        if id != ChangeId::MAIN && self.keeps_to_main() {
            return Err(SessionError::say(IS_SHARED));
        }
        self.check_leaving()?;
        let there = self.core.editor.read_alternative(id)?;
        self.fetch_settings()?;
        self.leave_song()?;
        let project = self.core.editor.project();
        let (bars, controllers) = (project.bars().clone(), controllers_of(project, true));
        self.core.editor.go_to(there)?;
        self.forget_song();
        self.begin_with_song(&bars, &controllers);
        Ok(())
    }

    /// Deleting only hides it, see [`restore_alternative`](Self::restore_alternative).
    pub fn delete_alternative(&mut self, id: ChangeId) -> Result<(), SessionError> {
        if id == self.core.editor.alternative() {
            return Err(SessionError::say(
                "This alternative is open. Open another one, and then delete it.",
            ));
        }
        self.edit_alternatives(|editor| editor.delete_alternative(id))
    }

    pub fn restore_alternative(&mut self, id: ChangeId) -> Result<(), SessionError> {
        self.edit_alternatives(|editor| editor.restore_alternative(id))
    }

    pub fn rename_alternative(&mut self, id: ChangeId, name: &str) -> Result<(), SessionError> {
        self.check_name(name.trim(), Some(id))?;
        self.edit_alternatives(|editor| editor.rename_alternative(id, name))
    }

    /// The menu and the answers to agents tell them apart by their names.
    fn check_name(&self, name: &str, of: Option<ChangeId>) -> Result<(), SessionError> {
        let all = self.core.editor.alternatives();
        match all.iter().any(|it| it.name == name && Some(it.id) != of) {
            true => Err(SessionError::say(
                "There is an alternative with this name already, or a deleted one. Choose another \
                 name.",
            )),
            false => Ok(()),
        }
    }

    /// The list is no part of any song, so this is no step to undo.
    fn edit_alternatives(
        &mut self,
        edit: impl FnOnce(&mut Editor) -> Result<(), EditError>,
    ) -> Result<(), SessionError> {
        if self.keeps_to_main() {
            return Err(SessionError::say(IS_SHARED));
        }
        edit(&mut self.core.editor)?;
        self.core.changed.project.other = true;
        Ok(())
    }

    /// Whether somebody can make one, apart from what is under way now.
    pub fn can_have_alternatives(&self) -> bool {
        #[cfg(test)]
        if self.core.shares_alternatives {
            return true;
        }
        !self.sharing.is_shared_or_will_be(&self.core)
    }

    /// Why nobody can go to another alternative now, or make one. A plug-in can still refuse.
    /// From another one than Main, the way back is always there.
    pub fn check_leaving(&self) -> Result<(), SessionError> {
        if !self.can_have_alternatives() && self.core.editor.alternative() == ChangeId::MAIN {
            return Err(SessionError::say(IS_SHARED));
        }
        self.check_recordings()?;
        if self.recording.is_refused() && !self.can_redo_recording() {
            return Err(SessionError::say(DISK_FULL));
        }
        if !self.recording.interrupted().is_empty() {
            return Err(SessionError::say(
                "Moss has found a recording that was interrupted. Recover or discard it first, \
                 so that it lands in the right alternative.",
            ));
        }
        self.sounds.check_leaving()
    }

    /// The last movements of knobs belong to the song that is left. On a full disk, they and
    /// what [`leave_song`](Self::leave_song) writes would be lost.
    fn fetch_settings(&mut self) -> Result<(), SessionError> {
        self.core.editor.check_disk()?;
        self.finish_settings(false);
        let Some((plugin, track)) = self.sounds.unsaved_plugins().next() else {
            return Ok(());
        };
        Err(SessionError::Say(format!(
            "“{plugin}” on “{track}” does not give Moss its settings, so your last changes there \
             would be lost. Try again. If that does not help, close the song and open it again."
        )))
    }

    /// Ends what somebody does in this song, and writes it there.
    fn leave_song(&mut self) -> Result<(), SessionError> {
        self.end_audition();
        self.core.end_preview();
        self.recording.audition(&mut self.core, None);
        self.sounds.end_parameter_rides(&mut self.core);
        self.automation.close(&mut self.core)?;
        // A start for which the room still waits is a place in this song.
        self.sharing.follow(&mut self.core, false);
        self.hold_region_gains(Default::default());
        self.sounds.leave_frozen(&mut self.core);
        Ok(())
    }

    /// What somebody can go on with as long as this song is open.
    fn forget_song(&mut self) {
        // After a crash, it would be offered to the other one.
        self.recording.forget_undone();
        self.core.mix.modes.clear();
    }

    /// What opening does, as far as it is not kept. The song that was open had these bars, and
    /// sent these controllers to its instruments.
    fn begin_with_song(&mut self, bars: &Bars, controllers: &BTreeSet<(SlotId, u8)>) {
        let missing = controllers - &controllers_of(self.core.editor.project(), false);
        let moved = missing.into_iter().map(|(slot, _)| slot).collect();
        self.sounds.song_changed(&mut self.core, &moved);
        self.crossings.clear();
        self.sharing.forget_take_backs(&mut self.core);
        self.agent_seen = None;
        self.loops_failed = false;
        let here = self.core.engine.playhead().max(0.0) as Ticks;
        let there = same_place(bars, self.core.editor.project().bars(), here);
        // The window and the engine get everything at once.
        self.core.changed = self.tick();
        // A jump also takes the pedals and the notes of the other song away.
        if self.core.transport.playing || here != there {
            self.core.seek(there);
        }
        self.recording.forget_what_was_played(&self.core);
    }
}

/// The controllers that a song sends to its instruments and that stay where they are when it
/// ends. The engine puts pedals and wheels back by itself. With `silent`, also those in regions
/// that are muted or shorter now, because they can have been heard before.
fn controllers_of(project: &Project, silent: bool) -> BTreeSet<(SlotId, u8)> {
    let mut all = BTreeSet::new();
    for track in project.tracks_in_order() {
        let Some(instrument) = project.instrument(track.id) else {
            continue;
        };
        for clip in project.clips_on(track.id) {
            let is_heard = |tick| silent || !clip.muted && tick < clip.source_end;
            for control in project.controls(clip.source).iter() {
                if let ControlKind::Controller(number) = control.kind
                    && !matches!(number, 1 | 64..=69)
                    && is_heard(control.tick)
                {
                    all.insert((instrument.id, number));
                }
            }
        }
    }
    all
}

/// The same bar and the same place in it, also if its bars have other lengths there.
fn same_place(before: &Bars, after: &Bars, tick: Ticks) -> Ticks {
    let old = before.at(tick);
    let new = after.get(old.index);
    (new.start + tick - old.start).min(new.end - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::job_edit;
    use crate::support::Rig;
    use moss_project_model::{EditConflict, Outcome, TICKS_PER_WHOLE, TimeSignature, TrackKind};

    /// Not even the last number of an agent, or its next step would be one of an old one.
    #[test]
    fn nothing_is_known_of_the_song_that_is_left() {
        let mut rig = Rig::new("Anna");
        let slow = rig.new_alternative("Slow").unwrap();
        for _ in 0..3 {
            let by = rig.agent_edit("Codex", "Add a Track");
            job_edit(&mut rig.core.editor, Some(&by), "", |e| {
                e.add_track(TrackKind::Audio, "Voice", None)
            })
            .unwrap();
        }
        rig.open_alternative(ChangeId::MAIN).unwrap();
        let song = rig.song();
        rig.open_song(&song);
        let author = rig.agent_edit("Codex", "Look").agent;
        assert_eq!(author.task, 1);
        let crossing = EditConflict {
            changes: Vec::new(),
            theirs: ChangeId::MAIN,
            author: moss_project_model::Author {
                person: rig.editor().me(),
                agent: Some(author),
            },
            outcome: Outcome::TakenBack,
            text: "It was taken back.".to_owned(),
        };
        rig.crossings.push(crossing);
        rig.loops_failed = true;

        rig.open_alternative(slow).unwrap();
        assert_eq!(rig.agent_edit("Codex", "Look").agent.task, 4);
        assert_eq!(rig.take_crossings(9, |_| true), (Vec::new(), 0));
        assert!(!rig.loops_failed);
    }

    /// The numbers of its steps say nothing in the alternative that it is working in now.
    #[test]
    fn of_a_closed_alternative_only_the_person_hears_what_has_become_of_edits_of_an_agent() {
        let mut rig = Rig::new("Anna");
        let slow = rig.new_alternative("Slow").unwrap();
        rig.open_alternative(ChangeId::MAIN).unwrap();
        let agent = rig.agent_edit("Codex", "Look").agent;
        let person = rig.editor().me();
        let edits = ["1", "2", "3", "4", "5", "6"].map(|name| rig.new_alternative(name).unwrap());
        rig.open_alternative(ChangeId::MAIN).unwrap();
        let crossing = |number: usize, agent| EditConflict {
            changes: vec![edits[number]],
            theirs: slow,
            author: moss_project_model::Author { person, agent },
            outcome: Outcome::TakenBack,
            text: format!("Edit {number}."),
        };
        let mut crossings = vec![crossing(0, None)];
        crossings.extend((1..=5).map(|number| crossing(number, Some(agent.clone()))));

        rig.tell(Some(slow), crossings.clone());
        rig.tick();
        let all = [
            "In the alternative “Slow”: Edit 0.",
            "For Codex: In the alternative “Slow”: Edit 1.",
            "For Codex: In the alternative “Slow”: Edit 2.",
            "For Codex: In the alternative “Slow”: Edit 3.",
            "For Codex: In the alternative “Slow”: This has happened to 5 of its edits in all.",
        ];
        assert_eq!(rig.notices(), all);
        assert_eq!(rig.take_crossings(9, |_| true), (Vec::new(), 0));

        // It was in the song before that was split, so another one has the same. Only the agent
        // has not heard of it yet, and does when it works there.
        for crossing in &mut crossings {
            crossing.text.push_str(" It has another name here.");
        }
        rig.tell(Some(ChangeId::MAIN), crossings.clone());
        rig.tell(None, crossings);
        rig.tick();
        assert_eq!(rig.notices(), all);
        assert_eq!(rig.take_crossings(9, |_| true).0.len(), 5);
    }

    #[test]
    fn the_same_place_is_in_the_same_bar() {
        const BAR: Ticks = TICKS_PER_WHOLE;
        let common = Bars::default();
        let mut waltz = Bars::default();
        waltz.set(0, TimeSignature::new(3, 4));
        let quarter = BAR / 4;
        assert_eq!(same_place(&common, &common, 5 * BAR + 7), 5 * BAR + 7);
        assert_eq!(
            same_place(&common, &waltz, 4 * BAR + quarter),
            4 * 3 * quarter + quarter
        );
        // There is no fourth beat.
        assert_eq!(
            same_place(&common, &waltz, BAR + 3 * quarter),
            2 * 3 * quarter - 1
        );
        assert_eq!(same_place(&waltz, &common, 3 * quarter), BAR);
    }
}
