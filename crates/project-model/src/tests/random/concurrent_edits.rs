//! Two or three people rearrange, split and join the same song at the same time, over
//! connections that break. Every note has a key of its own, every chord another root and
//! every section another key signature, so it is known which one is gone, plays twice or
//! stands in the wrong section.

mod places;

use std::collections::BTreeSet;

use super::super::closed_alternatives::settle_beside;
use super::super::conflicts::{heard, regions};
use super::super::project_folder::{Scratch, ends_of_records};
use super::*;
use crate::change::Write;
use crate::project::value::Birth;
use crate::project_folder::{Logged, read_log};
use crate::{
    ChangeId, ChangeKind, Chord, ChordId, ChordKind, Clip, EditConflict, Extension, Field,
    KeySignature, Outcome, SongSectionId, Value,
};

const PARTS: usize = 5;
const PART: Ticks = 4 * BAR;
/// Those with a higher key are added by the partners.
const OLD_NOTES: u8 = 4 * PARTS as u8;

/// How chords and key signatures are called together with the keys of notes.
const CHORDS: u8 = 128;
const SIGNATURES: u8 = 160;

/// Two in each section, of a bar each. The bars behind them are free.
fn old_chord(number: usize) -> Chord {
    let mut chord = Chord::parse("C").unwrap();
    chord.root = KeySignature::default().spell(number as u8);
    chord
}

/// The first ones are those of the sections.
fn signature(number: usize) -> KeySignature {
    KeySignature::all().nth(number).unwrap()
}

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
    told: Vec<EditConflict>,
    /// Keys that notes have been added with, and the steps that have added them.
    added: Vec<(u8, ChangeId)>,
    added_chords: Vec<(ChordId, ChangeId)>,
    /// Chords that have been behind another one that came at the same time. They go with it
    /// if somebody moves it on.
    hidden: HashSet<ChordId>,
    /// With the times where they were set, in songs that had none there.
    added_signatures: Vec<(KeySignature, Ticks, ChangeId)>,
    /// Notes that somebody has joined, split or moved with a section where they were wrong
    /// already, or has put back where they were before somebody else moved the section.
    /// They see what they get.
    excused: HashSet<u8>,
    /// Whether music may be deleted, and borders of sections moved.
    deletes: bool,
    resizes: bool,
    /// Whether the song has keys and chords, and whether they undo anything. Without this
    /// a seed does what it has always done.
    harmony: bool,
    /// Where recordings are heard, if they do more than the others.
    places: Option<places::Places>,
    /// Everybody closes the song before and after they look at what has come.
    closes: bool,
    /// They work in this alternative, but go to Main before anything comes, and settle it there.
    leaves: Option<ChangeId>,
    /// Tries that come to nothing use up times and ids. This lets the same ones follow however
    /// many there were, or somebody else would win when two do something at the same moment.
    rounds_up: bool,
}

/// The same as closing the song and opening it, but the next edits get the ids that they would
/// have had.
fn close(e: &mut Editor) {
    let there = e.read_alternative(e.alternative()).unwrap();
    e.go_to(there).unwrap();
}

fn round_up(e: &mut Editor) {
    while !(e.new_change(ChangeKind::Edit, "").unwrap().id.time + 1).is_multiple_of(256) {}
    while !(e.new_id().number + 1).is_multiple_of(256) {}
}

impl Partners {
    fn new(seed: u64) -> Self {
        Self::make(seed, false)
    }

    fn with_harmony(seed: u64) -> Self {
        Self::make(seed, true)
    }

    fn make(seed: u64, harmony: bool) -> Self {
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
            if harmony {
                e.set_key(start, Some(signature(part)), false).unwrap();
                for i in 0..2 {
                    let at = start + i as Ticks * 2 * BAR;
                    e.add_chord(at, Some(BAR), old_chord(part * 2 + i)).unwrap();
                }
            }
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
            added_chords: Vec::new(),
            hidden: HashSet::new(),
            added_signatures: Vec::new(),
            excused: HashSet::new(),
            deletes: seed.is_multiple_of(2),
            resizes: seed.is_multiple_of(5),
            harmony,
            places: None,
            closes: false,
            leaves: None,
            rounds_up: false,
        };
        partners.everybody();
        // Some clocks are ahead.
        for e in &mut partners.editors {
            e.set_clock_correction(partners.rng.below(3) as i64 * 20);
        }
        partners
    }

    /// The same song, but everybody has it in a folder.
    fn on_disk(mut self, scratch: &Scratch) -> Self {
        for (who, e) in self.editors.iter_mut().enumerate() {
            let path = scratch.0.join(format!("{who}.moss"));
            // Another start, so that no id is given twice.
            let (session, clock) = ((300 + who as u64) << 40, Clock::fixed(1_000_000));
            *e = Editor::create_with(&path, person(who), session, clock).unwrap();
        }
        self.everybody();
        for e in &mut self.editors {
            e.set_clock_correction(self.rng.below(3) as i64 * 20);
        }
        self
    }

    /// Everybody goes to an alternative that somebody has made.
    fn in_an_alternative(mut self) -> (Self, ChangeId) {
        let slow = self.editors[0].new_alternative("Slow").unwrap();
        for _ in 0..2 {
            (0..self.editors.len()).for_each(|who| self.connect(who, true));
        }
        for e in &mut self.editors {
            e.open_alternative(slow).unwrap();
        }
        self.everybody();
        (self, slow)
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
                self.watch(who, |it| it.land(who));
                self.cross(who);
            }
            self.records.as_mut().unwrap()[who] = !was_recording;
            return true;
        }
        was_recording
    }

    /// What was played goes into the regions that are there now.
    fn land(&mut self, who: usize) {
        let bars = if self.are_near() { 8 } else { 4 * PARTS };
        let start = self.below(bars) as Ticks * BAR + 2 * BEAT;
        let number = self.played.len() + self.sung.len();
        let tracks = self.editors[who].project().tracks_in_order().into_iter();
        let mut keys = tracks.filter(|track| track.kind == TrackKind::Instrument);
        let track = keys.next().unwrap().id;
        let is_sung = self.below(if self.are_near() { 4 } else { 2 }) == 0;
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
            let under = e.project().clips_on(track);
            let under = under.filter(|clip| clip.start <= start && start + BEAT <= clip.end());
            let into = under.max_by_key(|clip| (clip.start, clip.id));
            let into = into.map(|clip| clip.id);
            self.play(who, track, into, start);
        }
    }

    fn play(&mut self, who: usize, track: TrackId, into: Option<ClipId>, start: Ticks) {
        let key = 127 - (self.played.len() + self.sung.len()) as u8;
        let notes = [note(start, BEAT / 2, key)];
        self.editors[who]
            .record_midi(track, into, start, start + BEAT, &notes, &[])
            .unwrap();
        self.played.push(key);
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
        let starts: Vec<_> = project.song_sections().iter().map(|s| s.start).collect();
        let chords = project.chords().to_vec();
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
        let (mut kinds, mut chord, mut start) = (15, None, 0);
        if self.harmony {
            (kinds, chord) = (19, self.pick(&chords));
            start = self.pick(&starts).unwrap_or(0);
        }
        if let Some(kind) = self.more(number) {
            return self.do_more(who, kind);
        }
        if number % kinds < 3 {
            // Takes everything with it that stands in the section.
            let wrong = self.wrong(who).into_iter();
            self.excused.extend(wrong.map(|(key, _)| key));
        }
        let e = &mut self.editors[who];
        match (number % kinds, section, clip, pair) {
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
                    // Without harmony this number is always a multiple of 3.
                    match number % 3 {
                        0 => drop(e.redo(UndoScope::Edits)?),
                        _ => drop(e.undo(UndoScope::Edits)?),
                    }
                    let after = self.wrong(who).into_iter();
                    let new = after.filter(|note| !before.contains(note));
                    self.excused.extend(new.map(|(key, _)| key));
                    // Somebody else's join can play the same note at the same wrong place.
                    let moved = self.editors[who].project().clips();
                    let moved: Vec<_> = moved
                        .filter(|clip| !clips.contains(clip))
                        .cloned()
                        .collect();
                    self.excuse(who, moved.iter());
                }
            }
            (13, _, Some(clip), _) if clip.kind == TrackKind::Instrument => {
                let key = OLD_NOTES + self.added.len() as u8;
                let start = clip.source_start + BEAT * (2 + number as Ticks % 2);
                // Of some regions only the edge is left, and nobody would hear it there.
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
            (15, ..) => {
                let slot = self.added_chords.len() as Ticks % 8;
                let at = start + (1 + slot / 4 * 2) * BAR + slot % 4 * BEAT;
                let id = e.add_chord(at, Some(BEAT), Chord::parse("Cdim").unwrap())?;
                let step = e.history().last().map(|step| step.id);
                self.added_chords.extend(step.map(|step| (id, step)));
            }
            (16, ..) => {
                if let Some(chord) = chord {
                    let mut new = chord.chord;
                    new.extensions = match new.extensions.has(Extension::Ninth) {
                        true => new.extensions.without(Extension::Ninth),
                        false => new.extensions.with(Extension::Ninth),
                    };
                    e.set_chord(chord.id, new)?;
                }
            }
            (17, ..) => {
                let number = self.added_signatures.len();
                let at = start + BAR;
                if PARTS + number < 30 && e.project().keys().change_at(at).is_none() {
                    let key = signature(PARTS + number);
                    // It also holds in the next section if that has had the same key.
                    let before = self.wrong(who);
                    let e = &mut self.editors[who];
                    e.set_key(at, Some(key), false)?;
                    let step = e.history().last().map(|step| step.id);
                    self.added_signatures
                        .extend(step.map(|step| (key, at, step)));
                    let after = self.wrong(who).into_iter();
                    let new = after.filter(|wrong| !before.contains(wrong));
                    self.excused.extend(new.map(|(key, _)| key));
                }
            }
            (18, ..) if self.deletes => {
                if let Some(chord) = chord {
                    e.delete_chords(&[chord.id])?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn excuse<'a>(&mut self, who: usize, clips: impl Iterator<Item = &'a Clip>) {
        let spans: Vec<_> = clips.map(|clip| clip.start..clip.end()).collect();
        let wrong = self.wrong(who).into_iter();
        let wrong =
            wrong.filter(|(key, at)| *key < CHORDS && spans.iter().any(|span| span.contains(at)));
        self.excused.extend(wrong.map(|(key, _)| key));
    }

    /// A part of what one of them and the server have for each other arrives.
    fn connect(&mut self, who: usize, all: bool) {
        let gets = all || self.below(4) > 0;
        let some = self.below(6);
        let mut unsent = self.unsent_of(who);
        unsent.retain(|change| self.server.iter().all(|other| other.id != change.id));
        let e = &mut self.editors[who];
        for change in unsent.into_iter().chain(e.take_outgoing()) {
            self.server
                .push(Change::from_bytes(&change.to_bytes()).unwrap());
        }
        let slow = self.leaves.filter(|_| !self.is_recording(who));
        let e = &mut self.editors[who];
        if slow.is_some() {
            e.open_alternative(ChangeId::MAIN).unwrap();
        }
        if gets {
            let seen = e.seen() as usize;
            let missing = (1..).zip(self.server.iter().cloned()).skip(seen);
            e.receive(missing.take(if all { usize::MAX } else { some }))
                .unwrap();
        }
        if !self.is_recording(who) {
            let e = &mut self.editors[who];
            if self.closes {
                close(e);
            }
            if let Some(slow) = slow {
                assert_eq!(e.settle_crossings().unwrap(), []);
                round_up(e);
                self.told.extend(settle_beside(e, slow).unwrap().told);
                e.open_alternative(slow).unwrap();
                let count = e.history.steps.len();
                assert_eq!(e.settle_crossings().unwrap(), []);
                assert_eq!(e.history.steps.len(), count);
            }
            if self.rounds_up && slow.is_none() {
                round_up(e);
            }
            self.told.extend(e.settle_crossings().unwrap());
            if self.rounds_up {
                round_up(e);
            }
            if self.closes {
                close(e);
            }
            let hidden = e.project().hidden_chords.values().flatten();
            self.hidden.extend(hidden);
        }
    }

    /// Everybody starts again, one of them with so much of the log, until all have everything.
    /// `comes` is how many changes of the others this one gets before the first look. Returns
    /// the regions and what is heard.
    fn after_a_cut(
        &mut self,
        scratch: &Scratch,
        logs: &[Vec<u8>],
        server: &[Change],
        (who, left): (usize, usize),
        comes: usize,
    ) -> (Vec<(Ticks, Ticks)>, Vec<String>) {
        self.server = server.to_vec();
        if let Some(records) = &mut self.records {
            records.fill(false);
        }
        for (i, whole) in logs.iter().enumerate() {
            self.editors[i] = editor(i);
            let (left, comes) = match i == who {
                true => (&whole[..left], comes),
                false => (&whole[..], 0),
            };
            let path = scratch.0.join(format!("{i}.moss"));
            std::fs::write(path.join("changes.log"), left).unwrap();
            let (session, clock) = ((500 + i as u64) << 40, Clock::fixed(1_000_000));
            let opened = Editor::open_with(&path, person(i), session, clock);
            let mut e = opened.unwrap().0;
            let missing = (1..).zip(server.iter().cloned());
            e.receive(missing.skip(e.seen() as usize).take(comes))
                .unwrap();
            e.settle_crossings().unwrap();
            e.take_outgoing();
            let is_new = |it: &&Change| self.server.iter().all(|other| other.id != it.id);
            let unsent: Vec<_> = e.unsent().filter(is_new).cloned().collect();
            self.server.extend(unsent);
            self.editors[i] = e;
        }
        self.everybody();
        let e = &self.editors[0];
        let tracks = e.project().tracks_in_order().into_iter();
        let heard: Vec<_> = tracks.map(|track| heard(e, track.id)).collect();
        (regions(e), heard)
    }

    /// Whoever still records gets everything and stops.
    fn stop_recording(&mut self) {
        for who in 0..self.editors.len() {
            if self.is_recording(who) {
                self.connect(who, true);
                self.watch(who, |it| it.land(who));
                self.records.as_mut().unwrap()[who] = false;
            }
        }
    }

    /// Until everybody has everything and has nothing more to say.
    fn everybody(&mut self) {
        self.stop_recording();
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
        for c in project.chords() {
            let (length, start) = (c.length as f64 / BAR as f64, c.start as f64 / BAR as f64);
            eprintln!("{:?} {} {length} bars at {start}", c.id, c.chord);
        }
        for (at, key) in project.keys().chosen() {
            eprintln!("{key:?} at {}", at / BAR);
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
            self.work();
            self.check_music();
        }
    }

    fn work(&mut self) {
        self.work_apart();
        self.everybody();
    }

    fn work_apart(&mut self) {
        for _ in 0..10 {
            let who = self.below(self.editors.len());
            if self.below(6) == 0 {
                self.is_online[who] = !self.is_online[who];
            }
            if !self.record(who) {
                drop(self.act(who));
            }
            check_lists(self.editors[who].project());
            if self.is_online[who] {
                self.connect(who, false);
                check_lists(self.editors[who].project());
            }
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

    /// Where and how long every one of the first chords is heard.
    fn heard_chords(&self, who: usize) -> Vec<Vec<(Ticks, Ticks)>> {
        let mut heard = vec![Vec::new(); 2 * PARTS];
        for chord in self.editors[who].project().chords() {
            let is_it = |i: &usize| old_chord(*i).root == chord.chord.root;
            let is_old = chord.chord.kind == ChordKind::Major;
            if let Some(i) = (0..heard.len()).find(is_it).filter(|_| is_old) {
                heard[i].push((chord.start, chord.length));
            }
        }
        heard
    }

    fn is_old_chord(&self, i: usize, id: ChordId) -> bool {
        match self.editors[0].birth(id.0) {
            Some(Birth::Chord { chord, .. }) => chord.root == old_chord(i).root,
            _ => false,
        }
    }

    /// Whether somebody has seen a chord and has put a new one over it.
    fn is_covered(&self, is_it: impl Fn(ChordId) -> bool) -> bool {
        let mut steps = self.server.iter().filter(|c| c.label == "New Chord");
        steps.any(|change| {
            let mut writes = change.writes.iter();
            writes.any(|w| w.deletes() && is_it(ChordId(w.object)))
        })
    }

    /// Whether somebody has put a new chord into one of the first ones. What is behind it
    /// is then a chord of its own, which stays with the new one.
    fn is_parted(&self, i: usize) -> bool {
        let mut steps = self.added_chords.iter().map(|(_, step)| step);
        steps.any(|step| {
            let change = self.server.iter().find(|change| change.id == *step);
            let mut writes = change.iter().flat_map(|change| &change.writes);
            writes.any(|w| match self.editors[0].birth(w.object) {
                Some(Birth::Chord { chord, .. }) if w.field == Field::BIRTH => {
                    chord.root == old_chord(i).root && chord.kind == ChordKind::Major
                }
                _ => false,
            })
        })
    }

    /// Notes, chords and key signatures that are not where they belong in their section.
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
        let mut wrong: Vec<_> = wrong.map(|(key, at)| (key as u8, at)).collect();
        for (i, heard) in self.heard_chords(who).into_iter().enumerate() {
            // As the first note of each region.
            let heard = heard.into_iter().filter(|(at, _)| !is_home(i * 2, *at));
            wrong.extend(heard.map(|(at, _)| (CHORDS + i as u8, at)));
        }
        let keys = self.editors[who].project().keys();
        for section in sections {
            let part = self.home.iter().position(|id| *id == section.id);
            if let Some(part) = part.filter(|_| self.harmony)
                && keys.chosen_at(section.start) != Some(signature(part))
            {
                wrong.push((SIGNATURES + part as u8, section.start));
            }
        }
        wrong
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
        for (i, heard) in self.heard_chords(0).iter().enumerate() {
            let length: Ticks = heard.iter().map(|(_, length)| length).sum();
            assert!(
                length <= BAR || self.is_parted(i),
                "chord {i} is heard at {heard:?}"
            );
            assert!(
                self.deletes
                    || !self.harmony
                    || !heard.is_empty()
                    || self.hidden.iter().any(|id| self.is_old_chord(i, *id))
                    || self.is_covered(|id| self.is_old_chord(i, id)),
                "chord {i} is lost"
            );
        }
        let is_told_of = |step: &ChangeId| {
            let mut told = self.told.iter();
            told.any(|told| told.outcome == Outcome::Lost && told.changes.contains(step))
        };
        let project = self.editors[0].project();
        for (id, step) in &self.added_chords {
            let is_there = project.chords().iter().any(|c| c.id == *id) || self.hidden.contains(id);
            let makes = |change: &Change| {
                let mut writes = change.writes.iter();
                writes.any(|w| w.object == id.0 && w.field == Field::BIRTH)
            };
            assert!(
                is_there
                    || self.deletes
                    || is_told_of(step)
                    || self.is_covered(|other| other == *id)
                    || self.is_undone_where(makes),
                "the added chord {id:?} is gone, and nobody was told"
            );
        }
        for (key, at, step) in &self.added_signatures {
            let numbered = |id: ChangeId| {
                let mut changes = (1..).zip(&self.server);
                changes.find(|(_, change)| change.id == id)
            };
            let object = crate::ObjectId::signature_at(*at);
            let entry = self.editors[0]
                .document()
                .entry(object, Field::KEY_SIGNATURE);
            let (Some((number, mine)), Some((later, other))) = (
                numbered(*step),
                entry.and_then(|entry| numbered(entry.stamp)),
            ) else {
                continue;
            };
            // Whoever knew it has moved it, or meant to replace it.
            let has_crossed = other.seen < number
                && mine.seen < later
                && other.author.person != mine.author.person
                && other.takes_back().is_none();
            let is_section = |w: &Write| {
                let mut sections = self.home.iter();
                w.field == Field::ORDER && sections.any(|section| section.0 == w.object)
            };
            let is_moved = has_crossed && other.writes.iter().any(is_section);
            // Of two new ones at the same place the later one holds, wherever it goes then.
            let is_set_twice = self.added_signatures.iter().any(|(_, place, other)| {
                let other = numbered(*other).filter(|_| place == at && other != step);
                other.is_some_and(|(later, other)| other.seen < number && mine.seen < later)
            });
            let is_there = project.keys().iter().any(|(_, other)| other == *key);
            let is_set = |change: &Change| change.id == *step;
            assert!(
                !is_moved
                    || is_set_twice
                    || is_there
                    || is_told_of(step)
                    || self.is_undone_where(is_set),
                "{key} at bar {} is gone, and nobody was told",
                at / BAR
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
                matches!(told.outcome, Outcome::Lost | Outcome::TakenBack) && changes.any(is_it)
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
        self.is_undone_where(|change| self.makes(&change.id, key))
    }

    fn is_undone_where(&self, is_it: impl Fn(&Change) -> bool) -> bool {
        let mut undone = self
            .server
            .iter()
            .filter(|change| change.takes_back().is_none());
        let find = |id: &ChangeId| self.server.iter().find(|change| change.id == *id);
        undone.any(|change| match &change.kind {
            ChangeKind::Undo(ids) => ids.iter().filter_map(find).any(&is_it),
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

/// `MOSS_PARTNERS` is the number of seeds, and `MOSS_PARTNERS_FROM` the first one.
fn seeds(count: u64) -> std::ops::Range<u64> {
    let number = |name| std::env::var(name).ok()?.parse().ok();
    let first = number("MOSS_PARTNERS_FROM").unwrap_or(0);
    first..first + number("MOSS_PARTNERS").unwrap_or(count)
}

/// Returns how many songs there were, in how many something was taken back, and how many
/// were checked completely.
fn try_songs(song: fn(u64) -> Partners) -> (usize, usize, usize) {
    let seeds = seeds(300);
    let (mut crossed, mut clean) = (0, 0);
    for seed in seeds.clone() {
        song(seed).restore_in_section(seed);
        let mut partners = song(seed);
        let run = std::panic::AssertUnwindSafe(|| partners.run());
        if std::panic::catch_unwind(run).is_err() {
            partners.tell_story();
            panic!("seed {seed}");
        }
        // Moss makes these steps, so nobody has chosen what they write.
        let is_made = |it: &&EditConflict| {
            let made = ["“Move Section”. Yours was", "“Edit Regions”. Yours was"];
            it.outcome == Outcome::Overwritten && made.iter().any(|made| it.text.contains(made))
        };
        assert_eq!(partners.told.iter().find(is_made), None, "seed {seed}");
        let told: Vec<_> = partners.told.iter().map(|c| c.outcome).collect();
        crossed += usize::from(told.contains(&Outcome::TakenBack));
        clean += usize::from(!told.contains(&Outcome::Both) && !told.contains(&Outcome::Moved));
    }
    (seeds.count(), crossed, clean)
}

#[test]
fn partners() {
    check_songs(Partners::new);
}

#[test]
fn partners_with_harmony() {
    check_songs(Partners::with_harmony);
}

/// What the server gets and what everybody is told is the same if they close the song at every
/// exchange. With 9,000 songs of each kind, 30 differ, in the count of some ids and nothing else.
#[test]
fn closing_the_song_changes_nothing() {
    check_closing("plain", Partners::new, seeds(25));
    // A look repeats an edit, but has to wait with something else.
    check_closing("plain", Partners::new, 180..181);
    check_closing("harmony", Partners::with_harmony, seeds(25));
    check_closing("record", Partners::who_record, seeds(25));
    check_closing("places", Partners::with_places, seeds(25));
}

fn log_of(scratch: &Scratch, who: usize) -> Vec<u8> {
    std::fs::read(scratch.0.join(format!("{who}.moss/changes.log"))).unwrap()
}

fn check_closing(name: &str, song: fn(u64) -> Partners, seeds: std::ops::Range<u64>) {
    for seed in seeds {
        let run = |closes| {
            let scratch = Scratch::new(&format!("partners-{name}-{seed}-{closes}"));
            let mut partners = song(seed).on_disk(&scratch);
            partners.closes = closes;
            (0..2).for_each(|_| partners.work());
            let told = partners.told.into_iter();
            let told: Vec<_> = told.map(|it| (it.outcome, it.changes, it.text)).collect();
            (partners.server, told)
        };
        assert!(run(true) == run(false), "{name} {seed}");
    }
}

/// What the server gets and what they are told if they work in an alternative. If they leave it,
/// they have Main open whenever something comes.
fn hear_in_an_alternative(song: Partners, scratch: &Scratch, leaves: bool) -> (Vec<Change>, Told) {
    let (mut partners, slow) = song.on_disk(scratch).in_an_alternative();
    partners.leaves = leaves.then_some(slow);
    partners.rounds_up = true;
    (0..2).for_each(|_| partners.work());
    let told = partners.told.into_iter();
    let told = told.map(|it| (it.outcome, it.changes, it.text)).collect();
    (partners.server.into_iter().collect(), told)
}

type Told = Vec<(Outcome, Vec<ChangeId>, String)>;
type Song = fn(u64) -> Partners;

#[test]
fn settling_an_alternative_from_main_changes_nothing() {
    let songs: [(&str, Song); 4] = [
        ("plain", Partners::new),
        ("harmony", Partners::with_harmony),
        ("record", Partners::who_record),
        ("places", Partners::with_places),
    ];
    for (name, song) in songs {
        let mut count = 0;
        for seed in seeds(25) {
            let hear = |leaves| {
                let scratch = Scratch::new(&format!("leaves-{name}-{seed}-{leaves}"));
                hear_in_an_alternative(song(seed), &scratch, leaves)
            };
            let (stayed, left) = (hear(false), hear(true));
            assert_eq!(left.1, stayed.1, "{name} {seed}");
            assert!(
                left.0 == stayed.0,
                "{name} {seed}: the server has got something else"
            );
            count += stayed.1.len();
        }
        assert!(count > 0, "nobody was told anything with {name}");
    }
}

/// Moss stops at any moment while one of them gets what the others have done, and looks at it.
/// After that they hear the same as if the rest had only come a moment later. What Moss made of
/// it has not been sent yet: it goes to the disk first. Only when the power goes can the server
/// have more than the disk, and these songs do not always end the same then.
#[test]
fn cut_logs_end_with_the_same_song() {
    let seeds = seeds(25);
    let check = |name, song: fn(u64) -> Partners| {
        let is_settled = |seed: &u64| check_cuts(name, song(*seed), *seed);
        seeds.clone().filter(is_settled).count()
    };
    let settled = check("plain", Partners::new)
        + check("harmony", Partners::with_harmony)
        + check("record", Partners::who_record);
    // Otherwise this would show nothing.
    let count = 3 * seeds.count();
    assert!(count < 50 || settled * 5 > count, "{settled} of {count}");
}

/// Returns whether anything had to be settled where the log was cut.
fn check_cuts(name: &str, partners: Partners, seed: u64) -> bool {
    let scratch = Scratch::new(&format!("cuts-{name}-{seed}"));
    let mut partners = partners.on_disk(&scratch);
    let mut rng = SplitMix64(seed);
    partners.work();
    partners.work_apart();
    partners.stop_recording();
    let count = partners.editors.len();
    let who = rng.below(count as u64) as usize;
    let others = (0..count).filter(|other| *other != who);
    others.for_each(|other| partners.connect(other, true));

    let read = |who| log_of(&scratch, who);
    let sent = partners.editors[who].take_outgoing();
    partners.server.extend(sent);
    let server = partners.server.clone();
    let start = read(who).len();
    let e = &mut partners.editors[who];
    let missing = || (1..).zip(server.iter().cloned());
    let mut missing_here = missing().skip(e.seen() as usize).peekable();
    while missing_here.peek().is_some() {
        // So many come at once.
        let count = 1 + rng.below(3) as usize;
        e.receive(missing_here.by_ref().take(count)).unwrap();
    }
    e.settle_crossings().unwrap();
    let is_settled = !e.take_outgoing().is_empty();
    let logs: Vec<_> = (0..count).map(read).collect();
    let end = logs[who].len();

    let mut hear = |left, comes| partners.after_a_cut(&scratch, &logs, &server, (who, left), comes);
    let numbers = |left: usize| {
        let log = read_log(&logs[who][..left]).unwrap().records;
        let numbers = log.iter().filter(|it| matches!(it, Logged::Number(..)));
        numbers.count()
    };
    for _ in 0..4 {
        let cut = start + rng.below((end - start + 1) as u64) as usize;
        let is_same = hear(cut, 0) == hear(start, numbers(cut) - numbers(start));
        assert!(is_same, "{name} {seed}: {cut} in {start}..{end}");
    }
    is_settled
}

/// Somebody works on before Moss has looked at all that has come, so a note behind the edit says
/// how far it has looked. If Moss stops between the two, that has to be the same as if it had
/// stopped before the edit.
#[test]
fn cut_edits_keep_their_notes() {
    let seeds = seeds(25);
    let check = |name, song: fn(u64) -> Partners| {
        let has_note = |seed: &u64| check_a_cut_note(name, song(*seed), *seed);
        seeds.clone().filter(has_note).count()
    };
    let noted = check("plain", Partners::new)
        + check("harmony", Partners::with_harmony)
        + check("record", Partners::who_record);
    // Otherwise this would show nothing.
    let count = 3 * seeds.count();
    assert!(count < 50 || noted * 2 > count, "{noted} of {count}");
}

/// Returns whether there was an edit with a note.
fn check_a_cut_note(name: &str, partners: Partners, seed: u64) -> bool {
    let scratch = Scratch::new(&format!("cut-note-{name}-{seed}"));
    let mut partners = partners.on_disk(&scratch);
    partners.work();
    let count = partners.editors.len();
    for _ in 0..30 {
        let who = partners.below(count);
        let start = log_of(&scratch, who).len();
        if !partners.record(who) {
            drop(partners.act(who));
        }
        let log = log_of(&scratch, who);
        let mut ends = vec![start];
        ends.extend(ends_of_records(&log, start));
        let kind = |i: usize| log.get(ends[i] + 8).copied();
        let last = (0..ends.len() - 1).rfind(|i| kind(*i) == Some(0));
        if let Some(edit) = last
            && matches!(kind(edit + 1), Some(3 | 6))
        {
            // The record in front of a group names what belongs to it.
            let group = edit - usize::from(edit > 0 && kind(edit - 1) == Some(8));
            let logs: Vec<_> = (0..count).map(|who| log_of(&scratch, who)).collect();
            let server = partners.server.clone();
            let mut hear = |left| partners.after_a_cut(&scratch, &logs, &server, (who, left), 0);
            let is_same = hear(ends[edit + 1]) == hear(ends[group]);
            assert!(is_same, "{name} {seed}: {} behind {start}", ends[edit + 1]);
            return true;
        }
        partners.connect(who, false);
    }
    false
}

/// Now and then the disk is full while Moss looks at what has come, also while a take waits for
/// its safety copy. The others get only what the log has, and in the end all have the same song.
#[test]
fn the_others_get_only_what_the_log_has() {
    let seeds = seeds(25);
    let check = |name, song: fn(u64) -> Partners| {
        let has_refused = |seed: &u64| check_full_disks(name, song(*seed), *seed);
        seeds.clone().filter(has_refused).count()
    };
    let refused = check("plain", Partners::new)
        + check("harmony", Partners::with_harmony)
        + check("record", Partners::who_record);
    // Otherwise this would show nothing.
    let count = 3 * seeds.count();
    assert!(count < 50 || refused * 5 > count, "{refused} of {count}");
}

/// Returns whether a disk has refused what Moss made while a take was waiting.
fn check_full_disks(name: &str, partners: Partners, seed: u64) -> bool {
    let scratch = Scratch::new(&format!("full-{name}-{seed}"));
    let mut partners = partners.on_disk(&scratch);
    let mut rng = SplitMix64(seed);
    let count = partners.editors.len();
    let mut is_full = vec![false; count];
    // What the session holds back with a take, and all that comes after it. A take of nothing
    // holds back what was there before.
    let mut held = vec![None; count];
    let mut has_refused = false;
    for _ in 0..60 {
        let who = partners.below(count);
        if !is_full[who] && !partners.record(who) {
            drop(partners.act(who));
        }
        let is_recording = partners.is_recording(who);
        let e = &mut partners.editors[who];
        let missing = (1..).zip(partners.server.iter().cloned());
        let missing = missing.skip(e.seen() as usize).take(rng.below(6) as usize);
        assert!(e.receive(missing).is_ok() || is_full[who]);
        if rng.below(3) == 0 {
            is_full[who] = !is_full[who];
            let folder = e.folder_mut().unwrap();
            match is_full[who] {
                true => folder.break_log(),
                false => folder.mend_log(),
            }
        }
        let is_refused = !is_recording && e.settle_crossings().is_err();
        assert!(!is_refused || is_full[who], "{name} {seed}");
        match rng.below(4) {
            0 => held[who] = e.outgoing().last().map(|change| change.id),
            1 => held[who] = None,
            _ => {}
        }
        has_refused |= held[who].is_some() && !e.folder().unwrap().is_written();
        let sent = match held[who] {
            Some(take) => e.take_outgoing_before(take),
            None => e.take_outgoing(),
        };
        let log = std::fs::read(scratch.0.join(format!("{who}.moss/changes.log"))).unwrap();
        let log = read_log(&log).unwrap().records;
        for change in sent {
            let is_there = log.contains(&Logged::Change(change.clone()));
            assert!(is_there, "{name} {seed}: {}", change.label);
            partners.server.push(change);
        }
    }
    for e in &mut partners.editors {
        e.folder_mut().unwrap().mend_log();
        // What the disk has refused goes there with the next edit.
        e.rename_project("After").unwrap();
    }
    partners.everybody();
    has_refused
}

fn check_songs(song: fn(u64) -> Partners) {
    let (seeds, crossed, clean) = try_songs(song);
    if seeds < 100 {
        return;
    }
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

/// Undo and redo of joins, and joins and cuts that several have made, with work on top. And
/// chords that were brought back while their section was moved.
#[test]
fn undo_and_the_same_edit_by_two_lose_and_double_nothing() {
    let with_harmony = [
        2865, 8633, 15565, 18076, 21598, 22613, 26453, 34397, 41244, 45603, 45865, 89353, 103159,
        104667, 230967, 284230, 332045, 345922, 349206, 364741, 469174, 687267, 720489, 747324,
        768228, 786736,
    ];
    for seed in with_harmony {
        eprintln!("seed {seed} with harmony");
        Partners::with_harmony(seed).run();
    }
    for seed in [409472, 410165, 441434] {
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

/// In about one in 110,000 songs of three people and one in 300,000 of two, a region
/// ends in another section, a note plays twice or an added note is gone. Everybody still
/// gets the same song. Rules that repaired these songs lost recordings or changed finished
/// songs elsewhere.
#[test]
#[ignore = "known misplaced regions, missing and doubled notes"]
fn still_in_another_section_or_twice() {
    let plain: fn(u64) -> Partners = Partners::new;
    let songs = [
        // A late take-back leaves notes in another section.
        (plain, &[20077449, 20096807, 30054503, 20189817][..]),
        (Partners::who_record, &[30116163]),
        // Only one half moved, but the join took both along.
        (plain, &[30108721]),
        // A repeated cut leaves note 17 in another section.
        (plain, &[10166242]),
        // Two made the same join. One move was missed, or repeated so that note 10
        // starts before the song and is no longer heard.
        (plain, &[40058848, 40091291]),
        // Other misplaced notes, with and without recordings or chords.
        (plain, &[40265478, 500014438]),
        (Partners::who_record, &[5075559]),
        (Partners::with_harmony, &[530024742]),
        // The old region comes back beside the one made for the recording.
        (Partners::who_record, &[20177196, 30087714, 20307130]),
        // The same recording in two joins or in two regions made for it.
        (Partners::who_record, &[1961922, 40383294, 2492294]),
        // Undoing a join doubles note 4.
        (Partners::with_harmony, &[40191526]),
        // From 1,800,000 more songs: notes in another section.
        (
            plain,
            &[900096218, 900473021, 900511802, 900517433, 900553317],
        ),
        (
            Partners::with_harmony,
            &[900049612, 900100452, 900298692, 900356206],
        ),
        (Partners::who_record, &[900118192]),
        // The added note 21 is gone, and nobody was told.
        (plain, &[900169591]),
    ];
    let mut wrong = Vec::new();
    for (song, seeds) in songs {
        for &seed in seeds {
            if std::panic::catch_unwind(|| song(seed).run()).is_err() {
                wrong.push(seed);
            }
        }
    }
    assert_eq!(wrong, []);
}
