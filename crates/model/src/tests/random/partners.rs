//! Two or three people rearrange, split and join the same song at the same time, over
//! connections that break. Every note has a key of its own, so it is known which one is
//! gone, plays twice or stands in the wrong section.

use super::*;
use crate::change::Write;
use crate::value::Birth;
use crate::{ChangeId, ChangeKind, Clip, Crossing, Field, Outcome, SongSectionId, Value};

const PARTS: usize = 5;
const PART: Ticks = 4 * BAR;
/// Those with a higher key are added by the partners.
const OLD_NOTES: u8 = 4 * PARTS as u8;

struct Partners {
    rng: SplitMix64,
    editors: Vec<Editor>,
    server: Vec<Change>,
    is_online: Vec<bool>,
    /// The sections, and the key of the first note in each. The others follow it.
    home: Vec<SongSectionId>,
    audio: TrackId,
    /// Files, and the regions that they were recorded into.
    recordings: Vec<(FileHash, ClipId)>,
    told: Vec<Crossing>,
    /// Keys that notes have been added with, and the steps that have added them.
    added: Vec<(u8, ChangeId)>,
    /// Notes that somebody has joined, split or moved with a section where they were wrong
    /// already, or has put back where they were before somebody else moved the section.
    /// They see what they get.
    excused: HashSet<u8>,
    /// Whether music may be deleted, and borders of sections moved.
    deletes: bool,
    resizes: bool,
}

impl Partners {
    fn new(seed: u64) -> Self {
        let mut rng = SplitMix64(seed);
        let count = 2 + rng.below(2) as usize;
        // Somebody else has made the song, so that nobody here can undo that.
        let mut maker = editor(count);
        let e = &mut maker;
        // Everybody may edit the notes on a track without an instrument.
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let audio = e.audio_track();
        let mut home = Vec::new();
        for part in 0..PARTS {
            home.push(e.add_song_section(&format!("Part {part}"), PART).unwrap());
            // Two regions that meet, so that they can be joined, or one over both halves.
            let start = part as Ticks * PART;
            let clips = [(0, 2 * BAR), (2 * BAR, 2 * BAR)];
            for (i, (from, length)) in clips.into_iter().enumerate() {
                let clip = e
                    .add_midi_clip(track, start + from, length, "Keys")
                    .unwrap();
                let source = e.project().clip(clip).unwrap().source;
                let key = (part * 4 + i * 2) as u8;
                let notes = [note(0, BEAT, key), note(BAR, BEAT, key + 1)];
                e.add_notes(source, &notes).unwrap();
            }
        }
        let mut partners = Self {
            rng,
            server: maker.take_outgoing(),
            is_online: vec![true; count],
            editors: (0..count).map(editor).collect(),
            home,
            audio,
            recordings: Vec::new(),
            told: Vec::new(),
            added: Vec::new(),
            excused: HashSet::new(),
            deletes: seed.is_multiple_of(2),
            resizes: seed.is_multiple_of(5),
        };
        partners.everybody();
        // Some clocks are ahead.
        for e in &mut partners.editors {
            e.set_clock_correction(partners.rng.below(3) as i64 * 20);
        }
        partners
    }

    fn below(&mut self, n: usize) -> usize {
        self.rng.below(n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())])
    }

    fn act(&mut self, who: usize) -> Result<(), EditError> {
        let project = self.editors[who].project();
        let sections: Vec<_> = project.song_sections().iter().map(|s| s.id).collect();
        let mut clips: Vec<_> = project.clips().cloned().collect();
        clips.sort_by_key(|clip| (clip.track, clip.start, clip.id));
        let pairs: Vec<_> = (clips.windows(2))
            .filter(|pair| pair[0].track == pair[1].track)
            .map(|pair| [pair[0].id, pair[1].id])
            .collect();
        let (section, before) = (self.pick(&sections), self.pick(&sections));
        let (clip, pair) = (
            self.pick(&clips.iter().collect::<Vec<_>>()).cloned(),
            self.pick(&pairs),
        );
        let number = self.below(1_000);
        let audio = self.audio;
        if number % 15 < 3 {
            // Takes everything with it that stands in the section.
            self.excuse(who, clips.iter());
        }
        let e = &mut self.editors[who];
        match (number % 15, section, clip, pair) {
            (0 | 1, Some(section), ..) => e.move_song_sections(&[section], before)?,
            (2, Some(section), ..) if self.deletes && sections.len() > 2 => {
                e.remove_song_sections(&[section])?;
            }
            (3, ..) => drop(e.add_song_section("", PART)?),
            (4, Some(section), ..) if self.resizes => {
                e.resize_song_section(section, (1 + number as Ticks % 6) * BAR)?;
            }
            (5 | 6, _, Some(clip), _) => {
                self.excuse(who, [&clip].into_iter());
                // Between two notes.
                drop(self.editors[who].split_clips(&[clip.id], clip.start + BAR)?);
            }
            (7 | 8, .., Some(pair)) => {
                self.excuse(who, clips.iter().filter(|clip| pair.contains(&clip.id)));
                self.editors[who].join_clips(&pair)?;
            }
            (9, _, Some(clip), _) if self.deletes => e.delete_clips(&[clip.id])?,
            (10, _, Some(clip), _) => e.set_clip_gain(&[clip.id], -3.0)?,
            (11, ..) if self.recordings.len() < 6 => {
                let file = hash(1 + self.recordings.len() as u8);
                let at = (number as Ticks % 20) * BAR;
                let new = NewTakes {
                    file,
                    frames: 48_000,
                    bpm: e.project().bpm(),
                    takes: vec![NewTake {
                        start: at,
                        end: at + BEAT,
                        frame: 0.0,
                    }],
                };
                for clip in e.record_takes(audio, &new, "Take")? {
                    self.recordings.push((file, clip));
                }
            }
            (12, ..) => {
                if e.undo_label(UndoScope::Edits) != Some("Record") {
                    let before = self.wrong(who);
                    let e = &mut self.editors[who];
                    match number % 3 {
                        0 => drop(e.redo(UndoScope::Edits)?),
                        _ => drop(e.undo(UndoScope::Edits)?),
                    }
                    let after = self.wrong(who).into_iter();
                    let new = after.filter(|note| !before.contains(note));
                    self.excused.extend(new.map(|(key, _)| key));
                }
            }
            (13, _, Some(clip), _) if clip.kind == TrackKind::Instrument => {
                let key = OLD_NOTES + self.added.len() as u8;
                let start = clip.source_start + BEAT * (2 + number as Ticks % 2);
                e.add_notes(clip.source, &[note(start, BEAT / 2, key)])?;
                let step = e.history().last().map(|step| step.id);
                self.added.extend(step.map(|step| (key, step)));
            }
            (14, _, Some(clip), _) => {
                let notes = e.project().notes(clip.source);
                let ids: Vec<_> = notes.iter().map(|note| note.id).collect();
                match number % 4 {
                    0 if self.deletes => e.delete_notes(clip.source, &ids[..ids.len().min(1)])?,
                    _ => e.set_velocity(clip.source, &ids, 1 + (number % 100) as u8)?,
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn excuse<'a>(&mut self, who: usize, clips: impl Iterator<Item = &'a Clip>) {
        let spans: Vec<_> = clips.map(|clip| clip.start..clip.end()).collect();
        let wrong = self.wrong(who).into_iter();
        let wrong = wrong.filter(|(_, at)| spans.iter().any(|span| span.contains(at)));
        self.excused.extend(wrong.map(|(key, _)| key));
    }

    /// A part of what one of them and the server have for each other arrives.
    fn connect(&mut self, who: usize, all: bool) {
        let gets = all || self.below(4) > 0;
        let some = self.below(6);
        let e = &mut self.editors[who];
        for change in e.take_outgoing() {
            self.server
                .push(Change::from_bytes(&change.to_bytes()).unwrap());
        }
        if gets {
            let seen = e.seen() as usize;
            let missing = (1..).zip(self.server.iter().cloned()).skip(seen);
            e.receive(missing.take(if all { usize::MAX } else { some }))
                .unwrap();
        }
        self.told.extend(e.settle_crossings().unwrap());
    }

    /// Until everybody has everything and has nothing more to say.
    fn everybody(&mut self) {
        let mut quiet = 0;
        for round in 0.. {
            let before = self.server.len();
            for who in 0..self.editors.len() {
                self.connect(who, true);
            }
            quiet = if self.server.len() == before {
                quiet + 1
            } else {
                0
            };
            if quiet == 2 {
                break;
            }
            assert!(round < 30, "they never come to an end");
        }
        for e in &self.editors {
            check(e);
            assert_eq!(e.document(), self.editors[0].document());
            assert_eq!(e.project(), self.editors[0].project());
        }
    }

    /// What the server has got, to find out why a seed fails.
    fn tell_story(&self) {
        for (number, change) in (1..).zip(&self.server) {
            let (id, seen) = (change.id, change.seen);
            let who = self.editors[0].person_name(change.author.person);
            eprintln!(
                "{number} {who} {id:?} seen {seen}: {} {:?}",
                change.label, change.kind
            );
            let writes = change
                .writes
                .iter()
                .filter(|w| number > 30 && w.field != Field::NAME);
            for w in writes {
                eprintln!("    {:?} {:?} {:?}", w.object, w.field, w.value);
            }
        }
        let project = self.editors[0].project();
        for s in project.song_sections() {
            eprintln!("{:?} {} bars at {}", s.id, s.length / BAR, s.start / BAR);
        }
        for c in project.clips() {
            eprintln!("{:?} {} bars at {}", c.id, c.length / BAR, c.start / BAR);
        }
        self.told.iter().for_each(|told| eprintln!("{told:?}"));
    }

    // One person deletes a region, the other rearranges the song. The notes have
    // unique keys. Every one must come home, including those invisible during the move.
    fn restore_in_section(&mut self, seed: u64) {
        let part = 1 + self.below(PARTS - 1);
        let at = part as Ticks * PART;
        let clip = self.editors[0]
            .project()
            .clips()
            .find(|c| c.start == at)
            .unwrap()
            .id;
        self.editors[0].delete_clips(&[clip]).unwrap();
        self.everybody();
        let target = self.home[part];
        let earlier = self.home[seed as usize % part];
        match seed % 2 {
            0 => self.editors[1]
                .move_song_sections(&[target], Some(earlier))
                .unwrap(),
            _ => self.editors[1].remove_song_sections(&[earlier]).unwrap(),
        }
        self.everybody();
        self.editors[0].undo(UndoScope::Edits).unwrap();
        self.everybody();
        let start = self.editors[0]
            .project()
            .song_sections()
            .iter()
            .find(|s| s.id == target)
            .unwrap()
            .start;
        assert_eq!(
            self.editors[0].project().clip(clip).unwrap().start,
            start,
            "seed {seed}"
        );
        assert_eq!(self.wrong(0), [], "seed {seed}");
    }

    fn run(&mut self) {
        for _ in 0..4 {
            for _ in 0..10 {
                let who = self.below(self.editors.len());
                if self.below(6) == 0 {
                    self.is_online[who] = !self.is_online[who];
                }
                drop(self.act(who));
                if self.is_online[who] {
                    self.connect(who, false);
                }
            }
            self.everybody();
            self.check_music();
        }
    }

    /// Where and how long every note plays for one of them.
    fn played(&self, who: usize) -> Vec<Vec<(Ticks, Ticks)>> {
        let project = self.editors[who].project();
        let mut played = vec![Vec::new(); 128];
        for track in project.tracks_in_order() {
            for note in project.performance(track.id).notes {
                played[usize::from(note.key)].push((note.start, note.end - note.start));
            }
        }
        played
    }

    /// Notes that are not where they belong in their section.
    fn wrong(&self, who: usize) -> Vec<(u8, Ticks)> {
        let sections = self.editors[who].project().song_sections();
        let is_home = |key: usize, start: Ticks| {
            let into = (key % 4) as Ticks * BAR;
            let section = sections.iter().rfind(|s| s.start <= start);
            section.map(|s| (s.id, start - s.start)) == Some((self.home[key / 4], into))
        };
        let played = self.played(who).into_iter().enumerate();
        let notes =
            played.flat_map(|(key, starts)| starts.into_iter().map(move |(at, _)| (key, at)));
        let old = notes.filter(|(key, _)| *key < usize::from(OLD_NOTES));
        let wrong = old.filter(|(key, at)| !is_home(*key, *at));
        wrong.map(|(key, at)| (key as u8, at)).collect()
    }

    fn check_music(&self) {
        self.check_recordings();
        let has = |outcome| self.told.iter().any(|c| c.outcome == outcome);
        // Then somebody has to look at the song, and has been told so.
        if has(Outcome::Both) {
            return;
        }
        for (key, played) in self.played(0).iter().enumerate() {
            // The border of a section that two have resized can be inside of a note.
            let length: Ticks = played.iter().map(|(_, length)| length).sum();
            assert!(length <= BEAT, "note {key} plays at {played:?}");
            let is_old = key < usize::from(OLD_NOTES);
            assert!(
                self.deletes || !is_old || !played.is_empty(),
                "note {key} is lost"
            );
        }
        for (key, step) in &self.added {
            let is_there = !self.played(0)[usize::from(*key)].is_empty();
            // Perhaps it was made again first, and then that was lost.
            let is_told = self.told.iter().any(|told| {
                let mut changes = told.changes.iter();
                let is_it = |id: &ChangeId| id == step || self.makes(id, *key);
                told.outcome == Outcome::Lost && changes.any(is_it)
            });
            let is_there = is_there || is_told || self.deletes || self.is_undone(*key);
            assert!(
                is_there,
                "the added note {key} is gone, and nobody was told"
            );
        }
        if !self.resizes && !has(Outcome::Moved) {
            let mut wrong = self.wrong(0);
            wrong.retain(|(key, at)| !self.excused.contains(key) && !self.has_come_back(*at));
            assert_eq!(wrong, [], "not in their sections");
        }
    }

    fn makes(&self, id: &ChangeId, note: u8) -> bool {
        let is_it =
            |w: &Write| matches!(w.value, Value::Birth(Birth::Note { key, .. }) if key == note);
        let change = self.server.iter().find(|change| change.id == *id);
        change.is_some_and(|change| change.writes.iter().any(is_it))
    }

    /// Whether somebody has undone an edit that has made a note with this key.
    fn is_undone(&self, key: u8) -> bool {
        let mut undone = self
            .server
            .iter()
            .filter(|change| change.takes_back().is_none());
        undone.any(|change| match &change.kind {
            ChangeKind::Undo(ids) => ids.iter().any(|id| self.makes(id, key)),
            _ => false,
        })
    }

    /// If a join or an undo is taken back, regions are again where they were before. Its
    /// author has been told so.
    fn has_come_back(&self, at: Ticks) -> bool {
        let mut clips = self.editors[0].project().clips();
        let taken_back = || self.server.iter().filter(|c| c.takes_back().is_some());
        clips.any(|clip| {
            let revives =
                |w: &Write| (w.object, w.field) == (clip.id.0, Field::DELETED) && !w.deletes();
            (clip.start..clip.end()).contains(&at)
                && taken_back().any(|change| change.writes.iter().any(revives))
        })
    }

    /// Only somebody who has seen a recording can have deleted it.
    fn check_recordings(&self) {
        let project = self.editors[0].project();
        for (_, clip) in &self.recordings {
            if project.clip(*clip).is_some() {
                continue;
            }
            let is_birth = |w: &Write| w.object == clip.0 && w.field == Field::BIRTH;
            let mut changes = (1..).zip(&self.server);
            let record = changes.find(|(_, change)| change.writes.iter().any(is_birth));
            let (number, record) = record.unwrap();
            let deletes = |change: &Change| {
                let knew = change.author == record.author || change.seen >= number;
                knew && change
                    .writes
                    .iter()
                    .any(|w| w.object == clip.0 && w.deletes())
            };
            assert!(
                self.server.iter().any(deletes),
                "the recording {clip:?} is gone"
            );
        }
    }
}

/// `MOSS_PARTNERS` is the number of seeds, and `MOSS_PARTNERS_FROM` the first one.
#[test]
fn partners() {
    let seeds = std::env::var("MOSS_PARTNERS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(300);
    let (mut crossed, mut clean) = (0, 0);
    let first = std::env::var("MOSS_PARTNERS_FROM").ok();
    let first = first.and_then(|text| text.parse().ok()).unwrap_or(0);
    for seed in first..first + seeds {
        Partners::new(seed).restore_in_section(seed);
        let mut partners = Partners::new(seed);
        let run = std::panic::AssertUnwindSafe(|| partners.run());
        if std::panic::catch_unwind(run).is_err() {
            partners.tell_story();
            panic!("seed {seed}");
        }
        let told: Vec<_> = partners.told.iter().map(|c| c.outcome).collect();
        crossed += usize::from(told.contains(&Outcome::TakenBack));
        clean += usize::from(!told.contains(&Outcome::Both) && !told.contains(&Outcome::Moved));
    }
    // Otherwise this would show nothing.
    assert!(crossed * 3 > seeds as usize, "{crossed} of {seeds}");
    assert!(clean * 8 > seeds as usize, "{clean} of {seeds}");
}

#[test]
fn a_note_in_a_section_cut_is_heard_or_reported() {
    Partners::new(73961).run();
}

#[test]
fn a_take_back_does_not_cancel_the_next_edit_by_its_own_author() {
    for seed in [
        261228, 270527, 281281, 290153, 300364, 310332, 320688, 330341, 340428, 351652,
    ] {
        eprintln!("seed {seed}");
        Partners::new(seed).run();
    }
}

#[test]
fn a_cut_after_moving_sections_does_not_hide_the_move() {
    for seed in [263044, 312228] {
        Partners::new(seed).run();
    }
}

#[test]
fn joining_in_opposite_orders_does_not_double_the_music() {
    Partners::new(202750).run();
}

#[test]
fn a_later_cut_shows_the_notes_of_both_joins() {
    Partners::new(334351).run();
}
