//! What a song looks like from afar: its tracks, regions and notes. It is read without
//! opening the song.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::{
    App, Bounds, Corners, Hsla, IntoElement, Pixels, SharedString, Styled, Window, canvas, fill,
    point, px, size,
};
use moss_project_model::{
    Bars, Bpm, KeySignature, Note, PersonId, Project, ProjectFolder, SAMPLE_RATE, Ticks, Track,
    TrackKind,
};
use moss_project_session::SessionError;
use moss_ui_kit::words;

use crate::project_window::layout::SavedWindow;
use crate::project_window::people_panel::PersonData;
use crate::project_window::workspace::person_colour;
use crate::timeline::paint::colors;
use crate::widgets::theme::TrackColors;

/// Changes with the song. Nothing if it cannot be read.
pub(super) type Stamp = Option<(u64, SystemTime)>;

pub(super) fn stamp(song: &Path) -> Stamp {
    let log = song.join("changes.log").metadata().ok()?;
    Some((log.len(), log.modified().ok()?))
}

pub(super) const MOST_LANES: usize = 32;
/// Regions behind these notes stay plain.
const MOST_NOTES: usize = 8_000;
/// The width is that of the song, but never of fewer bars.
const LEAST_BARS: i64 = 8;
/// Of a small picture.
pub(super) const CORNER: f32 = 4.;

pub(super) struct Picture {
    /// The slowest and the fastest.
    pub tempo: (Bpm, Bpm),
    /// `None` if nobody has chosen one.
    pub key: Option<KeySignature>,
    pub seconds: f64,
    pub width: Ticks,
    pub bars: Bars,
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

pub(super) struct Lane {
    pub kind: TrackKind,
    pub color: Hsla,
    /// What lies on top comes last.
    pub regions: Vec<Region>,
}

/// From and to are parts of the width of the song.
pub(super) struct Region {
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
            status: String::new(),
            online: false,
            together: false,
            voice: None,
        });
        Self {
            tempo: (heard[0], heard[heard.len() - 1]),
            key: project.keys().chosen_at(0),
            seconds: tempo.frames_between(0, project.end()) / SAMPLE_RATE,
            width,
            bars: project.bars().clone(),
            lanes: lanes(project, &tracks[..tracks.len().min(MOST_LANES)], width),
            tracks: tracks.len(),
            me,
            people: people.collect(),
            playhead: Some(0),
            is_damaged: false,
        }
    }

    /// Only the lanes, in the size of a row of the list.
    pub fn small(self: &Rc<Self>) -> impl IntoElement + use<> {
        let picture = self.clone();
        let paint = move |place: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            // There is no gap below the last lane.
            let height = (place.size.height + px(1.)) / picture.lanes.len() as f32;
            let gap = px(1.).min(height / 2.);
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
                    let width = (right - left - gap_behind).max(px(0.5));
                    let bar = Bounds::new(point(left, top), size(width, height - gap));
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

pub(super) fn width_of(project: &Project) -> Ticks {
    project.end().max(project.bars().get(LEAST_BARS).start)
}

/// The first ones have a lane each.
pub(super) fn lane_tracks(project: &Project) -> Vec<&Track> {
    let mut tracks = project.tracks_in_order();
    tracks.retain(|track| track.kind.has_clips());
    tracks
}

fn lanes(project: &Project, tracks: &[&Track], width: Ticks) -> Vec<Lane> {
    let lanes = tracks.iter().map(|track| Lane {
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
                region.notes = small_notes(&notes, start - clip.source_start, (start, end), width);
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
    notes.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::{
        EditError, Editor, Loop, NewNote, StackKind, TICKS_PER_QUARTER, TICKS_PER_WHOLE as BAR,
        TrackId,
    };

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
}
