//! What there is before the first song: the empty lanes that wait for it, and at the very first
//! start two large buttons instead of a list.

use gpui::{
    Context, Div, FontWeight, Stateful, Window, canvas, div, prelude::*, px, relative, rgb,
};
use moss_project_model::{Project, TrackKind};

use super::frame::{FOOTER, TOOLBAR, height_below_menus};
use super::stage::{self, GAP, RULER, SIGNS, paint_grid, paint_playhead, paint_sign};
use super::{StartEvent, StartWindow};
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

const STAGE: f32 = 354.;
/// What the buttons and the fields below the stage need.
const BELOW: f32 = 240.;
const BARS: i64 = 32;
const LANES: f32 = 8.;
/// How many bars the region of the new song has.
const REGION: f32 = 4.;

const SIGN: [TrackKind; LANES as usize] = {
    use TrackKind::{Audio, Instrument};
    [
        Audio, Instrument, Instrument, Instrument, Audio, Audio, Audio, Instrument,
    ]
};

impl StartWindow {
    /// Nothing was ever opened with this profile, and nothing can be chosen.
    pub(super) fn is_first(&self) -> bool {
        self.data.is_first && self.data.recents.is_empty() && self.data.templates.is_empty()
    }

    pub(super) fn welcome(&self, window: &Window, cx: &Context<Self>) -> Div {
        let footer = if self.has_footer(cx) { FOOTER } else { 0. };
        let height = height_below_menus(window) - TOOLBAR - BELOW - footer;
        let height = height.clamp(120., STAGE);
        let welcome = div()
            .flex_none()
            .w(px(292.))
            .pl(px(24.))
            .text_size(px(33.))
            .line_height(relative(1.14))
            .font_weight(FontWeight::BOLD)
            .child(t!("Welcome to\nMoss"));
        let open = large_button(
            "open-panel",
            Icon::Folder,
            t!("Open…"),
            t!("Project on this {computer}", computer = computer!()),
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::OpenPanel)));
        let join = large_button(
            "join-invite",
            Icon::People,
            t!("Join"),
            t!("Invitation or server link"),
        )
        .on_click(cx.listener(|this, _, window, cx| this.show_join(window, cx)));
        let buttons = div()
            .flex_1()
            .min_w_0()
            .px(px(24.))
            .pt(px(40.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(open)
            .child(join);
        let below = div().flex_1().min_h_0().flex();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .line_height(relative(1.3))
            .child(
                stage::strip(height)
                    .debug_selector(|| "welcome".into())
                    .child(welcome)
                    .child(
                        self.blank_lanes(height - 32., cx)
                            .children(self.why_not_opened(window))
                            .mr(px(23.)),
                    ),
            )
            .child(below.child(buttons).child(self.new_project(window, cx)))
    }

    /// The new song, before there is anything in it.
    pub(super) fn blank_lanes(&self, height: f32, cx: &Context<Self>) -> Div {
        let room = height - RULER;
        let count = (room / stage::LANE).floor().clamp(1., LANES);
        let lane = room / count;
        let grid = canvas(
            |_, _, _| (),
            move |place, (), window, cx| {
                let song = Project::default();
                let bars = song.bars();
                let width = bars.get(BARS).start;
                let lanes = (count as usize, lane);
                let area = paint_grid(Some((bars, width)), lanes, place, window, cx);
                for (i, kind) in SIGN.into_iter().enumerate().take(count as usize) {
                    let top = area.top() + px(lane * i as f32);
                    let origin = gpui::point(place.left(), top);
                    paint_sign(kind, None, origin, lane - GAP, window, cx);
                }
            },
        );
        let playhead = canvas(
            |_, _, _| (),
            |place, (), window, _| paint_playhead(place.left() + px(SIGNS), place, window),
        );
        let name = div()
            .pt(px(1.))
            .pl(px(6.))
            .pr(px(4.))
            .line_height(px((lane - GAP - 4.).min(24.)))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(gpui::white())
            .truncate()
            .child(self.name.read(cx).text().to_owned());
        let strip = div().h(px(3.)).rounded(px(1.)).bg(theme::accent());
        let region = div()
            .debug_selector(|| "new-region".into())
            .h(px(lane - GAP))
            .rounded(px(3.))
            .bg(theme::accent_soft())
            .child(strip)
            .child(name);
        let region = div()
            .w(relative(REGION / BARS as f32))
            .pr(px(GAP))
            .child(region);
        let over = div().absolute().left(px(SIGNS)).right_0().top(px(RULER));
        div()
            .flex_1()
            .min_w_0()
            .h(px(height))
            .relative()
            .child(grid.size_full())
            .child(over.child(region))
            .child(playhead.absolute().inset_0())
    }
}

fn large_button(
    id: &'static str,
    shape: Icon,
    label: &'static str,
    about: impl IntoElement,
) -> Stateful<Div> {
    let button = div().id(id).debug_selector(|| id.into()).relative();
    let title = div()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label);
    let about = div().mt(px(4.)).text_color(rgb(0xc1c5c6)).child(about);
    widgets::findable(button, id, label)
        .flex_none()
        .h(px(72.))
        .px(px(26.))
        .flex()
        .items_center()
        .gap(px(18.))
        .rounded(px(10.))
        .bg(theme::capsule())
        .border_1()
        .border_color(gpui::white().opacity(0.094))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0x404446)))
        .child(icon(shape, 31., theme::text()))
        .child(div().child(title).child(about))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::project_window::layout::MENUS_HEIGHT;
    use gpui::{TestAppContext, VisualTestContext, size};

    fn window(
        is_first: bool,
        project_open: bool,
        cx: &mut TestAppContext,
    ) -> (Entity<StartWindow>, &mut VisualTestContext) {
        let data = StartData {
            is_first,
            ..StartData::without_recents("Music".into())
        };
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data, project_open, window, cx));
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        (view, cx)
    }

    fn there(cx: &mut VisualTestContext) -> [bool; 4] {
        ["welcome", "recents", "templates", "start-footer"].map(|id| cx.debug_bounds(id).is_some())
    }

    #[gpui::test]
    fn the_first_start_has_two_large_buttons_and_no_lists(cx: &mut TestAppContext) {
        let (view, cx) = window(true, false, cx);
        let mut events = cx.events(&view);
        assert_eq!(there(cx), [true, false, false, false]);
        let click = |id, cx: &mut VisualTestContext| {
            let place = cx.debug_bounds(id).unwrap();
            cx.simulate_click(place.center(), Default::default());
            place.size.height
        };
        assert_eq!(click("open-panel", cx), px(72.));
        assert!(matches!(events.try_recv(), Ok(StartEvent::OpenPanel)));
        assert_eq!(click("join-invite", cx), px(72.));
        assert!(cx.debug_bounds("continue-link").is_some());
        // Now it is in the toolbar.
        assert!(click("open-panel", cx) < px(46.));
        click("new-project", cx);
        cx.simulate_input("Duet");
        cx.simulate_keystrokes("enter");
        assert!(matches!(events.try_recv(), Ok(StartEvent::OpenPanel)));
        assert!(matches!(events.try_recv(), Ok(StartEvent::New { name, .. }) if name == "Duet"));

        let path = "Templates/Band".into();
        let name = "Band".into();
        view.update(cx, |it, cx| {
            it.set_templates(vec![Template { path, name }], true, cx)
        });
        cx.run_until_parked();
        assert_eq!(there(cx), [false, true, true, true]);
    }

    #[gpui::test]
    fn an_emptied_list_is_no_first_start(cx: &mut TestAppContext) {
        let (_, cx) = window(false, false, cx);
        assert_eq!(there(cx), [false, true, true, true]);
        let region = cx.debug_bounds("new-region");
        assert!(region.is_some(), "it waits for the first song, too");
    }

    #[gpui::test]
    fn all_of_the_welcome_is_in_reach_in_the_smallest_window(cx: &mut TestAppContext) {
        let (view, cx) = window(true, true, cx);
        assert!(cx.debug_bounds("reopen-last").is_none());
        let long = "Moss couldn’t save recent projects. Check permissions on the folder of the \
                    profile, or choose another one, and then open this project again. The disk \
                    says that it is full.";
        let sizes = [(976., 640.), (800., 470.), (1600., 1200.)];
        let sizes = sizes.into_iter().flat_map(|it| [(it, true), (it, false)]);
        for ((width, height), is_about_new) in sizes {
            view.update(cx, |view, cx| {
                view.is_about_new = is_about_new;
                view.set_error(long, cx);
            });
            cx.simulate_resize(size(px(width), px(height + MENUS_HEIGHT)));
            let footer = cx.debug_bounds("start-footer").unwrap();
            assert_eq!(footer.bottom(), px(height + MENUS_HEIGHT));
            for id in ["open-panel", "join-invite", "start-error", "choose-project"] {
                let place = cx.debug_bounds(id).unwrap();
                assert!(
                    place.bottom() <= footer.top(),
                    "{id} at {width} x {height}: {place:?}"
                );
            }
            assert!(cx.debug_bounds("cancel-start").is_some());
        }
    }
}
