//! Two or three people rearrange, split and join the same song at the same time, over
//! connections that break. Every note has a key of its own, so it is known which one is
//! gone, plays twice or stands in the wrong section.

use std::collections::BTreeSet;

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
    /// Who is recording now, if they do so in this song. What comes meanwhile is only
    /// looked at afterwards.
    records: Option<Vec<bool>>,
    /// Keys of notes that were played into the song, and files that were sung.
    played: Vec<u8>,
    sung: Vec<FileHash>,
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
            records: None,
            played: Vec::new(),
            sung: Vec::new(),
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

    fn who_record(seed: u64) -> Self {
        let mut partners = Self::new(seed);
        partners.records = Some(vec![false; partners.editors.len()]);
        partners
    }

    fn is_recording(&self, who: usize) -> bool {
        self.records.as_ref().is_some_and(|records| records[who])
    }

    /// Whether this person starts a recording now, goes on with it or ends it.
    fn record(&mut self, who: usize) -> bool {
        let Some(records) = &self.records else {
            return false;
        };
        let was_recording = records[who];
        if self.below(4) == 0 {
            if was_recording {
                self.land(who);
            }
            self.records.as_mut().unwrap()[who] = !was_recording;
            return true;
        }
        was_recording
    }

    /// What was played goes into the regions that are there now.
    fn land(&mut self, who: usize) {
        let start = self.below(4 * PARTS) as Ticks * BAR + 2 * BEAT;
        let number = self.played.len() + self.sung.len();
        let tracks = self.editors[who].project().tracks_in_order().into_iter();
        let mut keys = tracks.filter(|track| track.kind == TrackKind::Instrument);
        let track = keys.next().unwrap().id;
        let is_sung = self.below(2) == 0;
        let e = &mut self.editors[who];
        if is_sung {
            let file = hash(100 + number as u8);
            let new = NewTakes {
                file,
                frames: 48_000,
                bpm: e.project().bpm(),
                takes: vec![NewTake {
                    start,
                    end: start + BEAT,
                    frame: 0.0,
                }],
            };
            e.record_takes(self.audio, &new, "Take").unwrap();
            self.sung.push(file);
        } else {
            let key = 127 - number as u8;
            let under = e.project().clips_on(track);
            let under = under.filter(|clip| clip.start <= start && start + BEAT <= clip.end());
            let into = under.max_by_key(|clip| (clip.start, clip.id));
            let into = into.map(|clip| clip.id);
            let notes = [note(start, BEAT / 2, key)];
            e.record_midi(track, into, start, start + BEAT, &notes, &[])
                .unwrap();
            self.played.push(key);
        }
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
                if start >= clip.source_end {
                    return Ok(());
                }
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
        if !self.is_recording(who) {
            let e = &mut self.editors[who];
            self.told.extend(e.settle_crossings().unwrap());
        }
    }

    /// Until everybody has everything and has nothing more to say.
    fn everybody(&mut self) {
        for who in 0..self.editors.len() {
            if self.is_recording(who) {
                self.connect(who, true);
                self.land(who);
                self.records.as_mut().unwrap()[who] = false;
            }
        }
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

    fn run(&mut self) {
        for _ in 0..4 {
            for _ in 0..10 {
                let who = self.below(self.editors.len());
                if self.below(6) == 0 {
                    self.is_online[who] = !self.is_online[who];
                }
                if !self.record(who) {
                    drop(self.act(who));
                }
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
        self.check_played();
        let has = |outcome| self.told.iter().any(|c| c.outcome == outcome);
        // Then somebody has to look at the song, and has been told so.
        if has(Outcome::Both) {
            return;
        }
        let back = self.back_for_recordings();
        for (key, played) in self.played(0).iter().enumerate() {
            // The border of a section that two have resized can be inside of a note.
            let length: Ticks = played.iter().map(|(_, length)| length).sum();
            let is_once = length <= BEAT || back.contains(&(key as u8));
            assert!(is_once, "note {key} plays at {played:?}");
            let is_old = key < usize::from(OLD_NOTES);
            assert!(
                self.deletes || !is_old || !played.is_empty(),
                "note {key} is lost"
            );
        }
        let saved = self.told.iter().filter(|c| c.outcome == Outcome::Recovered);
        let saved: BTreeSet<_> = saved.flat_map(|c| &c.changes).collect();
        for key in &self.played {
            // A region that comes back for a recording brings all its notes with it.
            if back.contains(key) && !saved.iter().all(|id| self.makes(id, *key)) {
                continue;
            }
            let count = self.played(0)[usize::from(*key)].len();
            assert!(count < 2, "the played note {key} is there {count} times");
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
            let is_excused = |key: &u8| self.excused.contains(key) || back.contains(key);
            wrong.retain(|(key, at)| !is_excused(key) && !self.has_come_back(*at));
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

    /// The notes of regions that have come back or were made because somebody was recording
    /// into them. They can have been cut or joined since.
    fn back_for_recordings(&self) -> HashSet<u8> {
        let writes = || self.server.iter().flat_map(|change| &change.writes);
        let mut spans = Vec::new();
        let kept = self.server.iter();
        for change in kept.filter(|change| change.label == "Keep Recording") {
            for clip in &change.writes {
                let is_new = clip.value == Value::Birth(Birth::Clip);
                if !is_new && (clip.field != Field::DELETED || clip.deletes()) {
                    continue;
                }
                let edge = |field, or| {
                    let mut own = change.writes.iter().filter(|_| is_new);
                    let edge = own.find(|w| (w.object, w.field) == (clip.object, field));
                    match edge.map(|w| &w.value) {
                        Some(Value::Integer(tick)) => *tick,
                        _ => or,
                    }
                };
                let span = edge(Field::LEFT, Ticks::MIN)..edge(Field::RIGHT, Ticks::MAX);
                let sources = writes()
                    .filter(|w| (w.object, w.field) == (clip.object, Field::SOURCE))
                    .filter_map(|w| match w.value {
                        Value::Object(source) => Some(source),
                        _ => None,
                    });
                spans.extend(sources.map(|source| (source, span.clone())));
            }
        }
        let keys = writes().filter_map(|w| match &w.value {
            Value::Birth(Birth::Note {
                source, start, key, ..
            }) => {
                let mut spans = spans.iter();
                let is_in = spans.any(|(from, span)| *from == source.0 && span.contains(start));
                is_in.then_some(*key)
            }
            _ => None,
        });
        keys.collect()
    }

    /// What was played during edits of the others is always there, if nobody deletes
    /// anything in this song. Only if two joins both stay, a note can be in the one that is
    /// not shown. Then both have been told to look at the song.
    fn check_played(&self) {
        if self.deletes {
            return;
        }
        let played = self.played(0);
        let is_told = self.told.iter().any(|told| told.outcome == Outcome::Both);
        for key in &self.played {
            let is_excused = is_told || self.is_undone(*key);
            let is_there = !played[usize::from(*key)].is_empty();
            assert!(is_there || is_excused, "the played note {key} is gone");
        }
        let project = self.editors[0].project();
        for file in &self.sung {
            let has = |source| project.recording(source).is_some_and(|it| it.file == *file);
            let is_there = project.clips().any(|clip| {
                let takes = project.takes_of(clip);
                let mut takes = takes.iter().flat_map(|folder| &folder.takes);
                has(clip.source) || takes.any(|take| has(take.source))
            });
            assert!(is_there, "the take {file:?} is gone");
        }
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

/// `MOSS_PARTNERS` is the number of seeds, and `MOSS_PARTNERS_FROM` the first one. Returns
/// how many there were, in how many something was taken back, and how many were checked
/// completely.
fn try_songs(song: fn(u64) -> Partners) -> (usize, usize, usize) {
    let seeds = std::env::var("MOSS_PARTNERS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(300);
    let (mut crossed, mut clean) = (0, 0);
    let first = std::env::var("MOSS_PARTNERS_FROM").ok();
    let first = first.and_then(|text| text.parse().ok()).unwrap_or(0);
    for seed in first..first + seeds {
        let mut partners = song(seed);
        let run = std::panic::AssertUnwindSafe(|| partners.run());
        if std::panic::catch_unwind(run).is_err() {
            partners.tell_story();
            panic!("seed {seed}");
        }
        let told: Vec<_> = partners.told.iter().map(|c| c.outcome).collect();
        crossed += usize::from(told.contains(&Outcome::TakenBack));
        clean += usize::from(!told.contains(&Outcome::Both) && !told.contains(&Outcome::Moved));
    }
    (seeds as usize, crossed, clean)
}

#[test]
fn partners() {
    let (seeds, crossed, clean) = try_songs(Partners::new);
    // Otherwise this would show nothing.
    assert!(crossed * 3 > seeds, "{crossed} of {seeds}");
    assert!(clean * 8 > seeds, "{clean} of {seeds}");
}

#[test]
fn partners_who_record() {
    let (seeds, crossed, clean) = try_songs(Partners::who_record);
    assert!(crossed * 4 > seeds, "{crossed} of {seeds}");
    assert!(clean * 12 > seeds, "{clean} of {seeds}");
}

#[test]
fn recordings_that_once_were_lost_or_played_twice_are_heard_once() {
    for seed in [
        1001247, 1005253, 1005593, 1006826, 1014355, 1017341, 1068666, 1094512, 1106385, 1109826,
        1130876, 1205730, 1216288, 1219037, 1304445, 1437402, 1549538,
    ] {
        eprintln!("seed {seed}");
        Partners::who_record(seed).run();
    }
}

#[test]
fn a_part_follows_also_if_a_third_person_moves_the_region_again() {
    for seed in [871122, 1494606, 20150134] {
        eprintln!("seed {seed}");
        Partners::new(seed).run();
    }
}

#[test]
fn a_note_that_goes_with_a_part_is_kept_or_reported() {
    for seed in [1181589, 5154191, 20153919, 20224991] {
        eprintln!("seed {seed}");
        Partners::new(seed).run();
    }
}

#[test]
fn joins_with_other_distances_do_not_double_the_music() {
    Partners::new(10034522).run();
}

#[test]
fn an_edge_goes_to_the_right_part_of_what_two_have_joined() {
    for seed in [80692, 1144974, 20005108] {
        eprintln!("seed {seed}");
        Partners::new(seed).run();
    }
}

#[test]
fn a_note_in_a_section_cut_is_heard_or_reported() {
    for seed in [16957, 73961] {
        eprintln!("seed {seed}");
        Partners::new(seed).run();
    }
}

#[test]
fn a_cut_is_made_again_in_what_stays_and_not_in_what_goes() {
    for seed in [109440, 481831] {
        eprintln!("seed {seed}");
        Partners::new(seed).run();
    }
}

#[test]
fn a_part_that_two_have_cut_off_stays_where_one_of_them_has_put_it() {
    Partners::new(905784).run();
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
fn parts_of_a_region_go_along_also_if_the_move_is_taken_back() {
    for seed in [71111, 81984, 96103, 113569, 253993, 256432, 719334] {
        eprintln!("seed {seed}");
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
