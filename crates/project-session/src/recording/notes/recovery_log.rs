//! What is being played is also written to a file, about once a second, so that a
//! crash does not take more than that with it. On a slow disk it can be more: nothing
//! is written while the disk is still busy with what came before, see
//! `recording/safety_copies.rs`. Things are only added to the file: each line says what
//! has happened next.
//!
//! ```text
//! track = 00000000000000000000000000000011
//! name = Keys
//! from = 61440
//! starts = 0
//! pass = 0
//! takes = 0 0              each pass is a take
//! punch = 0 0 61440 90000  the two locators, after a pass and tick for older readers
//! cycle = 61440 90000 1
//! now = 0 -2305843009213693952
//! jump = 90000 61440       the end of the first pass and the start of the next
//! entry = 1 70000          the next one starts here instead, because the cycle was moved
//! ride = 1 75000 …         new points of a plug-in gesture
//! on = 0 62000 60 100      a key: pass, tick, key, velocity
//! off = 0 70000 60
//! move = 0 70100 64 1      a pedal or a wheel
//! now = 1 75000            until here
//! ```

use std::fmt::{self, Write};
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use moss_project_model::{
    ControlKind, Editor, OverlappingMidi, SourceId, Ticks, TrackId, project_file,
};

use super::{BEFORE, Beginning, HeldMidiInput, Move, NoteTake, Place, Punch, SHORTEST};
use crate::recording::audio_take::new_name;
use crate::recording::recovery::NOTES;
use crate::sounds::{RecordedAutomation, Sounds};

/// The file of a [`NoteTake`].
#[derive(Default)]
pub(super) struct MidiRecoveryLog {
    /// `None` before it is there, and for good if it cannot be made.
    file: Option<(File, PathBuf)>,
    /// What is in the file for sure.
    length: u64,
    /// What is not.
    news: String,
    /// For a punch, how much input has been seen.
    strokes: usize,
    moves: usize,
    /// Stroke, pass and whether its attack is already in the log.
    pending: Vec<(usize, usize, bool)>,
}

pub(crate) struct CopiedDiary {
    file: File,
    path: PathBuf,
    length: u64,
}

#[derive(PartialEq, Eq)]
pub(crate) struct DiaryCopy {
    from: PathBuf,
    length: u64,
    end: String,
}

impl DiaryCopy {
    pub fn write(&self, folder: &Path) -> io::Result<CopiedDiary> {
        let mut bytes = project_file::read(&self.from)?;
        if (bytes.len() as u64) < self.length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // A failed write can leave a partial line. The rest is still in memory.
        bytes.truncate(self.length as usize);
        bytes.extend_from_slice(self.end.as_bytes());
        let path = folder.join(self.from.file_name().unwrap_or_default());
        let mut file = project_file::create_new(&path)?;
        file.write_all(&bytes)?;
        project_file::sync(&path)?;
        Ok(CopiedDiary {
            file,
            path,
            length: bytes.len() as u64,
        })
    }
}

impl MidiRecoveryLog {
    pub fn add(&mut self, line: fmt::Arguments) {
        // Writing to a string cannot fail.
        let _ = writeln!(self.news, "{line}");
    }
}

impl NoteTake {
    /// Makes the file. A recording does not need it, so it goes on without one if
    /// this fails.
    pub fn write_to(&mut self, folder: &Path) -> io::Result<()> {
        moss_project_model::project_file::directory(folder)?;
        let path = folder.join(new_name(NOTES));
        self.diary.file = Some((moss_project_model::project_file::create_new(&path)?, path));
        let name: String = (self.track_name.chars())
            .filter(|c| !c.is_control())
            .collect();
        let mut text = format!(
            "track = {:032x}\nname = {name}\nfrom = {}\nstarts = {}\npass = {}\n",
            self.track.raw(),
            self.from,
            self.starts_at,
            self.first_pass,
        );
        if let Some(grid) = self.grid.filter(|_| self.punch.is_none()) {
            text += &format!("grid = {grid}\n");
        }
        for source in &self.shared {
            let _ = writeln!(text, "alias = {:032x}", source.raw());
        }
        if self.makes_takes() {
            // The numbers mean nothing. Without them, Moss 0.2.8 would stop reading here.
            text += "takes = 0 0\n";
        }
        if let Some(Punch { left, right }) = self.punch {
            // 0.2.10 reads a pass and tick before skipping an unknown line.
            let _ = writeln!(text, "punch = 0 0 {left} {right}");
            // Its quantizer could move the attack out of the punch.
            if let Some(grid) = self.grid {
                let _ = writeln!(text, "punch_grid = 0 0 {grid}");
            }
        }
        self.diary.news.insert_str(0, &text);
        self.save()
    }

    /// Writes down what is new, also what a hand is just doing to a plug-in.
    pub fn write_down(&mut self, rides: Option<&mut RecordedAutomation>, sounds: &mut Sounds) {
        if self.diary.file.is_some() {
            if let Some(rides) = rides {
                rides.write_down(
                    Some(sounds),
                    &mut self.diary.news,
                    self.now.pass,
                    self.now.tick,
                );
            }
            // A full disk may have room again the next time. At the end, the user
            // hears of it.
            let _ = self.save();
        }
    }

    /// Finish the log in the plug-in's own time before cutting its passes.
    pub fn finish_rides(&mut self) {
        if self.punch.is_none() {
            return;
        }
        let (left, right) = self.range();
        let Some(rides) = &mut self.rides else { return };
        if self.diary.file.is_some() {
            rides.write_down(None, &mut self.diary.news, self.now.pass, self.now.tick);
        }
        if !rides.cut(left, right) {
            self.rides = None;
        }
    }

    /// Wait for the left edge before writing a key. Even a reader without
    /// Autopunch then sees just the strokes that made it into each pass.
    fn write_keys(&mut self, right: Ticks) {
        let mut pending = std::mem::take(&mut self.diary.pending);
        let new = self.strokes.iter().enumerate().skip(self.diary.strokes);
        pending.extend(new.map(|(i, stroke)| (i, stroke.start.pass, false)));
        self.diary.strokes = self.strokes.len();
        for (i, first, down) in pending {
            let stroke = &self.strokes[i];
            let last = stroke.end.unwrap_or(self.now).pass;
            for pass in first..=last {
                let note = self.note(stroke, pass, self.now);
                let open = pass == self.now.pass;
                let Some((_, note)) = note else {
                    let start = stroke.start.tick.max(self.left(pass));
                    let shortest = start + SHORTEST;
                    let waits = self.now.tick < shortest && shortest <= right;
                    if open && (stroke.end.is_none() || waits) {
                        self.diary.pending.push((i, pass, false));
                    }
                    continue;
                };
                let key = stroke.key;
                let start = note.played.start;
                if pass != first || !down {
                    let velocity = stroke.velocity;
                    self.diary
                        .add(format_args!("on = {pass} {start} {key} {velocity}"));
                }
                let end = start + note.played.length;
                let early = stroke.start.tick < start && end == self.now.tick && end < right;
                if open && (stroke.end.is_none() || early) {
                    self.diary.pending.push((i, pass, true));
                } else {
                    self.diary.add(format_args!("off = {pass} {end} {key}"));
                }
            }
        }
    }

    /// Older readers play every move after a jump. Give them the value at
    /// entry, and keep the earlier tick so it still counts as held, not played.
    fn write_moves(&mut self, right: Ticks) {
        for m in &self.moves[self.diary.moves..] {
            let Place { pass, tick } = m.place;
            let left = self.left(pass);
            if pass == self.now.pass && self.now.tick <= left {
                break;
            }
            self.diary.moves += 1;
            if tick >= right {
                continue;
            }
            let kind = KindText::of(m.kind).unwrap();
            let amount = m.amount;
            if pass > 0 && tick < left {
                self.diary
                    .add(format_args!("move = {pass} {left} {kind} {amount} {tick}"));
            } else {
                self.diary
                    .add(format_args!("move = {pass} {tick} {kind} {amount}"));
            }
        }
    }

    /// Writes down everything until now.
    pub fn save(&mut self) -> io::Result<()> {
        if let Some(punch) = self.punch {
            self.write_keys(punch.right);
            self.write_moves(punch.right);
        }
        let now = self.diary_end();
        let MidiRecoveryLog {
            file, length, news, ..
        } = &mut self.diary;
        let (file, _) = file.as_mut().ok_or(io::ErrorKind::NotFound)?;
        if let Some(rides) = &mut self.rides {
            rides.write_down(None, news, self.now.pass, self.now.tick);
        }
        let text = [&**news, &now].concat();
        // What an error has left half written is written again at the same place.
        file.seek(SeekFrom::Start(*length))?;
        file.write_all(text.as_bytes())?;
        *length += text.len() as u64;
        news.clear();
        Ok(())
    }

    fn diary_end(&self) -> String {
        let Place { pass, mut tick } = self.now;
        if self.punch.is_some() && pass > 0 {
            // An older reader would release the pedal in the gap.
            tick = tick.max(self.left(pass));
        }
        format!("now = {pass} {tick}\n")
    }

    pub(in crate::recording) fn diary_copy(&self) -> Option<DiaryCopy> {
        Some(DiaryCopy {
            from: self.path()?.to_owned(),
            length: self.diary.length,
            end: self.diary.news.clone() + &self.diary_end(),
        })
    }

    pub(in crate::recording) fn use_diary(&mut self, copy: CopiedDiary) {
        let CopiedDiary { file, path, length } = copy;
        self.diary.file = Some((file, path));
        self.diary.length = length;
        self.diary.news.clear();
    }

    /// Where the file is, if there is one.
    pub fn path(&self) -> Option<&Path> {
        self.diary.file.as_ref().map(|(_, path)| &**path)
    }

    /// There is nothing in it.
    pub fn remove_file(&self) {
        // What cannot be removed is looked at after the next start.
        let _ = self.path().map(fs::remove_file);
    }

    /// From now on it cannot be written, as if the disk were full.
    #[cfg(test)]
    pub fn break_file(&mut self) {
        if let Some((file, path)) = &mut self.diary.file {
            *file = File::open(path).unwrap();
        }
    }
}

/// Reads a recording of which only the file is left. Without its last lines, it is
/// only shorter.
pub(in crate::recording) fn read(path: &Path, editor: &Editor) -> io::Result<NoteTake> {
    let text = moss_project_model::project_file::read(path)?;
    let text = String::from_utf8_lossy(&text);
    parse(&text, editor).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[test]
fn a_torn_now_after_a_jump_keeps_the_start_of_the_cycle_in_merge() {
    let mut rig = crate::support::Rig::new("Player");
    let (track, _) = rig.add_instrument("Keys");
    let text = format!(
        "track = {:032x}\nname = Keys\nfrom = 61440\nstarts = 0\npass = 0\n\
         cycle = 0 122880 1\non = 0 61440 60 95\noff = 0 70000 60\n\
         jump = 122880 0\nnow = 1 ",
        track.raw()
    );
    let take = parse(&text, rig.editor()).unwrap();
    rig.edit(|editor| take.land(editor)).unwrap();
    assert_eq!(rig.project().clips_on(track).next().unwrap().start, 0);
}

#[test]
fn recovery_keeps_an_early_downbeat_without_another_attack_in_its_pass() {
    let mut rig = crate::support::Rig::new("Player");
    let (track, _) = rig.add_instrument("Keys");
    let text = format!(
        "track = {:032x}\nname = Keys\nfrom = 0\nstarts = 0\npass = 0\n\
         takes = 0 0\ncycle = 0 61440 1\non = 0 61000 60 95\n\
         jump = 61440 0\noff = 1 15360 60\njump = 61440 0\nnow = 2 0\n",
        track.raw()
    );
    let take = parse(&text, rig.editor()).unwrap();
    rig.edit(|editor| take.land(editor)).unwrap();
    let notes = rig.project().performance(track).notes;
    assert_eq!(notes.len(), 1);
    assert_eq!((notes[0].start, notes[0].end, notes[0].key), (0, 15360, 60));
}

#[test]
fn only_keys_that_can_still_make_a_note_wait_for_the_next_save() {
    let rig = crate::support::Rig::new("Player");
    let text = "track = 11\nname = Keys\nfrom = 100\nstarts = 0\npass = 0\n\
                punch = 0 0 100 200\n";
    let mut take = parse(text, rig.editor()).unwrap();
    take.now = Place { pass: 0, tick: 180 };
    take.press(60, 90, take.now);
    take.release(60, take.now);
    take.write_keys(200);
    assert_eq!(take.diary.pending.len(), 1);
    take.now.tick = 200;
    for tick in [199, 200] {
        take.press(62, 90, Place { pass: 0, tick });
        take.release(62, take.now);
    }
    take.write_keys(200);
    assert!(take.diary.pending.is_empty());
    assert!(take.diary.news.contains("on = 0 180 60 90"));
}

#[test]
fn a_pedal_less_than_a_tick_into_the_punch_range_leaves_nothing_to_recover() {
    let mut rig = crate::support::Rig::new("Player");
    let (track, _) = rig.add_instrument("Keys");
    for (inside, regions) in [(8, 0), (15, 0), (16, 1), (17, 2)] {
        let end = 61440 + inside;
        let text = format!(
            "track = {:032x}\nname = Keys\nfrom = 61440\nstarts = 0\npass = 0\n\
             punch = 0 0 61440 122880\nmove = 0 61441 64 1\nnow = 0 {end}\n",
            track.raw()
        );
        let take = parse(&text, rig.editor()).unwrap();
        rig.edit(|editor| take.land(editor)).unwrap();
        let found = rig.project().clips_on(track).count();
        assert_eq!(found, regions, "{inside} ticks");
    }
}

#[test]
fn recovery_reads_older_diaries_and_shared_sources() {
    let rig = crate::support::Rig::new("Player");
    let header = "track = 11\nname = Pad\nfrom = 0\nstarts = 0\npass = 0\n";
    let notes = "on = 0 0 60 95\noff = 0 960 60\nnow = 0 1920\n";
    for aliases in ["", "alias = ab\nalias = cd\n"] {
        let text = format!("{header}{aliases}{notes}");
        let take = parse(&text, rig.editor()).unwrap();
        assert_eq!(take.track, TrackId::from_raw(0x11));
        let keys: Vec<_> = take.notes().iter().map(|n| n.key).collect();
        assert_eq!(keys, [60]);
        let sources: Vec<_> = take.shared.iter().map(|s| s.raw()).collect();
        assert_eq!(
            sources,
            if aliases.is_empty() {
                vec![]
            } else {
                vec![0xab, 0xcd]
            }
        );
    }
}

/// What Moss 0.2.8 does with a line that it does not know: it reads on after two numbers, of
/// which the first one is a pass that there was. Otherwise it drops all that follows.
#[test]
fn an_older_moss_reads_on_after_the_line_about_takes() {
    let rig = crate::support::Rig::new("Anna");
    let mut texts = OverlappingMidi::ALL.map(|overlapping| {
        let beginning = Beginning {
            track: TrackId::from_raw(0x11),
            track_name: "Pad".into(),
            from: 0,
            punch: None,
            starts_at: Some(0),
            first_pass: 0,
            waits_for_old: false,
            grid: Some(960),
            overlapping,
        };
        let mut take = NoteTake::new(
            beginning,
            rig.project().bars().clone(),
            &HeldMidiInput::default(),
        );
        take.write_to(rig.folder()).unwrap();
        let text = fs::read_to_string(take.path().unwrap()).unwrap();
        assert_eq!(parse(&text, rig.editor()).unwrap().overlapping, overlapping);
        text
    });
    let new: Vec<_> = texts[0]
        .lines()
        .filter(|line| !texts[1].contains(line))
        .collect();
    assert_eq!(new, ["takes = 0 0"]);
    texts[0] = texts[0].replace("takes", "something newer");
    let text = format!("{}on = 0 0 60 95\noff = 0 960 60\n", texts[0]);
    assert_eq!(parse(&text, rig.editor()).unwrap().notes().len(), 1);
}

fn parse(text: &str, editor: &Editor) -> Option<NoteTake> {
    let bars = editor.project().bars();
    let mut lines = text.split_inclusive('\n').peekable();
    let mut field = |name: &str| {
        let line = lines.next_if(|line| line.starts_with(name))?;
        line.strip_prefix(name)?
            .strip_prefix(" = ")?
            .strip_suffix('\n')
    };
    let track = u128::from_str_radix(field("track")?, 16).ok()?;
    let name = field("name")?.to_owned();
    let from = field("from")?.parse().ok()?;
    let starts_at = field("starts")?.parse().ok()?;
    let first_pass = field("pass")?.parse().ok()?;
    let grid = match field("grid") {
        Some(grid) => Some(grid.parse().ok()?),
        None => None,
    };
    let beginning = Beginning {
        track: TrackId::from_raw(track),
        track_name: name,
        from,
        punch: None,
        starts_at: Some(starts_at),
        first_pass,
        waits_for_old: false,
        grid,
        overlapping: OverlappingMidi::Merge,
    };
    let mut take = NoteTake::new(beginning, bars.clone(), &HeldMidiInput::default());
    while let Some(alias) = field("alias") {
        take.shared
            .insert(SourceId::from_raw(u128::from_str_radix(alias, 16).ok()?));
    }
    for line in lines {
        // The crash has cut it off.
        let Some(line) = line.strip_suffix('\n') else {
            break;
        };
        if take.repeat(line, editor).is_none() {
            break;
        }
    }
    take.finish_rides();
    take.drop_short_pass();
    Some(take)
}

impl NoteTake {
    /// Does what a line of the file says. `None` if that makes no sense.
    fn repeat(&mut self, line: &str, editor: &Editor) -> Option<()> {
        let (what, values) = line.split_once(" = ")?;
        let mut values = values.split(' ');
        let mut number = || values.next()?.parse::<i64>().ok();
        if what == "jump" {
            let (end, start) = (number()?, number()?);
            self.jumps.push((end, start));
            if self.punch.is_some() {
                // Even a log torn just here has the whole previous pass.
                self.now = Place {
                    pass: self.jumps.len(),
                    tick: start,
                };
            }
            return Some(());
        }
        if what == "cycle" {
            self.cycle = Some((number()?, number()?));
            self.is_cycling = number()? == 1;
            return Some(());
        }
        let place = Place {
            pass: usize::try_from(number()?).ok()?,
            tick: number()?,
        };
        if place.pass > self.jumps.len() {
            return None;
        }
        if what == "punch" {
            let (left, right) = (number()?, number()?);
            if !(0..=self.from).contains(&left) || right <= self.from || right > super::MAX_TIME {
                return None;
            }
            self.punch = Some(Punch { left, right });
            self.now = BEFORE;
            return Some(());
        }
        if what == "entry" && place.pass > 0 {
            self.jumps[place.pass - 1].1 = place.tick;
            self.now = place;
            return Some(());
        }
        if what == "punch_grid" && self.punch.is_some() {
            self.grid = Some(number()?).filter(|grid| *grid > 0);
            return Some(());
        }
        let mut seven_bits = || u8::try_from(number()?).ok().filter(|n| *n < 128);
        match what {
            "on" => self.strike(seven_bits()?, seven_bits()?.max(1), place),
            "off" => self.release(seven_bits()?, place),
            "move" => {
                let kind = kind_of(values.next()?)?;
                let amount = values.next()?.parse().ok()?;
                let mut place = place;
                if self.punch.is_some()
                    && let Some(earlier) = values.next()
                {
                    place.tick = earlier.parse().ok()?;
                }
                self.moves.push(Move {
                    place,
                    kind,
                    amount,
                });
            }
            "ride" => {
                let rides = self
                    .rides
                    .get_or_insert_with(|| RecordedAutomation::new(self.track));
                // If it makes no sense, all else still does.
                let _ = rides.repeat(values, editor);
            }
            "takes" => self.overlapping = OverlappingMidi::TakeFolder,
            "now" => {}
            // Of a newer version.
            _ => return Some(()),
        }
        self.now = self.now.max(place);
        Some(())
    }
}

/// As it is in the file.
pub(super) enum KindText {
    Controller(u8),
    PitchBend,
    Pressure,
}

impl KindText {
    pub fn of(kind: ControlKind) -> Option<Self> {
        match kind {
            ControlKind::Controller(n) => Some(Self::Controller(n)),
            ControlKind::PitchBend => Some(Self::PitchBend),
            ControlKind::Pressure => Some(Self::Pressure),
            ControlKind::Parameter { .. } => None,
        }
    }
}

impl fmt::Display for KindText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Controller(number) => write!(f, "{number}"),
            Self::PitchBend => f.write_str("bend"),
            Self::Pressure => f.write_str("pressure"),
        }
    }
}

fn kind_of(text: &str) -> Option<ControlKind> {
    match text {
        "bend" => Some(ControlKind::PitchBend),
        "pressure" => Some(ControlKind::Pressure),
        number => {
            let number = number.parse().ok().filter(|number| *number < 120)?;
            Some(ControlKind::Controller(number))
        }
    }
}
