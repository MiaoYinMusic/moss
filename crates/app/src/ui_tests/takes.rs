//! Take folders in the tracks area.

use moss_model::{Choice, Clip, FileHash, NewTake, NewTakes, TakeId};

use super::*;
use crate::takes::{Button, TAKE_HEIGHT};

const BEAT: Ticks = TICKS_PER_QUARTER;
const BAR: Ticks = 4 * BEAT;

/// What is heard of each take: beats of the region, and the number of the take.
type Played = Vec<(Ticks, Ticks, usize)>;

struct Folder<'a> {
    rig: Rig<'a>,
    clip: ClipId,
    row: usize,
    start: Ticks,
}

impl<'a> Folder<'a> {
    /// Three passes of two bars behind all other regions of the first audio track.
    fn new(cx: &'a mut TestAppContext) -> Self {
        let mut rig = Rig::new(cx);
        let track = rig.clip(DRUMS).0;
        let start = rig.project(|p| p.clips_on(track).map(Clip::end).max().unwrap());
        let start = (start / BAR + 1) * BAR;
        let pass = |index: usize| NewTake {
            start,
            end: start + 2 * BAR,
            frame: (index * 4 * 48_000) as f64,
        };
        let new = NewTakes {
            file: FileHash([77; 32]),
            frames: 12 * 48_000,
            bpm: rig.project(Project::bpm),
            takes: (0..3).map(pass).collect(),
        };
        rig.document.update(rig.cx, |w, cx| {
            let clips = w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap();
            w.select(Some(track), clips, cx);
        });
        let clip = rig.selected()[0];
        let row = rig.project(|p| {
            let tracks = p.tracks_in_order();
            tracks.iter().position(|it| it.id == track).unwrap()
        });
        // From half a bar before it.
        rig.timeline.update(rig.cx, |t, cx| {
            let extent = t.extent(cx);
            let x = t.viewport.x_of((start - BAR / 2) as f64);
            t.viewport.pan(-x, 0.0, extent);
            cx.notify();
        });
        rig.cx.run_until_parked();
        Self {
            rig,
            clip,
            row,
            start,
        }
    }

    fn open(cx: &'a mut TestAppContext) -> Self {
        let mut folder = Self::new(cx);
        folder.rig.press("alt-f", false);
        assert!(folder.is_open());
        folder
    }

    fn is_open(&mut self) -> bool {
        let clip = self.clip;
        self.rig.timeline(|t| t.shows_takes(clip))
    }

    fn take_ids(&mut self) -> Vec<TakeId> {
        let clip = self.clip;
        self.rig.project(|p| {
            let folder = p.takes_of(p.clip(clip).unwrap()).unwrap();
            folder.takes.iter().map(|take| take.id).collect()
        })
    }

    /// In the lane of a take, which are numbered from 1, at a beat of the region.
    fn in_lane(&mut self, take: usize, beat: f32) -> Point<Pixels> {
        let takes = self.take_ids().len();
        let tick = self.start + (beat * BEAT as f32) as Ticks;
        let row = self.row;
        let x = self.rig.at(tick, row).x;
        let bottom = self.rig.timeline(|t| t.lane_bounds(row).bottom());
        let y = ((takes - take) as f32 + 0.5) * TAKE_HEIGHT;
        point(x, bottom + px(y))
    }

    fn played(&mut self) -> Played {
        self.played_by(self.clip)
    }

    fn played_by(&mut self, clip: ClipId) -> Played {
        self.rig.project(|p| {
            let clip = p.clip(clip).unwrap();
            let folder = p.takes_of(clip).unwrap();
            let number = |id| folder.takes.iter().position(|take| take.id == id);
            let sections = p.sections(clip).into_iter().map(|it| {
                let beat = |tick| (clip.edge_at(tick) - clip.start) / BEAT;
                let take = it.take.and_then(number).unwrap() + 1;
                (beat(it.start), beat(it.end), take)
            });
            sections.collect()
        })
    }

    fn name(&mut self) -> String {
        let clip = self.clip;
        self.rig.project(|p| {
            let clip = p.clip(clip).unwrap();
            let folder = p.takes_of(clip).unwrap();
            folder.name_of(clip.chosen.unwrap().choice).to_owned()
        })
    }

    fn swipe(&mut self, take: usize, from: f32, to: f32) {
        let (from, to) = (self.in_lane(take, from), self.in_lane(take, to));
        self.rig.drag(from, to);
    }

    fn click_button(&mut self, button: Button) {
        let (clip, row) = (self.clip, self.row);
        let at = self.rig.cx.read(|cx| {
            let t = self.rig.timeline.read(cx);
            let clip = t.document.read(cx).project().clip(clip).unwrap();
            let lane = t.lane_bounds(row);
            let x = |tick: Ticks| t.areas.lanes.left() + px(t.viewport.x_of(tick as f64));
            let title = gpui::Bounds::from_corners(
                point(x(clip.start), lane.top()),
                point(x(clip.end()), lane.top() + px(16.0)),
            );
            let mut buttons = crate::takes::buttons(title).into_iter();
            buttons.find(|it| it.0 == button).unwrap().1.center()
        });
        self.rig.click(at);
        self.rig.frames();
    }
}

#[gpui::test]
fn recording_round_a_cycle_opens_a_folder_with_a_take_for_each_pass(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut interface = r.document.update(r.cx, |w, _| {
        let session = w.session_mut();
        session.use_offline_input(1)
    });
    let track = r.clip(DRUMS).0;
    let start = r.project(|p| p.end()) + BAR;
    r.document.update(r.cx, |w, cx| {
        w.select_track(track, cx);
        let cycle = Some((start, start + BAR));
        w.with_session(cx, |session| session.set_cycle(cycle, true));
        w.session_mut().seek(start);
    });
    r.press("r", false);
    let bar = 4.0 * 60.0 / r.project(Project::bpm).get();
    // A bar to count in, two passes, and a little too much.
    let steps = (3.1 * bar * 100.0) as usize;
    let mut passes = Vec::new();
    for _ in 0..steps {
        let host_time = r.document.read_with(r.cx, |w, _| w.session().host_time());
        // It goes on by whole buffers.
        let heard = r.advance(10);
        interface.feed(&vec![0.2; heard.len() / 2], host_time);
        r.document.read_with(r.cx, |w, _| {
            let preview = &w.recording()[0];
            let previous = preview.previous.map(|it| (it.start, it.end));
            if preview.pass > 0 && previous.is_none() {
                // The file is far behind, as this test is faster than a song.
                return;
            }
            if passes.last() != Some(&(preview.pass, previous)) {
                passes.push((preview.pass, previous));
            }
        });
    }
    // The pass before is still shown.
    let whole = Some((start, start + BAR));
    assert_eq!(passes, [(0, None), (1, whole), (2, whole)]);
    r.press("space", false);
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !r.document.read_with(r.cx, |w, _| w.recording().is_empty()) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
        let host_time = r.document.read_with(r.cx, |w, _| w.session().host_time());
        r.advance(10);
        interface.feed(&[0.0; 480], host_time);
    }
    r.tick();
    let [clip] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    let takes = r.project(|p| {
        let clip = p.clip(clip).unwrap();
        let folder = p.takes_of(clip).unwrap();
        eprintln!(
            "DBG {:?} {:?} {} {}",
            folder.takes,
            clip.start,
            p.recording(clip.source).unwrap().frames,
            bar
        );
        assert_eq!((clip.start, clip.end()), (start, start + BAR));
        let last = folder.takes.last().unwrap().id;
        assert_eq!(clip.chosen.unwrap().choice, Choice::Take(last));
        folder.takes.len()
    });
    assert_eq!(takes, 2);
    assert!(r.timeline(|t| t.shows_takes(clip)));
}

#[gpui::test]
fn swiping_over_takes_puts_a_comp_together(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));

    // Nothing is changed before the button is released, but one sees it.
    let (from, to) = (f.in_lane(1, 2.0), f.in_lane(1, 5.0));
    f.rig.drag_moves(from, to, Modifiers::default());
    assert_eq!(f.played(), [(0, 8, 3)]);
    let strokes = f.rig.cx.read(|cx| {
        let t = f.rig.timeline.read(cx);
        let Some(crate::timeline::Gesture::Swipe(swipe)) = &t.gesture else {
            panic!()
        };
        t.strokes(swipe, cx).len()
    });
    assert_eq!(strokes, 1);
    let none = Modifiers::default();
    f.rig.cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(f.name(), "Comp A");
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (5, 8, 3)]);

    f.swipe(2, 5.0, 7.0);
    let before = vec![(0, 2, 3), (2, 5, 1), (5, 7, 2), (7, 8, 3)];
    assert_eq!(f.played(), before);

    // One edge for both of its neighbours, from either side.
    f.swipe(2, 5.0, 4.0);
    assert_eq!(f.played(), [(0, 2, 3), (2, 4, 1), (4, 7, 2), (7, 8, 3)]);
    f.swipe(1, 3.99, 5.0);
    assert_eq!(f.played(), before);

    // The part as a whole. What it leaves goes to what was before it.
    f.swipe(1, 3.0, 4.0);
    assert_eq!(f.played(), [(0, 3, 3), (3, 6, 1), (6, 7, 2), (7, 8, 3)]);
    f.rig.press("cmd-z", false);
    assert_eq!(f.played(), before);

    // A click somewhere else takes the part there from another take.
    let at = f.in_lane(3, 6.0);
    f.rig.click(at);
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (5, 8, 3)]);
    f.rig.press("cmd-z", false);
    // On what is chosen already, it does nothing, but with shift it is silent.
    let at = f.in_lane(2, 6.0);
    f.rig.click(at);
    assert_eq!(f.played(), before);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    f.rig.cx.simulate_click(at, shift);
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (7, 8, 3)]);

    // Each was one step.
    for _ in 0..4 {
        f.rig.press("cmd-z", false);
    }
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (5, 8, 3)]);
    f.rig.press("cmd-z", false);
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));
}

#[gpui::test]
fn a_click_chooses_a_take_if_nothing_is_put_together_or_quick_swipe_is_off(
    cx: &mut TestAppContext,
) {
    let mut f = Folder::open(cx);
    let at = f.in_lane(1, 4.0);
    f.rig.click(at);
    assert_eq!(f.name(), "Take 1");
    f.swipe(2, 1.0, 3.0);
    assert_eq!(f.name(), "Comp A");
    f.rig.press("alt-q", false);
    assert!(!f.rig.timeline(|t| t.takes.quick_swipe));
    f.swipe(3, 1.0, 3.0);
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));
    f.click_button(Button::QuickSwipe);
    assert!(f.rig.timeline(|t| t.takes.quick_swipe));

    // Up and down as in the menu: comps first, then the newest take.
    for name in ["Comp A", "Comp A"] {
        f.rig.press("cmd-shift-up", false);
        assert_eq!(f.name(), name);
    }
    for name in ["Take 3", "Take 2", "Take 1", "Take 1"] {
        f.rig.press("cmd-shift-down", false);
        assert_eq!(f.name(), name);
    }
}

#[gpui::test]
fn the_menu_of_a_take_folder_chooses_renames_and_deletes(cx: &mut TestAppContext) {
    let mut f = Folder::new(cx);
    f.click_button(Button::Triangle);
    assert!(f.is_open());
    f.click_button(Button::Menu);
    assert_eq!(
        f.rig.shell(|s| s.open_popup.map(Popup::id)),
        Some("menu-takes")
    );
    f.rig.click_widget("Take 2");
    f.rig.frames();
    assert_eq!(f.name(), "Take 2");

    // Of the one under the pointer, not of the one that is heard.
    let at = f.in_lane(1, 4.0);
    f.rig.right_click(at);
    f.rig.click_widget("Rename “Take 1”…");
    f.rig.frames();
    f.rig.cx.simulate_keystrokes("cmd-a");
    f.rig.enter_text("Whispered");
    assert_eq!(f.name(), "Take 2");
    f.rig.right_click(at);
    f.rig.click_widget("Delete “Whispered”");
    assert_eq!(f.take_ids().len(), 2);
    f.rig.press("cmd-z", false);
    f.click_button(Button::Menu);
    f.rig.click_widget("Whispered");
    assert_eq!(
        (f.name(), f.played()),
        ("Whispered".into(), vec![(0, 8, 1)])
    );

    f.click_button(Button::Menu);
    f.rig.click_widget("New Comp");
    f.rig.frames();
    assert_eq!((f.name(), f.played()), ("Comp A".into(), vec![(0, 8, 1)]));
    f.swipe(3, 2.0, 5.0);
    f.click_button(Button::Menu);
    f.rig.click_widget("Flatten Take Folder");
    let pieces = f.rig.selected();
    assert_eq!(pieces.len(), 3);
    let plain = |p: &Project| (pieces.iter()).all(|id| p.clip(*id).unwrap().chosen.is_none());
    assert!(f.rig.project(plain));
}

#[gpui::test]
fn the_lanes_of_takes_push_the_other_tracks_down(cx: &mut TestAppContext) {
    let mut f = Folder::new(cx);
    let (row, lanes) = (f.row, 3.0 * TAKE_HEIGHT);
    let top = |f: &mut Folder, row| f.rig.timeline(|t| t.y_of_row(row));
    let before = [row, row + 1].map(|row| top(&mut f, row));
    // In the next track now, and in the lane of the newest take later.
    let below = f.in_lane(3, 4.0);
    let track =
        |f: &mut Folder, at| (f.rig.cx).read(|cx| f.rig.timeline.read(cx).track_under(at, cx));
    let next = f.rig.project(|p| p.tracks_in_order()[row + 1].id);
    assert_eq!(track(&mut f, below), Some(next));

    f.rig.press("alt-f", false);
    let after = [row, row + 1].map(|row| top(&mut f, row));
    assert_eq!(after, [before[0], before[1] + lanes]);
    let own = f.rig.clip(f.clip).0;
    assert_eq!(track(&mut f, below), Some(own));
    let at = f.rig.at(f.start, row + 1);
    assert_eq!(track(&mut f, at), Some(next));
    // The header reaches as far down as the lanes.
    let header = f.rig.header(row, 60.0, 0.0);
    f.rig.click(point(header.x, below.y));
    assert_eq!(f.rig.selected_track(), own);

    // To the next track, over the lanes between them.
    let (from, to) = (
        f.rig.at(f.start + BEAT, row),
        f.rig.at(f.start + BEAT, row + 1),
    );
    f.rig.drag(from, to);
    let clip = f.clip;
    assert_eq!(f.rig.clip(clip), (next, f.start));
    assert_eq!(top(&mut f, row + 1), before[1], "they went with it");
    f.rig.press("cmd-z", false);

    // The lowest track can still be seen, and Z fits the lanes as well.
    let height = |f: &mut Folder| f32::from(f.rig.timeline(|t| t.areas.lanes.size.height));
    let tracks = f.rig.project(Project::track_count);
    f.rig.timeline.update(f.rig.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.pan(0.0, -10_000.0, extent);
        cx.notify();
    });
    f.rig.cx.run_until_parked();
    let (bottom, visible) = (top(&mut f, tracks), height(&mut f));
    assert!((bottom - visible).abs() < 0.5, "{bottom} {visible}");
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![clip], cx);
    });
    f.rig.press("z", false);
    f.rig.cx.run_until_parked();
    let (top, bottom) = (top(&mut f, row), top(&mut f, row + 1));
    assert!(top.abs() < 0.5 && bottom <= visible + 0.5, "{top} {bottom}");
}

#[gpui::test]
fn a_take_folder_can_be_copied_cut_and_split(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2.0, 5.0);
    let played = vec![(0, 2, 3), (2, 5, 1), (5, 8, 3)];
    let to = f.start + 2 * BAR;
    f.rig.press("cmd-c", false);
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(to));
    f.rig.press("cmd-v", false);
    let [copy] = f.rig.selected()[..] else {
        panic!()
    };
    assert_ne!(copy, f.clip);
    assert_eq!(f.played_by(copy), played);
    // What is done to one does not change the other.
    f.swipe(2, 0.0, 1.0);
    assert_eq!(f.played_by(copy), played);
    f.rig.press("cmd-z", false);

    let clip = f.clip;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![clip], cx);
    });
    f.rig.press("cmd-x", false);
    assert!(f.rig.project(|p| p.clip(clip).is_none()));
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(to + 2 * BAR));
    f.rig.press("cmd-v", false);
    let [pasted] = f.rig.selected()[..] else {
        panic!()
    };
    assert_eq!(f.played_by(pasted), played);
    eprintln!(
        "DBG {:?} to {to} head {}",
        f.rig.clip(pasted),
        f.rig.playhead()
    );

    // Both halves keep their takes.
    f.rig.press("alt-f", false);
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(to + 3 * BAR));
    f.rig.tick();
    f.rig.press("cmd-t", false);
    let halves = f.rig.selected();
    assert_eq!(halves.len(), 2);
    assert_eq!(f.played_by(halves[0]), [(0, 2, 3), (2, 4, 1)]);
    assert_eq!(f.played_by(halves[1]), [(0, 1, 1), (1, 4, 3)]);
    assert!(
        halves
            .iter()
            .all(|id| f.rig.timeline(|t| t.shows_takes(*id)))
    );
}

#[gpui::test]
fn regions_are_packed_and_unpacked(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let tracks = f.rig.project(Project::track_count);
    f.rig.press("ctrl-shift-cmd-u", false);
    assert_eq!(f.rig.project(Project::track_count), tracks + 2);
    assert!(
        f.rig
            .project(|p| p.clips().all(|clip| clip.chosen.is_none()))
    );
    f.rig.press("cmd-z", false);

    let clip = f.clip;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![clip], cx);
    });
    f.rig.press("ctrl-cmd-u", false);
    let regions = f.rig.selected();
    assert_eq!(regions.len(), 3);
    f.rig.press("ctrl-cmd-f", false);
    let [packed] = f.rig.selected()[..] else {
        panic!()
    };
    f.clip = packed;
    assert!(f.is_open());
    assert_eq!(f.take_ids().len(), 3);
}

#[gpui::test]
fn the_audio_editor_shows_what_a_comp_plays(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2.0, 5.0);
    f.rig.press("e", false);
    f.rig.frames();
    let editor = f.rig.shell(|s| s.audio.clone());
    let names = f.rig.cx.read(|cx| {
        let editor = editor.read(cx);
        let regions = editor.regions().iter();
        let regions = regions.filter(|it| it.clip.id == f.clip);
        regions.map(|it| it.name.clone()).collect::<Vec<_>>()
    });
    let takes = names.iter().map(|name| name.rsplit(": ").next());
    let takes: Vec<_> = takes.flatten().collect();
    assert_eq!(takes, ["Take 3", "Take 1", "Take 3"]);
}
