//! Waveforms and facts of files for the rows in view, without their samples.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::sync::Arc;

use moss_media_files::{FileFacts, MediaError, Peaks, Store, file_facts, preview_peaks};
use moss_project_model::FileHash;

use super::{Sounds, Task};
use crate::state::{Core, media_hash};
use crate::{SAMPLE_RATE, Session};

#[derive(Debug)]
pub struct FileOverview {
    pub facts: FileFacts,
    pub peaks: Arc<Peaks>,
}

#[derive(Default)]
pub(super) struct Overviews {
    shown: Vec<FileHash>,
    requested: Option<FileHash>,
    /// One at a time. `None` if the file is not there any more.
    reading: Option<(FileHash, Task<Option<FileOverview>>)>,
    /// These stay. One of a file of any length takes 22 KB.
    ready: BTreeMap<FileHash, Arc<FileOverview>>,
}

impl Overviews {
    /// Another folder: what the old one has does not count any more.
    pub fn store_changed(&mut self) {
        self.reading = None;
    }
}

impl Session {
    /// The rows in view and the selected file, in the order in which they are wanted.
    /// None when the list closes.
    pub fn show_files(&mut self, files: &[FileHash]) {
        let overviews = &mut self.sounds.overviews;
        overviews
            .reading
            .take_if(|(file, _)| Some(*file) != overviews.requested && !files.contains(file));
        overviews.shown.clear();
        overviews.shown.extend_from_slice(files);
    }

    /// For an edit that needs the length, independently of the rows in view.
    pub fn request_file_overview(&mut self, file: FileHash) {
        self.sounds.overviews.requested = Some(file);
        if self.is_with_others(file) {
            self.request_file(Some(file), true);
        }
    }

    /// The length of a file of the project, counted at SAMPLE_RATE. `None` while nobody has read it.
    pub fn file_frames(&self, file: FileHash) -> Option<u64> {
        self.read_frames(file)
            .or_else(|| self.project().recording_frames(file))
    }

    /// The same, but only what has been read. This does not search the project.
    pub fn read_frames(&self, file: FileHash) -> Option<u64> {
        self.sounds.read_frames(file)
    }

    /// `None` until it has been read. Then the file is in `Changed::files`.
    pub fn file_overview(&self, file: FileHash) -> Option<Arc<FileOverview>> {
        self.sounds.overviews.ready.get(&file).cloned()
    }
}

impl Sounds {
    pub(super) fn read_frames(&self, file: FileHash) -> Option<u64> {
        if let Some(sound) = self.files.sound(file) {
            return Some(sound.samples.len() as u64 / 2);
        }
        Some(self.overviews.ready.get(&file)?.peaks.frames() as u64)
    }

    /// Reads the next one while nothing of the song is being read. After an edit, what the
    /// song needs is known in the next tick.
    pub(super) fn tick_overviews(&mut self, core: &mut Core, has_edits: bool) {
        if self.files.readers() > 0 || !self.imports.is_empty() {
            self.overviews.reading = None;
            return;
        }
        self.collect_overview(core);
        if has_edits || self.overviews.reading.is_some() {
            return;
        }
        let is_next = |file: &&FileHash| {
            !self.overviews.ready.contains_key(file) && self.files.is_readable(**file)
        };
        let requested = self.overviews.requested.iter();
        let Some(&file) = requested.chain(&self.overviews.shown).find(is_next) else {
            return;
        };
        let (store, peaks) = (core.store.clone(), self.files.peaks(file));
        let task =
            Task::start(
                move |signals| match read(&store, file, peaks, || !signals.report(0.)) {
                    Err(MediaError::Io(error)) if error.kind() == ErrorKind::NotFound => Ok(None),
                    other => Ok(other?),
                },
            );
        self.overviews.reading = Some((file, task));
    }

    fn collect_overview(&mut self, core: &mut Core) {
        let Some((file, task)) = &self.overviews.reading else {
            return;
        };
        let (file, Some(result)) = (*file, task.poll()) else {
            return;
        };
        self.overviews.reading = None;
        self.overviews.requested.take_if(|f| *f == file);
        match result {
            Ok(Some(overview)) => {
                self.overviews.ready.insert(file, Arc::new(overview));
            }
            other => self.files.is_bad(file, other.is_err()),
        }
        core.changed.files.insert(file);
    }
}

fn read(
    store: &Store,
    file: FileHash,
    peaks: Option<Arc<Peaks>>,
    is_cancelled: impl Fn() -> bool,
) -> Result<Option<FileOverview>, MediaError> {
    let Some(path) = store.path(&media_hash(file)) else {
        return Ok(None);
    };
    let facts = file_facts(&path)?;
    let peaks = match peaks {
        Some(peaks) => peaks,
        None => Arc::new(preview_peaks(&path, SAMPLE_RATE, is_cancelled)?),
    };
    Ok(Some(FileOverview {
        facts,
        peaks: peaks.thinned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileState;
    use crate::state::file_hash;
    use crate::support::{LIMIT, Rig, TICK};
    use moss_media_files::{Format, write_wav};
    use std::time::Instant;

    fn store(rig: &Rig, samples: &[f32]) -> FileHash {
        let path = rig.folder().join("Take.wav");
        write_wav(&path, samples, SAMPLE_RATE, 1, Format::Float32).unwrap();
        file_hash(rig.core.store.put_file(path).unwrap())
    }

    fn imported(rig: &mut Rig) -> FileHash {
        let path = rig.folder().join("Voice.wav");
        write_wav(&path, &[0.25; 4800], SAMPLE_RATE, 1, Format::Pcm24).unwrap();
        rig.import_audio(&path, None, 0).unwrap();
        rig.until("the import", |s| s.project().clips().len() == 1);
        let clip = rig.project().clips().next().unwrap();
        rig.project().recording(clip.source).unwrap().file
    }

    #[test]
    fn adding_an_unused_recording_loads_it_for_the_song() {
        let mut rig = Rig::new("Test");
        let file = imported(&mut rig);
        let clip = rig.project().clips().next().unwrap().id;
        rig.edit(|e| e.delete_clips(&[clip])).unwrap();
        rig.open();
        assert!(rig.frames(file).is_none());
        assert!(rig.file_overview(file).is_none());
        let frames = rig.file_frames(file).unwrap();
        assert_eq!(frames, 4800);
        rig.edit(|e| e.add_audio_file(file, frames, e.free_place(frames, None, 0)))
            .unwrap();
        rig.until("the region", |s| s.frames(file).is_some());
        assert_eq!(rig.file_frames(file), Some(4800));
    }

    #[test]
    fn the_overview_of_a_trimmed_sample_does_not_replace_the_rows_in_view() {
        use moss_project_model::{Device, TrackKind, Zone};

        let mut rig = Rig::new("Test");
        let file = store(&rig, &[0.; 4800]);
        let shown = store(&rig, &[0.; 2400]);
        rig.edit(|e| {
            let keys = e.add_track(TrackKind::Instrument, "", None)?;
            let sampler = Device::Instrument {
                number: 2,
                name: "Sampler".into(),
            };
            let slot = e.add_slot(keys, sampler, None, None)?;
            let id = e.add_named_zone(slot, Zone::new(file, 480), "Bell.wav")?;
            e.remove_zone(id)
        })
        .unwrap();
        rig.open();
        assert_eq!(rig.file_frames(file), None);
        rig.show_files(&[shown]);
        rig.request_file_overview(file);
        rig.until("both waveforms", |s| {
            s.file_overview(shown).is_some() && s.file_overview(file).is_some()
        });
        assert_eq!(rig.sounds.overviews.shown, [shown]);
        assert!(rig.frames(file).is_none());
        assert_eq!(rig.file_frames(file), Some(4800));
    }

    #[test]
    fn an_unused_recording_gets_a_waveform_without_loading_its_samples() {
        let mut rig = Rig::new("Test");
        let file = imported(&mut rig);
        let clip = rig.project().clips().next().unwrap().id;
        rig.edit(|e| e.delete_clips(&[clip])).unwrap();
        rig.open();
        rig.show_files(&[file]);
        rig.until("the waveform", |s| {
            assert!(s.frames(file).is_none());
            assert_eq!(s.file_state(file), FileState::OnDisk);
            assert!(s.jobs().is_empty());
            s.file_overview(file).is_some()
        });
        let overview = rig.file_overview(file).unwrap();
        assert_eq!(overview.facts.channels, 1);
        assert_eq!(overview.peaks.frames(), 4800);
        assert!(rig.changes.last().unwrap().files.contains(&file));
    }

    #[test]
    fn only_the_rows_in_view_are_read() {
        let mut rig = Rig::new("Test");
        let [a, b, c] = [0.1, 0.2, 0.3].map(|x| store(&rig, &[x; 480]));
        rig.open();
        rig.tick();
        rig.show_files(&[b, a]);
        rig.until("the first row", |s| s.file_overview(b).is_some());
        rig.show_files(&[]);
        rig.until("the reader stops", |s| s.sounds.overviews.reading.is_none());
        assert!(rig.file_overview(a).is_none());
        assert!(rig.file_overview(c).is_none());
        assert!(rig.file_overview(b).is_some());
        rig.show_files(&[c]);
        rig.until("the new row", |s| s.file_overview(c).is_some());
        assert!(rig.file_overview(a).is_none());
    }

    #[test]
    fn missing_and_damaged_files_are_reported_quietly() {
        let mut rig = Rig::new("Test");
        let gone = store(&rig, &[0.1; 480]);
        let bad = store(&rig, &[0.2; 480]);
        rig.open();
        let path = |file| rig.core.store.path(&media_hash(file)).unwrap();
        std::fs::remove_file(path(gone)).unwrap();
        std::fs::write(path(bad), b"broken").unwrap();
        rig.show_files(&[gone, bad]);
        rig.until("both rows", |s| {
            s.file_state(gone) == FileState::Missing && s.file_state(bad) == FileState::Damaged
        });
        assert!(rig.play_file(gone, 0).is_err());
        assert!(rig.play_file(bad, 0).is_err());
        assert!(!rig.sounds.files.is_here(gone));
        assert!(rig.notices().is_empty());
        assert_eq!(store(&rig, &[0.2; 480]), bad);
        rig.tick();
        assert!(rig.sounds.overviews.reading.is_none());
        rig.sounds.files.add_to_store(bad);
        rig.until("the replacement", |s| s.file_overview(bad).is_some());
    }

    #[test]
    fn a_row_that_cannot_be_read_does_not_hold_up_the_next() {
        let mut rig = Rig::new("Test");
        let song = imported(&mut rig);
        let other = store(&rig, &[0.5; 480]);
        rig.open();
        rig.until("the song", |s| s.frames(song).is_some());
        // Its samples stay in memory.
        std::fs::remove_file(rig.core.store.path(&media_hash(song)).unwrap()).unwrap();
        rig.show_files(&[song, other]);
        rig.until("the next row", |s| s.file_overview(other).is_some());
        assert!(rig.file_overview(song).is_none());
    }

    #[test]
    fn a_missing_file_that_is_put_back_can_be_played() {
        let mut rig = Rig::new("Test");
        let file = store(&rig, &[0.5; 480]);
        let path = rig.core.store.path(&media_hash(file)).unwrap();
        let away = rig.folder().join("Away.wav");
        std::fs::rename(&path, &away).unwrap();
        rig.open();
        rig.show_files(&[file]);
        rig.tick();
        assert_eq!(rig.file_state(file), FileState::Missing);
        // The message says to put it back and to try again.
        assert!(rig.play_file(file, 0).is_err());
        std::fs::rename(&away, &path).unwrap();
        rig.changes.clear();
        rig.until("it is found", |s| s.file_overview(file).is_some());
        assert!(rig.changes.iter().any(|c| c.files.contains(&file)));
        rig.play_file(file, 0).unwrap();
    }

    #[test]
    fn save_as_ignores_a_missing_file_in_the_old_folder() {
        let mut rig = Rig::new("Test");
        let file = store(&rig, &[0.5; 480]);
        rig.open();
        rig.show_files(&[file]);
        // It has just looked into the old folder.
        rig.sounds.overviews.reading = Some((file, Task::start(|_| Ok(None))));
        let copy = rig.folder().join("Copy.moss");
        rig.save_as(&copy).unwrap();
        rig.until("the copy", |s| {
            assert_eq!(s.file_state(file), FileState::OnDisk);
            s.file_overview(file).is_some()
        });
    }

    #[test]
    fn save_as_finds_an_unused_file_that_was_missing() {
        let mut rig = Rig::new("Test");
        let song = imported(&mut rig);
        let path = rig.core.store.path(&media_hash(song)).unwrap();
        let away = rig.folder().join("Away");
        std::fs::rename(&path, &away).unwrap();
        rig.open();
        rig.until("missing", |s| s.sounds.files.missing().eq([song]));
        let clip = rig.project().clips().next().unwrap().id;
        rig.edit(|e| e.delete_clips(&[clip])).unwrap();
        std::fs::rename(&away, &path).unwrap();
        let copy = rig.folder().join("Copy.moss");
        rig.save_as(&copy).unwrap();
        rig.until("the copy", |s| s.file_state(song) == FileState::OnDisk);
    }

    #[test]
    fn the_song_loads_before_the_rows() {
        let mut rig = Rig::new("Test");
        let song = imported(&mut rig);
        let other = store(&rig, &[0.5; 480]);
        rig.open();
        rig.show_files(&[other, song]);
        rig.until("the song", |s| {
            if s.frames(song).is_some() {
                return true;
            }
            assert!(s.sounds.overviews.reading.is_none());
            assert!(s.file_overview(other).is_none());
            false
        });
        rig.until("both rows", |s| s.file_overview(song).is_some());
        assert!(rig.file_overview(other).is_some());
        let overview = rig.file_overview(song).unwrap();
        assert!(Arc::ptr_eq(&overview.peaks, &rig.peaks(song).unwrap()));
    }

    #[test]
    #[ignore = "a measurement"]
    fn five_hundred_waveforms() {
        let mut rig = Rig::new("Test");
        let mut samples = vec![0.; 30 * SAMPLE_RATE as usize];
        let files: Vec<_> = (0..500)
            .map(|i| {
                samples[0] = i as f32 / 500.;
                store(&rig, &samples)
            })
            .collect();
        rig.open();
        let start = Instant::now();
        for (page, rows) in files.chunks(15).enumerate() {
            rig.show_files(rows);
            loop {
                assert!(start.elapsed() < LIMIT);
                rig.tick();
                if rows.iter().all(|&file| rig.file_overview(file).is_some()) {
                    break;
                }
                std::thread::sleep(TICK);
            }
            if page == 0 {
                eprintln!("First 15 rows in {:?}", start.elapsed());
            }
        }
        eprintln!("500 rows in {:?}", start.elapsed());
    }
}
