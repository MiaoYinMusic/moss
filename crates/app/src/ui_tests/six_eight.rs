//! Test a division that does not fit the time signature, such as quarter triplets in 6/8.

use moss_ui_kit::words;

use super::automation::speaks;
use super::*;
use crate::widgets::theme;

const EIGHTH: Ticks = TICKS_PER_QUARTER / 2;

impl Rig<'_> {
    fn count_in(&mut self, beats: u8, unit: u8) {
        self.edit(|e| e.set_signature(0, TimeSignature::new(beats, unit)).unwrap());
    }

    fn divide(&mut self, division: u8) {
        self.timeline.update(self.cx, |t, cx| {
            t.grid.division = division;
            cx.notify();
        });
        self.frames();
    }

    /// The lines of the second bar, from the left: how high they stand in the ruler, and how
    /// light they are in the lanes.
    fn lines_of_a_bar(&mut self) -> (Vec<Pixels>, Vec<f32>) {
        self.frames();
        let bar = self.project(|p| p.bars().get(1));
        let (seek, lanes) = self.timeline(|t| (t.areas.seek, t.areas.lanes));
        let [from, to] = [bar.start, bar.end].map(|tick| self.at(tick, 0).x - px(1.0));
        let (mut heights, mut colors) = (Vec::new(), Vec::new());
        self.cx.update(|window, _| {
            for quad in window.painted_quads() {
                let at = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
                let (top, bottom) = (at.top(), at.bottom());
                if at.size.width > px(1.0) || at.left() < from || at.left() >= to {
                    continue;
                }
                if bottom == seek.bottom() && top >= seek.top() {
                    heights.push((at.left(), at.size.height));
                }
                if bottom == lanes.bottom() && top == lanes.top() {
                    let color = quad.background.as_solid().unwrap();
                    let below = theme::lane().l * (1.0 - color.a);
                    colors.push((at.left(), color.l * color.a + below));
                }
            }
        });
        heights.sort_by_key(|line| line.0);
        colors.sort_by_key(|line| line.0);
        (
            heights.into_iter().map(|line| line.1).collect(),
            colors.into_iter().map(|line| line.1).collect(),
        )
    }
}

#[gpui::test]
fn the_ruler_and_the_lanes_show_the_groups_of_six_eight_apart_from_bars_and_beats(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    r.count_in(6, 8);
    r.divide(6);
    let (heights, colors) = r.lines_of_a_bar();
    let whole = r.timeline(|t| t.areas.seek.size.height);
    assert_eq!(heights, [whole, px(6.), px(6.), px(10.), px(6.), px(6.)]);
    let [bar, beat, _, group, ..] = colors[..] else {
        panic!("{colors:?}")
    };
    assert_eq!(colors, [bar, beat, beat, group, beat, beat]);
    assert!(bar > group && group > beat, "{colors:?}");
}

#[gpui::test]
fn the_lcd_says_which_division_to_take_if_one_does_not_fit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.count_in(6, 8);
    let button = r.center("menu-division");
    let away = r.at(BAR, 0);
    for (division, tip) in [
        (
            6,
            "/6 does not fit 6/8, so only the beats have lines.\n/24 fits and covers every position of /6.",
        ),
        (24, "The length of a division"),
    ] {
        r.divide(division);
        for to in [away, button] {
            (r.cx).simulate_mouse_move(to, None, Modifiers::default());
            r.cx.executor().advance_clock(Duration::from_secs(1));
            r.frames();
        }
        assert!(r.is_shown(tip), "/{division}");
    }
}

#[gpui::test]
fn the_division_menu_names_the_note_values_and_what_does_not_fit(cx: &mut TestAppContext) {
    let test = "six_eight::the_division_menu_names_the_note_values_and_what_does_not_fit";
    if !speaks(test, &["en", "zh-Hans"]) {
        return;
    }
    let (triplet, heading) = match words::is_english() {
        true => ("Triplet", "Do not fit"),
        false => ("三连音", "不适合"),
    };
    let mut r = Rig::new(cx);
    let all = [4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192];
    for (beats, unit, others) in [
        (4, 4, &[][..]),
        (3, 4, &[6]),
        (6, 8, &[6, 12]),
        (7, 8, &[6, 12]),
        (6, 16, &[6, 12, 24]),
    ] {
        let mut lines: Vec<_> = (all.iter().filter(|it| !others.contains(it)))
            .map(|division| format!("/{division}"))
            .collect();
        if !others.is_empty() {
            lines.push(format!("{heading} {beats}/{unit}"));
            lines.extend(others.iter().map(|division| format!("/{division}")));
        }
        let menu = Popup::Division(TimeSignature::new(beats, unit).unwrap());
        assert_eq!(r.labels(menu), lines);
    }
    let values = r.keys_in_menu(Popup::Division(TimeSignature::default()));
    let named = |note: u8| [format!("1/{note}"), format!("1/{note} {triplet}")];
    assert_eq!(values, [4, 8, 16, 32, 64, 128].map(named).concat());

    // The song can have other signatures further on, so one can still choose it.
    r.count_in(6, 8);
    r.click_widget("menu-division");
    r.frames();
    r.click_widget("/12");
    assert_eq!(r.timeline(|t| t.grid.division), 12);

    // An open menu stays as it is if the song plays on into another signature. The third
    // line is /16 in 6/8, and /8 in 4/4.
    r.click_widget("menu-division");
    r.frames();
    r.count_in(4, 4);
    r.frames();
    assert!(r.is_shown("menu-division-list"));
    for key in ["down", "down", "down", "enter"] {
        r.press(key, false);
    }
    assert_eq!(r.timeline(|t| t.grid.division), 16);
}

#[gpui::test]
fn what_moves_in_steps_follows_the_lines_but_q_keeps_the_chosen_division(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.count_in(6, 8);
    r.divide(12);
    r.timeline.update(r.cx, |t, _| t.grid.snap = Snap::Division);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    assert_eq!(r.selected(), [MIDI]);
    r.press("alt-right", false);
    assert_eq!(r.clip(MIDI).1, EIGHTH);
    r.press("cmd-z", false);

    // The number in the LCD, too. Five pixels are one step.
    let division = r.center("lcd-division");
    r.drag(division, division - point(px(0.), px(5.)));
    assert_eq!(r.playhead() as Ticks, EIGHTH);

    r.press("q", false);
    let starts = r.project(|p| {
        let notes = p.notes(p.clip(MIDI).unwrap().source);
        notes.iter().map(|note| note.start).collect::<Vec<_>>()
    });
    let triplet = TICKS_PER_WHOLE / 12;
    assert!(
        starts.iter().all(|start| start % triplet == 0),
        "{starts:?}"
    );
}
