//! Headless checks of the tracks area, with no devices or plug-in discovery.
use crate::{
    args::Args, offline_session::TempProfile, project_window::workspace::Workspace,
    timeline::Timeline,
};
use gpui::{HeadlessAppContext, prelude::*, px, size};
use moss_project_model::{
    ClipId, ClipTarget, Device, Editor, Loop, Person, PersonId, Plugin, TICKS_PER_WHOLE as BAR,
    TrackId, demo,
};
use moss_project_session::RecordingPreview;

pub fn capture(show: &str, args: &Args) -> Result<(), String> {
    let Some((path, _)) = args.capture.as_ref().filter(|_| args.mute) else {
        return Err("Use --mute --capture PATH 0.".into());
    };
    let (width, height) = match show {
        "tracks" => (1120., 660.),
        "tracks-narrow" => (410., 328.),
        "tracks-empty" => (550., 320.),
        "tracks-small" => (760., 310.),
        _ => return Err("Choose tracks, tracks-narrow, tracks-small or tracks-empty.".into()),
    };
    let empty = show == "tracks-empty";
    let profile = TempProfile::new()?;
    let mut w = if empty {
        Workspace::new(profile.session(Editor::in_memory(Person {
            id: PersonId::from_raw(1),
            name: "You".into(),
            colour: None,
        }))?)
    } else {
        Workspace::demo(profile.session(example().map_err(|e| e.to_string())?)?)
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let handle = cx
        .open_window(size(px(width), px(height)), |_, cx| {
            let workspace = cx.new(|cx| {
                if !empty {
                    let track = TrackId::from_raw(7);
                    w.select(Some(track), vec![ClipId::from_raw(0x1001)], cx);
                    w.toggle_arm(track, false, cx);
                    w.example_recording = Some(RecordingPreview {
                        track,
                        start: 3 * BAR,
                        end: 5 * BAR,
                        notes: vec![],
                        peaks: w
                            .project()
                            .clip(ClipId::from_raw(0x1001))
                            .and_then(|c| w.project().recording(c.source))
                            .and_then(|r| w.peaks(r.file)),
                        first_frame: 0,
                        frames: 4 * 48_000,
                        pass: 0,
                        makes_takes: false,
                        new_region: false,
                        previous: None,
                        passes: vec![(3 * BAR, 5 * BAR)],
                        complete_until: None,
                    });
                }
                w
            });
            cx.new(|cx| {
                let mut t = Timeline::new(workspace, cx.new(|_| std::rc::Rc::default()), None, cx);
                if show == "tracks-small" {
                    t.zoom_tracks_by(0.25, cx);
                }
                t.set_levels(&[(2, [0.7, 0.6], -3.), (3, [0.25, 0.34], -8.)], cx);
                t
            })
        })
        .map_err(|e| e.to_string())?;
    cx.run_until_parked();
    cx.capture_screenshot(handle.into())
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
}

fn example() -> Result<Editor, moss_project_model::EditError> {
    let mut e = demo::editor(32, 7);
    let id = ClipId::from_raw(0x1000);
    let track = TrackId::from_raw(1);
    e.rename_track(track, "Electric piano with a particularly long name")?;
    e.rename_clips(&[id], "Verse")?;
    e.delete_clips(&[ClipId::from_raw(0x1008)])?;
    e.copy_clips(
        &[ClipTarget {
            clip: id,
            track,
            start: 4 * BAR,
        }],
        true,
    )?;
    e.mute_clips(&[ClipId::from_raw(0x1002)], true)?;
    e.loop_clips(&[ClipId::from_raw(0x1003)], Loop::Until(4 * BAR))?;
    e.set_clip_fades(&[ClipId::from_raw(0x1004)], 900., 430.)?;
    let other = Person {
        id: PersonId::from_raw(23),
        name: "Jo".into(),
        colour: Some(0xf29968),
    };
    e.introduce(&other)?;
    let slot = e.add_slot(
        track,
        Device::Plugin(Plugin {
            format: moss_project_model::PluginFormat::Vst3,
            id: String::new(),
            class_id: [0; 16],
            name: "Piano".into(),
            vendor: "Example".into(),
            version: "1".into(),
            is_instrument: true,
        }),
        None,
        None,
    )?;
    e.hand_over_slot(slot, other.id)?;
    Ok(e)
}
