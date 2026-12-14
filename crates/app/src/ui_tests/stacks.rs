use super::*;
use moss_model::StackKind;

#[gpui::test]
fn stack_keys_and_disclosure_share_focus_with_the_mixer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(0, Modifiers::default());
    r.pick(
        1,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    let selected = r.tracks();
    r.press("shift-cmd-d", false);
    r.click_widget("folder-stack");
    let main = r.selected_track();
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), selected);
    r.press("down", false);
    assert_eq!(r.selected_track(), selected[0]);
    let arrow = r.header(0, 15., 39.);
    r.click(arrow);
    assert_eq!(r.selected_track(), main);
    r.press("down", false);
    assert_ne!(r.selected_track(), selected[0]);
    r.press("up", false);
    r.press("shift-cmd-u", false);
    assert!(r.project(|p| p.track(main).is_none()));
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.stack_kind(main)), Some(StackKind::Folder));
}

#[gpui::test]
fn a_closed_overview_moves_only_in_time(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (home, start) = r.clip(DRUMS);
    r.pick(1, Modifiers::default());
    r.press("shift-cmd-g", false);
    let sum = r.selected_track();
    assert_eq!(r.project(|p| p.stack_kind(sum)), Some(StackKind::Summing));
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    let from = r.at(start + TICKS_PER_QUARTER, 1);
    r.click(from);
    assert!(r.selected().contains(&DRUMS));
    let to = r.at(start + 3 * TICKS_PER_QUARTER, 3);
    r.drag(from, to);
    assert_eq!(r.clip(DRUMS), (home, start + 2 * TICKS_PER_QUARTER));
    r.press("cmd-z", false);
    r.double_click(from);
    r.press("down", false);
    assert_eq!(r.selected_track(), home);
}

#[gpui::test]
fn drop_into_a_closed_stack_and_back_out_at_the_left_edge(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    let drums = r.selected_track();
    r.press("shift-cmd-h", false);
    let main = r.selected_track();
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    r.pick(2, Modifiers::default());
    let bass = r.selected_track();
    let from = r.header(2, 40., 30.);
    let onto = r.header(1, 40., 39.);
    r.drag(from, onto);
    r.tick();
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), [drums, bass]);
    assert_eq!(r.selected_track(), main);
    r.click(arrow);
    let from = r.header(3, 40., 30.);
    let out = r.header(3, 10., 77.);
    r.drag(from, out);
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), [drums]);
    assert_eq!(r.project(|p| p.track(bass).unwrap().stack), None);
}
