//! What a song looks like from afar: its tracks, regions and notes, and what there is to know
//! about it. It is read without opening the song.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{
    App, Bounds, Corners, Hsla, IntoElement, Pixels, SharedString, Styled, Window, canvas, fill,
    point, px, size,
};
use moss_media_files::Peaks;
use moss_project_model::{
    Bars, Bpm, FileHash, KeySignature, Note, PersonId, Project, ProjectFolder, SAMPLE_RATE,
    TempoMap, Ticks, Track, TrackId, TrackKind,
};
use moss_project_session::SessionError;
use moss_ui_kit::words;

use crate::musical_time::bpm_text;
use crate::project_window::layout::SavedWindow;
use crate::project_window::people_panel::PersonData;
use crate::project_window::workspace::person_colour;
use crate::timeline::paint::colors;
use crate::timeline::regions::sample_columns;
use crate::widgets::editor_paint::at_least_a_pixel;
use crate::widgets::theme::TrackColors;

/// Changes with the song. Nothing if it cannot be read.
pub(crate) type Stamp = Option<(u64, SystemTime)>;

pub(crate) fn stamp(song: &Path) -> Stamp {
    let log = song.join("changes.log").metadata().ok()?;
    Some((log.len(), log.modified().ok()?))
}

pub(crate) const MOST_LANES: usize = 32;
/// Regions behind these notes stay plain.
const MOST_NOTES: usize = 8_000;
/// The width is that of the song, but never of fewer bars.
pub(crate) const LEAST_BARS: i64 = 8;
/// Of a small picture.
pub(crate) const CORNER: f32 = 4.;
/// Over the width of a song. In a window of the usual size, there are two for each point.
const COLUMNS: usize = 1_300;

/// The lowest and the highest sample in each column, and `None` where there is nothing to draw.
pub(crate) type Wave = Arc<[Option<(f32, f32)>]>;

pub(crate) struct Picture {
    /// The slowest and the fastest.
    pub tempo: (Bpm, Bpm),
    /// `None` if nobody has chosen one.
    pub key: Option<KeySignature>,
    pub seconds: f64,
    /// Until the end of the last region.
    pub bar_count: i64,
    pub width: Ticks,
    pub bars: Bars,
    pub times: TempoMap,
    pub lanes: Vec<Lane>,
    /// Also those that have no lane, because there are too many.
    pub tracks: usize,
    /// The one who uses this Mac, if the folder says so.
    pub me: Option<PersonId>,
    /// All the others.
    pub people: Vec<PersonData>,
    /// Where it opens, unless that is behind the end.
    pub playhead: Option<Ticks>,
    pub is_damaged: bool,
}

pub(crate) struct Lane {
    pub track: TrackId,
    pub kind: TrackKind,
    pub color: Hsla,
    /// What lies on top comes last.
    pub regions: Vec<Region>,
}

/// From and to are parts of the width of the song.
pub(crate) struct Region {
    pub from: f32,
    pub to: f32,
    pub colors: TrackColors,
    /// From, to, and the middle as a part of the height of the region.
    pub notes: Vec<[f32; 3]>,
}

impl Picture {
    /// Writes nothing. Of a damaged song it shows what comes before the damage.
    pub fn read(path: &Path) -> Result<Self, SharedString> {
        let glance = ProjectFolder::glance(path);
        let glance = glance.map_err(|error| words::say(&SessionError::from(error).to_string()))?;
        let me = glance.local.as_ref().map(|local| local.person);
        let window = glance.local.and_then(|local| {
            let window = SavedWindow::read(&local.window)?;
            Some(window.with_extra(&local.window_extra))
        });
        let playhead = window.map_or(0, |it| it.playhead_in(&glance.project));
        Ok(Self {
            playhead: (playhead <= glance.project.end()).then_some(playhead),
            is_damaged: glance.is_damaged,
            ..Self::of(&glance.project, me)
        })
    }

    pub fn of(project: &Project, me: Option<PersonId>) -> Self {
        let width = width_of(project);
        let tracks = lane_tracks(project);
        let tempo = project.tempo();
        let changes = tempo
            .changes()
            .take_while(|(tick, _)| *tick < project.end());
        let mut heard = vec![tempo.bpm_at(0.)];
        heard.extend(changes.map(|(_, bpm)| bpm));
        heard.sort_by(|a, b| a.get().total_cmp(&b.get()));
        let others = project.people().filter(|person| Some(person.id) != me);
        let people = others.map(|person| PersonData {
            id: person.id.to_bytes(),
            name: person.name.clone(),
            colour: person_colour(project, person.id, person.colour),
            you: false,
            place: None,
            status: String::new(),
            online: false,
            together: false,
            has_to_take_back: false,
            voice: None,
        });
        Self {
            tempo: (heard[0], heard[heard.len() - 1]),
            key: project.keys().chosen_at(0),
            seconds: tempo.frames_between(0, project.end()) / SAMPLE_RATE,
            bar_count: match project.end() {
                0 => 0,
                end => project.bars().at(end - 1).index + 1,
            },
            width,
            bars: project.bars().clone(),
            times: tempo.clone(),
            lanes: lanes(project, &tracks[..tracks.len().min(MOST_LANES)], width),
            tracks: tracks.len(),
            me,
            people: people.collect(),
            playhead: Some(0),
            is_damaged: false,
        }
    }

    pub fn width_in_seconds(&self) -> f64 {
        self.times.frames_between(0, self.width) / SAMPLE_RATE
    }

    pub fn tempo_text(&self) -> String {
        let (slow, fast) = (bpm_text(self.tempo.0), bpm_text(self.tempo.1));
        match slow == fast {
            true => format!("{slow} BPM"),
            false => format!("{slow}–{fast} BPM"),
        }
    }

    pub fn key_text(&self) -> Option<String> {
        let key = self.key?;
        let tonic = key.tonic();
        Some(match key.is_minor() {
            true => t!("{tonic} minor", tonic),
            false => t!("{tonic} major", tonic),
        })
    }

    pub fn length_text(&self) -> String {
        clock_text(self.seconds.round() as u64)
    }

    pub fn bars_text(&self) -> String {
        t!(self.bar_count, "{n} bar" | "{n} bars")
    }

    pub fn tracks_text(&self) -> String {
        t!(self.tracks, "{n} track" | "{n} tracks")
    }

    /// Only the lanes, in the size of a row of the list.
    pub fn small(self: &Rc<Self>) -> impl IntoElement + use<> {
        let picture = self.clone();
        let paint = move |place: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            // There is no gap below the last lane.
            let height = (place.size.height + px(1.)) / picture.lanes.len() as f32;
            let gap = px(1.).min(height / 2.);
            let least = px(least(window));
            let round = |is_outside| match is_outside {
                true => px(CORNER).min((height - gap) / 2.),
                false => px(0.55),
            };
            for (i, lane) in picture.lanes.iter().enumerate() {
                let top = place.top() + height * i as f32;
                let (is_first, is_last) = (i == 0, i + 1 == picture.lanes.len());
                for region in &lane.regions {
                    let left = place.left() + place.size.width * region.from;
                    let right = place.left() + place.size.width * region.to;
                    let gap_behind = if region.to < 1. { px(1.) } else { px(0.) };
                    let width = (right - left - gap_behind).max(least);
                    let height = (height - gap).max(least);
                    let bar = Bounds::new(point(left, top), size(width, height));
                    // What is around them does not clip to its own round corners.
                    let (begins, ends) = (region.from <= 0., region.to >= 1.);
                    window.paint_quad(fill(bar, region.colors.wave).corner_radii(Corners {
                        top_left: round(is_first && begins),
                        top_right: round(is_first && ends),
                        bottom_left: round(is_last && begins),
                        bottom_right: round(is_last && ends),
                    }));
                }
            }
        };
        canvas(|_, _, _| (), paint).size_full()
    }
}

/// Minutes and seconds, and hours if there are any.
pub(crate) fn clock_text(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

/// Where the parts of a song lie beside each other.
pub(crate) struct Scale<'a> {
    left: Pixels,
    width: Pixels,
    /// If the tempo changes, but a second is to be as wide everywhere.
    times: Option<&'a Picture>,
}

impl<'a> Scale<'a> {
    /// A bar is as wide everywhere, whatever its tempo is.
    pub fn of_bars(left: Pixels, width: Pixels) -> Self {
        let times = None;
        Self { left, width, times }
    }

    pub fn of_seconds(picture: &'a Picture, left: Pixels, second: Pixels) -> Self {
        Self {
            left,
            width: second * picture.width_in_seconds() as f32,
            times: picture.times.constant().is_none().then_some(picture),
        }
    }

    fn x(&self, part: f32) -> Pixels {
        let part = match self.times {
            None => part,
            Some(it) => {
                let frames = it.times.frames_at(f64::from(part) * it.width as f64);
                (frames / it.times.frames_at(it.width as f64)) as f32
            }
        };
        self.left + self.width * part
    }

    fn part(&self, x: Pixels) -> f32 {
        let part = (x - self.left) / self.width;
        match self.times {
            None => part,
            Some(it) => {
                let frames = f64::from(part) * it.times.frames_at(it.width as f64);
                (it.times.tick_at(frames) / it.width as f64) as f32
            }
        }
    }
}

/// Edges go to whole pixels, so what is thinner than one can lie between two and is not drawn.
fn least(window: &Window) -> f32 {
    (1. / window.scale_factor()).max(0.5)
}

/// The regions with their notes and waves, with `gap` below and behind each.
pub(crate) fn paint_regions(
    lane: &Lane,
    wave: Option<&Wave>,
    (top, height): (Pixels, f32),
    gap: f32,
    scale: &Scale,
    window: &mut Window,
) {
    let least = least(window);
    let height = (height - gap).max(least);
    let strip = (height / 4.).min(3.).max(least);
    let room = height - strip - 1.;
    let thickness = (room * 0.11).max(least).min(2.);
    for region in &lane.regions {
        let from = scale.x(region.from);
        let to = (scale.x(region.to) - px(gap)).max(from + px(least));
        let body = Bounds::new(point(from, top), size(to - from, px(height)));
        let round = |radius: f32| px(radius).min(body.size.width / 2.);
        window.paint_quad(fill(body, region.colors.body).corner_radii(round(2.)));
        let title = Bounds::new(body.origin, size(body.size.width, px(strip)));
        window.paint_quad(fill(title, region.colors.title).corner_radii(round(1.)));
        for [start, end, middle] in &region.notes {
            let start = scale.x(*start).max(from + px(0.5));
            let end = (scale.x(*end) - px(0.5)).min(to - px(0.5));
            let note = Bounds::new(
                point(start, top + px(strip + 0.5 + (room - thickness) * middle)),
                size((end - start).max(px(least)), px(thickness)),
            );
            window.paint_quad(fill(note, region.colors.wave).corner_radii(px(0.45)));
        }
        if let Some(wave) = wave {
            let place = Bounds::from_corners(
                point(from, top + px(strip + 0.5)),
                point(to, top + px(height - 0.5)),
            );
            paint_wave(wave, scale, place, region.colors.wave, window);
        }
    }
}

/// The part of `wave` in `place`.
fn paint_wave(wave: &Wave, scale: &Scale, place: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let pixel = px(1. / window.scale_factor());
    let column = |x: Pixels| (scale.part(x) * COLUMNS as f32).max(0.) as usize;
    let (middle, half) = (place.center().y, place.size.height / 2.);
    let mut x = window.pixel_snap(place.left());
    while x < place.right() {
        let last = column(x + pixel).clamp(1, wave.len());
        let columns = &wave[column(x).min(last - 1)..last];
        if let Some((low, high)) = extremes(columns.iter().flatten().copied()) {
            let (top, bottom) = (middle - half * high, middle - half * low);
            let height = (bottom - top).max(pixel);
            let bar = Bounds::new(point(x, top), size(pixel, height));
            // Silence between two pixels could still be lost.
            window.paint_quad(fill(at_least_a_pixel(window, bar), color));
        }
        x += pixel;
    }
}

pub(crate) fn width_of(project: &Project) -> Ticks {
    project.end().max(project.bars().get(LEAST_BARS).start)
}

/// The first ones have a lane each.
pub(crate) fn lane_tracks(project: &Project) -> Vec<&Track> {
    let mut tracks = project.tracks_in_order();
    tracks.retain(|track| track.kind.has_clips());
    tracks
}

fn lanes(project: &Project, tracks: &[&Track], width: Ticks) -> Vec<Lane> {
    let lanes = tracks.iter().map(|track| Lane {
        track: track.id,
        kind: track.kind,
        color: colors(track.created, track.colour, track.muted).wave,
        regions: Vec::new(),
    });
    let mut lanes: Vec<_> = lanes.collect();
    let places: HashMap<_, _> = tracks.iter().zip(0..).map(|(t, i)| (t.id, i)).collect();
    let mut clips: Vec<_> = project.clips().collect();
    clips.sort_by_key(|clip| clip.height());
    let mut small = HashMap::new();
    let mut note_count = 0;
    for clip in clips {
        let Some(&lane) = places.get(&clip.track) else {
            continue;
        };
        let (track, regions) = (tracks[lane], &mut lanes[lane].regions);
        let colour = clip.colour.or(track.colour);
        let colors = colors(track.created, colour, clip.muted || track.muted);
        let notes = project.notes(clip.source);
        for (start, end) in clip.passes() {
            if let Some(thousandth) = thousandth(start, end, width) {
                let first = *small.entry((lane, thousandth)).or_insert(regions.len());
                if let Some(first) = regions.get_mut(first) {
                    first.to = first.to.max(part(end, width));
                    continue;
                }
            }
            let mut region = Region {
                from: part(start, width),
                to: part(end, width),
                colors,
                notes: Vec::new(),
            };
            if note_count < MOST_NOTES {
                region.notes = small_notes(
                    &notes,
                    start - clip.source_start,
                    (start, end),
                    width,
                    MOST_NOTES - note_count,
                );
                note_count += region.notes.len();
            }
            regions.push(region);
        }
    }
    lanes
}

fn part(tick: Ticks, width: Ticks) -> f32 {
    (tick as f64 / width as f64) as f32
}

/// Where this begins, if it is shorter than a thousandth of the song. Then all that begins
/// there becomes one, which nobody can see.
fn thousandth(start: Ticks, end: Ticks, width: Ticks) -> Option<Ticks> {
    ((end - start) * 1_000 < width).then(|| start * 1_000 / width)
}

/// Those that sound from `start` to `end`.
fn small_notes(
    notes: &[Note],
    offset: Ticks,
    (start, end): (Ticks, Ticks),
    width: Ticks,
    limit: usize,
) -> Vec<[f32; 3]> {
    let keys = notes.iter().map(|note| note.key);
    let (Some(low), Some(high)) = (keys.clone().min(), keys.max()) else {
        return Vec::new();
    };
    let rows = f32::from(high - low + 1);
    let mut small = HashSet::new();
    let notes = notes.iter().filter_map(|note| {
        let from = (note.start + offset).max(start);
        let to = (note.end() + offset).min(end);
        let is_new = |thousandth| small.insert((note.key, thousandth));
        if from >= to || !thousandth(from, to, width).is_none_or(is_new) {
            return None;
        }
        let middle = (f32::from(high - note.key) + 0.5) / rows;
        Some([part(from, width), part(to, width), middle])
    });
    notes.take(limit).collect()
}

/// `None` behind the last lane.
pub(crate) fn wave_of(
    project: &Project,
    lane: usize,
    mut peaks: impl FnMut(FileHash) -> Option<Arc<Peaks>>,
) -> Option<Wave> {
    let width = width_of(project);
    let track = lane_tracks(project).get(lane)?.id;
    let mut clips: Vec<_> = project.clips_on(track).collect();
    // As in the picture, what lies on top comes last.
    clips.sort_by_key(|clip| clip.height());
    let mut wave = vec![None; COLUMNS];
    let all = COLUMNS as i64;
    for clip in clips {
        let count = (clip.length * all / width + 1) as usize;
        let columns = (project.recording(clip.source))
            .and_then(|_| sample_columns(project, clip, count, &mut peaks));
        for (start, end) in clip.passes() {
            // Also those that it only touches. The body of the region covers no more than its own.
            for column in start * all / width..(end * all / width + 1).min(all) {
                let place = |column: i64| {
                    let tick = (column * width / all).clamp(start, end) - start;
                    tick as f64 / clip.length as f64 * count as f64
                };
                let first = (place(column) as usize).min(count - 1);
                let last = (place(column + 1).ceil() as usize).clamp(first + 1, count);
                let columns = columns.iter().flat_map(|it| &it[first..last]);
                wave[column as usize] = extremes(columns.copied());
            }
        }
    }
    Some(wave.into())
}

pub(crate) fn extremes(columns: impl Iterator<Item = (f32, f32)>) -> Option<(f32, f32)> {
    columns.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use gpui::VisualContext as _;
    use moss_project_model::{
        EditError, Editor, Loop, NewNote, NewRecording, StackKind, TICKS_PER_QUARTER,
        TICKS_PER_WHOLE as BAR, TrackId,
    };

    const SECOND: usize = SAMPLE_RATE as usize;

    fn midi_track(e: &mut Editor, name: &str) -> Result<TrackId, EditError> {
        e.add_track(TrackKind::Instrument, name, None)
    }

    #[test]
    fn every_pass_of_a_loop_is_drawn_with_its_notes() {
        let mut rig = Rig::new("Loop");
        rig.edit(|e| {
            let track = midi_track(e, "Bass")?;
            let clip = e.add_midi_clip(track, 0, 4 * BAR, "")?;
            let source = e.project().clip(clip).unwrap().source;
            let note = |bar, key| NewNote {
                start: bar * BAR,
                length: BAR,
                key,
                velocity: 100,
                hold: Default::default(),
            };
            e.add_notes(source, &[note(0, 40), note(3, 43)])?;
            e.loop_clips(&[clip], Loop::Until(64 * BAR))
        })
        .unwrap();
        rig.close();

        let picture = Picture::read(&rig.song()).unwrap();
        assert_eq!(picture.width, 64 * BAR);
        assert_eq!(picture.lanes.len(), 1);
        let regions = &picture.lanes[0].regions;
        assert_eq!(regions.len(), 16);
        for (i, region) in regions.iter().enumerate() {
            let start = i as f32 / 16.;
            assert_eq!([region.from, region.to], [start, start + 1. / 16.]);
            let bar = 1. / 64.;
            // The lowest note lies in the lowest of four rows.
            assert_eq!(
                region.notes,
                [
                    [start, start + bar, 0.875],
                    [start + 3. * bar, start + 4. * bar, 0.125]
                ]
            );
        }
    }

    #[test]
    fn only_tracks_with_regions_are_lanes() {
        let mut rig = Rig::new("Lanes");
        rig.edit(|e| {
            let drums = midi_track(e, "Drums")?;
            let bass = midi_track(e, "Bass")?;
            let voice = e.add_track(TrackKind::Audio, "Voice", None)?;
            e.create_track_stack(&[drums], StackKind::Folder, "Folder")?;
            e.create_track_stack(&[bass, voice], StackKind::Summing, "Sum")?;
            let echo = e.add_track(TrackKind::Bus, "Echo", None)?;
            e.show_in_tracks(&[echo, TrackId::OUTPUT], true)
        })
        .unwrap();
        assert_eq!(rig.project().tracks_in_order().len(), 7);
        rig.close();

        let picture = Picture::read(&rig.song()).unwrap();
        let kinds: Vec<_> = picture.lanes.iter().map(|lane| lane.kind).collect();
        use TrackKind::{Audio, Instrument};
        assert_eq!(kinds, [Instrument, Instrument, Audio]);
        assert_eq!(picture.tracks, 3);
        // Nothing divides by the length of an empty song.
        assert_eq!(picture.width, LEAST_BARS * BAR);
        assert_eq!(picture.seconds, 0.);
    }

    #[test]
    fn a_large_song_stays_within_the_limits() {
        let mut rig = Rig::new("Large");
        rig.edit(|e| {
            let notes: Vec<_> = (0..8)
                .map(|i| NewNote {
                    start: i * BAR / 16,
                    length: BAR / 16,
                    key: 60 + i as u8,
                    velocity: 100,
                    hold: Default::default(),
                })
                .collect();
            let hits = midi_track(e, "Hits")?;
            for i in 0..1_500 {
                e.add_midi_clip(hits, i * BAR / 16, BAR / 16, "")?;
            }
            for track in 1..40 {
                let track = midi_track(e, &format!("Track {track}"))?;
                for i in 0..39 {
                    let clip = e.add_midi_clip(track, 2 * i * BAR, BAR, "")?;
                    let source = e.project().clip(clip).unwrap().source;
                    e.add_notes(source, &notes)?;
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(rig.project().clips().len(), 3_021);
        rig.close();

        let picture = Picture::read(&rig.song()).unwrap();
        assert_eq!((picture.lanes.len(), picture.tracks), (32, 40));
        // Each is shorter than a thousandth of the song. Together they still have no gap.
        let hits = &picture.lanes[0].regions;
        assert!((900..=1_000).contains(&hits.len()), "{}", hits.len());
        assert!(hits.windows(2).all(|two| two[1].from - two[0].to < 1e-6));
        assert_eq!(hits.last().unwrap().to, 1.);
        let others = &picture.lanes[1..];
        assert!(others.iter().all(|lane| lane.regions.len() == 39));
        let regions = || others.iter().flat_map(|lane| &lane.regions);
        assert_eq!(regions().map(|it| it.notes.len()).sum::<usize>(), 8_000);
        assert!(regions().any(|it| it.notes.is_empty()));
    }

    #[test]
    fn one_region_cannot_use_more_than_the_remaining_notes() {
        let mut rig = Rig::new("Dense");
        rig.edit(|e| {
            let track = midi_track(e, "Keys")?;
            for (bar, count) in [(0, 1), (1, MOST_NOTES), (2, 1)] {
                let clip = e.add_midi_clip(track, bar * BAR, BAR, "")?;
                let source = e.project().clip(clip).unwrap().source;
                let notes: Vec<_> = (0..count)
                    .map(|i| NewNote {
                        start: (i / 128) as Ticks * BAR / 100,
                        length: BAR / 32,
                        key: (i % 128) as u8,
                        velocity: 100,
                        hold: Default::default(),
                    })
                    .collect();
                e.add_notes(source, &notes)?;
            }
            Ok(())
        })
        .unwrap();
        let picture = Picture::of(rig.project(), None);
        let counts: Vec<_> = picture.lanes[0]
            .regions
            .iter()
            .map(|region| region.notes.len())
            .collect();
        assert_eq!(counts, [1, MOST_NOTES - 1, 0]);
    }

    #[test]
    fn what_comes_after_the_end_of_a_short_song_is_not_shown() {
        let mut rig = Rig::new("Short");
        let slow = Bpm::new(90.).unwrap();
        rig.edit(|e| {
            let track = midi_track(e, "Keys")?;
            e.add_midi_clip(track, 0, 2 * BAR, "")?;
            e.set_bpm(slow)?;
            // Behind the end, but still in the eight bars that are drawn.
            e.add_tempo_point(3 * BAR, Bpm::new(180.))
        })
        .unwrap();
        let window = SavedWindow {
            playhead: 4 * BAR,
            ..SavedWindow::default()
        };
        rig.set_window_state_with_extra(window.write(), window.write_extra())
            .unwrap();
        rig.close();
        let picture = Picture::read(&rig.song()).unwrap();
        assert_eq!(picture.tempo, (slow, slow));
        assert_eq!(picture.playhead, None);
    }

    #[test]
    fn it_says_what_there_is_to_know_about_a_song() {
        let mut rig = Rig::new("Anna");
        let slow = Bpm::new(90.).unwrap();
        let fast = Bpm::new(180.).unwrap();
        rig.edit(|e| {
            let track = midi_track(e, "Keys")?;
            e.add_midi_clip(track, 0, 2 * BAR, "")?;
            e.set_bpm(slow)?;
            e.add_tempo_point(BAR, Some(fast))?;
            // Nobody hears this one.
            e.add_tempo_point(100 * BAR, Bpm::new(200.))
        })
        .unwrap();
        rig.close();
        let picture = Picture::read(&rig.song()).unwrap();
        assert_eq!(picture.tempo, (slow, fast));
        assert_eq!(picture.key, None);
        let quarters = (BAR / TICKS_PER_QUARTER) as f64;
        let seconds = quarters * 60. / 90. + quarters * 60. / 180.;
        assert!((picture.seconds - seconds).abs() < 1e-3);
        assert!(picture.people.is_empty() && !picture.is_damaged);
        assert_eq!(picture.playhead, Some(0));

        rig.open();
        let window = SavedWindow {
            playhead: BAR,
            ..SavedWindow::default()
        };
        rig.set_window_state_with_extra(window.write(), window.write_extra())
            .unwrap();
        let key = KeySignature::new(-3, true);
        rig.edit(|e| e.set_key(0, key, false)).unwrap();
        rig.close();
        let picture = Picture::read(&rig.song()).unwrap();
        assert_eq!((picture.key, picture.playhead), (key, Some(BAR)));

        // As if somebody else had sent this folder, and lost its end.
        std::fs::remove_file(rig.song().join("local")).unwrap();
        let log = rig.song().join("changes.log");
        let mut bytes = std::fs::read(&log).unwrap();
        bytes.extend([200, 0, 0, 0, 1, 2, 3]);
        std::fs::write(&log, bytes).unwrap();
        let picture = Picture::read(&rig.song()).unwrap();
        assert!(picture.is_damaged);
        assert_eq!(picture.lanes[0].regions.len(), 1);
        let names: Vec<_> = picture.people.iter().map(|it| &it.name).collect();
        assert_eq!(names, ["Anna"]);

        std::fs::remove_file(&log).unwrap();
        let reason = Picture::read(&rig.song()).err().unwrap();
        assert!(
            reason.ends_with('.') && reason.contains("“Song”"),
            "{reason}"
        );
    }

    /// Two bars, the first one quiet and the second one loud, and then the same once more.
    #[test]
    fn a_region_looks_like_its_sound_in_every_pass() {
        let mut rig = Rig::new("Wave");
        rig.edit(|e| {
            e.set_bpm(Bpm::new(120.).unwrap())?;
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let sound = NewRecording {
                file: FileHash([1; 32]),
                frames: 4 * SECOND as u64,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            let clip = e.add_recording(track, sound, 0, 0, "")?;
            e.loop_clips(&[clip], Loop::Until(4 * BAR))
        })
        .unwrap();
        let mut peaks = Peaks::new();
        for level in [0.25, 0.75] {
            peaks.append(&vec![level; 2 * SECOND]).unwrap();
        }
        let peaks = Arc::new(peaks);
        let project = rig.project();
        let wave = wave_of(project, 0, |_| Some(peaks.clone())).unwrap();
        // Eight bars are shown.
        let at = |bar: f64| wave[(bar / 8. * COLUMNS as f64) as usize];
        let percent = |bar| at(bar).map(|(_, high)| (high * 100.).round());
        let bars = [0.5, 1.5, 2.5, 3.5, 4.5].map(percent);
        assert_eq!(bars, [Some(25.), Some(75.), Some(25.), Some(75.), None]);
        assert!(wave_of(project, 1, |_| None).is_none());

        let silent = wave_of(project, 0, |_| None).unwrap();
        assert!(
            silent.iter().all(Option::is_none),
            "not here, so nothing is drawn"
        );
    }

    /// A display without Retina has one pixel for each point.
    #[gpui::test]
    fn thin_regions_and_notes_are_there_on_every_display(cx: &mut gpui::TestAppContext) {
        let mut rig = Rig::new("Thin");
        rig.edit(|e| {
            for i in 0..24 {
                let track = midi_track(e, &format!("Track {i}"))?;
                let clip = e.add_midi_clip(track, 0, 4 * BAR, "")?;
                let source = e.project().clip(clip).unwrap().source;
                let note = |step: i64| NewNote {
                    start: step * BAR / 16,
                    length: BAR / 64,
                    key: 40 + step as u8 % 12,
                    velocity: 100,
                    hold: Default::default(),
                };
                e.add_notes(source, &(0..64).map(note).collect::<Vec<_>>())?;
            }
            Ok(())
        })
        .unwrap();
        rig.close();
        let picture = Rc::new(Picture::read(&rig.song()).unwrap());
        assert!(
            picture
                .lanes
                .iter()
                .all(|lane| lane.regions[0].notes.len() == 64)
        );

        struct Pictures(Rc<Picture>);
        impl gpui::Render for Pictures {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                use gpui::ParentElement;
                let picture = self.0.clone();
                let paint = move |place: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                    let scale = Scale::of_bars(place.left(), px(120.));
                    for (i, lane) in picture.lanes.iter().enumerate() {
                        let top = place.top() + px(i as f32 * 4.7);
                        paint_regions(lane, None, (top, 4.7), 1., &scale, window);
                    }
                };
                gpui::div()
                    .child(canvas(|_, _, _| (), paint).w(px(120.)).h(px(120.)))
                    .child(gpui::div().w(px(64.)).h(px(20.)).child(self.0.small()))
            }
        }
        // GPUI draws a body in five parts, so count only what is thin.
        let colors = picture.lanes.iter().map(|lane| lane.regions[0].colors);
        let thin: Vec<_> = colors.flat_map(|it| [it.title, it.wave]).collect();
        // A title and the notes of each lane, and one bar in the row of the list.
        let wanted = 24 * (1 + 64) + 24;
        let (_, cx) = cx.add_window_view(|_, _| Pictures(picture));
        for scale in [1., 1.25, 1.5, 2.] {
            let window = cx.window_handle();
            cx.simulate_window_scale_factor_change(window, scale);
            cx.run_until_parked();
            let quads = cx.update(|window, _| window.painted_quads());
            let there = quads.iter().filter(|quad| {
                let is_thin = (quad.background.as_solid()).is_some_and(|it| thin.contains(&it));
                is_thin && quad.bounds.size.width.0 >= 1. && quad.bounds.size.height.0 >= 1.
            });
            assert_eq!(there.count(), wanted, "at {scale}");
        }
    }

    #[gpui::test]
    fn silence_is_a_line_on_every_display(cx: &mut gpui::TestAppContext) {
        struct Silence;
        impl gpui::Render for Silence {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let paint = |place: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                    let wave: Wave = vec![Some((0., 0.)); COLUMNS].into();
                    // One column, whose middle is on a pixel or just between two.
                    let pixel = px(1. / window.scale_factor());
                    let scale = Scale::of_bars(place.left(), px(120.));
                    for i in 0..2_000 {
                        let origin = place.origin + point(px(0.), pixel * (i as f32 / 2.));
                        let place = Bounds::new(origin, size(pixel, px(20.)));
                        paint_wave(&wave, &scale, place, gpui::white(), window);
                    }
                };
                canvas(|_, _, _| (), paint).w(px(120.)).h(px(1_020.))
            }
        }
        let (_, cx) = cx.add_window_view(|_, _| Silence);
        cx.simulate_resize(size(px(120.), px(1_020.)));
        for scale in [1., 1.25, 1.5, 2.] {
            let window = cx.window_handle();
            cx.simulate_window_scale_factor_change(window, scale);
            cx.run_until_parked();
            let quads = cx.update(|window, _| window.painted_quads());
            let there = quads.iter().filter(|quad| quad.bounds.size.height.0 >= 1.);
            assert_eq!(there.count(), 2_000, "at {scale}");
        }
    }
}
