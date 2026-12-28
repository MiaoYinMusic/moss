//! A file drag belongs to the window. Only a drop reaches the session.
use super::*;
use gpui::ExternalPaths;
use moss_media_files::{Peaks, preview_frames, preview_peaks};
use moss_project_model::{Bars, SAMPLE_RATE, TempoMap, TrackKind};
use moss_project_session::{MidiPreview, SampleTarget};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::effect_panel::SamplePreview;
use crate::musical_time::Position;
use crate::project_window::is_midi;

type Pt = Point<Pixels>;

#[derive(Clone, Debug, PartialEq)]
pub struct MovingFile {
    pub file: moss_project_model::FileHash,
    pub name: String,
    pub frames: u64,
}

pub struct FileDrag {
    pub position: Pt,
    pub files: Vec<File>,
    _alive: Arc<()>,
    samples: bool,
}

pub struct File {
    path: PathBuf,
    pub name: String,
    /// The frame with which its region will begin.
    pub first: u64,
    pub data: Data,
}

pub enum Data {
    Waiting,
    Audio(usize, Option<Arc<Peaks>>),
    Midi(MidiPreview),
    Invalid,
}

pub struct Placement {
    pub track: Option<TrackId>,
    pub audio: Ticks,
    pub midi: Ticks,
}

pub fn midi_start(tick: f64, bars: &Bars) -> Ticks {
    let bar = bars.at(tick as Ticks);
    if tick - (bar.start as f64) < bar.end as f64 - tick {
        bar.start
    } else {
        bar.end
    }
}

pub fn samples(paths: &[PathBuf]) -> bool {
    paths.iter().all(|p| {
        p.extension().is_some_and(|e| {
            matches!(
                e.to_string_lossy().to_lowercase().as_str(),
                "wav" | "aif" | "aiff" | "mp3" | "m4a" | "flac" | "caf" | "aac"
            )
        })
    })
}

fn inspect(path: &Path, cancelled: impl Fn() -> bool) -> Data {
    if !path.is_file() {
        return Data::Invalid;
    }
    if is_midi(path) {
        return MidiPreview::read(path, cancelled).map_or(Data::Invalid, Data::Midi);
    }
    match preview_frames(path, SAMPLE_RATE) {
        Err(_) => Data::Invalid,
        Ok(None) => Data::Waiting,
        Ok(Some(frames)) => Data::Audio(frames, None),
    }
}

impl Timeline {
    pub fn placement(&self, position: Pt, mods: Modifiers, cx: &Context<Self>) -> Placement {
        let tick = self.tick_under(position);
        let w = self.document.read(cx);
        let tracks = w.session().visible_tracks(false);
        let y = position.y - self.areas.lanes.top();
        let track = self
            .row_at(y.into())
            .and_then(|row| tracks.get(row))
            .filter(|t| t.kind == TrackKind::Audio)
            .map(|t| t.id);
        Placement {
            track,
            audio: self.snapped(tick, mods, cx).max(0),
            midi: midi_start(tick.max(0.), w.project().bars()),
        }
    }

    pub fn accepts_file(&self, position: Pt, cx: &Context<Self>) -> bool {
        self.areas.lanes.contains(&position)
            && !self
                .panels
                .as_ref()
                .is_some_and(|p| p.read(cx).covers(position))
    }

    pub fn drag_audio(&mut self, file: &MovingFile, position: Pt, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.files {
            drag.position = position;
        } else {
            let w = self.document.read(cx);
            let peaks = w.peaks(file.file).or_else(|| {
                w.session()
                    .file_overview(file.file)
                    .map(|o| o.peaks.clone())
            });
            self.files = Some(FileDrag {
                position,
                files: vec![File {
                    path: PathBuf::new(),
                    name: file.name.clone(),
                    first: w.session().editor().first_frame(file.file),
                    data: Data::Audio(file.frames as usize, peaks),
                }],
                _alive: Arc::new(()),
                samples: true,
            });
        }
        self.show_files(cx);
    }

    pub fn drag_files(&mut self, paths: &ExternalPaths, position: Pt, cx: &mut Context<Self>) {
        if self
            .files
            .as_ref()
            .is_none_or(|d| !d.files.iter().map(|f| &f.path).eq(paths.paths()))
        {
            let alive = Arc::new(());
            let files = paths
                .paths()
                .iter()
                .enumerate()
                .map(|(index, path)| {
                    Self::read_file(path.clone(), index, Arc::downgrade(&alive), cx);
                    File {
                        name: path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        path: path.clone(),
                        first: 0,
                        data: Data::Waiting,
                    }
                })
                .collect();
            self.files = Some(FileDrag {
                position,
                files,
                _alive: alive,
                samples: samples(paths.paths()),
            });
        }
        if let Some(drag) = &mut self.files {
            drag.position = position;
        }
        self.show_files(cx);
    }

    fn read_file(
        source: PathBuf,
        index: usize,
        token: std::sync::Weak<()>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let path = source.clone();
            let check = token.clone();
            let data = cx
                .background_spawn(async move {
                    if check.strong_count() == 0 {
                        return Data::Invalid;
                    }
                    inspect(&path, || check.strong_count() == 0)
                })
                .await;
            if token.strong_count() == 0 {
                return;
            }
            let audio = matches!(data, Data::Waiting | Data::Audio(..));
            let _ = this.update(cx, |t, cx| t.file_ready(index, data, cx));
            if !audio {
                return;
            }
            let check = token.clone();
            let peaks = cx
                .background_spawn(async move {
                    preview_peaks(&source, SAMPLE_RATE, || check.strong_count() == 0)
                })
                .await;
            if token.strong_count() != 0 {
                let data = peaks.map_or(Data::Invalid, |p| {
                    Data::Audio(p.frames(), Some(Arc::new(p)))
                });
                let _ = this.update(cx, |t, cx| t.file_ready(index, data, cx));
            }
        })
        .detach();
    }

    fn file_ready(&mut self, index: usize, data: Data, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.files {
            drag.files[index].data = data;
            self.show_files(cx);
        }
    }

    pub fn clear_files(&mut self, cx: &mut Context<Self>) {
        if self.files.take().is_some() {
            self.show_files(cx);
        }
    }

    fn show_files(&self, cx: &mut Context<Self>) {
        let preview = self.files.as_ref().and_then(|drag| {
            let SampleTarget::Slot(slot) = self.sample_target(drag.position, cx)? else {
                return None;
            };
            let file = drag.files.first()?;
            if !drag.samples && !matches!(file.data, Data::Invalid) {
                return None;
            }
            let mut view = SamplePreview::new(slot, file.name.clone());
            match &file.data {
                Data::Audio(frames, peaks) => {
                    view.seconds = Some(*frames as f64 / SAMPLE_RATE);
                    if let Some(peaks) = peaks {
                        let n = *frames;
                        let level = peaks.level_for(n / 878);
                        view.columns = (0..878)
                            .map(|i| {
                                let start = i * n / 878;
                                peaks.range(level, start..((i + 1) * n / 878).max(start + 1))
                            })
                            .collect();
                    }
                }
                Data::Invalid => view.invalid = true,
                Data::Midi(_) => return None,
                Data::Waiting => {}
            }
            Some(view)
        });
        self.show_sample(preview, cx);
        cx.notify();
    }

    pub(super) fn show_sample(&self, preview: Option<SamplePreview>, cx: &mut Context<Self>) {
        if let Some(panels) = &self.panels {
            panels.update(cx, |p, cx| p.show_sample(preview, cx));
        }
    }
}

pub struct Region<'a> {
    pub row: usize,
    pub file: &'a File,
    pub start: Ticks,
    pub end: Option<Ticks>,
    pub notes: &'a [moss_project_model::NewNote],
}

impl Region<'_> {
    pub fn tag(&self, bars: &Bars, division: Ticks) -> String {
        let position = Position::of(self.start, bars, division);
        let length = self.end.map_or_else(
            || "…".into(),
            |end| {
                // Count from the meter at the drop, even when earlier bars differ.
                let first = bars.at(self.start);
                let n = Position::of(first.start + end - self.start, bars, division);
                format!(
                    "{} {} {} {}",
                    n.bar - 1 - first.index,
                    n.beat - 1,
                    n.division - 1,
                    n.tick - 1
                )
            },
        );
        t!(
            "{name}   Position  {position}    Length  {length}",
            name = self.file.name,
            position,
            length
        )
    }
}

pub struct Preview<'a> {
    pub regions: Vec<Region<'a>>,
    pub header: Option<(usize, &'static str)>,
    pub tempo: TempoMap,
    pub bars: Bars,
    pub first_new: usize,
    pub error: Option<String>,
}

impl Timeline {
    pub fn file_preview(&self, mods: Modifiers, cx: &Context<Self>) -> Option<Preview<'_>> {
        let drag = self.files.as_ref()?;
        let pos = drag.position;
        if self.panels.as_ref().is_some_and(|p| p.read(cx).covers(pos)) {
            return None;
        }
        let w = self.document.read(cx);
        let project = w.project();
        let tracks = w.session().visible_tracks(false);
        let mut next = tracks.len();
        let mut plan = Preview {
            regions: Vec::new(),
            header: None,
            tempo: project.tempo().clone(),
            bars: project.bars().clone(),
            first_new: next,
            error: drag
                .files
                .iter()
                .find(|f| matches!(f.data, Data::Invalid))
                .map(|f| t!("Cannot import {file}", file = f.name)),
        };
        if self.areas.headers.contains(&pos) {
            if drag.samples && drag.files.iter().any(|f| !matches!(f.data, Data::Invalid)) {
                plan.header = match self.sample_target(pos, cx)? {
                    SampleTarget::New => Some((next, t!("New Sampler track"))),
                    SampleTarget::Track(id) => {
                        let row = self.row_of(id, cx)?;
                        match project.instrument(id).map(|s| &s.device) {
                            None => Some((row, t!("Create Sampler"))),
                            Some(moss_project_model::Device::Instrument { number: 2, .. }) => {
                                Some((row, t!("Add to Sampler")))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
            }
            return Some(plan);
        }
        if !self.areas.lanes.contains(&pos) {
            return None;
        }
        let Placement { track, audio, midi } = self.placement(pos, mods, cx);
        let mut existing = track.and_then(|id| self.row_of(id, cx));
        let mut waiting_for_meter = false;
        // MIDI is placed synchronously. The audio queue appends its rows later.
        let mut empty = project.clips().next().is_none();
        for file in drag.files.iter().filter(|f| is_midi(&f.path)) {
            match &file.data {
                Data::Midi(song) => {
                    let ends = if waiting_for_meter {
                        None
                    } else {
                        let Some(ends) = song.place(midi, empty, &mut plan.bars, &mut plan.tempo)
                        else {
                            plan.error.get_or_insert_with(|| {
                                t!("Cannot import {file}", file = file.name)
                            });
                            continue;
                        };
                        Some(ends)
                    };
                    empty = false;
                    for (i, (_, notes)) in song.tracks.iter().enumerate() {
                        plan.regions.push(Region {
                            row: next,
                            file,
                            start: midi,
                            end: ends.as_ref().map(|ends| ends[i]),
                            notes,
                        });
                        next += 1;
                    }
                }
                Data::Waiting => {
                    waiting_for_meter |= empty;
                    empty = false;
                    plan.regions.push(Region {
                        row: next,
                        file,
                        start: midi,
                        end: None,
                        notes: &[],
                    });
                    next += 1;
                }
                _ => {}
            }
        }
        for file in drag.files.iter().filter(|f| !is_midi(&f.path)) {
            let row = existing.take();
            let end = match file.data {
                Data::Audio(frames, _) => {
                    let played = file.first..frames as u64;
                    (!waiting_for_meter).then(|| audio + plan.tempo.imported_length(audio, played))
                }
                Data::Waiting => None,
                _ => continue,
            };
            let row = row.unwrap_or_else(|| {
                next += 1;
                next - 1
            });
            plan.regions.push(Region {
                row,
                file,
                start: audio,
                end,
                notes: &[],
            });
        }
        Some(plan)
    }
}
