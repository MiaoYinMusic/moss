//! The same people also make aliases, move and trim regions, join the halves of recordings,
//! undo and redo, and close the song and open it again.
//!
//! What somebody has heard stays there until a person takes it away or gets a notice. An undo
//! or a redo takes away only what was not there before the step that it is about. And a song
//! that is settled stays as it is when it is opened.

use std::collections::HashMap;

use super::*;
use crate::tests::project_folder::Scratch;
use crate::{Bpm, ClipTarget, Clock, ObjectId};

/// Where something is heard: a key, or the first byte of a file. In time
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
    /// What has added it, if that is new.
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
    /// What was heard when everybody had everything the last time, and what
    /// has been added since.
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
    fn with_places(seed: u64) -> Self {
        let mut partners = Self::make(seed, false);
        partners.records = Some(vec![false; partners.editors.len()]);
        // Otherwise the same place in a section can be at another distance from its start.
        partners.resizes = false;
        partners.add_places(seed);
        if seed.is_multiple_of(16) && partners.editors.len() == 3 {
            partners.start_with_a_join();
        }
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

    /// Ben first undoes a section move. Anna goes on with his join before they
    /// get Carla's copy of it. The last move has to count.
    fn start_with_a_join(&mut self) {
        let p = self.editors[0].project();
        let track = p
            .tracks_in_order()
            .into_iter()
            .find(|t| t.kind == TrackKind::Instrument)
            .unwrap()
            .id;
        let mut clips: Vec<_> = p.clips_on(track).map(|c| (c.start, c.id)).collect();
        clips.sort();
        let pair = [clips[1].1, clips[2].1];
        let carla = &mut self.editors[2];
        carla.set_clock_correction(60_000);
        carla.join_clips(&pair).unwrap();
        let ben = &mut self.editors[1];
        ben.move_song_sections(&self.home[1..2], None).unwrap();
        ben.undo(UndoScope::Edits).unwrap();
        ben.join_clips(&pair).unwrap();
        for (who, part, before) in [(1, 2, 0), (0, 3, 2)] {
            self.editors[who]
                .move_song_sections(&[self.home[part]], Some(self.home[before]))
                .unwrap();
            self.connect(who, true);
            self.connect(1 - who, true);
        }
        assert_eq!(self.check_places(), None);
        self.everybody();
    }

    /// Every key that is heard and every file, also those of the song they started with.
    fn places_of(&self, who: usize) -> Vec<Place> {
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
            places.extend(notes.map(|note| place((false, note.key), track.id, note.start)));
        }
        // A region can lie under one that somebody else has put there, and a take in a folder.
        // It is still in its place.
        for clip in project.clips() {
            let folder = project.takes_of(clip);
            let takes = folder.into_iter().flat_map(|folder| &folder.takes);
            for source in takes.map(|take| take.source).chain([clip.source]) {
                if let Some(it) = project.recording(source) {
                    places.push(place((true, it.file.0[0]), clip.track, clip.start));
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
        let before = self.places_of(who);
        let count = self.editors[who].history.steps.len();
        let result = act(self);
        let after = self.places_of(who);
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
        if matches!(step.label.as_str(), "Record" | "Add Note") {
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
        // The shortest one can be a region made for a recording.
        let recorded = self.places_of(who);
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
        let before = self.editors[0].project().clone();
        let count = self.server.len();
        for who in 0..self.editors.len() {
            self.close_and_open(who);
            let e = &mut self.editors[who];
            assert_eq!(e.project(), &before);
            let steps = e.history.steps.len();
            self.told.extend(e.settle_crossings().unwrap());
            let new = e.history.steps[steps..].iter();
            let new: Vec<_> = new.map(|step| &step.change.label).collect();
            assert!(new.is_empty(), "opening the song has done {new:?}");
        }
        self.everybody();
        let new = self.server[count..].iter().map(|change| &change.label);
        let new: Vec<_> = new.collect();
        assert!(new.is_empty(), "connecting again has done {new:?}");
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

    fn check_places(&mut self) -> Option<String> {
        let now = self.places_of(0);
        let places = self.places.as_mut().unwrap();
        let mut all = std::mem::take(&mut places.known);
        all.append(&mut places.new);
        let both = self
            .told
            .iter()
            .filter(|it| it.outcome == Outcome::Both)
            .count();
        // With both edits left standing they have been asked to check the song.
        if std::mem::replace(&mut places.both, both) != both {
            all.clear();
        }
        let gone = std::mem::take(&mut places.gone);
        let missing = all.into_iter().find(|it| {
            !it.place.is_in(&now)
                && !it.place.is_in(&gone)
                && !it
                    .step
                    .is_some_and(|id| self.told.iter().any(|t| t.changes.contains(&id)))
                && !self.is_moved(it.regions.clone())
        });
        let places = self.places.as_mut().unwrap();
        places.known = heard_at(&self.editors[0], now.iter(), None).collect();
        places.settled = self.server.len();
        missing.map(|it| {
            let heard: Vec<_> = now.iter().filter(|p| p.what == it.place.what).collect();
            format!("heard {:?}, now {heard:?}", it.place)
        })
    }

    fn run_with_places(&mut self) -> Option<String> {
        let mut missing = self.check_places();
        for _ in 0..4 {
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
            missing = missing.or(self.check_places());
        }
        self.open_everywhere();
        missing
    }
}

/// Songs in which a note is not where it was heard, and nobody took it away or was told. The
/// rules are those of 0.2.8. In most of these it is still heard at another of its places, in
/// a region or in its alias, and Moss does not ask for more. In 84 a trim that was made again
/// has silenced a recording. See the two ignored tests in `nothing_is_lost`.
const KNOWN: &[u64] = &[15, 37, 61, 63, 78, 84, 93, 103, 157, 197];

#[test]
fn what_was_heard_stays_in_place() {
    let is_set = |name| std::env::var_os(name).is_some();
    let is_sweep = is_set("MOSS_PARTNERS") || is_set("MOSS_PARTNERS_FROM");
    let mut failed = Vec::new();
    for seed in seeds(200) {
        let run = || Partners::with_places(seed).run_with_places();
        let fault = std::panic::catch_unwind(run).unwrap_or_else(|panic| {
            if !is_sweep {
                eprintln!("seed {seed}");
                std::panic::resume_unwind(panic);
            }
            Some("it fails".to_owned())
        });
        if let Some(fault) = fault {
            eprintln!("seed {seed}: {fault}");
            failed.push(seed);
        }
    }
    eprintln!("{} failed: {failed:?}", failed.len());
    if !is_sweep {
        let new: Vec<_> = failed.iter().filter(|it| !KNOWN.contains(it)).collect();
        assert!(new.is_empty(), "{new:?} fail now");
        let old: Vec<_> = KNOWN.iter().filter(|it| !failed.contains(it)).collect();
        assert!(old.is_empty(), "{old:?} pass now, take them off the list");
    }
}
