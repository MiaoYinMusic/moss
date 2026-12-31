//! Test a division that does not fit the time signature, such as quarter triplets in 6/8.

use moss_ui_kit::words;

use super::automation::speaks;
use super::*;

const EIGHTH: Ticks = TICKS_PER_QUARTER / 2;

impl Rig<'_> {
    fn count_in(&mut self, beats: u8, unit: u8) {
        self.edit(|e| drop(e.set_signature(0, TimeSignature::new(beats, unit)).unwrap()));
    }

    fn divide(&mut self, division: u8) {
        self.timeline.update(self.cx, |t, cx| {
            t.grid.division = division;
            cx.notify();
        });
        self.frames();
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
