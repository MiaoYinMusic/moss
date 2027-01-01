//! What is open in the window and how large it is. Kept with the project, only on
//! this Mac.

use gpui::{Pixels, px};
use moss_project_model::{MAX_TIME, Project, Ticks};
use serde::{Deserialize, Serialize};

use crate::project_window::control_bar::Display;
use crate::timeline::View;

/// The first byte of the saved state. Anything else is from another version of
/// Moss, and the window opens as if the project were new.
const VERSION: u8 = 1;

pub const INSPECTOR_WIDTH: f32 = 224.0;
pub const SIDE_WIDTH: f32 = 280.0;
/// The name of the song and its alternatives. On a Mac, this is the title bar.
pub const TITLE_ROW_HEIGHT: f32 = 28.0;
/// The menus, above everything else. Elsewhere they are not in the window.
#[cfg(not(target_os = "macos"))]
pub const MENUS_HEIGHT: f32 = crate::app_menu::STRIP_HEIGHT;
#[cfg(target_os = "macos")]
pub const MENUS_HEIGHT: f32 = 0.0;
pub const BELOW_TITLE_ROW: f32 = MENUS_HEIGHT + TITLE_ROW_HEIGHT;
pub const CONTROL_BAR_HEIGHT: f32 = 56.0;
/// All of them, one above the other.
pub const BARS_HEIGHT: f32 = BELOW_TITLE_ROW + CONTROL_BAR_HEIGHT;
/// The tracks stay at least this high.
const MIN_TRACKS_HEIGHT: f32 = 160.0;
const MIN_LOWER_HEIGHT: f32 = 180.0;

/// What lies below the tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lower {
    /// The piano roll or the audio editor, whatever suits the selected region.
    Editor,
    Mixer,
}

/// What lies to the right of everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    People,
    History,
    Messages,
    Audio,
}

impl Side {
    pub const ALL: [Self; 4] = [Self::Audio, Self::People, Self::History, Self::Messages];

    pub fn width(self) -> f32 {
        match self {
            Self::Audio => 360.,
            _ => SIDE_WIDTH,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Audio => t!("Project Audio"),
            Self::People => t!("People"),
            Self::History => t!("History"),
            Self::Messages => t!("Messages"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub inspector: bool,
    pub lower: Option<Lower>,
    /// What the key of `lower` brings back. Never saved: it is only known while the window is open.
    #[serde(skip)]
    replaced: Option<Lower>,
    /// The same control brings back what was there before.
    pub side: Option<Side>,
    pub last_side: Side,
    roll_height: f32,
    mixer_height: f32,
    pub display: Display,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            inspector: true,
            lower: None,
            replaced: None,
            side: None,
            last_side: Side::People,
            roll_height: 340.0,
            mixer_height: 420.0,
            display: Display::BeatsAndProject,
        }
    }
}

impl Layout {
    /// The same key twice leads back to where it began, so what this replaces comes back.
    pub fn toggle_lower(&mut self, lower: Lower) {
        (self.lower, self.replaced) = if self.lower == Some(lower) {
            (self.replaced, None)
        } else {
            (Some(lower), self.lower)
        };
    }

    /// Begins afresh: the key of this view closes the area.
    pub fn show_lower(&mut self, lower: Option<Lower>) {
        (self.lower, self.replaced) = (lower, None);
    }

    pub fn toggle_side(&mut self) {
        self.side = match self.side {
            Some(_) => None,
            None => Some(self.last_side),
        };
    }

    pub fn show_side(&mut self, side: Side) {
        self.side = Some(side);
        self.last_side = side;
    }

    /// `room` is what the tracks and the part below them share.
    pub fn lower_height(&self, lower: Lower, room: Pixels) -> Pixels {
        let wanted = match lower {
            Lower::Editor => self.roll_height,
            Lower::Mixer => self.mixer_height,
        };
        let most = (f32::from(room) - MIN_TRACKS_HEIGHT).max(MIN_LOWER_HEIGHT);
        px(wanted.clamp(MIN_LOWER_HEIGHT, most))
    }

    pub fn set_lower_height(&mut self, lower: Lower, height: Pixels, room: Pixels) {
        let wanted = match lower {
            Lower::Editor => &mut self.roll_height,
            Lower::Mixer => &mut self.mixer_height,
        };
        *wanted = height.into();
        let height = self.lower_height(lower, room).into();
        match lower {
            Lower::Editor => self.roll_height = height,
            Lower::Mixer => self.mixer_height = height,
        }
    }
}

/// Everything that comes back when the project is opened again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    #[serde(skip)]
    pub stacks: moss_project_session::StackView,
    /// See [`Self::playhead_in`].
    #[serde(skip)]
    pub playhead: Ticks,
    pub layout: Layout,
    pub view: View,
    pub cycle: Option<(Ticks, Ticks)>,
    pub cycle_is_on: bool,
    #[serde(skip)]
    pub punch: Option<(Ticks, Ticks)>,
    #[serde(skip)]
    pub punch_is_on: bool,
    pub metronome: bool,
    pub master_db: f64,
    pub track: Option<u128>,
    /// Left, top, width and height on the screen.
    pub bounds: Option<[f32; 4]>,
    #[serde(skip)]
    pub display: Option<[u8; 16]>,
}

impl SavedWindow {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let (&version, rest) = bytes.split_first()?;
        if version != VERSION {
            return None;
        }
        postcard::from_bytes(rest).ok()
    }

    pub fn with_extra(mut self, extra: &[u8]) -> Self {
        let Ok(((automation, globals), rest)) = postcard::take_from_bytes(extra) else {
            return self;
        };
        self.view.shows_automation = automation;
        self.view.globals = globals;
        let Ok((stacks, rest)) = postcard::take_from_bytes(rest) else {
            return self;
        };
        self.stacks = stacks;
        let Ok((chord, rest)) = postcard::take_from_bytes(rest) else {
            return self;
        };
        self.view.globals.chord = chord;
        let Ok((playhead, rest)) = postcard::take_from_bytes(rest) else {
            return self;
        };
        self.playhead = playhead;
        let Ok(((open, last), rest)) = postcard::take_from_bytes(rest) else {
            return self;
        };
        if open {
            self.layout.side = Some(Side::Audio);
        }
        if last {
            self.layout.last_side = Side::Audio;
        }
        if let Ok(((range, on), rest)) = postcard::take_from_bytes(rest) {
            self.punch = range;
            self.punch_is_on = on;
            if let Ok((display, _)) = postcard::take_from_bytes(rest) {
                self.display = display;
            }
        }
        self
    }

    pub fn write(&self) -> Vec<u8> {
        // Postcard is positional. Adding fields inside View would consume
        // the cycle and everything that follows it in a 0.2.1 window.
        // 0.2.11 knows only three sides. It ignores the tail of the extra settings.
        let mut saved = self.clone();
        if saved.layout.side == Some(Side::Audio) {
            saved.layout.side = None;
        }
        if saved.layout.last_side == Side::Audio {
            saved.layout.last_side = Side::People;
        }
        postcard::to_extend(&saved, vec![VERSION]).expect("plain values in memory")
    }

    pub fn write_extra(&self) -> Vec<u8> {
        let extra = postcard::to_stdvec(&(
            self.view.shows_automation,
            self.view.globals,
            &self.stacks,
            self.view.globals.chord,
            self.playhead,
            self.layout.side == Some(Side::Audio),
            self.layout.last_side == Side::Audio,
            self.punch,
            self.punch_is_on,
        ))
        .expect("only plain values");
        if self.display.is_some() {
            postcard::to_extend(&self.display, extra).expect("only plain values")
        } else {
            extra
        }
    }

    /// Where the playhead stopped. A new song has the window of its template, and begins at
    /// the first bar.
    pub fn playhead_in(&self, project: &Project) -> Ticks {
        match project.clips().next() {
            Some(_) => self.playhead.clamp(0, MAX_TIME),
            None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressing_the_same_key_twice_brings_back_what_was_shown() {
        use Lower::{Editor, Mixer};

        for (keys, shown, replaced) in [
            (&[][..], None, None),
            (&[Editor][..], Some(Editor), None),
            (&[Mixer][..], Some(Mixer), None),
            (&[Editor, Mixer][..], Some(Mixer), Some(Editor)),
            (&[Mixer, Editor][..], Some(Editor), Some(Mixer)),
        ] {
            let mut layout = Layout::default();
            for &key in keys {
                layout.toggle_lower(key);
            }
            assert_eq!((layout.lower, layout.replaced), (shown, replaced));
            for key in [Mixer, Editor] {
                let mut layout = layout.clone();
                layout.toggle_lower(key);
                let after_one = if shown == Some(key) {
                    replaced
                } else {
                    Some(key)
                };
                assert_eq!(layout.lower, after_one, "{keys:?}, {key:?}");
                layout.toggle_lower(key);
                assert_eq!(layout.lower, shown, "{keys:?}, {key:?} twice");
            }
            for _ in 0..2 {
                if let Some(shown) = layout.lower {
                    layout.toggle_lower(shown);
                }
            }
            assert_eq!(layout.lower, None, "{keys:?}");
        }
    }

    #[test]
    fn the_window_saves_only_the_visible_lower_view() {
        let mut saved = SavedWindow::default();
        saved.layout.show_lower(Some(Lower::Mixer));
        let bytes = saved.write();
        let extra = saved.write_extra();

        let mut with_replaced = saved.clone();
        with_replaced.layout.show_lower(Some(Lower::Editor));
        with_replaced.layout.toggle_lower(Lower::Mixer);
        assert_eq!(with_replaced.layout.replaced, Some(Lower::Editor));
        assert_eq!(with_replaced.write(), bytes);
        assert_eq!(with_replaced.write_extra(), extra);
        for shown in [None, Some(Lower::Mixer)] {
            let mut layout = with_replaced.layout.clone();
            layout.show_lower(shown);
            assert_eq!((layout.lower, layout.replaced), (shown, None));
        }

        let mut reopened = SavedWindow::read(&bytes).unwrap().with_extra(&extra);
        assert_eq!(reopened, saved);
        reopened.layout.toggle_lower(Lower::Mixer);
        assert_eq!(reopened.layout.lower, None);
    }

    #[test]
    fn project_audio_is_only_in_the_tail_of_the_window() {
        #[derive(Deserialize, Serialize, PartialEq, Debug)]
        enum OldSide {
            People,
            History,
            Messages,
        }
        type OldLayout = (
            bool,
            Option<Lower>,
            Option<OldSide>,
            OldSide,
            f32,
            f32,
            Display,
        );
        type OldWindow = (
            OldLayout,
            View,
            Option<(Ticks, Ticks)>,
            bool,
            bool,
            f64,
            Option<u128>,
            Option<[f32; 4]>,
        );
        type OldExtra = (bool, [bool; 4], moss_project_session::StackView, bool);

        let mut saved = SavedWindow {
            track: Some(12),
            bounds: Some([3., 4., 1200., 600.]),
            playhead: 123_456,
            ..SavedWindow::default()
        };
        saved.view.globals.chord = false;
        saved.layout.show_side(Side::Audio);
        for open in [true, false] {
            let bytes = saved.write();
            let extra = saved.write_extra();
            let old: OldWindow = postcard::from_bytes(&bytes[1..]).unwrap();
            let flags: OldExtra = postcard::from_bytes(&extra).unwrap();
            assert_eq!(old.0.2, None);
            assert_eq!(old.0.3, OldSide::People);
            assert_eq!((old.6, old.7), (saved.track, saved.bounds));
            assert!(!flags.3);
            assert_eq!(SavedWindow::read(&bytes).unwrap().with_extra(&extra), saved);
            assert_eq!(saved.layout.side.is_some(), open);

            let mut old = old;
            old.0.2 = Some(OldSide::Messages);
            old.0.3 = OldSide::Messages;
            let bytes = postcard::to_extend(&old, vec![VERSION]).unwrap();
            let extra = postcard::to_stdvec(&flags).unwrap();
            let reopened = SavedWindow::read(&bytes).unwrap().with_extra(&extra);
            assert_eq!(reopened.layout.side, Some(Side::Messages));
            assert_eq!(reopened.layout.last_side, Side::Messages);
            assert!(!reopened.view.globals.chord);
            assert_eq!(reopened.playhead, 0);
            saved.layout.toggle_side();
        }
    }

    /// Between 0.2.11 and Project Audio the tail ended with the playhead.
    #[test]
    fn a_window_without_project_audio_has_its_playhead_and_reads_a_new_one() {
        use moss_project_session::StackView;

        for side in [Side::Audio, Side::History] {
            let mut saved = SavedWindow {
                playhead: 123_456,
                ..SavedWindow::default()
            };
            saved.layout.show_side(Side::Messages);
            let globals = saved.view.globals;
            let old = postcard::to_stdvec(&(true, globals, &saved.stacks, false, 654_321_i64));
            let read = SavedWindow::read(&saved.write()).unwrap();
            let read = read.with_extra(&old.unwrap());
            assert_eq!(read.playhead, 654_321);
            assert_eq!(read.layout, saved.layout);

            saved.layout.show_side(side);
            // As `with_extra` read it then.
            let extra = saved.write_extra();
            type Flags = (bool, [bool; 4]);
            let (_, rest) = postcard::take_from_bytes::<Flags>(&extra).unwrap();
            let (stacks, rest) = postcard::take_from_bytes::<StackView>(rest).unwrap();
            let (chord, rest) = postcard::take_from_bytes::<bool>(rest).unwrap();
            let playhead: Ticks = postcard::from_bytes(rest).unwrap();
            assert_eq!((stacks, chord, playhead), (saved.stacks, true, 123_456));
        }
    }

    #[test]
    fn a_window_from_0_2_1_keeps_its_cycle_and_monitor_level() {
        let bytes = include_bytes!("../../../project-session/tests/fixtures/0.2.1/local");
        let local: moss_project_model::Local = postcard::from_bytes(&bytes[8..]).unwrap();
        let mut saved = SavedWindow::read(&local.window).unwrap();
        assert_eq!(saved.layout.lower, Some(Lower::Mixer));
        assert_eq!(saved.layout.side, Some(Side::History));
        assert_eq!(saved.view, View::default());
        assert_eq!(
            saved.cycle,
            Some((0, moss_project_model::TICKS_PER_QUARTER))
        );
        assert!(saved.cycle_is_on && saved.metronome);
        assert_eq!(saved.master_db, -7.);
        assert_eq!(saved.bounds, Some([5., 10., 960., 640.]));

        saved.view.shows_automation = true;
        let new = saved.write();
        assert_eq!(new, local.window);
        let reopened = SavedWindow::read(&new)
            .unwrap()
            .with_extra(&saved.write_extra());
        assert_eq!(reopened, saved);
    }

    #[test]
    fn a_window_comes_back_as_it_was_and_damage_does_no_harm() {
        let mut saved = SavedWindow {
            cycle: Some((0, 100)),
            metronome: true,
            bounds: Some([1.0, 2.0, 3.0, 4.0]),
            ..SavedWindow::default()
        };
        saved.layout.show_lower(Some(Lower::Mixer));
        saved.layout.show_side(Side::History);
        let bytes = saved.write();
        assert_eq!(SavedWindow::read(&bytes), Some(saved));
        assert_eq!(SavedWindow::read(&[]), None);
        assert_eq!(SavedWindow::read(&bytes[..4]), None);
        assert_eq!(SavedWindow::read(&[VERSION + 1, 1, 2]), None);
    }

    #[test]
    fn old_and_new_windows_agree_on_flags_and_stacks() {
        use crate::timeline::global_tracks::GlobalTrack::*;
        use crate::timeline::global_tracks::Visible;
        use moss_project_session::StackView;
        type Old = (
            bool,
            [bool; 4],
            (
                Vec<moss_project_model::TrackId>,
                Vec<moss_project_model::TrackId>,
                bool,
            ),
        );
        let old: Old = (
            true,
            [false, true, false, true],
            (vec![moss_project_model::TrackId::OUTPUT], vec![], true),
        );
        let bytes = postcard::to_stdvec(&old).unwrap();
        let mut saved = SavedWindow::default().with_extra(&bytes);
        assert!(saved.view.shows_automation);
        assert_eq!(
            [Arrangement, Marker, Signature, Tempo, Chord].map(|r| saved.view.globals.has(r)),
            [false, true, false, true, true]
        );
        saved.view.globals.chord = false;
        let before = saved.clone();
        saved.punch = Some((100, 500));
        saved.punch_is_on = true;
        assert_ne!(saved, before);
        assert_eq!(saved.write(), before.write());
        let new = saved.write_extra();
        assert_eq!(postcard::from_bytes::<Old>(&new).unwrap(), old);

        // The reader in 0.2.10 stops at chord.
        let ((automation, mut globals), rest) =
            postcard::take_from_bytes::<(bool, Visible)>(&new).unwrap();
        let (stacks, tail) = postcard::take_from_bytes::<StackView>(rest).unwrap();
        globals.chord = postcard::from_bytes::<bool>(tail).unwrap();
        assert_eq!(automation, saved.view.shows_automation);
        assert_eq!(globals, saved.view.globals);
        assert_eq!(stacks, saved.stacks);

        let read = |extra: &[u8]| SavedWindow::read(&saved.write()).unwrap().with_extra(extra);
        assert_eq!(read(&new), saved);
        assert_eq!(read(&new[..new.len() - tail.len() + 1]), before);
        assert_eq!(read(&new[..new.len() - 1]), before);
    }

    #[test]
    fn a_window_from_0_2_10_begins_at_the_first_bar_and_reads_a_new_one() {
        use moss_project_model::TrackId;
        type Old = (bool, [bool; 4], (Vec<TrackId>, Vec<TrackId>, bool), bool);
        let old: Old = (
            true,
            [false; 4],
            (vec![TrackId::OUTPUT], vec![], true),
            false,
        );
        let bytes = postcard::to_stdvec(&old).unwrap();
        let mut saved = SavedWindow::default().with_extra(&bytes);
        assert!(!saved.view.globals.chord);
        assert_eq!(saved.playhead, 0);
        saved.playhead = 123_456;
        let new = saved.write_extra();
        assert_eq!(postcard::from_bytes::<Old>(&new).unwrap(), old);
        assert_eq!(SavedWindow::default().with_extra(&new), saved);
    }

    #[test]
    fn the_punch_range_stands_behind_the_panel_and_needs_nothing_after_it() {
        use moss_project_model::TrackId;
        let closed = (vec![TrackId::OUTPUT], Vec::<TrackId>::new(), true);
        let flags = postcard::to_stdvec(&(true, [true; 4], closed, false)).unwrap();
        let mut saved = SavedWindow::default().with_extra(&flags);
        saved.cycle = Some((0, 100));
        assert!(!saved.view.globals.chord);
        let extra = |saved: &SavedWindow| {
            let v = &saved.view;
            // What 0.2.11 writes, and what was added since.
            let released = (
                v.shows_automation,
                v.globals,
                &saved.stacks,
                v.globals.chord,
            );
            let released = postcard::to_stdvec(&released).unwrap();
            let playhead = postcard::to_stdvec(&saved.playhead).unwrap();
            (released.clone(), [released, playhead].concat())
        };
        let read = |saved: &SavedWindow, extra: &[u8]| {
            let window = SavedWindow::read(&saved.write()).unwrap();
            window.with_extra(extra)
        };
        assert_eq!(read(&saved, &extra(&saved).0), saved);

        saved.playhead = 123_456;
        let (_, with_playhead) = extra(&saved);
        assert_eq!(read(&saved, &with_playhead), saved);
        // Project Audio is neither open nor the last panel, and there is no range.
        assert_eq!(
            saved.write_extra(),
            [&with_playhead[..], &[0, 0], &[0, 0]].concat()
        );

        for (side, panel) in [(None, [0, 1]), (Some(Side::Audio), [1, 1])] {
            saved.layout.last_side = Side::Audio;
            saved.layout.side = side;
            let with_panel = [&with_playhead[..], &panel].concat();
            let without = SavedWindow {
                punch: None,
                punch_is_on: false,
                ..saved.clone()
            };
            assert_eq!(read(&saved, &with_panel), without);

            saved.punch = Some((1, 300));
            saved.punch_is_on = true;
            assert_eq!(saved.write(), without.write());
            let new = saved.write_extra();
            // There is a range, its ends as zigzag varints, and it is on.
            let punch = [1, 2, 0xd8, 0x04, 1];
            assert_eq!(new, [&with_panel[..], &punch].concat());
            assert_eq!(read(&saved, &new), saved);
            assert_eq!(read(&saved, &[&new[..], &[1, 9, 255]].concat()), saved);
            for cut in with_panel.len()..new.len() {
                assert_eq!(read(&saved, &new[..cut]), without, "{cut}");
            }

            // This is how the window is read that knows the panel, but no punch range.
            type Known = (bool, crate::timeline::global_tracks::Visible);
            let (_, rest) = postcard::take_from_bytes::<Known>(&new).unwrap();
            let (_, tail) =
                postcard::take_from_bytes::<moss_project_session::StackView>(rest).unwrap();
            let (_, tail) = postcard::take_from_bytes::<bool>(tail).unwrap();
            let (playhead, tail) = postcard::take_from_bytes::<Ticks>(tail).unwrap();
            let known = postcard::from_bytes::<(bool, bool)>(tail).unwrap();
            assert_eq!(playhead, 123_456);
            assert_eq!(known, (side.is_some(), true));
        }
    }

    #[test]
    fn the_display_uuid_is_optional_at_the_end_of_the_window_tail() {
        let mut saved = SavedWindow {
            bounds: Some([3., 4., 1200., 600.]),
            playhead: 123_456,
            punch: Some((1, 300)),
            punch_is_on: true,
            ..SavedWindow::default()
        };
        let old = saved.clone();
        let old_tail = saved.write_extra();
        let display = [42; 16];
        saved.display = Some(display);
        let bytes = saved.write();
        let extra = saved.write_extra();
        let read = |tail: &[u8]| SavedWindow::read(&bytes).unwrap().with_extra(tail);
        assert_eq!(bytes, old.write());
        assert_eq!(extra, [&old_tail[..], &[1], &display].concat());
        assert_eq!(read(&extra), saved);
        assert_eq!(read(&old_tail), old);
    }

    #[test]
    fn the_lower_part_never_covers_the_tracks() {
        let mut layout = Layout::default();
        layout.set_lower_height(Lower::Editor, px(5_000.0), px(700.0));
        assert_eq!(layout.lower_height(Lower::Editor, px(700.0)), px(540.0));
        // A larger window does not make it larger again.
        assert_eq!(layout.lower_height(Lower::Editor, px(900.0)), px(540.0));
        assert_eq!(layout.lower_height(Lower::Editor, px(500.0)), px(340.0));
        layout.set_lower_height(Lower::Editor, px(0.0), px(700.0));
        assert_eq!(
            layout.lower_height(Lower::Editor, px(700.0)),
            px(MIN_LOWER_HEIGHT)
        );
        assert_eq!(layout.lower_height(Lower::Mixer, px(900.0)), px(420.0));
    }

    #[test]
    fn the_side_panel_comes_back_with_what_it_showed() {
        let mut layout = Layout::default();
        layout.show_side(Side::History);
        layout.toggle_side();
        assert_eq!(layout.side, None);
        layout.toggle_side();
        assert_eq!(layout.side, Some(Side::History));
    }
}
