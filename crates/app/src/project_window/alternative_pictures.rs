//! What each alternative looks like, for its card and for the list. The songs are read from the
//! disk in the background, one after the other, so none of them has to be opened for it.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, Hsla, Pixels, Task, Window, fill,
    point, px, size,
};
use moss_media_files::Peaks;
use moss_project_model::{AllSongs, ChangeId, FileHash, Project, TrackId};
use moss_project_session::{Changed, JobKind};

use super::workspace::Workspace;
use crate::song_picture::{Picture, Scale, Wave, paint_regions, wave_of};
use crate::widgets::theme;

pub struct Known {
    pub picture: Picture,
    /// Of the first lanes of the picture.
    pub waves: Vec<Wave>,
    /// Files that were not in memory. Their regions have no wave.
    missing: Vec<FileHash>,
}

struct ReadSong {
    version: Version,
    picture: Option<Rc<Known>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    last: ChangeId,
    /// An older change can arrive after the last one.
    count: usize,
}

impl Known {
    fn of(project: &Project, peaks: &AllPeaks) -> Self {
        let picture = Picture::of(project, None);
        let mut missing = Vec::new();
        let mut find = |file| {
            let peaks = peaks.get(&file).cloned();
            if peaks.is_none() {
                missing.push(file);
            }
            peaks
        };
        let lanes = 0..picture.lanes.len();
        let waves = lanes.map_while(|lane| wave_of(project, lane, &mut find));
        Self {
            waves: waves.collect(),
            picture,
            missing,
        }
    }

    /// Each lane in the row of its track, and `lines` behind them from top to bottom.
    pub fn paint(
        &self,
        place: Bounds<Pixels>,
        rows: &[TrackId],
        scale: &Scale,
        lines: impl Iterator<Item = Pixels>,
        window: &mut Window,
    ) {
        /// Of a song with few tracks.
        const HIGHEST: f32 = 16.0;
        let height = f32::from(place.size.height) / rows.len().max(1) as f32;
        let height = height.min(HIGHEST);
        // In one layer, so that GPUI does not look for what lies over each of them.
        window.paint_layer(|window| {
            window.paint_quad(fill(place, theme::lcd()).corner_radii(px(3.0)));
            for x in lines {
                paint_line(x, place, theme::grid_bar(), window);
            }
            for (i, lane) in self.picture.lanes.iter().enumerate() {
                if let Some(row) = rows.iter().position(|track| *track == lane.track) {
                    let top = window.pixel_snap(place.top() + px(height * row as f32));
                    let gap = (height / 4.0).min(1.0);
                    paint_regions(lane, self.waves.get(i), (top, height), gap, scale, window);
                }
            }
        });
    }
}

/// From top to bottom.
pub fn paint_line(x: Pixels, place: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let top = point(window.pixel_snap(x), place.top());
    window.paint_quad(fill(
        Bounds::new(top, size(px(1.0), place.size.height)),
        color,
    ));
}

/// One row for each track that any of them has, so that it is at the same height in all.
pub fn rows_of<'a>(pictures: impl Iterator<Item = &'a Picture>) -> Vec<TrackId> {
    let mut rows: Vec<TrackId> = Vec::new();
    for picture in pictures {
        let mut next = 0;
        for lane in &picture.lanes {
            let row = rows.iter().position(|track| *track == lane.track);
            next = 1 + row.unwrap_or_else(|| {
                rows.insert(next, lane.track);
                next
            });
        }
    }
    rows
}

type AllPeaks = HashMap<FileHash, Arc<Peaks>>;

pub struct AlternativePictures {
    document: Entity<Workspace>,
    songs: HashMap<ChangeId, ReadSong>,
    /// Which one was open when the project was read last.
    open: Option<ChangeId>,
    /// Whether the song or its files have changed since then.
    is_old: bool,
    /// A request for the next read from Edit Alternatives.
    is_wanted: bool,
    /// It ends where this is dropped.
    reading: Option<Task<Option<()>>>,
}

/// Somebody has worked in one that is closed here. Only for who shows more of them than a picture.
pub(super) struct WorkElsewhere;

impl EventEmitter<WorkElsewhere> for AlternativePictures {}

impl AlternativePictures {
    pub fn new(document: Entity<Workspace>) -> Self {
        Self {
            document,
            songs: HashMap::new(),
            open: None,
            is_old: true,
            is_wanted: false,
            reading: None,
        }
    }

    /// Nothing if it is not read yet, or if this Moss cannot read it.
    pub fn get(&self, id: ChangeId) -> Option<&Rc<Known>> {
        self.songs.get(&id)?.picture.as_ref()
    }

    pub(super) fn last_change(&self, id: ChangeId) -> Option<ChangeId> {
        self.songs.get(&id).map(|it| it.version.last)
    }

    /// The one that is open changes all the time, and is only read again for somebody who looks.
    pub fn want(&mut self) {
        self.is_wanted = true;
    }

    /// Refreshes stale pictures for a viewer, or when the songs or files we can show change.
    pub fn tick(&mut self, changed: &Changed, shows_card: bool, cx: &mut Context<Self>) {
        self.is_old |=
            !changed.project.is_empty() || changed.alternatives || !changed.files.is_empty();
        if changed.alternatives {
            cx.emit(WorkElsewhere);
        }
        let is_reading = self.reading.as_ref().is_some_and(|it| !it.is_ready());
        let is_seen = shows_card || self.is_wanted;
        if self.is_old && !is_reading && (is_seen || self.is_due(cx)) {
            self.read(cx);
        }
    }

    fn is_due(&self, cx: &Context<Self>) -> bool {
        let w = self.document.read(cx);
        let session = w.session();
        let was_left =
            self.open != Some(session.editor().alternative()) && session.alternatives().len() > 1;
        let missing = self.songs.values().filter_map(|it| it.picture.as_ref());
        let mut missing = missing.flat_map(|it| &it.missing);
        let mut has_come = || missing.any(|file| w.peaks(*file).is_some());
        // Each file that comes could be in all of them.
        let is_loading = || {
            let jobs = w.session().jobs();
            jobs.iter().any(|job| job.kind == JobKind::Loading)
        };
        (was_left || has_come()) && !is_loading()
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let editor = w.session().editor();
        let Some(folder) = editor.folder() else {
            return;
        };
        let (path, peaks) = (folder.path().to_owned(), w.all_peaks());
        self.open = Some(editor.alternative());
        self.is_old = false;
        self.is_wanted = false;
        let known = self.songs.iter().filter_map(|(id, it)| {
            let has_come = it
                .picture
                .as_ref()
                .is_some_and(|picture| picture.missing.iter().any(|file| peaks.contains_key(file)));
            (!has_come).then_some((*id, it.version))
        });
        let known: HashMap<_, _> = known.collect();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let reader = cx.background_spawn(async move { Reader::open(&path, &known, peaks) });
            let Some(mut reader) = reader.await else {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                this.update(cx, |this, _| this.is_old = true).ok()?;
                return None;
            };
            loop {
                // At the end it is dropped there, too. A large song needs time for that.
                let next = cx.background_spawn(async move { Some((reader.next()?, reader)) });
                let ((id, version, picture), it) = next.await?;
                reader = it;
                let show = |this: &mut Self, cx: &mut Context<Self>| {
                    let picture = picture.map(Rc::new);
                    this.songs.insert(id, ReadSong { version, picture });
                    cx.notify();
                };
                this.update(cx, show).ok()?;
            }
        }));
    }
}

struct Reader {
    songs: AllSongs,
    /// The first one comes last.
    rest: Vec<(ChangeId, Version)>,
    peaks: AllPeaks,
}

impl Reader {
    /// `known` has those that need no new picture.
    fn open(path: &Path, known: &HashMap<ChangeId, Version>, peaks: AllPeaks) -> Option<Self> {
        let songs = AllSongs::read(path).ok()?;
        let versions = songs.last_changes().map(|(id, last)| {
            let count = songs.changes_in(id);
            (id, Version { last, count })
        });
        let mut rest: Vec<_> = versions.collect();
        rest.retain(|(id, version)| known.get(id) != Some(version));
        rest.reverse();
        Some(Self { songs, rest, peaks })
    }

    /// The version is available even if this Moss cannot read the song.
    fn next(&mut self) -> Option<(ChangeId, Version, Option<Known>)> {
        let (id, version) = self.rest.pop()?;
        let song = self.songs.song(id);
        Some((id, version, song.map(|it| Known::of(&it, &self.peaks))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::{Editor, Person, PersonId, TrackKind};

    #[test]
    fn a_track_has_the_same_row_in_all_pictures() {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Ann".into(),
            colour: None,
        };
        let mut e = Editor::in_memory(person);
        let tracks = [(); 4].map(|()| e.add_track(TrackKind::Audio, "", None).unwrap());
        let picture = |e: &Editor| Picture::of(e.project(), None);
        let all = picture(&e);
        e.delete_tracks(&[tracks[1]]).unwrap();
        let without = picture(&e);
        let more = e.add_track(TrackKind::Audio, "", Some(tracks[0])).unwrap();
        let other = picture(&e);

        assert_eq!(rows_of([&all, &without].into_iter()), tracks);
        assert_eq!(
            rows_of([&without].into_iter()),
            [0, 2, 3].map(|i| tracks[i])
        );
        let [a, b, c, d] = tracks;
        assert_eq!(rows_of([&all, &other].into_iter()), [a, more, b, c, d]);
    }
}
