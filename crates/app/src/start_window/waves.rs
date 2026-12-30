//! What the recordings of the song on the stage sound like, for its regions. The stage shows
//! everything else before the first file is decoded.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use gpui::{AppContext as _, Context};
use moss_media_files::{Hash, Peaks, Store, preview_peaks};
use moss_project_model::{FileHash, Project, ProjectFolder, SAMPLE_RATE};

use super::StartWindow;
use crate::song_picture::{MOST_LANES, Wave, wave_of};

/// How long a song is on the stage before Moss reads it for its waves.
const PAUSE: Duration = Duration::from_millis(100);

pub(super) struct Waves {
    pub song: PathBuf,
    /// Of the first lanes, as far as they are decoded.
    pub lanes: Vec<Wave>,
    /// Decoding stops as soon as this is gone. Without the task it would only go on unheard.
    pub _alive: Arc<()>,
    pub _task: gpui::Task<()>,
}

impl StartWindow {
    /// Follows the stage. Nothing is decoded before the picture of the song is there.
    pub(super) fn read_waves(&mut self, cx: &mut Context<Self>) {
        let song = self.song_on_stage();
        let song = song.filter(|it| self.pictures.get(*it).is_some_and(Result::is_ok));
        if self.waves.as_ref().map(|it| it.song.as_path()) == song {
            return;
        }
        self.waves = song.map(Path::to_path_buf).map(|song| {
            let alive = Arc::new(());
            let (path, is_wanted) = (song.clone(), Arc::downgrade(&alive));
            let task = cx.spawn(async move |this, cx| {
                // Whoever goes on through the list wants none of what comes between.
                cx.background_executor().timer(PAUSE).await;
                let decoder = cx.background_spawn(async move { Decoder::open(&path, is_wanted) });
                let Some(mut decoder) = decoder.await else {
                    return;
                };
                for lane in 0.. {
                    // At the end it is dropped there, too. A large song needs time for that.
                    let decoded =
                        cx.background_spawn(async move { Some((decoder.lane(lane)?, decoder)) });
                    let Some((wave, it)) = decoded.await else {
                        return;
                    };
                    decoder = it;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(waves) = &mut this.waves {
                            waves.lanes.push(wave);
                            cx.notify();
                        }
                    });
                }
            });
            Waves {
                song,
                lanes: Vec::new(),
                _alive: alive,
                _task: task,
            }
        });
    }
}

struct Decoder {
    project: Project,
    files: Store,
    /// `None` for what is missing or damaged.
    peaks: HashMap<FileHash, Option<Arc<Peaks>>>,
    is_wanted: Weak<()>,
}

impl Decoder {
    /// Writes nothing. There is none for a song without a folder for its files.
    fn open(song: &Path, is_wanted: Weak<()>) -> Option<Self> {
        is_wanted.upgrade()?;
        Some(Self {
            project: ProjectFolder::glance(song).ok()?.project,
            // Reading the song can take long enough for somebody to remove it.
            files: Store::existing(&song.join("files"))?,
            peaks: HashMap::new(),
            is_wanted,
        })
    }

    /// `None` behind the last lane, and as soon as nobody wants it any more.
    fn lane(&mut self, lane: usize) -> Option<Wave> {
        if lane == MOST_LANES {
            return None;
        }
        let (files, is_wanted) = (&self.files, &self.is_wanted);
        let is_cancelled = || is_wanted.strong_count() == 0;
        let wave = wave_of(&self.project, lane, |file| {
            let decode = || {
                if is_cancelled() {
                    return None;
                }
                let path = files.path(&Hash(file.0))?;
                preview_peaks(&path, SAMPLE_RATE, is_cancelled).ok()
            };
            let peaks = self.peaks.entry(file);
            peaks.or_insert_with(|| decode().map(Arc::new)).clone()
        });
        wave.filter(|_| !is_cancelled())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::{Rig, until};
    use crate::song_picture::extremes;
    use crate::start_window::{Recent, StartData};
    use gpui::TestAppContext;

    const SECOND: usize = SAMPLE_RATE as usize;

    fn window(songs: &[&Path], cx: &mut TestAppContext) -> gpui::Entity<StartWindow> {
        let recents = songs.iter().map(|path| Recent {
            name: path.file_stem().unwrap().to_string_lossy().into(),
            path: path.to_path_buf(),
            id: None,
            missing: false,
            can_trash: true,
            shared: None,
            when: "Today".into(),
            shared_with: vec![],
        });
        let folder = songs[0].parent().unwrap().to_path_buf();
        let data = StartData::in_folder(recents.collect(), folder).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        view
    }

    fn sound(rig: &mut Rig, name: &str) {
        let path = rig.folder().join(name);
        let samples = vec![0.5; SECOND];
        moss_media_files::write_wav(
            &path,
            &samples,
            SAMPLE_RATE,
            1,
            moss_media_files::Format::Float32,
        )
        .unwrap();
        rig.import_audio(&path, None, 0).unwrap();
        until([rig], "imported", |[s]| s.project().clips().len() == 1);
    }

    #[gpui::test]
    fn the_stage_shows_the_sound_of_its_song(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sound");
        sound(&mut rig, "voice.wav");
        rig.close();
        let view = window(&[&rig.song()], cx);
        view.read_with(cx, |it, _| {
            let waves = it.waves.as_ref().unwrap();
            assert_eq!((&waves.song, waves.lanes.len()), (&rig.song(), 1));
            let (_, high) = extremes(waves.lanes[0].iter().flatten().copied()).unwrap();
            assert!((high - 0.5).abs() < 0.001, "{high}");
        });
    }

    #[test]
    fn a_song_that_nobody_wants_is_not_read_to_the_end() {
        let mut rig = Rig::new("Sound");
        sound(&mut rig, "voice.wav");
        rig.close();
        let alive = Arc::new(());
        let open = || Decoder::open(&rig.song(), Arc::downgrade(&alive));
        let (mut wanted, mut unwanted) = (open().unwrap(), open().unwrap());
        assert!(wanted.lane(0).is_some());
        let gone = Arc::downgrade(&alive);
        drop(alive);
        assert!(unwanted.lane(0).is_none());
        assert_eq!(unwanted.peaks.values().flatten().count(), 0);
        assert!(Decoder::open(&rig.song(), gone).is_none());
    }

    #[gpui::test]
    fn choosing_another_song_ends_the_decoding(cx: &mut TestAppContext) {
        let (mut first, mut second) = (Rig::new("First"), Rig::new("Second"));
        sound(&mut second, "voice.wav");
        first.close();
        second.close();
        let view = window(&[&first.song(), &second.song()], cx);
        let show = |song: PathBuf, cx: &mut TestAppContext| {
            view.update(cx, |it, cx| {
                it.stage = Some(song);
                it.read_waves(cx);
                Arc::downgrade(&it.waves.as_ref().unwrap()._alive)
            })
        };
        let lanes = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            view.read_with(cx, |it, _| it.waves.as_ref().unwrap().lanes.len())
        };
        // Who goes through the list with the keys does not stay long enough.
        let is_wanted = show(second.song(), cx);
        cx.executor().advance_clock(PAUSE / 2);
        assert_eq!((lanes(cx), is_wanted.strong_count()), (0, 1));
        show(first.song(), cx);
        assert_eq!(is_wanted.strong_count(), 0);
        cx.executor().advance_clock(PAUSE);
        assert_eq!(lanes(cx), 0);
        show(second.song(), cx);
        cx.executor().advance_clock(PAUSE);
        assert_eq!(lanes(cx), 1);
    }

    #[gpui::test]
    fn a_song_without_a_folder_for_files_gets_none(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Bare");
        rig.close();
        let files = rig.song().join("files");
        if files.exists() {
            std::fs::remove_dir_all(&files).unwrap();
        }
        let view = window(&[&rig.song()], cx);
        view.read_with(cx, |it, _| assert!(it.waves.is_some()));
        assert!(!files.exists());
    }
}
