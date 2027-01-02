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

impl Session {
    /// Those to which somebody can go here, the deleted ones among them. In a shared song, everybody
    /// has the same ones.
    pub fn alternatives(&self) -> Vec<Alternative> {
        self.core.editor.alternatives()
    }

    /// Makes an alternative that begins with the song as it is now, and opens it.
    pub fn new_alternative(&mut self, name: &str) -> Result<ChangeId, SessionError> {
        self.check_leaving()?;
        self.sharing.check_arrived(&self.core)?;
        let name = self.core.editor.check_new_alternative(name)?;
        Self::check_name(&self.core.editor.alternatives(), &name)?;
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
        self.sounds.fork_song(&mut self.core);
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
        let name = name.trim();
        let all = self.core.editor.alternatives();
        if all.iter().any(|it| it.id == id && it.name == name) {
            return Ok(());
        }
        Self::check_name(&all, name)?;
        self.edit_alternatives(|editor| editor.rename_alternative(id, name))
    }

    /// Two people can still choose the same name before they see each other's edits.
    fn check_name(all: &[Alternative], name: &str) -> Result<(), SessionError> {
        match all.iter().any(|it| it.name == name) {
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
        edit(&mut self.core.editor)?;
        self.core.changed.project.other = true;
        Ok(())
    }

    /// Why nobody can go to another alternative now, or make one. A plug-in can still refuse.
    pub fn check_leaving(&self) -> Result<(), SessionError> {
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
        self.finish_open_plugin_settings(false);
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
        self.keep_tried()?;
        self.end_audition();
        self.let_go_of_zones();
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
    use crate::session::{CrossingNotices, job_edit};
    use crate::support::Rig;
    use moss_project_model::{
        Author, EditConflict, Outcome, PersonId, TICKS_PER_WHOLE, TimeSignature, TrackKind,
    };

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
            lost: Vec::new(),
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
            lost: Vec::new(),
        };
        let mut crossings = vec![crossing(0, None)];
        crossings.extend((1..=5).map(|number| crossing(number, Some(agent.clone()))));

        let mut notices = CrossingNotices::default();
        rig.tell(Some(slow), crossings.clone(), &mut notices);
        notices.show(&mut rig.core);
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
        let mut notices = CrossingNotices::default();
        rig.tell(Some(ChangeId::MAIN), crossings.clone(), &mut notices);
        rig.tell(None, crossings, &mut notices);
        notices.show(&mut rig.core);
        rig.tick();
        assert_eq!(rig.notices(), all);
        assert_eq!(rig.take_crossings(9, |_| true).0.len(), 5);
    }

    fn crossed_edit(person: PersonId, change: u8, text: &str) -> EditConflict {
        EditConflict {
            changes: vec![ChangeId::from_bytes([change; 16])],
            theirs: ChangeId::MAIN,
            author: Author {
                person,
                agent: None,
            },
            outcome: Outcome::TakenBack,
            text: text.to_owned(),
            lost: Vec::new(),
        }
    }

    #[test]
    fn the_open_and_closed_alternatives_share_one_limit() {
        let mut rig = Rig::new("Ben");
        let slow = rig.new_alternative("Slow").unwrap();
        rig.open_alternative(ChangeId::MAIN).unwrap();
        let person = rig.editor().me();
        let main = vec![
            crossed_edit(person, 1, "First."),
            crossed_edit(person, 2, "Second."),
        ];
        let mut slow_edit = crossed_edit(person, 1, "First.");
        slow_edit.theirs = ChangeId::from_bytes([4; 16]);
        slow_edit.changes.push(ChangeId::from_bytes([3; 16]));
        let mut already_told = main[0].clone();
        already_told.text = "Another name for the same edit.".to_owned();

        let mut notices = CrossingNotices::default();
        rig.tell(None, main, &mut notices);
        rig.tell(
            Some(slow),
            vec![
                already_told,
                slow_edit,
                crossed_edit(person, 4, "Fourth."),
                crossed_edit(person, 5, "First."),
            ],
            &mut notices,
        );
        notices.show(&mut rig.core);
        rig.tick();
        assert_eq!(
            rig.notices(),
            [
                "First.",
                "Second.",
                "In the alternative “Slow”: First. Repeated 2 times.",
                "This has happened to 5 of your edits in all. Look at Undo History.",
            ]
        );
    }

    #[test]
    fn identical_notices_keep_their_first_place_and_say_how_often() {
        let mut rig = Rig::new("Ben");
        let person = rig.editor().me();
        let crossing = |change, text| crossed_edit(person, change, text);
        let mut notices = CrossingNotices::default();
        rig.tell(
            None,
            vec![
                crossing(1, "Move Region."),
                crossing(2, "Trim Region."),
                crossing(3, "Move Region."),
            ],
            &mut notices,
        );
        notices.show(&mut rig.core);
        rig.tick();
        assert_eq!(
            rig.notices(),
            ["Move Region. Repeated 2 times.", "Trim Region."]
        );

        let mut notices = CrossingNotices::default();
        rig.tell(
            None,
            vec![
                crossing(4, "Move Region."),
                crossing(5, "Trim Region."),
                crossing(6, "Split Region."),
            ],
            &mut notices,
        );
        notices.show(&mut rig.core);
        rig.tick();
        assert_eq!(
            rig.notices()[2..],
            ["Move Region.", "Trim Region.", "Split Region."]
        );

        let mut notices = CrossingNotices::default();
        let repeated = (7..=10).map(|change| crossing(change, "Move Region."));
        rig.tell(None, repeated.collect(), &mut notices);
        let later = "Moss could not read the other alternative.";
        rig.core.notice(later);
        notices.show(&mut rig.core);
        rig.tick();
        assert_eq!(
            rig.notices()[5..],
            [
                "Move Region. Repeated 4 times.",
                "This has happened to 4 of your edits in all. Look at Undo History.",
                later,
            ]
        );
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
