//! Songs and servers that nobody has, for the pictures of `--show start` and `--show join`.

use super::*;
use crate::song_picture::wave_of;
use crate::timeline::waveform::synthetic;
use moss_project_model::{
    Bpm, Editor, FileHash, KeySignature, NewNote, NewRecording, Person, PersonId, Project,
    SAMPLE_RATE, TICKS_PER_QUARTER, TICKS_PER_WHOLE, TrackKind,
};
use std::sync::Arc;

struct Song {
    name: &'static str,
    folder: &'static str,
    when: &'static str,
    bpm: f64,
    /// Sharps, or flats below zero, and whether it is minor.
    key: (i8, bool),
    people: &'static [&'static str],
    tracks: Tracks,
}

/// The colour of each track, what it holds, and the first bar and the length of each region.
type Tracks = &'static [(usize, TrackKind, &'static [(f32, f32)])];

const NOTES: TrackKind = TrackKind::Instrument;
const SOUND: TrackKind = TrackKind::Audio;

const SONGS: [Song; 5] = [
    Song {
        name: "Low Tide",
        folder: "~/Music/Moss",
        when: "Dec 23, 2026 · 18:23",
        bpm: 96.,
        key: (-1, true),
        people: &["Anna", "Ben"],
        tracks: &[
            (0, SOUND, &[(2., 8.), (10., 8.), (18., 4.), (22., 8.)]),
            (
                1,
                NOTES,
                &[(2., 4.), (6., 4.), (10., 8.), (18., 4.), (22., 8.)],
            ),
            (
                2,
                NOTES,
                &[(0., 2.), (2., 8.), (10., 8.), (22., 4.), (26., 6.)],
            ),
            (
                3,
                NOTES,
                &[(10., 4.), (14., 4.), (20., 2.), (22., 4.), (26., 4.)],
            ),
            (4, SOUND, &[(4., 6.), (10., 8.), (18., 4.), (22., 8.)]),
            (
                5,
                SOUND,
                &[(2., 4.), (6., 3.6), (10., 8.), (22., 4.), (26., 3.6)],
            ),
            (6, SOUND, &[(7., 2.6), (12., 6.), (23., 3.), (26., 4.)]),
            (
                7,
                NOTES,
                &[(0., 6.), (10., 8.), (18., 4.), (22., 8.), (30., 2.)],
            ),
        ],
    },
    Song {
        name: "Signal Path",
        folder: "~/Music/Moss",
        when: "Dec 22, 2026 · 14:06",
        bpm: 120.,
        key: (3, false),
        people: &[],
        tracks: &[
            (2, NOTES, &[(0., 32.), (32., 32.)]),
            (7, NOTES, &[(8., 48.)]),
            (3, NOTES, &[(16., 24.), (40., 24.)]),
            (0, SOUND, &[(0., 24.), (32., 32.)]),
        ],
    },
    Song {
        name: "Glass Garden",
        folder: "~/Music/Demos",
        when: "Dec 21, 2026 · 21:48",
        bpm: 80.,
        key: (1, false),
        people: &["Mei"],
        tracks: &[
            (1, NOTES, &[(0., 8.), (8., 8.), (24., 16.)]),
            (4, NOTES, &[(4., 4.), (8., 6.), (26., 4.), (32., 4.)]),
            (6, NOTES, &[(2., 12.), (24., 8.), (32., 8.)]),
            (2, SOUND, &[(8., 8.), (28., 8.)]),
            (5, SOUND, &[(4., 8.), (24., 6.), (32., 8.)]),
            (1, SOUND, &[(0., 16.), (24., 16.)]),
        ],
    },
    Song {
        name: "Night Shift",
        folder: "~/Music/Moss",
        when: "Dec 19, 2026 · 09:15",
        bpm: 128.,
        key: (-4, true),
        people: &[],
        tracks: &[
            (
                4,
                SOUND,
                &[
                    (0., 8.),
                    (8., 8.),
                    (16., 8.),
                    (24., 8.),
                    (32., 8.),
                    (40., 8.),
                ],
            ),
            (
                0,
                SOUND,
                &[
                    (2., 4.),
                    (6., 6.),
                    (12., 4.),
                    (16., 8.),
                    (24., 4.),
                    (32., 8.),
                ],
            ),
            (
                3,
                SOUND,
                &[
                    (0., 6.),
                    (6., 4.),
                    (10., 6.),
                    (24., 6.),
                    (30., 6.),
                    (42., 6.),
                ],
            ),
            (
                5,
                SOUND,
                &[
                    (4., 8.),
                    (12., 8.),
                    (20., 4.),
                    (26., 6.),
                    (32., 8.),
                    (40., 4.),
                ],
            ),
            (
                2,
                SOUND,
                &[
                    (0., 4.),
                    (4., 6.),
                    (10., 8.),
                    (18., 6.),
                    (24., 8.),
                    (40., 8.),
                ],
            ),
            (
                1,
                NOTES,
                &[
                    (0., 12.),
                    (12., 4.),
                    (16., 8.),
                    (24., 12.),
                    (36., 4.),
                    (40., 8.),
                ],
            ),
            (
                3,
                NOTES,
                &[
                    (2., 6.),
                    (8., 4.),
                    (12., 8.),
                    (20., 4.),
                    (24., 8.),
                    (36., 8.),
                ],
            ),
            (
                4,
                NOTES,
                &[
                    (4., 4.),
                    (8., 8.),
                    (16., 6.),
                    (24., 4.),
                    (28., 4.),
                    (40., 8.),
                ],
            ),
            (
                5,
                SOUND,
                &[
                    (0., 6.),
                    (8., 6.),
                    (16., 4.),
                    (20., 4.),
                    (24., 6.),
                    (40., 6.),
                ],
            ),
            (
                7,
                SOUND,
                &[
                    (4., 4.),
                    (8., 4.),
                    (12., 8.),
                    (20., 4.),
                    (26., 6.),
                    (40., 4.),
                ],
            ),
            (
                0,
                SOUND,
                &[
                    (0., 8.),
                    (8., 8.),
                    (16., 8.),
                    (24., 8.),
                    (32., 8.),
                    (40., 8.),
                ],
            ),
        ],
    },
    Song {
        name: "Soft Focus",
        folder: "~/Music/Sketches",
        when: "Dec 17, 2026 · 16:32",
        bpm: 72.,
        key: (0, false),
        people: &[],
        tracks: &[
            (3, NOTES, &[(0., 36.)]),
            (5, SOUND, &[(4., 24.)]),
            (4, SOUND, &[(12., 24.)]),
        ],
    },
];

/// Each has a colour of the same number.
const PEOPLE: [&str; 5] = ["Ben", "Mei", "Jonas", "Anna", "Maximilian Reyes de la Cruz"];

fn editor(bpm: f64) -> Editor {
    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Sam".into(),
        colour: None,
    });
    let bpm = Bpm::new(bpm).expect("sample tempo");
    editor.set_bpm(bpm).expect("sample tempo");
    editor
}

fn add_track(editor: &mut Editor, colour: usize, kind: TrackKind, regions: &[(f32, f32)]) {
    let track = editor.add_track(kind, "Track", None);
    let track = track.expect("sample track");
    let file = FileHash([colour as u8; 32]);
    let colour = Some(theme::person(colour));
    (editor.set_track_colour(track, colour)).expect("sample colour");
    let ticks = |bars: f32| (f64::from(bars) * TICKS_PER_WHOLE as f64) as i64;
    for (start, length) in regions {
        let (start, length) = (ticks(*start), ticks(*length));
        if kind == SOUND {
            let samples = editor.project().bpm().samples_per_tick(SAMPLE_RATE);
            let sound = NewRecording {
                file,
                frames: (length as f64 * samples) as u64,
                beat_zero: 0,
                bpm: None,
                follow_tempo: true,
            };
            let region = editor.add_recording(track, sound, start, 0, "");
            region.expect("sample region");
            continue;
        }
        let region = editor.add_midi_clip(track, start, length, "");
        let region = region.expect("sample region");
        let source = editor.project().clip(region).expect("sample region").source;
        let notes = (0..length / TICKS_PER_QUARTER / 2).map(|i| NewNote {
            start: i * TICKS_PER_QUARTER * 2,
            length: TICKS_PER_QUARTER * 5 / 4,
            key: [60, 64, 67, 71, 62, 65, 69, 72][i as usize % 8],
            velocity: 100,
            hold: Default::default(),
        });
        let notes: Vec<_> = notes.collect();
        editor.add_notes(source, &notes).expect("sample notes");
    }
}

fn picture(project: &Project, people: &[&str]) -> Picture {
    let people = people.iter().map(|name| {
        let place = PEOPLE.iter().position(|it| it == name).unwrap_or_default();
        let person = moss_sharing::Person {
            id: [place as u8; 16],
            name: (*name).into(),
            colour: theme::person(place),
            status: vec![],
        };
        PersonData {
            online: *name == "Anna",
            ..online_person(&person)
        }
    });
    Picture {
        people: people.collect(),
        ..Picture::of(project, Some(PersonId::from_raw(1)))
    }
}

fn waves(song: &Path, project: &Project) -> Waves {
    let sound = |file| Some(Arc::new(synthetic(file, 64 * TICKS_PER_WHOLE)));
    Waves {
        song: song.into(),
        lanes: (0..)
            .map_while(|lane| wave_of(project, lane, sound))
            .collect(),
        _alive: Arc::new(()),
        _task: gpui::Task::ready(()),
    }
}

/// `start`, or with the name of what is unusual about the song on the stage.
pub(super) fn window(
    name: &str,
    window: &mut Window,
    cx: &mut Context<StartWindow>,
) -> StartWindow {
    // It only says how large the window is.
    let name = name.trim_end_matches("-narrow");
    let recent = |path: PathBuf, when: &str| Recent {
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        path,
        id: None,
        when: when.into(),
        shared_with: Vec::new(),
        missing: false,
        can_trash: true,
        shared: None,
    };
    let path = |folder: &str, name: &str| Path::new(folder).join(format!("{name}.moss"));
    let mut pictures = HashMap::new();
    let mut stage_waves = None;
    let mut recents = Vec::new();
    for song in &SONGS {
        let mut editor = editor(song.bpm);
        let key = KeySignature::new(song.key.0, song.key.1);
        editor.set_key(0, key, false).expect("sample key");
        for (colour, kind, regions) in song.tracks {
            add_track(&mut editor, *colour, *kind, regions);
        }
        let path = path(song.folder, song.name);
        let picture = Picture {
            playhead: Some(37 * TICKS_PER_WHOLE / 4),
            ..picture(editor.project(), song.people)
        };
        stage_waves.get_or_insert_with(|| waves(&path, editor.project()));
        pictures.insert(path.clone(), Ok(Rc::new(picture)));
        recents.push(recent(path, song.when));
    }
    let templates = ["Band", "Podcast", "Beat"];
    let mut templates: Vec<_> = templates.map(String::from).into();
    let mut folder = "~/Music/Moss";
    if name.contains("many") {
        folder = "~/Documents/Music Projects/Commissions 2026";
        templates.push("Live Recording with Strings and Choir".into());
        templates.extend((1..=6).map(|i| format!("Room {i}")));
        let mut editor = editor(96.);
        for i in 0..40 {
            let start = (i * 5 % 23) as f32;
            let kind = if i % 3 == 0 { SOUND } else { NOTES };
            add_track(&mut editor, i, kind, &[(start, 6.), (start + 9., 14.)]);
        }
        let point = editor.add_tempo_point(TICKS_PER_WHOLE, Bpm::new(180.5));
        point.expect("sample tempo");
        let title = "Rehearsal Recording from the Old Theatre, Second Evening";
        let path = path(folder, title);
        let people = ["Anna", "Ben", "Mei", "Jonas", "Maximilian Reyes de la Cruz"];
        let picture = picture(editor.project(), &people);
        stage_waves = Some(waves(&path, editor.project()));
        pictures.insert(path.clone(), Ok(Rc::new(picture)));
        recents.insert(0, recent(path, "Dec 24, 2026 · 10:30"));
    }
    let on_stage = recents[0].path.clone();
    if name.contains("short") {
        let mut editor = editor(120.);
        add_track(&mut editor, 1, NOTES, &[(0., 2.)]);
        let picture = picture(editor.project(), &[]);
        pictures.insert(on_stage, Ok(Rc::new(picture)));
        templates.clear();
    } else if name.contains("damaged") {
        let mut editor = editor(120.);
        add_track(&mut editor, 1, NOTES, &[(0., 8.)]);
        let picture = Picture {
            is_damaged: true,
            ..picture(editor.project(), &["Anna"])
        };
        pictures.insert(on_stage, Ok(Rc::new(picture)));
    } else if name.contains("refused") {
        let newer = "This project was changed by a newer version of Moss. Update Moss to open it.";
        pictures.insert(on_stage, Err(newer.into()));
    } else if name.contains("unread") {
        pictures.clear();
        recents[0].shared_with = vec!["Anna".into(), "Ben".into()];
    }
    recents.push(Recent {
        missing: true,
        can_trash: false,
        ..recent(
            path("/Volumes/Studio", "Paper Planes"),
            "Dec 12, 2026 · 11:04",
        )
    });
    if name.contains("empty") || name.contains("first") {
        recents.clear();
        templates.clear();
    }
    let template = |(i, name): (usize, String)| {
        let mut editor = editor(120.);
        add_track(
            &mut editor,
            [0, 5, 3][i % 3],
            [SOUND, SOUND, NOTES][i % 3],
            &[],
        );
        let path = Path::new("Templates").join(&name);
        let picture = picture(editor.project(), &[]);
        pictures.insert(path.clone(), Ok(Rc::new(picture)));
        Template { path, name }
    };
    let data = StartData {
        templates: templates.into_iter().enumerate().map(template).collect(),
        recents,
        copies: Vec::new(),
        can_trash_templates: true,
        reopen_last: false,
        suggested_name: "Untitled 2".into(),
        default_folder: folder.into(),
        is_first: name.contains("first"),
    };
    let mut view = StartWindow::new(data, name.starts_with("join"), window, cx);
    view.pictures = pictures;
    view.waves = stage_waves;
    view.reading = Some(cx.spawn(async |_, _| std::future::pending().await));
    if name.contains("missing") {
        view.stage = view.data.recents.last().map(|it| it.path.clone());
    }
    if name.contains("list") {
        view.give_keys(true, window, cx);
    }
    if name.contains("problem") {
        let template = view.data.templates[0].clone();
        view.rename(template, window, cx);
        let why = "There is already a template named “Podcast”. Choose another name.";
        view.refuse(words::say(why), cx);
    }
    if name == "start-error" {
        let why = "“Low Tide” is open in another copy of Moss; close it there first.";
        view.set_error(words::say(why), cx);
    }
    if name == "start-note" {
        view.set_note("Making “Untitled 2” from the template “Band”…", cx);
    }
    if name.starts_with("join") {
        view.show_join(window, cx);
        if name == "join-error" {
            view.invite.update(cx, |field, cx| {
                field.set_value("moss://127.0.0.1".into(), false, cx)
            });
        }
        if !matches!(name, "join-empty" | "join-error") {
            add_sessions(&mut view, name);
            let step = match name.contains("copy") {
                true => {
                    let name = cx.new(|cx| {
                        let mut field = TextField::with_value("First Snow".into(), cx);
                        field.set_tall(31.);
                        field
                    });
                    let group = &view.groups[0];
                    let (server, song) = (&group.server, &group.sessions[0]);
                    let invite = Invite {
                        address: server.address().clone(),
                        project: song.project,
                        secret: song.secret,
                    };
                    Step::Copy {
                        invite,
                        title: Some(song.name.clone()),
                        name,
                        suggested: song.name.clone(),
                    }
                }
                false => {
                    let place = usize::from(name.contains("local"))
                        + 2 * usize::from(name.contains("left"));
                    let group = &view.groups[0];
                    Step::Session(group.key(&group.sessions[place]))
                }
            };
            view.turn_to(Page::Join(step), window, cx);
        }
        if name.contains("copy-error") {
            let why = "“First Snow” already exists here. Choose another name.";
            view.set_error(words::say(why), cx);
        }
    }
    view
}

/// One is only on the server, one also on this Mac, and one was left.
fn add_sessions(view: &mut StartWindow, name: &str) {
    let group = |address: &str, key: &str| {
        let server = SavedServer::parse(address, &key.repeat(32));
        Group::new(server.expect("sample address"))
    };
    let song = |id, title: &str, changed, people: &[&str]| ListedSession {
        project: [id; 16],
        name: title.into(),
        secret: [0; 32],
        changed,
        people: people
            .iter()
            .map(|name| {
                let place = PEOPLE.iter().position(|it| it == name).unwrap_or_default();
                moss_sharing::Person {
                    id: [place as u8; 16],
                    name: (*name).into(),
                    colour: theme::person(place),
                    status: vec![],
                }
            })
            .collect(),
    };
    let there: &[&str] = match name.contains("many") {
        true => &[
            "Anna",
            "Ben",
            "Mei",
            "Jonas",
            "Maximilian Reyes de la Cruz",
            "Anna",
            "Ben",
        ],
        false => &["Anna", "Ben"],
    };
    let mut studio = group("studio.moss.test:8443", "ab");
    studio.sessions = vec![
        song(1, "First Snow", 1_797_801_600, there),
        song(2, "Glass Garden", 1_797_886_080, &[]),
        song(3, "Blue Hour", 1_797_607_500, &[]),
    ];
    let copy = |id, left| {
        Some(SharedCopy {
            server: "studio.moss.test:8443".into(),
            project: [id; 16],
            person: PersonId::from_raw(1),
            left,
        })
    };
    view.data.recents[2].shared = copy(2, false);
    view.data.recents[4].shared = copy(3, true);
    view.groups = vec![studio];
    if name.contains("failed") {
        let mut band = group("band.moss.test:443", "cd");
        band.error = Some("Couldn’t reach the sharing server. Check your connection.".into());
        view.groups.insert(1, band);
    }
}
