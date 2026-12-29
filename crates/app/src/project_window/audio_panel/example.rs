//! An invented song with a file in every state, for tests and pictures.

use moss_project_model::{
    Bpm, Clock, EditError, Editor, NewRecording, NewTake, NewTakes, Person, PersonId, Stroke,
    TICKS_PER_WHOLE as BAR, TrackKind,
};
use moss_project_session::FileState;

use super::*;

const NOW: u64 = 1_798_104_480_000;
const HOUR: u64 = 3_600_000;
const BAR_FRAMES: u64 = 96_000;

struct Take {
    who: u64,
    hours_ago: u64,
    track: usize,
    name: &'static str,
    bars: u64,
    /// The bar of its region. `None` if that is deleted again.
    at: Option<i64>,
}

const fn take(
    who: u64,
    hours_ago: u64,
    track: usize,
    name: &'static str,
    bars: u64,
    at: Option<i64>,
) -> Take {
    Take {
        who,
        hours_ago,
        track,
        name,
        bars,
        at,
    }
}

const TRACKS: [&str; 5] = ["Drums", "Guitar", "Lead Vocal", "Harmony", "Noise"];
const PEOPLE: [&str; 3] = ["Anna", "Mei", "Jonas"];
const TAKES: [Take; 13] = [
    take(2, 420, 0, "Drums Verse.wav", 8, Some(2)),
    take(2, 410, 0, "Drums Chorus.wav", 8, Some(10)),
    take(2, 300, 1, "Guitar Verse", 6, Some(4)),
    take(2, 290, 1, "Guitar Chorus", 8, Some(10)),
    take(2, 133, 4, "Vinyl Crackle.aif", 14, Some(0)),
    take(1, 61, 2, "Lead Vocal Verse", 8, Some(2)),
    take(0, 39, 3, "Harmony Verse", 4, Some(7)),
    take(0, 38, 3, "Harmony Chorus", 8, Some(12)),
    take(0, 37, 3, "Harmony Chorus Low", 8, None),
    take(2, 30, 1, "Guitar Idea", 9, None),
    take(1, 11, 2, "Vocal Idea", 7, None),
    take(1, 2, 2, "Lead Vocal Ad-lib", 10, None),
    take(0, 1, 3, "Harmony Chorus High", 8, None),
];

fn person(index: u64) -> Person {
    Person {
        id: PersonId::from_raw(u128::from(index) + 1),
        name: PEOPLE[index as usize].into(),
        colour: Some([0x3d6fb5, 0xb5476f, 0x2f8f73][index as usize]),
    }
}

/// Edits of one person at one time, in the order of the time.
struct Song {
    changes: Vec<(u64, moss_project_model::Change)>,
}

impl Song {
    fn editor(&self, who: u64, ms: u64) -> Result<Editor, EditError> {
        let session = self.changes.len() as u64 + 1;
        let mut e = Editor::with_session(person(who), session, Clock::fixed(ms));
        e.receive(self.changes.iter().cloned())?;
        Ok(e)
    }

    fn by<R>(
        &mut self,
        who: u64,
        ms: u64,
        edit: impl FnOnce(&mut Editor) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let mut e = self.editor(who, ms)?;
        let result = edit(&mut e)?;
        for change in e.take_outgoing() {
            self.changes.push((self.changes.len() as u64 + 1, change));
        }
        Ok(result)
    }
}

/// Five passes of a cycle in one file. The comp plays two of them.
fn record_passes(e: &mut Editor, track: TrackId) -> Result<(), EditError> {
    let passes = NewTakes {
        file: FileHash([99; 32]),
        frames: 40 * BAR_FRAMES,
        bpm: Bpm::default(),
        takes: (0..5)
            .map(|i| NewTake {
                start: 10 * BAR,
                end: 18 * BAR,
                frame: (i * 8 * BAR_FRAMES) as f64,
            })
            .collect(),
    };
    let clip = e.record_takes(track, &passes, "Lead Vocal Chorus")?[0];
    let folder = e.project().clip(clip).and_then(|c| e.project().takes_of(c));
    let takes: Vec<_> = folder
        .into_iter()
        .flat_map(|f| &f.takes)
        .map(|t| t.id)
        .collect();
    let stroke = |start, end, take: usize| Stroke {
        start: start * BAR,
        end: end * BAR,
        take: Some(takes[take]),
    };
    e.comp(clip, &[stroke(0, 4, 1), stroke(4, 8, 3)])?;
    Ok(())
}

/// With the regions that are to be deleted, after their waveforms have been invented.
pub(crate) fn song() -> Result<(Editor, Vec<ClipId>), EditError> {
    let mut song = Song { changes: vec![] };
    let ago = |hours: u64| NOW - hours * HOUR;
    let tracks = song.by(0, ago(500), |e| {
        TRACKS
            .iter()
            .map(|name| e.add_track(TrackKind::Audio, name, None))
            .collect::<Result<Vec<_>, _>>()
    })?;
    let mut unused = vec![];
    for (i, t) in TAKES.iter().enumerate() {
        if t.name == "Harmony Verse" {
            song.by(1, ago(60), |e| record_passes(e, tracks[2]))?;
        }
        let recording = NewRecording {
            file: FileHash([i as u8 + 1; 32]),
            frames: t.bars * BAR_FRAMES,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        let start = t.at.unwrap_or(40) * BAR;
        let id = song.by(t.who, ago(t.hours_ago), |e| {
            let id = e.add_recording(tracks[t.track], recording, start, start, t.name)?;
            if t.name.contains('.') {
                e.name_recording_file(id, t.name)?;
            }
            Ok(id)
        })?;
        if t.at.is_none() {
            unused.push(id);
        }
    }
    Ok((song.editor(0, NOW)?, unused))
}

/// What a Moss says that reads no audio files yet.
const CANNOT_READ: &str = "Audio files can't be read on Linux yet.";

pub(crate) fn invent_states(w: &mut Workspace) {
    let files = w.session().editor().audio_files();
    let states = [
        ("Vocal Idea", FileState::Downloading(0.62), false),
        ("Guitar Idea", FileState::Missing, true),
        ("Vinyl Crackle.aif", FileState::Missing, false),
        ("Harmony Chorus Low", FileState::Damaged, false),
        (
            "Lead Vocal Ad-lib",
            FileState::Unsupported(CANNOT_READ),
            false,
        ),
    ];
    for (name, state, with_others) in states {
        if let Some(file) = files.iter().find(|f| f.name == name) {
            w.example_files.insert(file.file, (state, with_others));
        }
    }
}

#[cfg(feature = "capture")]
struct Side(Entity<AudioPanel>);

#[cfg(feature = "capture")]
impl gpui::Render for Side {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div()
            .size_full()
            .bg(crate::widgets::theme::panel())
            .child(self.0.clone())
    }
}

#[cfg(feature = "capture")]
pub(crate) fn capture(show: &str, args: &crate::args::Args) -> Result<(), String> {
    use crate::offline_session::TempProfile;
    use gpui::{HeadlessAppContext, px, size};

    let Some((path, _)) = args.capture.as_ref().filter(|_| args.mute) else {
        return Err("Use --mute --capture PATH 0.".into());
    };
    let height = if show == "audio-small" { 440. } else { 802. };
    let (mut editor, unused) = song().map_err(|e| e.to_string())?;
    if show == "audio-small" {
        let long = "Second backing vocal with the old microphone in the kitchen";
        let clips: Vec<_> = editor.project().clips().map(|c| c.id).collect();
        let tracks: Vec<_> = editor
            .project()
            .tracks_in_order()
            .iter()
            .map(|t| t.id)
            .collect();
        (|| {
            editor.rename_clips(&clips, long)?;
            tracks
                .iter()
                .try_for_each(|&id| editor.rename_track(id, long))
        })()
        .map_err(|e: EditError| e.to_string())?;
    }
    let profile = TempProfile::new()?;
    let mut w = Workspace::demo(profile.session(editor)?);
    w.session_mut()
        .edit(|e| e.delete_clips(&unused))
        .map_err(|e| e.to_string())?;
    invent_states(&mut w);
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let handle = cx
        .open_window(size(px(360.), px(height)), |window, cx| {
            let document = cx.new(|_| w);
            let panel = cx.new(|cx| {
                let mut panel = AudioPanel::new(document, window, cx);
                panel.sync(None, cx);
                let chorus = panel
                    .rows
                    .iter()
                    .find(|r| r.audio.regions.len() == 1 && r.audio.frames == 40 * BAR_FRAMES);
                panel.select(chorus.map(|r| r.audio.file), cx);
                panel.unused = show == "audio-unused";
                panel.filter(cx);
                if panel.unused {
                    // One that is still on its way.
                    panel.choose(2, cx);
                }
                if matches!(show, "audio-open" | "audio-small") {
                    panel.fold(true, cx);
                }
                panel
            });
            cx.new(|_| Side(panel))
        })
        .map_err(|e| e.to_string())?;
    cx.run_until_parked();
    cx.capture_screenshot(handle.into())
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
}
