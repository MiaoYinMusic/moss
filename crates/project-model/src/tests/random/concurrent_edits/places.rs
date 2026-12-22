//! The same people also make aliases, move and trim regions, join the halves of recordings,
//! undo and redo, and close the song and open it again, perhaps after an update from 0.2.8.
//!
//! What somebody has recorded stays where it was heard until a person takes it away. An undo
//! or a redo takes away only what was not there before the step that it is about. And a song
//! that is settled stays as it is when it is opened.

use std::collections::HashMap;

use super::*;
use crate::conflicts::AS_0_2_8;
use crate::tests::project_folder::Scratch;
use crate::{Bpm, ClipTarget, Clock, ObjectId, SourceId};

/// Where something that was recorded is heard: a key, or the first byte of a file. In time
/// of the song, and of its section.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    what: (bool, u8),
    track: TrackId,
    at: Ticks,
    section: Option<(SongSectionId, Ticks)>,
}

impl Place {
    /// Also if it has gone along with its section, or has stayed while the sections went.
    fn is_same(&self, other: &Self) -> bool {
        (self.what, self.track) == (other.what, other.track)
            && (self.at == other.at || self.section.is_some() && self.section == other.section)
    }

    fn is_in(&self, places: &[Self]) -> bool {
        places.iter().any(|other| self.is_same(other))
    }
}

struct Heard {
    place: Place,
    /// The regions that were there.
    regions: HashSet<ObjectId>,
    /// What has recorded it, if that is new.
    step: Option<ChangeId>,
}

pub(super) struct Places {
    scratch: Scratch,
    /// Whether they all work on the same few bars. Then they cross more often.
    is_near: bool,
    /// How often somebody has opened the song.
    opened: u64,
    /// What the server may not have got yet, because they have opened the song again.
    unsent: Vec<Vec<Change>>,
    voices: TrackId,
    /// Where the recordings were heard when everybody had everything the last time, and what
    /// has been recorded since.
    known: Vec<Heard>,
    new: Vec<Heard>,
    /// What a person has taken away since.
    gone: Vec<Place>,
    /// What was heard before each step of a person.
    before: HashMap<ChangeId, Vec<Place>>,
    both: usize,
    /// How much the server had got then.
    settled: usize,
}

fn heard_at<'a>(
    e: &'a Editor,
    places: impl Iterator<Item = &'a Place>,
    step: Option<ChangeId>,
) -> impl Iterator<Item = Heard> {
    places.map(move |place| {
        let clips = e.project().clips_on(place.track);
        let clips = clips.filter(|clip| (clip.start..clip.end()).contains(&place.at));
        Heard {
            place: *place,
            regions: clips.map(|clip| clip.id.0).collect(),
            step,
        }
    })
}

impl Partners {
    pub(super) fn with_places(seed: u64) -> Self {
        let mut partners = Self::make(seed, false);
        partners.records = Some(vec![false; partners.editors.len()]);
        // Otherwise the same place in a section can be at another distance from its start.
        partners.resizes = false;
        partners.add_places(seed);
        partners
    }

    fn add_places(&mut self, seed: u64) {
        let scratch = Scratch::new(&format!("places-{seed}-{:?}", std::thread::current().id()));
        let count = self.editors.len();
        // Two halves of a recording in each section, and another track to put things on.
        let clock = Clock::fixed(1_000_000);
        let mut maker = Editor::with_session(person(3), 200 << 40, clock);
        maker
            .receive((1..).zip(self.server.iter().cloned()))
            .unwrap();
        maker.take_outgoing();
        let voices = maker.audio_track();
        maker
            .add_track(TrackKind::Instrument, "More", None)
            .unwrap();
        for part in 0..PARTS {
            let new = NewRecording {
                file: hash(200 + part as u8),
                ..two_bars(0)
            };
            let start = part as Ticks * PART;
            let clip = maker.add_recording(voices, new, start, 0, "Voice").unwrap();
            match seed % 4 {
                1 => maker.set_region_reverse(&[clip], true).unwrap(),
                2 => maker.set_region_stretch(&[clip], 150.).unwrap(),
                _ => {}
            }
            maker.split_clips(&[clip], start + BAR).unwrap();
        }
        if seed % 4 == 3 {
            maker.set_bpm(Bpm::new(90.).unwrap()).unwrap();
        }
        self.server.extend(maker.take_outgoing());
        for who in 0..count {
            let path = scratch.0.join(format!("{who}.moss"));
            let session = (100 + who as u64) << 40;
            let clock = Clock::fixed(1_000_000);
            let mut e = Editor::create_with(&path, person(who), session, clock).unwrap();
            e.receive((1..).zip(self.server.iter().cloned())).unwrap();
            e.set_clock_correction(self.rng.below(3) as i64 * 20);
            self.editors[who] = e;
        }
        self.places = Some(Places {
            scratch,
            is_near: seed % 8 >= 4,
            opened: 0,
            unsent: vec![Vec::new(); count],
            voices,
            known: Vec::new(),
            new: Vec::new(),
            gone: Vec::new(),
            before: HashMap::new(),
            both: 0,
            settled: 0,
        });
        self.everybody();
    }

    /// Where somebody hears what was recorded.
    fn recordings_of(&self, who: usize) -> Vec<Place> {
        let project = self.editors[who].project();
        let sections = project.song_sections();
        let place = |what, track, at| {
            let section = sections.iter().rfind(|s| s.start <= at);
            let section = section.filter(|s| at < s.start + s.length);
            Place {
                what,
                track,
                at,
                section: section.map(|s| (s.id, at - s.start)),
            }
        };
        let mut places = Vec::new();
        for track in project.tracks_in_order() {
            let notes = project.performance(track.id).notes.into_iter();
            let notes = notes.filter(|note| self.played.contains(&note.key));
            places.extend(notes.map(|note| place((false, note.key), track.id, note.start)));
        }
        let files: Vec<_> = { self.recordings.iter().map(|(file, _)| *file) }
            .chain(self.sung.iter().copied())
            .collect();
        for clip in project.clips() {
            let file = |source: SourceId| project.recording(source).map(|it| it.file);
            for section in project.sections(clip) {
                if let Some(file) = file(section.source).filter(|file| files.contains(file)) {
                    let at = clip.edge_at(section.start);
                    places.push(place((true, file.0[0]), clip.track, at));
                }
            }
        }
        places
    }

    /// Lets somebody do something, and remembers what they have taken away with it.
    pub(super) fn watch<R>(&mut self, who: usize, act: impl FnOnce(&mut Self) -> R) -> R {
        if self.places.is_none() {
            return act(self);
        }
        let before = self.recordings_of(who);
        let count = self.editors[who].history.steps.len();
        let result = act(self);
        let after = self.recordings_of(who);
        let steps = &self.editors[who].history.steps[count..];
        let step = steps.last().map(|step| step.change.clone());
        let (Some(step), Some(places)) = (step, &mut self.places) else {
            return result;
        };
        // An undo and a redo go back to what was there before.
        let back = match &step.kind {
            ChangeKind::Undo(ids) => ids.iter().min(),
            ChangeKind::Redo(id) => Some(id),
            _ => None,
        };
        let back = back.and_then(|id| places.before.get(id));
        let gone = before.iter().filter(|place| !place.is_in(&after));
        let gone = gone.filter(|place| !back.is_some_and(|back| place.is_in(back)));
        places.gone.extend(gone);
        if step.label == "Record" {
            let new = after.iter().filter(|place| !place.is_in(&before));
            let new = heard_at(&self.editors[who], new, Some(step.id));
            places.new.extend(new);
        }
        places.before.insert(step.id, before);
        result
    }

    pub(super) fn are_near(&self) -> bool {
        self.places.as_ref().is_some_and(|places| places.is_near)
    }

    /// What the others do not do. Nothing if they do the same as the others now.
    pub(super) fn more(&self, number: usize) -> Option<usize> {
        let is_more = number % 27 >= 15 || self.are_near() && number.is_multiple_of(2);
        (self.places.is_some() && is_more).then_some(number / 3 % 12)
    }

    pub(super) fn do_more(&mut self, who: usize, kind: usize) -> Result<(), EditError> {
        let project = self.editors[who].project();
        let end = if self.are_near() {
            2 * PART
        } else {
            Ticks::MAX
        };
        let clips = project.clips().filter(|clip| clip.start < end);
        let mut clips: Vec<_> = clips.cloned().collect();
        clips.sort_by_key(|clip| (clip.track, clip.start, clip.id));
        let tracks = project.tracks_in_order().into_iter();
        let tracks = tracks.filter(|track| track.kind == TrackKind::Instrument);
        let tracks: Vec<_> = tracks.map(|track| track.id).collect();
        let voices = self.places.as_ref().map(|places| places.voices);
        let is_voice = |clip: &Clip| Some(clip.track) == voices;
        // The neighbours are often halves of the same.
        let pairs = clips
            .windows(2)
            .filter(|pair| pair[0].track == pair[1].track);
        let is_met = |pair: &&[Clip]| pair[0].end() == pair[1].start;
        let pairs: Vec<_> = pairs.filter(is_met).map(|pair| pair.to_vec()).collect();
        let voice_pairs = pairs.iter().filter(|pair| is_voice(&pair[0]));
        let voice_pairs: Vec<_> = voice_pairs.cloned().collect();
        let pick = self.below(1000);
        let (Some(clip), Some(pair)) = (
            clips.get(pick % clips.len().max(1)).cloned(),
            pairs.get(pick % pairs.len().max(1)).cloned(),
        ) else {
            return Ok(());
        };
        // The shortest one that plays a recording can be one that was made for it.
        let recorded = self.recordings_of(who);
        let plays = |clip: &&Clip| {
            let mut places = recorded.iter().filter(|it| it.track == clip.track);
            places.any(|it| (clip.start..clip.end()).contains(&it.at))
        };
        let shortest = { clips.iter().filter(plays) }.min_by_key(|clip| clip.length);
        let is_about_it = self.are_near() && pick.is_multiple_of(2);
        let clip = shortest.filter(|_| is_about_it).cloned().unwrap_or(clip);
        let bars = [1, 2, 4, 8, 20][self.below(5)] * BAR;
        let to = |clip: &Clip, track, start| ClipTarget {
            clip: clip.id,
            track,
            start,
        };
        let later = |clip: &Clip| to(clip, clip.track, clip.start + bars);
        if kind == 5 && self.are_near() {
            return self.join_together(who, &pair);
        }
        let e = &mut self.editors[who];
        match kind {
            0 | 1 => {
                let track = match clip.kind == TrackKind::Instrument && pick.is_multiple_of(3) {
                    true => tracks[pick % tracks.len()],
                    false => clip.track,
                };
                e.copy_clips(&[to(&clip, track, clip.start + bars)], true)?;
            }
            2 => e.move_clips(&[later(&clip)])?,
            3 => e.move_clips(&pair.iter().map(later).collect::<Vec<_>>())?,
            4 => {
                self.watch(who, |it| it.editors[who].move_clips(&[later(&clip)]))?;
                self.go_back(who, true)?;
            }
            5 => {
                let targets: Vec<_> = pair.iter().map(later).collect();
                for target in targets.iter().rev() {
                    self.watch(who, |it| it.editors[who].move_clips(&[*target]))?;
                }
            }
            6 => {
                let pair = voice_pairs.get(pick % voice_pairs.len().max(1));
                if let Some(pair) = pair {
                    e.join_clips(&[pair[0].id, pair[1].id])?;
                }
            }
            7 => e.trim_right(&[(clip.id, clip.start + BAR)])?,
            8 => e.trim_right(&[(clip.id, clip.end() + bars.min(4 * BAR))])?,
            9 | 10 => self.go_back(who, true)?,
            _ => self.go_back(who, false)?,
        }
        Ok(())
    }

    /// Two join the same regions, and one of them goes on with the new one before anybody has
    /// got anything.
    fn join_together(&mut self, who: usize, pair: &[Clip]) -> Result<(), EditError> {
        let other = (who + 1) % self.editors.len();
        let ids = [pair[0].id, pair[1].id];
        let is_there = |id: &ClipId| self.editors[other].project().clip(*id).is_some();
        let are_notes = pair[0].kind == TrackKind::Instrument;
        if !are_notes || self.is_recording(other) || !ids.iter().all(is_there) {
            return Ok(());
        }
        let has_alias = self.below(2) == 0;
        self.watch(other, |it| it.editors[other].join_clips(&ids))?;
        let joined = self.watch(who, |it| it.editors[who].join_clips(&ids))?;
        let target = ClipTarget {
            clip: joined,
            track: pair[0].track,
            start: pair[0].start + 20 * BAR,
        };
        if has_alias {
            self.watch(who, |it| it.editors[who].copy_clips(&[target], true))?;
        }
        let start = pair[0].start + 2 * BEAT;
        self.watch(who, |it| it.play(who, target.track, Some(joined), start));
        Ok(())
    }

    /// Somebody else cuts or joins the region into which this person has just played, and has
    /// not heard it.
    pub(super) fn cross(&mut self, who: usize) {
        let who = (who + 1) % self.editors.len();
        if !self.are_near() || self.is_recording(who) {
            return;
        }
        let Some(played) = self.places.as_ref().and_then(|places| places.new.last()) else {
            return;
        };
        let at = played.place.at;
        let clips = self.editors[who].project().clips_on(played.place.track);
        let mut clips: Vec<_> = clips.cloned().collect();
        clips.sort_by_key(|clip| (clip.start, clip.id));
        let is_there = |clip: &Clip| (clip.start..clip.end()).contains(&at);
        let Some(n) = clips.iter().position(is_there) else {
            return;
        };
        let (clip, cut) = (clips[n].id, clips[n].start + BAR);
        let next = clips.get(n + 1).map(|clip| clip.id);
        let kind = self.below(4);
        self.watch(who, |it| {
            let e = &mut it.editors[who];
            // Not everything is possible everywhere.
            drop(match (kind, next) {
                (0, _) => e.split_clips(&[clip], cut).map(drop),
                (1, Some(next)) => e.join_clips(&[clip, next]).map(drop),
                _ => e.trim_right(&[(clip, cut)]),
            });
        });
    }

    fn go_back(&mut self, who: usize, is_undo: bool) -> Result<(), EditError> {
        self.watch(who, |it| {
            let e = &mut it.editors[who];
            match is_undo {
                true if e.undo_label(UndoScope::Edits) == Some("Record") => Ok(()),
                true => e.undo(UndoScope::Edits).map(drop),
                false => e.redo(UndoScope::Edits).map(drop),
            }
        })
    }

    pub(super) fn unsent_of(&mut self, who: usize) -> Vec<Change> {
        let places = self.places.as_mut();
        places.map_or_else(Vec::new, |places| std::mem::take(&mut places.unsent[who]))
    }

    fn close_and_open(&mut self, who: usize) {
        let places = self.places.as_mut().unwrap();
        places.opened += 1;
        let path = places.scratch.0.join(format!("{who}.moss"));
        let number = places.opened;
        let session = (1000 + number * 10 + self.rng.below(900) * 1000) << 40;
        // It unlocks the folder.
        drop(std::mem::replace(&mut self.editors[who], editor(3)));
        let clock = Clock::fixed(1_000_000);
        let (mut e, repaired) = Editor::open_with(&path, person(who), session, clock).unwrap();
        assert_eq!(repaired, None);
        e.set_clock_correction(self.rng.below(3) as i64 * 20);
        self.places.as_mut().unwrap().unsent[who] = e.unsent().cloned().collect();
        self.editors[who] = e;
    }

    /// Everybody has everything. Nothing more happens if they open the song now, alone or
    /// connected.
    fn open_everywhere(&mut self) {
        let count = self.server.len();
        for who in 0..self.editors.len() {
            self.close_and_open(who);
            self.as_who(who);
            let e = &mut self.editors[who];
            let steps = e.history.steps.len();
            self.told.extend(e.settle_crossings().unwrap());
            let new = e.history.steps[steps..].iter();
            let new: Vec<_> = new.map(|step| &step.change.label).collect();
            assert!(
                new.is_empty() || !self.is_checked,
                "opening the song has done {new:?}"
            );
        }
        self.everybody();
        let new = self.server[count..].iter().map(|change| &change.label);
        let new: Vec<_> = new.collect();
        assert!(
            new.is_empty() || !self.is_checked,
            "connecting again has done {new:?}"
        );
    }

    /// Whether somebody has moved one of these regions without the section, or one that it was
    /// joined with or cut from. Then what is in there has gone along.
    fn is_moved(&self, mut regions: HashSet<ObjectId>) -> bool {
        let start = self.places.as_ref().map_or(0, |places| places.settled);
        let changes = &self.server[start..];
        let is_edge = |w: &&Write| matches!(w.field, Field::LEFT | Field::RIGHT | Field::DELETED);
        // Not in the order in which they were made.
        for _ in 0..3 {
            for change in changes {
                if change.writes.iter().any(|w| regions.contains(&w.object)) {
                    regions.extend(change.writes.iter().filter(is_edge).map(|w| w.object));
                }
            }
        }
        changes.iter().any(|change| {
            let mut writes = change.writes.iter();
            change.label.contains("Move")
                && !change.label.contains("Section")
                && writes.any(|w| w.field == Field::PLACEMENT && regions.contains(&w.object))
        })
    }

    fn check_places(&mut self) {
        let now = self.recordings_of(0);
        let places = self.places.as_mut().unwrap();
        let mut all = std::mem::take(&mut places.known);
        all.append(&mut places.new);
        // Nobody can say where something belongs that is outside of the sections.
        all.retain(|it| it.place.section.is_some());
        let is_told = |step| self.told.iter().any(|told| told.changes.contains(&step));
        all.retain(|it| !it.step.is_some_and(is_told) && !self.is_moved(it.regions.clone()));
        let both = self.told.iter().filter(|it| it.outcome == Outcome::Both);
        let both = both.count();
        let places = self.places.as_mut().unwrap();
        // Then somebody has to look at the song, and has been told so.
        if std::mem::replace(&mut places.both, both) == both && self.is_checked {
            for Heard { place, step, .. } in all {
                // Without the step, or the text would not be the same with 0.2.8.
                let when = step.map_or("before", |_| "when it was recorded");
                assert!(
                    place.is_in(&now) || place.is_in(&places.gone),
                    "{place:?} was heard {when}, and is not now: {now:?}"
                );
            }
        }
        places.known = heard_at(&self.editors[0], now.iter(), None).collect();
        places.settled = self.server.len();
        places.gone.clear();
    }

    /// After one of the rounds, those who still have 0.2.8 get the new version.
    pub(super) fn run_with_places(&mut self) {
        let update = self.below(4);
        for round in 0..4 {
            for _ in 0..12 {
                let who = self.below(self.editors.len());
                if self.below(6) == 0 {
                    self.is_online[who] = !self.is_online[who];
                }
                if !self.record(who) {
                    drop(self.watch(who, |it| it.act(who)));
                    if self.below(16) == 0 {
                        self.close_and_open(who);
                    }
                }
                if self.is_online[who] {
                    self.connect(who, false);
                }
            }
            self.everybody();
            self.check_places();
            if round == update && self.gets_update {
                self.is_old.fill(false);
            }
            if round == update || self.below(3) == 0 {
                self.open_everywhere();
                self.check_places();
            }
        }
    }
}

/// What the server gets in a song in which everybody decides as 0.2.8 does, or nobody.
fn log_of(song: Song, seed: u64, is_old: bool) -> Vec<Change> {
    let mut partners = song(seed);
    partners.is_checked = false;
    partners.is_old.fill(is_old);
    match partners.places.is_some() {
        true => partners.run_with_places(),
        false => partners.run(),
    }
    std::mem::take(&mut partners.server)
}

/// The first step that differs from what 0.2.8 does, unless 0.2.8 makes it a bit later. Until
/// then the songs are the same.
fn first_difference(song: Song, seed: u64) -> Option<Change> {
    let [old, new] = [true, false].map(|is_old| log_of(song, seed, is_old));
    // Not when: whoever is told something looks at less when the song is opened again, and
    // even an edit that changes nothing takes a time.
    let what = |change: &Change| {
        let writes = change.writes.iter();
        let writes = writes.map(|w| (w.object, w.field, w.value.clone()));
        (change.author.person, writes.collect::<Vec<_>>())
    };
    let is_same = |(old, new): &(&Change, &Change)| what(old) == what(new);
    let same = old.iter().zip(&new).take_while(is_same).count();
    let step = new.get(same)?;
    // With other times, a taking back can put back something else.
    let takes_back = |change: &Change| {
        let label = change.takes_back().map(|_| change.label.clone());
        label.map(|label| (change.author.person, label))
    };
    let is_later = old[same..].iter().any(|old| {
        let is_same_back = takes_back(old).is_some() && takes_back(old) == takes_back(step);
        what(old) == what(step) || is_same_back
    });
    (!is_later).then(|| step.clone())
}

type Song = fn(u64) -> Partners;

/// What goes wrong in a song, if anything does.
fn fault_of(seed: u64, versions: impl Fn(&mut Partners)) -> Option<String> {
    let mut partners = Partners::with_places(seed);
    versions(&mut partners);
    let run = std::panic::AssertUnwindSafe(|| partners.run_with_places());
    let fault = std::panic::catch_unwind(run).err()?;
    let fault = fault.downcast::<String>().map(|text| *text);
    Some(fault.unwrap_or_else(|_| "it fails".to_owned()))
}

#[test]
fn no_recording_is_lost_with_aliases_and_undo_and_after_opening() {
    for seed in seeds(400) {
        let versions = |partners: &mut Partners| match seed % 3 {
            0 => {}
            // Everybody gets the new version in the middle of the song.
            1 => {
                partners.is_old.fill(true);
                partners.gets_update = true;
            }
            // One of them never does.
            _ => {
                let count = partners.is_old.len();
                partners.is_old[seed as usize / 3 % count] = true;
            }
        };
        // In about one of 40 songs 0.2.8 has the same fault. It is content if an alias shows a
        // recording at another place, see the ignored test in `nothing_is_lost`. And rarely it
        // takes back a join only when the song is opened again.
        if let Some(fault) = fault_of(seed, versions) {
            let old = fault_of(seed, |partners| partners.is_old.fill(true));
            assert_eq!(Some(fault), old, "seed {seed}");
        }
    }
}

/// Somebody has moved the regions of a join and opened the song again. Then her computer
/// does not know from the numbers that she knew her own move. It must not move the join once
/// more, neither when another one's join is taken back nor when she opens the song.
#[test]
fn who_opens_the_song_again_does_not_move_a_join_twice() {
    for seed in [620000820, 620003366] {
        assert_eq!(fault_of(seed, |_| {}), None, "seed {seed}");
    }
}

/// In these songs this version does not put a region where 0.2.8 does. What 0.2.8 has settled
/// stays when somebody opens the song.
#[test]
fn a_song_that_0_2_8_has_settled_stays_as_it_is() {
    for seed in [40058848, 40091291] {
        let scratch = Scratch::new(&format!("settled-{seed}"));
        let path = |who: usize| scratch.0.join(format!("{who}.moss"));
        let new = |who: usize| {
            let session = (100 + who as u64) << 40;
            let clock = Clock::fixed(1_000_000);
            Editor::create_with(&path(who), person(who), session, clock).unwrap()
        };
        let mut partners = Partners::make_with(seed, false, new);
        partners.is_old.fill(true);
        partners.is_checked = false;
        partners.run_and(|partners| {
            AS_0_2_8.set(false);
            for (who, e) in partners.editors.iter().enumerate() {
                // The others go on with their own.
                let copy = scratch.0.join("Copy.moss");
                std::fs::create_dir(&copy).unwrap();
                std::fs::copy(path(who).join("changes.log"), copy.join("changes.log")).unwrap();
                let (mut opened, _) = Editor::open(&copy, person(who)).unwrap();
                opened.settle_crossings().unwrap();
                assert_eq!(opened.history_len(), e.history_len(), "seed {seed}");
                assert_eq!(opened.project(), e.project(), "seed {seed}");
                drop(opened);
                std::fs::remove_dir_all(&copy).unwrap();
            }
        });
    }
}

#[test]
fn nothing_is_taken_back_or_deleted_that_0_2_8_leaves() {
    let songs: [Song; 4] = [
        Partners::new,
        Partners::with_harmony,
        Partners::who_record,
        Partners::with_places,
    ];
    for (n, song) in songs.into_iter().enumerate() {
        for seed in seeds(150) {
            let Some(new) = first_difference(song, seed) else {
                continue;
            };
            let deletes = new.writes.iter().any(Write::deletes);
            let is_harm =
                new.takes_back().is_some() || new.kind == ChangeKind::Automatic && deletes;
            assert!(!is_harm, "song {n}, seed {seed}: {}", new.label);
        }
    }
}

/// One of them has 0.2.8. They still end with the same song, and nothing else goes wrong.
#[test]
fn partners_with_two_versions() {
    try_songs(|seed| {
        let song: Song = match seed % 3 {
            0 => Partners::new,
            1 => Partners::with_harmony,
            _ => Partners::who_record,
        };
        let mut partners = song(seed);
        let count = partners.is_old.len();
        partners.is_old[seed as usize / 3 % count] = true;
        partners
    });
}

impl Drop for Partners {
    fn drop(&mut self) {
        AS_0_2_8.set(false);
    }
}
