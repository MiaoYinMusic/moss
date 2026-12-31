//! MIDI file gestures shared by the window and headless callers.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use moss_media_files::midi_file::{self, Control, Note, Song, Track};
use moss_project_model::{
    Bars, Bpm, Clip, ClipId, ControlKind, EditError, Editor, KeySignature, MAX_TIME, NewControl,
    NewNote, PlayControl, Project, TICKS_PER_QUARTER, TempoMap, Ticks, TimeSignature, TrackKind,
};
use moss_sharing::MAX_CHANGE;

use crate::{Notice, Session, SessionError};

const DIVISION: u16 = 960;
const STEP: &str = "Import MIDI File";
const TOO_LONG: EditError = EditError::OutOfRange(
    "the MIDI file would extend past the end of the project. Move it earlier or import a shorter section",
);

fn check_start(at: Ticks) -> Result<(), EditError> {
    if !(0..MAX_TIME).contains(&at) {
        return Err(TOO_LONG);
    }
    Ok(())
}

fn check_conductor(song: &Song) -> Result<(), SessionError> {
    if song.signatures.len() > 4096 || song.keys.len() > 4096 {
        return Err(SessionError::say(
            "This MIDI file is too large. Import it in parts.",
        ));
    }
    Ok(())
}

fn check_tracks(song: &mut Song) -> Result<(), SessionError> {
    song.tracks.retain(|track| !track.notes.is_empty());
    if song.tracks.is_empty() {
        return Err(SessionError::say("Choose a MIDI file with notes in it."));
    }
    // Bound work before building the draft, especially the repeated updates
    // to track order and the bar map. The actual wire size is checked below.
    let events: usize = song
        .tracks
        .iter()
        .map(|t| t.notes.len() + t.controls.len())
        .sum();
    let names: usize = song.tracks.iter().map(|t| t.name.len()).sum();
    if names > MAX_CHANGE / 2 || events > MAX_CHANGE / 16 || song.tracks.len() > 1024 {
        return Err(SessionError::say(
            "This MIDI file is too large. Import it in parts.",
        ));
    }
    Ok(())
}

/// A file read for placement at a particular tick.
pub struct MidiImport {
    at: Ticks,
    song: Song,
}

impl MidiImport {
    pub fn read(path: &Path, at: Ticks) -> Result<Self, SessionError> {
        check_start(at)?;
        Ok(Self {
            at,
            song: midi_file::read(path)?,
        })
    }
}

impl Session {
    /// File tick zero lands at `at`, even between bar lines. One undo per file.
    pub fn import_midi_file(
        &mut self,
        path: &Path,
        at: Ticks,
    ) -> Result<Vec<ClipId>, SessionError> {
        self.import_midi(path, MidiImport::read(path, at)?)
    }

    /// Places a prepared MIDI file in one undo step.
    pub fn import_midi(
        &mut self,
        path: &Path,
        midi: MidiImport,
    ) -> Result<Vec<ClipId>, SessionError> {
        self.place_midi(path, midi.at, midi.song, None, &mut Vec::new())
    }

    pub(crate) fn place_midi(
        &mut self,
        path: &Path,
        at: Ticks,
        mut song: Song,
        by: Option<&crate::AgentEdit>,
        remarks: &mut Vec<String>,
    ) -> Result<Vec<ClipId>, SessionError> {
        let mut skipped = Vec::new();
        let mut limited = 0;
        let before = song.tracks.len();
        let empty = self.project().clips().next().is_none();
        check_tracks(&mut song)?;
        if empty {
            check_conductor(&song)?;
        }
        let time = FileTime {
            at,
            division: song.division,
        };
        let clips = self.edit(|editor| {
            crate::session::job_edit(editor, by, STEP, |editor| {
                if empty {
                    limited = conductor(editor, &song, time, &mut skipped)?;
                }
                song.tracks
                    .iter()
                    .map(|track| import_track(editor, track, time))
                    .collect()
            })
        })?;
        let mut report = |text: String| {
            self.core.notice(&text);
            remarks.push(text);
        };
        if limited > 0 {
            report(format!(
                "MIDI import adjusted tempos outside 20 to 400 BPM ({limited})."
            ));
        }
        let tempos = if empty { 0 } else { song.tempos.len() };
        for (count, what) in [
            (tempos, "tempo events"),
            (
                if empty { 0 } else { song.signatures.len() },
                "time signatures",
            ),
            (if empty { 0 } else { song.keys.len() }, "key signatures"),
            (
                if empty { 0 } else { song.unsupported_keys },
                "unsupported key signatures",
            ),
            (song.program_changes, "program changes"),
            (song.key_pressures, "key pressure events"),
            (song.sysex_packets, "system exclusive packets"),
            (before - song.tracks.len(), "tracks without notes"),
            (
                song.missing_tracks,
                "tracks that are missing because the file ends early",
            ),
        ] {
            if count != 0 {
                skipped.push(format!("{what} ({count})"));
            }
        }
        if !skipped.is_empty() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            report(format!(
                "MIDI import of “{name}” left out {}.",
                skipped.join(", ")
            ));
        }
        Ok(clips)
    }

    /// Write exactly the requested MIDI regions. The project is unchanged.
    pub fn export_midi_file(&self, clips: &[ClipId], path: &Path) -> Result<(), SessionError> {
        let song = export(self.project(), clips)?;
        midi_file::write(path, &song)?;
        Ok(())
    }

    /// Queues an omission notice on a successful write.
    pub fn export_midi_file_with_notice(
        &mut self,
        clips: &[ClipId],
        path: &Path,
    ) -> Result<(), SessionError> {
        let (song, notice) = self.prepare_midi_export(clips)?;
        midi_file::write(path, &song)?;
        if let Some(notice) = notice {
            self.core.notice(notice);
        }
        Ok(())
    }

    /// Captures the requested regions and any omission to report after a successful write.
    pub fn prepare_midi_export(
        &self,
        clips: &[ClipId],
    ) -> Result<(Song, Option<Notice>), SessionError> {
        let project = self.project();
        let song = export(project, clips)?;
        let omits_parameters = clips.iter().filter_map(|id| project.clip(*id)).any(|c| {
            project
                .controls(c.source)
                .iter()
                .any(|p| p.kind.is_parameter())
        });
        let notice = omits_parameters.then(|| {
            Notice::from("The MIDI file leaves out plug-in parameter automation. Bounce to audio to keep its sound.")
        });
        Ok((song, notice))
    }
}

#[derive(Clone, Copy)]
struct FileTime {
    at: Ticks,
    division: u16,
}

impl FileTime {
    // Round positions, including note ends, exactly once from the same origin.
    fn tick(self, time: u64) -> Result<Ticks, EditError> {
        let division = u128::from(self.division);
        let scaled = (u128::from(time) * TICKS_PER_QUARTER as u128 + division / 2) / division;
        if scaled > (MAX_TIME - self.at) as u128 {
            return Err(TOO_LONG);
        }
        Ok(self.at + scaled as Ticks)
    }
}

fn midi_bpm(micros: u32, first: bool, limited: &mut usize) -> Result<Bpm, EditError> {
    let micros = f64::from(micros);
    let bpm = 60_000_000.0 / micros;
    let invalid = EditError::OutOfRange(
        "the first MIDI tempo must be between 20 and 400 BPM. Adjust it before importing",
    );
    if !(Bpm::MIN..=Bpm::MAX).contains(&bpm) {
        if first {
            return Err(invalid);
        }
        *limited += 1;
        return Bpm::new(bpm).ok_or(invalid);
    }
    // Only discard precision if the file would store exactly the same tempo.
    let rounded = (bpm * 1000.0).round() / 1000.0;
    let bpm = if (60_000_000.0 / rounded).round() == micros {
        rounded
    } else {
        bpm
    };
    Bpm::new(bpm).ok_or(invalid)
}

fn file_tempos(song: &Song, time: FileTime) -> Result<(BTreeMap<Ticks, Bpm>, usize), EditError> {
    let mut limited = 0;
    let mut tempos = BTreeMap::new();
    for (index, &(tick, micros)) in song.tempos.iter().enumerate() {
        // Some files write the first one a little late. It counts from the start.
        let tick = if index == 0 { 0 } else { tick };
        tempos.insert(
            time.tick(tick)?,
            midi_bpm(micros, index == 0, &mut limited)?,
        );
    }
    Ok((tempos, limited))
}

fn file_signatures(
    song: &Song,
    time: FileTime,
) -> Result<(BTreeMap<Ticks, TimeSignature>, usize), EditError> {
    let mut changes = BTreeMap::new();
    let mut unsupported = 0;
    for &(tick, beats, power) in &song.signatures {
        let unit = 1u8.checked_shl(power.into()).unwrap_or(0);
        if let Some(signature) = TimeSignature::new(beats, unit) {
            changes.insert(time.tick(tick)?, signature);
        } else {
            unsupported += 1;
        }
    }
    Ok((changes, unsupported))
}

fn track_notes(
    track: &Track,
    time: FileTime,
    start: Ticks,
) -> Result<(Ticks, Vec<NewNote>), EditError> {
    let mut end = time.tick(track.end)?;
    let mut notes = Vec::with_capacity(track.notes.len());
    for note in &track.notes {
        let on = time.tick(note.start)?;
        let off = time.tick(note.end)?.max(on + 1);
        end = end.max(off);
        notes.push(NewNote {
            hold: Default::default(),
            start: on - start,
            length: off - on,
            key: note.key,
            velocity: note.velocity,
        });
    }
    Ok((end, notes))
}

fn track_end(bars: &Bars, end: Ticks) -> Result<Ticks, EditError> {
    let end = bars.at(end - 1).end;
    if end > MAX_TIME {
        return Err(TOO_LONG);
    }
    Ok(end)
}

/// Converted once, relative to the bar where the file will land.
pub struct MidiPreview {
    pub tracks: Vec<(Ticks, Vec<NewNote>)>,
    conductor: Result<Conductor, SessionError>,
}

struct Conductor {
    signatures: BTreeMap<Ticks, TimeSignature>,
    tempos: BTreeMap<Ticks, Bpm>,
}

impl MidiPreview {
    pub fn read(path: &Path, cancelled: impl Fn() -> bool) -> Result<Self, SessionError> {
        let mut song = midi_file::read_until_cancelled(path, cancelled)?;
        check_tracks(&mut song)?;
        let time = FileTime {
            at: 0,
            division: song.division,
        };
        let tracks = song
            .tracks
            .iter()
            .map(|t| track_notes(t, time, 0))
            .collect::<Result<Vec<_>, _>>()?;

        let conductor = check_conductor(&song).and_then(|()| {
            Ok(Conductor {
                signatures: file_signatures(&song, time)?.0,
                tempos: file_tempos(&song, time)?.0,
            })
        });
        Ok(Self { tracks, conductor })
    }

    /// Only a file that fits can set the meter and tempo for later files.
    pub fn place(
        &self,
        at: Ticks,
        empty: bool,
        bars: &mut Bars,
        tempo: &mut TempoMap,
    ) -> Option<Vec<Ticks>> {
        check_start(at).ok()?;
        let ends = |bars: &Bars| {
            self.tracks
                .iter()
                .map(|(end, _)| track_end(bars, at + end).ok())
                .collect()
        };
        if !empty {
            return ends(bars);
        }
        let conductor = self.conductor.as_ref().ok()?;
        if conductor
            .signatures
            .keys()
            .chain(conductor.tempos.keys())
            .any(|tick| *tick > MAX_TIME - at)
        {
            return None;
        }
        let mut proposed = bars.clone();
        conductor.apply_meter(at, &mut proposed);
        let ends = ends(&proposed)?;
        *bars = proposed;
        conductor.apply_tempo(at, tempo);
        Some(ends)
    }
}

impl Conductor {
    fn apply_meter(&self, at: Ticks, bars: &mut Bars) {
        if !self.signatures.is_empty() {
            let later: Vec<_> = bars.signatures().filter(|(t, _)| *t > at).collect();
            for (tick, _) in later {
                bars.set(tick, None);
            }
            bars.set(at, Some(TimeSignature::default()));
            for (&tick, &sig) in &self.signatures {
                bars.set(at + tick, Some(sig));
            }
        }
    }

    fn apply_tempo(&self, at: Ticks, tempo: &mut TempoMap) {
        if !self.tempos.is_empty() {
            let before = tempo.changes().take_while(|(t, _)| *t < at);
            let after = self.tempos.iter().map(|(&t, &b)| (at + t, b));
            *tempo = TempoMap::new(
                if at == 0 {
                    self.tempos[&0]
                } else {
                    tempo.bpm_at(0.)
                },
                before.chain(after).map(|(t, b)| (t, b, None)),
            );
        }
    }
}

fn conductor(
    editor: &mut Editor,
    song: &Song,
    time: FileTime,
    skipped: &mut Vec<String>,
) -> Result<usize, EditError> {
    // What a short file does not say stays as it was set in the project.
    let (tempos, limited) = file_tempos(song, time)?;
    if !tempos.is_empty() {
        editor.clear_tempo_from(time.at)?;
        let tempos = tempos.into_iter().map(|(tick, bpm)| (tick, bpm, None));
        editor.write_tempo(&tempos.collect::<Vec<_>>())?;
    }
    let (changes, unsupported) = file_signatures(song, time)?;
    if unsupported > 0 {
        let what = "unsupported time signatures";
        skipped.push(format!("{what} ({unsupported})"));
    }
    replace_signatures(
        editor,
        time.at,
        changes,
        |p| p.bars().signatures().map(|(at, _)| at).collect(),
        Editor::set_signature,
    )?;
    let mut keys = BTreeMap::new();
    let mut unsupported = song.unsupported_keys;
    for &(tick, fifths, minor) in &song.keys {
        if let (Ok(at), Some(key)) = (time.tick(tick), KeySignature::new(fifths, minor)) {
            keys.insert(at, Some(key));
        } else {
            unsupported += 1;
        }
    }
    if unsupported > 0 {
        let what = "unsupported key signatures";
        skipped.push(format!("{what} ({unsupported})"));
    }
    replace_signatures(
        editor,
        time.at,
        keys,
        |p| p.keys().chosen().map(|(at, _)| at).collect(),
        // A file that begins without a key does not say that it is in C major.
        |e, at, key| match key {
            Some(None) => e.open_key(at),
            key => e.set_key(at, key.flatten(), false),
        },
    )?;
    Ok(limited)
}

// Deleting the last region leaves both maps in place. Replace only the
// ones the file supplies, keeping changes before file tick zero.
fn replace_signatures<S: Default>(
    editor: &mut Editor,
    start: Ticks,
    mut changes: BTreeMap<Ticks, S>,
    positions: impl FnOnce(&Project) -> Vec<Ticks>,
    set: fn(&mut Editor, Ticks, Option<S>) -> Result<(), EditError>,
) -> Result<(), EditError> {
    if changes.is_empty() {
        return Ok(());
    }
    changes.entry(start).or_default();
    for at in positions(editor.project()) {
        if at > start && !changes.contains_key(&at) {
            set(editor, at, None)?;
        }
    }
    for (at, signature) in changes {
        set(editor, at, Some(signature))?;
    }
    Ok(())
}

fn import_track(editor: &mut Editor, track: &Track, time: FileTime) -> Result<ClipId, EditError> {
    let bars = editor.project().bars();
    let start = bars.at(time.at).start;
    let (end, notes) = track_notes(track, time, start)?;
    let mut controls = Vec::with_capacity(track.controls.len());
    for &(tick, control) in &track.controls {
        let tick = time.tick(tick)?;
        let (kind, amount) = match control {
            // "All notes off" and the like have numbers of controllers, but are none.
            Control::Controller(120.., _) => continue,
            Control::Controller(number, value) => {
                (ControlKind::Controller(number), f32::from(value) / 127.0)
            }
            Control::Pressure(value) => (ControlKind::Pressure, f32::from(value) / 127.0),
            Control::PitchBend(bend) => (
                ControlKind::PitchBend,
                f32::from(bend) / if bend < 0 { 8192.0 } else { 8191.0 },
            ),
        };
        // The track end already includes the last control. A message
        // exactly on a bar line must not add a silent bar to every loop.
        controls.push(NewControl::new(tick - start, kind, amount));
    }
    let end = track_end(bars, end)?;
    let id = editor.add_track(TrackKind::Instrument, &track.name, None)?;
    let clip = editor.add_midi_clip(id, start, end - start, "")?;
    let source = editor
        .project()
        .clip(clip)
        .ok_or(EditError::NoSuchClip(clip))?
        .source;
    editor.add_notes(source, &notes)?;
    editor.add_controls(source, &controls)?;
    Ok(clip)
}

pub(crate) fn export(project: &Project, ids: &[ClipId]) -> Result<Song, EditError> {
    let mut groups = BTreeMap::<_, Vec<&Clip>>::new();
    let mut first = MAX_TIME;
    let mut end = 0;
    for id in ids.iter().copied().collect::<BTreeSet<_>>() {
        let clip = project.clip(id).ok_or(EditError::NoSuchClip(id))?;
        if clip.kind != TrackKind::Instrument {
            return Err(EditError::WrongKind(
                "select only MIDI regions to export a MIDI file",
            ));
        }
        groups.entry(clip.track).or_default().push(clip);
        first = first.min(clip.start);
        end = end.max(clip.repeats_until);
    }
    if groups.is_empty() {
        return Err(EditError::Impossible("select MIDI regions to export"));
    }
    let bar = project.bars().at(first);
    let tick = |at| {
        ((at - bar.start) * i64::from(DIVISION) + TICKS_PER_QUARTER / 2) as u64
            / TICKS_PER_QUARTER as u64
    };
    let mut song = Song {
        division: DIVISION,
        tempos: std::iter::once((bar.start, project.tempo().bpm_at(bar.start as f64)))
            .chain(
                project
                    .tempo()
                    .changes()
                    .filter(|(t, _)| *t > bar.start && *t < end),
            )
            .map(|(at, bpm)| (tick(at), (60_000_000.0 / bpm.get()).round() as u32))
            .collect(),
        ..Song::default()
    };
    let changes = project
        .bars()
        .signatures()
        .filter(|(at, _)| *at > bar.start && *at < end);
    for (at, sig) in std::iter::once((bar.start, bar.signature)).chain(changes) {
        song.signatures
            .push((tick(at), sig.beats(), sig.unit().trailing_zeros() as u8));
    }
    let keys = project.keys();
    let changes = keys.chosen();
    let changes = changes.filter(|(at, _)| *at > bar.start && *at < end);
    for (at, key) in std::iter::once((bar.start, keys.chosen_at(bar.start))).chain(changes) {
        // Where a key ends, a file can only go back to C major.
        if key.is_some() || !song.keys.is_empty() {
            let key = key.unwrap_or_default();
            song.keys.push((tick(at), key.fifths(), key.is_minor()));
        }
    }

    for track in project.tracks_in_order() {
        let Some(clips) = groups.remove(&track.id) else {
            continue;
        };
        let mut part = Track {
            name: track.name.clone(),
            ..Track::default()
        };
        for clip in &clips {
            part.end = part.end.max(tick(clip.repeats_until));
        }
        let played = project.performance_alone(&clips);
        for note in played.notes {
            let start = tick(note.start);
            part.notes.push(Note {
                start,
                end: tick(note.end).max(start + 1),
                key: note.key,
                velocity: note.velocity,
            });
        }
        for event in played.controls {
            if let Some(value) = control(event) {
                part.controls.push((tick(event.tick), value));
            }
        }
        song.tracks.push(part);
    }
    Ok(song)
}

fn control(event: PlayControl) -> Option<Control> {
    let value = (event.amount * 127.0).round() as u8;
    Some(match event.kind {
        ControlKind::Controller(number) => Control::Controller(number, value),
        ControlKind::Pressure => Control::Pressure(value),
        ControlKind::PitchBend => {
            let scale = if event.amount < 0.0 { 8192.0 } else { 8191.0 };
            Control::PitchBend((event.amount * scale).round() as i16)
        }
        ControlKind::Parameter { .. } => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SharingStatus;
    use crate::support::{Rig, texts, until};
    use moss_project_model::{Clock, Loop, Person, PersonId, UndoScope};

    const Q: Ticks = TICKS_PER_QUARTER;

    #[test]
    fn preview_rejects_an_end_past_the_limit_without_changing_the_meter() {
        let mut rig = Rig::new("Mo");
        let path = rig.folder().join("long.mid");
        let mut song = example();
        song.tempos.truncate(1);
        song.signatures.truncate(1);
        song.keys.clear();
        midi_file::write(&path, &song).unwrap();
        let preview = MidiPreview::read(&path, || false).unwrap();
        for at in [MAX_TIME - 1, MAX_TIME - Q] {
            let mut bars = rig.project().bars().clone();
            let mut tempo = rig.project().tempo().clone();
            assert!(rig.import_midi_file(&path, at).is_err());
            assert!(preview.place(at, true, &mut bars, &mut tempo).is_none());
            assert_eq!(bars.at(at).end, rig.project().bars().at(at).end);
            assert_eq!(
                tempo.bpm_at(at as f64),
                rig.project().tempo().bpm_at(at as f64)
            );
        }
    }

    fn example() -> Song {
        let track = |name: &str, key| Track {
            name: name.into(),
            notes: vec![Note {
                start: 1,
                end: 7,
                key,
                velocity: 93,
            }],
            controls: vec![
                (0, Control::Controller(11, 99)),
                (1, Control::PitchBend(-4096)),
                (2, Control::Pressure(90)),
                (6, Control::PitchBend(0)),
                (6, Control::Pressure(0)),
            ],
            end: 7,
        };
        Song {
            division: 7,
            tempos: vec![(0, 600_000), (7, 500_000), (14, 400_000)],
            signatures: vec![(0, 3, 2), (21, 7, 3)],
            keys: vec![(0, -3, true), (14, 2, false)],
            tracks: vec![track("Piano", 60), track("Bass", 42)],
            ..Song::default()
        }
    }

    fn import(rig: &mut Rig, at: Ticks) -> Vec<ClipId> {
        let path = rig.folder().join("song.mid");
        midi_file::write(&path, &example()).unwrap();
        rig.import_midi_file(&path, at).unwrap()
    }

    #[test]
    fn one_step_with_absolute_rounding_and_song_settings() {
        let mut r = Rig::new("Mo");
        let before = r.project().clone();
        let ids = import(&mut r, 0);
        assert_eq!(ids.len(), 2);
        let after = r.project().clone();
        assert_eq!(after.bpm().get(), 100.0);
        assert_eq!(after.bars().at(0).end, 3 * Q);
        assert_eq!(after.bars().signature_at(3 * Q), TimeSignature::new(7, 8));
        assert_eq!(after.keys().at(0).to_string(), "Cm");
        assert_eq!(after.keys().at(2 * Q).to_string(), "D");
        for (id, name) in ids.iter().zip(["Piano", "Bass"]) {
            let clip = after.clip(*id).unwrap();
            assert_eq!(after.track(clip.track).unwrap().name, name);
            assert_eq!((clip.start, clip.end()), (0, 3 * Q));
            let note = after.notes(clip.source)[0];
            assert_eq!((note.start, note.end(), note.velocity), (2194, Q, 93));
            assert_eq!(after.controls(clip.source).len(), 5);
        }
        assert!(!texts(&r.tick()).join(" ").contains("tempo events"));
        assert_eq!(after.tempo().bpm_at(Q as f64).get(), 120.);
        assert_eq!(after.tempo().bpm_at((2 * Q) as f64).get(), 150.);
        assert_eq!(r.undo(UndoScope::Edits).unwrap(), "Import MIDI File");
        // Deleted sources remain available for redo.
        assert_eq!(r.project().bars(), before.bars());
        assert_eq!(r.project().keys(), before.keys());
        assert_eq!(r.project().bpm(), before.bpm());
        assert_eq!(r.project().track_count(), 0);
        assert_eq!(r.project().clips().len(), 0);
        r.redo(UndoScope::Edits).unwrap();
        assert_eq!(r.project(), &after);

        r.edit(|e| e.set_bpm(Bpm::new(130.0).unwrap())).unwrap();
        let ids = import(&mut r, 4 * Q);
        let clip = r.project().clip(ids[0]).unwrap();
        assert_eq!((clip.start, clip.end()), (3 * Q, 3 * Q + 7 * Q / 2));
        assert_eq!(
            r.project().performance(clip.track).notes[0].start,
            4 * Q + 2194
        );
        assert_eq!(r.project().bpm().get(), 130.0);
        assert_eq!(r.project().bars(), after.bars());
        assert_eq!(r.project().keys(), after.keys());
        let notice = texts(&r.tick()).join(" ");
        assert!(notice.contains("song.mid"));
        assert!(notice.contains("tempo events (3)") && notice.contains("time signatures (2)"));
        assert!(notice.contains("key signatures (2)"));
    }

    #[test]
    fn key_changes_respect_the_import_limits() {
        let mut r = Rig::new("Mo");
        let path = r.folder().join("keys.mid");
        let mut song = example();
        song.keys = vec![(0, 1, true); 4097];
        midi_file::write(&path, &song).unwrap();
        assert!(r.import_midi_file(&path, 0).is_err());
        assert_eq!(r.project().clips().len(), 0);

        song.keys = vec![(0, -2, false), (20_000_000, 4, true)];
        midi_file::write(&path, &song).unwrap();
        r.import_midi_file(&path, 0).unwrap();
        assert_eq!(r.project().keys().iter().len(), 1);
        assert_eq!(r.project().keys().at(0).to_string(), "Bb");
        assert!(
            texts(&r.tick())
                .join(" ")
                .contains("unsupported key signatures (1)")
        );
    }

    #[test]
    fn keys_replace_only_the_imported_part_without_transposing_chords() {
        let mut r = Rig::new("Mo");
        let chord = moss_project_model::Chord::parse("G7").unwrap();
        r.edit(|e| {
            e.set_key(0, KeySignature::parse("F"), false)?;
            e.set_key(2 * Q, KeySignature::parse("D"), false)?;
            e.add_chord(3 * Q, None, chord)
        })
        .unwrap();
        let old = r.project().keys().clone();
        let path = r.folder().join("keys.mid");
        let song = Song {
            signatures: vec![],
            keys: vec![(14, -2, false), (14, 3, true)],
            ..example()
        };
        midi_file::write(&path, &song).unwrap();
        r.import_midi_file(&path, Q).unwrap();
        let keys = r.project().keys();
        assert_eq!(keys.iter().len(), 3);
        assert_eq!(keys.at(0).to_string(), "F");
        assert_eq!(keys.at(Q).to_string(), "C");
        assert_eq!(keys.chosen_at(Q), None);
        assert_eq!(keys.at(3 * Q).to_string(), "F#m");
        assert_eq!(r.project().chords()[0].chord, chord);
        r.undo(UndoScope::Edits).unwrap();
        assert_eq!(r.project().keys(), &old);

        let mut bytes = std::fs::read(&path).unwrap();
        for i in 0..bytes.len() - 4 {
            if bytes[i..i + 3] == [0xff, 0x59, 2] {
                bytes[i + 4] = 2;
            }
        }
        std::fs::write(&path, bytes).unwrap();
        r.import_midi_file(&path, 0).unwrap();
        assert_eq!(r.project().keys(), &old);
        assert!(
            texts(&r.tick())
                .join(" ")
                .contains("unsupported key signatures (2)")
        );
    }

    #[test]
    fn controller_order_survives_import_playback_trim_and_export() {
        let mut r = Rig::new("Mo");
        let path = r.folder().join("sequence.mid");
        let mut song = example();
        song.tracks.truncate(1);
        let sequence = [
            (121, 0),
            (101, 0),
            (100, 0),
            (6, 12),
            (38, 0),
            (101, 127),
            (100, 127),
            (11, 90),
        ];
        song.tracks[0].controls = sequence
            .map(|(cc, value)| (0, Control::Controller(cc, value)))
            .to_vec();
        midi_file::write(&path, &song).unwrap();
        let id = r.import_midi_file(&path, 0).unwrap()[0];
        let track = r.project().clip(id).unwrap().track;
        // A reset is no value that could be carried over.
        let expected = &song.tracks[0].controls[1..];
        let live = || {
            r.project()
                .performance(track)
                .controls
                .into_iter()
                .map(|event| (event.tick as u64, control(event).unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(live(), expected);
        r.export_midi_file(&[id], &path).unwrap();
        assert_eq!(midi_file::read(&path).unwrap().tracks[0].controls, expected);

        r.edit(|e| e.trim_left(&[(id, Q / 2)])).unwrap();
        let next = r.edit(|e| e.add_midi_clip(track, 3 * Q, Q, "")).unwrap();
        for (clip, tick) in [(id, 480), (next, 0)] {
            r.export_midi_file(&[clip], &path).unwrap();
            let controls = &midi_file::read(&path).unwrap().tracks[0].controls;
            assert_eq!(
                controls,
                &expected.iter().map(|&(_, c)| (tick, c)).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn the_first_tempo_counts_from_the_start_and_none_keeps_that_of_the_project() {
        for (tempos, opening, changes) in [
            (vec![(0, 500_000), (0, 400_000)], 150.0, vec![]),
            // Some write it a little late.
            (vec![(1, 400_000), (7, 300_000)], 150.0, vec![(Q, 200.0)]),
            (vec![], 90.0, vec![]),
        ] {
            let mut r = Rig::new("Mo");
            r.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
            let path = r.folder().join("tempo.mid");
            let song = Song {
                tempos,
                ..example()
            };
            midi_file::write(&path, &song).unwrap();
            r.import_midi_file(&path, 0).unwrap();
            assert_eq!(r.project().bpm().get(), opening);
            let found: Vec<_> = r.project().tempo().changes().collect();
            let found: Vec<_> = found.iter().map(|(at, bpm)| (*at, bpm.get())).collect();
            assert_eq!(found, changes);
            let notice = texts(&r.tick()).join(" ");
            assert!(!notice.contains("tempo events"), "{notice}");
        }
    }

    #[test]
    fn tempos_of_a_deleted_song_make_room_for_those_of_the_next() {
        let mut r = Rig::new("Mo");
        let clips = import(&mut r, 0);
        r.edit(|e| e.delete_clips(&clips)).unwrap();
        let before = r.project().tempo().clone();
        let path = r.folder().join("next.mid");
        let song = Song {
            tempos: vec![(0, 750_000), (7, 400_000)],
            ..example()
        };
        midi_file::write(&path, &song).unwrap();
        r.import_midi_file(&path, 2 * Q).unwrap();
        let tempo = r.project().tempo();
        let heard = [0, Q, 2 * Q, 3 * Q, 9 * Q].map(|at| tempo.bpm_at(at as f64).get());
        assert_eq!(heard, [100.0, 120.0, 80.0, 150.0, 150.0]);
        r.undo(UndoScope::Edits).unwrap();
        assert_eq!(*r.project().tempo(), before);
    }

    #[test]
    fn no_ramp_leads_into_the_tempos_of_a_file() {
        let path = |r: &Rig| {
            let path = r.folder().join("next.mid");
            let song = Song {
                tempos: vec![(0, 500_000), (7, 400_000)],
                ..example()
            };
            midi_file::write(&path, &song).unwrap();
            path
        };
        let ramp = [(0, 100.0, Some(0.0)), (8 * Q, 60.0, None)];
        let ramp = ramp.map(|(tick, bpm, bend)| (tick, Bpm::new(bpm).unwrap(), bend));
        for at in [0, 4 * Q] {
            let mut r = Rig::new("Mo");
            let path = path(&r);
            r.edit(|e| e.write_tempo(&ramp)).unwrap();
            let before = r.project().tempo().clone();
            r.import_midi_file(&path, at).unwrap();
            let tempo = r.project().tempo();
            // What was there before the file sounds as it did.
            assert_eq!(tempo.frames_at(at as f64), before.frames_at(at as f64));
            let heard = [at, at + Q - 1, at + Q].map(|tick| tempo.bpm_at(tick as f64).get());
            assert_eq!(heard, [120.0, 120.0, 150.0]);
            r.undo(UndoScope::Edits).unwrap();
            assert_eq!(*r.project().tempo(), before);
        }
    }

    #[test]
    fn only_an_invalid_opening_tempo_stops_import() {
        let mut r = Rig::new("Mo");
        let path = r.folder().join("slow.mid");
        let mut song = Song {
            tempos: vec![(0, 4_000_000)],
            ..example()
        };
        midi_file::write(&path, &song).unwrap();
        assert!(r.import_midi_file(&path, 0).is_err());
        assert!(r.project().clips().next().is_none());
        song.tempos = vec![(0, 600_000), (7, 4_000_000), (14, 100_000)];
        midi_file::write(&path, &song).unwrap();
        assert_eq!(r.import_midi_file(&path, 0).unwrap().len(), 2);
        let tempo = r.project().tempo();
        assert_eq!(
            [0, Q, 2 * Q].map(|t| tempo.bpm_at(t as f64).get()),
            [100., 20., 400.]
        );
        assert!(texts(&r.tick()).join(" ").contains("20 to 400 BPM (2)"));
    }

    #[test]
    fn tempo_rounding_keeps_the_original_microseconds() {
        for (micros, bpm) in [
            (461_538, 130.0),
            (618_557, 97.0),
            (2_345_678, 60_000_000.0 / 2_345_678.0),
        ] {
            let mut r = Rig::new("Mo");
            let path = r.folder().join("tempo.mid");
            let song = Song {
                tempos: vec![(0, micros)],
                ..example()
            };
            midi_file::write(&path, &song).unwrap();
            let ids = r.import_midi_file(&path, 0).unwrap();
            assert_eq!(r.project().bpm().get(), bpm);
            r.export_midi_file(&ids, &path).unwrap();
            assert_eq!(midi_file::read(&path).unwrap().tempos, song.tempos);
        }
    }

    #[test]
    fn replacing_a_deleted_song_keeps_earlier_bars_and_undo_restores_the_map() {
        let mut r = Rig::new("Mo");
        let clips = import(&mut r, 0);
        r.edit(|e| e.delete_clips(&clips)).unwrap();
        let old = r.project().bars().clone();
        let path = r.folder().join("plain.mid");
        let song = Song {
            signatures: vec![(21, 5, 2)],
            ..example()
        };
        midi_file::write(&path, &song).unwrap();
        let at = Q + 123;
        let ids = r.import_midi_file(&path, at).unwrap();
        let bars = r.project().bars();
        assert_eq!(bars.signature_at(0), TimeSignature::new(3, 4));
        assert_eq!(bars.signature_at(at), TimeSignature::new(4, 4));
        assert_eq!(bars.signature_at(3 * Q), None);
        assert_eq!(bars.signatures().count(), 3);
        let clip = r.project().clip(ids[0]).unwrap();
        assert_eq!(
            r.project().performance(clip.track).notes[0].start,
            at + 2194
        );
        r.undo(UndoScope::Edits).unwrap();
        assert_eq!(r.project().bars(), &old);

        // A file that does not say anything about it leaves it alone.
        let song = Song {
            signatures: vec![],
            ..example()
        };
        midi_file::write(&path, &song).unwrap();
        r.import_midi_file(&path, 0).unwrap();
        assert_eq!(r.project().bars(), &old);
    }

    #[test]
    fn controllers_at_the_final_bar_line_do_not_add_a_bar() {
        let mut r = Rig::new("Mo");
        let path = r.folder().join("end.mid");
        let mut song = example();
        song.tracks[0].controls = [123, 121, 7, 11]
            .map(|cc| (21, Control::Controller(cc, 0)))
            .to_vec();
        song.tracks[0].end = 21;
        midi_file::write(&path, &song).unwrap();
        let ids = r.import_midi_file(&path, 0).unwrap();
        let clip = r.project().clip(ids[0]).unwrap();
        assert_eq!(clip.end(), 3 * Q);
        assert_eq!(r.project().controls(clip.source).len(), 2);
    }

    #[test]
    fn a_failure_on_the_last_track_leaves_no_history_or_changes() {
        let mut r = Rig::new("Mo");
        let path = r.folder().join("late.mid");
        let mut song = example();
        song.tracks[1].end = 20_000_000;
        midi_file::write(&path, &song).unwrap();
        let before = r.editor().document().clone();
        let history = r.editor().history();
        assert!(r.import_midi_file(&path, 0).is_err());
        assert_eq!(r.editor().document(), &before);
        assert_eq!(r.editor().history(), history);
        assert!(r.tick().notices.is_empty());
        assert!(r.export_midi_file(&[], &path).is_err());
        assert_eq!(midi_file::read(&path).unwrap(), song);
    }

    #[test]
    fn a_punch_later_in_the_region_keeps_both_attacks_in_the_midi_file() {
        use moss_project_model::NewMidiTake;
        let mut e = Editor::in_memory(Person {
            id: PersonId::generate(),
            name: "A".into(),
            colour: None,
        });
        let t = e.add_track(TrackKind::Instrument, "", None).unwrap();
        let a = e.add_midi_clip(t, 0, 8 * Q, "").unwrap();
        let b = e.add_midi_clip(t, 4 * Q, 8 * Q, "").unwrap();
        let note = |start, length, key| NewNote {
            hold: Default::default(),
            start,
            length,
            key,
            velocity: 100,
        };
        e.add_notes(e.project().clip(a).unwrap().source, &[note(0, 5 * Q, 60)])
            .unwrap();
        e.add_notes(e.project().clip(b).unwrap().source, &[note(0, Q, 60)])
            .unwrap();
        e.trim_right(&[(a, 4 * Q)]).unwrap();

        let attacks = |e: &Editor| {
            let song = export(e.project(), &[a, b]).unwrap();
            song.tracks[0]
                .notes
                .iter()
                .filter(|n| n.key == 60)
                .map(|n| (n.start, n.end))
                .collect::<Vec<_>>()
        };
        let before = attacks(&e);
        e.record_midi_takes(
            t,
            Some(b),
            &[NewMidiTake {
                start: 6 * Q,
                end: 7 * Q,
                notes: vec![note(6 * Q, Q, 70)],
                ..Default::default()
            }],
            Some(0),
        )
        .unwrap();
        assert_eq!(attacks(&e), before);
    }

    #[test]
    fn selection_plays_trimmed_transposed_repeats_with_controller_state() {
        let mut r = Rig::new("Mo");
        let (track, _) = r.add_instrument("Keys");
        let clip = r
            .edit(|e| {
                let old = e.add_midi_clip(track, 0, 4 * Q, "")?;
                let source = e.project().clip(old).unwrap().source;
                e.add_controls(
                    source,
                    &[
                        NewControl::new(1, ControlKind::Controller(11), 1.0),
                        NewControl::new(1, ControlKind::Controller(64), 1.0),
                    ],
                )?;
                e.set_signature(4 * Q, TimeSignature::new(3, 4))?;
                e.set_signature(7 * Q, TimeSignature::new(5, 8))?;
                e.set_signature(10 * Q, TimeSignature::new(4, 4))?;
                e.set_key(Q, KeySignature::parse("Bb"), false)?;
                e.set_key(6 * Q, KeySignature::parse("Em"), false)?;
                e.set_key(8 * Q, KeySignature::parse("C"), false)?;
                let clip = e.add_midi_clip(track, 4 * Q, 3 * Q, "")?;
                let source = e.project().clip(clip).unwrap().source;
                let notes = e.add_notes(
                    source,
                    &[NewNote {
                        hold: Default::default(),
                        start: 0,
                        length: 3 * Q,
                        key: 60,
                        velocity: 70,
                    }],
                )?;
                e.move_notes(source, &notes, 0, 12)?;
                e.add_controls(
                    source,
                    &[
                        NewControl::new(0, ControlKind::Controller(7), 0.5),
                        NewControl {
                            hold: Default::default(),
                            tick: Q,
                            kind: ControlKind::Parameter {
                                plugin: moss_project_model::PluginKey::Vst3([1; 16]),
                                nth: 0,
                                parameter: 1,
                            },
                            amount: 1.0,
                            bend: Default::default(),
                        },
                    ],
                )?;
                e.trim_left(&[(clip, 5 * Q)])?;
                e.loop_clips(&[clip], Loop::Until(8 * Q))?;
                Ok(clip)
            })
            .unwrap();
        let path = r.folder().join("selected.mid");
        r.export_midi_file_with_notice(&[clip], &path).unwrap();
        assert!(texts(&r.tick()).join(" ").contains("parameter automation"));
        let song = midi_file::read(&path).unwrap();
        assert_eq!(song.division, 960);
        assert_eq!(song.signatures, [(0, 3, 2), (2880, 5, 3)]);
        assert_eq!(song.keys, [(0, -2, false), (1920, 1, true)]);
        assert_eq!(song.tracks[0].name, "Keys");
        assert_eq!(
            song.tracks[0].notes,
            [
                Note {
                    start: 960,
                    end: 2880,
                    key: 72,
                    velocity: 70
                },
                Note {
                    start: 2880,
                    end: 3840,
                    key: 72,
                    velocity: 70
                },
            ]
        );
        let cc = &song.tracks[0].controls;
        assert!(cc.contains(&(960, Control::Controller(11, 127))));
        assert!(cc.contains(&(960, Control::Controller(7, 64))));
        assert!(cc.contains(&(2880, Control::Controller(7, 64))));
        assert_eq!(cc.len(), 3);
    }

    #[test]
    fn a_pedal_release_on_the_bar_line_does_not_add_silence() {
        let mut r = Rig::new("Mo");
        let path = r.folder().join("pedal.mid");
        let mut song = example();
        song.tracks[0].controls = vec![
            (0, Control::Controller(64, 127)),
            (21, Control::Controller(64, 0)),
        ];
        song.tracks[0].end = 21;
        midi_file::write(&path, &song).unwrap();
        let clips = r.import_midi_file(&path, 0).unwrap();
        assert_eq!(r.project().clip(clips[0]).unwrap().end(), 3 * Q);
        r.export_midi_file(&clips, &path).unwrap();
        assert_eq!(
            midi_file::read(&path).unwrap().tracks[0].controls[1],
            (2880, Control::Controller(64, 0))
        );
    }

    #[test]
    fn midi_round_trip_keeps_the_performance() {
        let mut a = Rig::new("Mo");
        let mut b = Rig::new("Ben");
        let ids = import(&mut a, 0);
        let path = a.folder().join("selection.mid");
        a.export_midi_file(&ids, &path).unwrap();
        let song = midi_file::read(&path).unwrap();
        assert_eq!(song.tempos, [(0, 600_000), (960, 500_000), (1920, 400_000)]);
        assert_eq!(song.keys, [(0, -3, true), (1920, 2, false)]);
        assert_eq!(song.tracks.len(), 2);
        assert_eq!(song.tracks[1].name, "Bass");
        assert_eq!(song.tracks[1].notes[0].end, 960);
        assert_eq!(
            song.tracks[1]
                .controls
                .iter()
                .map(|c| c.1)
                .collect::<Vec<_>>(),
            example().tracks[1]
                .controls
                .iter()
                .map(|c| c.1)
                .collect::<Vec<_>>()
        );
        let ids = b.import_midi_file(&path, 0).unwrap();
        assert_eq!(a.project().keys(), b.project().keys());
        let path2 = b.folder().join("again.mid");
        b.export_midi_file(&ids, &path2).unwrap();
        assert_eq!(midi_file::read(&path2).unwrap(), song);
    }

    #[test]
    fn the_serialized_import_and_undo_merge_on_another_computer() {
        fn deliver(from: &mut Rig, to: &mut Rig) {
            let changes = from.core.editor.take_outgoing();
            let start = to.editor().seen() + 1;
            let received = (start..).zip(changes.iter().map(|change| {
                let bytes = change.to_bytes();
                assert!(bytes.len() <= MAX_CHANGE);
                moss_project_model::Change::from_bytes(&bytes).unwrap()
            }));
            to.core.editor.receive(received).unwrap();
        }
        let mut a = Rig::new("Anna");
        let mut b = Rig::new("Ben");
        deliver(&mut a, &mut b);
        deliver(&mut b, &mut a);
        import(&mut a, 0);
        deliver(&mut a, &mut b);
        assert_eq!(a.project(), b.project());
        assert_eq!(b.project().clips().len(), 2);
        a.undo(UndoScope::Edits).unwrap();
        deliver(&mut a, &mut b);
        assert_eq!(a.project(), b.project());
        assert_eq!(b.project().clips().len(), 0);
    }

    #[test]
    fn the_size_guard_rolls_back_the_draft_before_sending() {
        let mut r = Rig::new("Mo");
        let before = r.editor().document().clone();
        let count = r.editor().unsent().count();
        let error = r
            .edit(|editor| {
                editor.group_within(100, STEP, |editor| {
                    let time = FileTime { at: 0, division: 7 };
                    Ok(vec![import_track(editor, &example().tracks[0], time)?])
                })
            })
            .unwrap_err();
        assert!(error.to_string().contains("several parts"));
        assert_eq!(r.editor().document(), &before);
        assert_eq!(r.editor().unsent().count(), count);
    }

    #[test]
    fn both_people_get_the_import_and_the_undo() {
        fn agree(a: &mut Rig, b: &mut Rig) {
            until([a, b], "both have all changes", |[a, b]| {
                let done = |r: &Rig| {
                    r.sharing().status == SharingStatus::Connected && r.sharing().unsent == 0
                };
                done(a) && done(b) && a.editor().document() == b.editor().document()
            });
            assert_eq!(a.project(), b.project());
        }
        let mut a = Rig::new("Anna");
        let mut b = Rig::without_project("Ben");
        a.share().unwrap();
        a.until("ready to invite", |s| {
            s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0
        });
        b.join(&a.sharing().invite.clone().unwrap());
        agree(&mut a, &mut b);
        let ids = import(&mut a, 0);
        agree(&mut a, &mut b);
        assert!(ids.iter().all(|id| b.project().clip(*id).is_some()));
        a.undo(UndoScope::Edits).unwrap();
        agree(&mut a, &mut b);
        assert_eq!(b.project().clips().len(), 0);
    }

    // Fixed ten-byte session id and a quarter note every beat. Run explicitly
    // to measure the share limit without making every test run build a long song.
    #[test]
    #[ignore = "measures the 4 MiB sharing boundary"]
    fn sharing_boundary() {
        for count in [108_189, 108_190] {
            let me = Person {
                id: PersonId::from_raw(1),
                name: "Mo".into(),
                colour: None,
            };
            let editor = || {
                Editor::with_session(
                    me.clone(),
                    0x8901_2345_6789_abcd,
                    Clock::fixed(1_800_000_000_000),
                )
            };
            let mut e = editor();
            let track = Track {
                name: "Keys".into(),
                notes: (0..count)
                    .map(|i| Note {
                        start: i,
                        end: i + 1,
                        key: 60,
                        velocity: 90,
                    })
                    .collect(),
                end: count,
                ..Track::default()
            };
            let time = FileTime { at: 0, division: 1 };
            let add = |e: &mut Editor| Ok(vec![import_track(e, &track, time)?]);
            if count == 108_190 {
                let before = e.document().clone();
                assert!(e.group_within(MAX_CHANGE, STEP, add).is_err());
                assert_eq!(e.document(), &before);
                e = editor();
                e.group_within(usize::MAX, STEP, add).unwrap();
            } else {
                e.group_within(MAX_CHANGE, STEP, add).unwrap();
            }
            let bytes = e.take_outgoing().last().unwrap().to_bytes().len();
            e.undo(UndoScope::Edits).unwrap();
            let undo = e.take_outgoing().last().unwrap().to_bytes().len();
            assert_eq!(bytes <= MAX_CHANGE, count == 108_189);
            eprintln!("{count} notes, {bytes} bytes, undo {undo} bytes");
        }
    }
}
