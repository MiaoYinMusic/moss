//! Assemble a continuous CAF from the pieces of each recorded pass.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use moss_media_files::{Hash, MediaError, Store};
use moss_project_model::{Bpm, FileHash, project_file};

use super::super::recovery::{AUDIO, HEADER, Unfinished, read_header};
use super::super::take_placement::Facts;
use super::note_of;
use crate::state::{file_hash, media_hash};

struct Splice {
    // Copy up to this frame, then resume at `after`.
    before: u64,
    after: u64,
    // The frame in the new file at which copying resumes.
    at: u64,
}

#[derive(Default)]
pub(super) struct Alignment(Vec<Splice>);

impl Alignment {
    fn new(facts: &Facts, frames: u64) -> Self {
        let mut result = Self::default();
        let stretches = facts.stretches(frames);
        for parts in stretches.chunk_by(|a, b| a.pass == b.pass) {
            let first = parts[0];
            // Measure from the pass start so rounding does not accumulate at the joins.
            let start = result.frame(first.frame);
            for pair in parts.windows(2) {
                let (last, next) = (pair[0], pair[1]);
                let after = next.first_frame;
                let distance = facts.recorded_frames_between(first.start, next.start);
                let at = (start + distance + next.frame_offset()).round() as u64;
                let room = at.saturating_sub(result.frames(last.first_frame));
                let before = last
                    .end_frame
                    .min(last.first_frame.saturating_add(room))
                    .min(after);
                result.0.push(Splice { before, after, at });
            }
        }
        result
    }

    pub fn frame(&self, raw: f64) -> f64 {
        let next = self
            .0
            .partition_point(|splice| splice.after as f64 <= raw.round());
        let Some(i) = next.checked_sub(1) else {
            return raw;
        };
        let splice = &self.0[i];
        raw - splice.after as f64 + splice.at as f64
    }

    pub fn frames(&self, raw: u64) -> u64 {
        self.frame(raw as f64).round() as u64
    }

    pub fn store(
        path: &Path,
        facts: &Facts,
        frames: u64,
        store: &Store,
    ) -> Result<(FileHash, Self), MediaError> {
        let alignment = Self::new(facts, frames);
        let hash = if alignment.0.is_empty() {
            store.put_file(path)?
        } else {
            // Restoring the published file needs the final placement note as well as the samples.
            let note = note_of(path);
            project_file::sync(&note)?;
            let folder = note.parent().unwrap_or(Path::new("."));
            project_file::if_possible(project_file::sync_folder(folder))?;
            alignment.write(path, frames, store, None)?
        };
        Ok((file_hash(hash), alignment))
    }

    fn write(
        &self,
        path: &Path,
        frames: u64,
        store: &Store,
        expected: Option<Hash>,
    ) -> Result<Hash, MediaError> {
        let mut source = project_file::open(path)?;
        let (mut header, _, channels) = read_header(&mut source)?;
        let width = 4 * u64::from(channels);
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        let length = self
            .frames(frames)
            .checked_mul(width)
            .and_then(|bytes| bytes.checked_add(4))
            .and_then(|bytes| i64::try_from(bytes).ok())
            .ok_or_else(invalid)?;
        header[56..64].copy_from_slice(&length.to_be_bytes());

        store.put_with(AUDIO, expected, |out| {
            out.write_all(&header)?;
            let mut raw = 0;
            let mut output = 0;
            let mut copy = |from: u64, to: u64, out: &mut std::fs::File| {
                let bytes = to.checked_sub(from).ok_or_else(invalid)? * width;
                source.seek(SeekFrom::Start(HEADER as u64 + from * width))?;
                if io::copy(&mut (&mut source).take(bytes), out)? != bytes {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                Ok(())
            };
            for splice in &self.0 {
                copy(raw, splice.before, out)?;
                output += splice.before - raw;
                let silence = splice.at.checked_sub(output).ok_or_else(invalid)?;
                io::copy(&mut io::repeat(0).take(silence * width), out)?;
                raw = splice.after;
                output = splice.at;
            }
            copy(raw, frames, out)
        })
    }
}

/// A saved song may still need its safety copy after a power cut.
pub(in crate::recording) fn restore_file(
    path: &Path,
    store: &Store,
    expected: FileHash,
) -> Result<(), MediaError> {
    let expected = Some(media_hash(expected));
    // Older versions kept the raw file, even when a pass had split.
    let raw = || {
        store
            .put_with(AUDIO, expected, |out| {
                io::copy(&mut project_file::open(path)?, out)?;
                Ok(())
            })
            .map(|_| ())
    };
    let Unfinished { facts, frames } = match Unfinished::read(path, Bpm::default()) {
        Ok(unfinished) => unfinished,
        Err(error) => return raw().map_err(|_| error.into()),
    };
    let alignment = Alignment::new(&facts, frames);
    if alignment.0.is_empty() {
        return raw();
    }
    alignment
        .write(path, frames, store, expected)
        .map(|_| ())
        .or_else(|error| raw().map_err(|_| error))
}
