//! What a new project begins with, its name and its folder.

use gpui::{
    ClickEvent, Context, Div, FontWeight, Hsla, MouseDownEvent, SharedString, Window, div,
    prelude::*, px, rgb,
};
use moss_project_session::Template;

use super::picture::Picture;
use super::{
    MESSAGE, StartEvent, StartWindow, folder, green_button, heading, small_button, soft, stage,
};
use crate::timeline::track_header::icon_of;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

const TILE: f32 = 35.;
const GAP: f32 = 7.;

/// How high the list of so many tiles in two columns is. If they do not fit, a third of a row
/// shows that it goes on.
fn tiles_height(tiles: usize, room: f32) -> f32 {
    let all = tiles.div_ceil(2) as f32 * (TILE + GAP) - GAP;
    let part = TILE / 3.;
    if all <= room {
        return all;
    }
    ((room - part) / (TILE + GAP)).floor().max(1.) * (TILE + GAP) + part
}

/// The icon and the color of the first track.
fn sign(picture: Option<&Picture>) -> (Icon, Hsla) {
    let lane = picture.and_then(|it| it.lanes.first());
    lane.map_or((Icon::Tracks, theme::text_dim()), |lane| {
        (icon_of(lane.kind), lane.color)
    })
}

fn label(text: &'static str) -> Div {
    div()
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xc3c7c8))
        .child(text)
}

impl StartWindow {
    pub(super) fn new_project(&self, window: &Window, cx: &Context<Self>) -> Div {
        let room = stage::room_below(window);
        // In a low window everything moves closer together.
        let is_low = room < 320.;
        let space = |full: f32, low: f32| px(if is_low { low } else { full });
        let room = room - if is_low { 187. } else { 222. };
        let is_first = self.is_first();
        let create = self.create_button(window, cx);
        let templates = label("Templates")
            .mt(space(12., 6.))
            .mb(px(6.))
            .text_size(px(12.));
        let row = |name| {
            let name = label(name).w(px(69.));
            div().flex_none().flex().items_center().child(name)
        };
        div()
            .debug_selector(|| "new-project-form".into())
            .flex_none()
            .w(px(356.))
            .px(px(23.))
            .pt(if is_first { px(40.) } else { space(16., 14.) })
            .pb(space(21., 10.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_l_1()
            .border_color(theme::border())
            .bg(rgb(0x202223))
            .child(heading("New Project"))
            .when(!is_first, |it| {
                it.child(templates).child(self.tiles(room, cx))
            })
            .child(
                row("Name")
                    .mt(if is_first { px(16.) } else { space(21., 11.) })
                    .child(div().flex_1().min_w_0().child(self.name.clone())),
            )
            .child(
                row("Location")
                    .mt(space(11., 5.))
                    .h(px(28.))
                    .child(self.location(cx)),
            )
            .when(!is_first, |it| it.child(div().flex_1()))
            .child(create.when(is_first, |it| it.mt(px(20.))))
    }

    /// The folder for something new, and the button for another one.
    pub(super) fn location(&self, cx: &Context<Self>) -> Div {
        let choose = small_button("project-folder", "Choose…")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::ChooseFolder)));
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(Icon::Folder, 17., rgb(0xacb0b2).into()))
            .child(folder(&self.data.default_folder).flex_1())
            .child(choose)
    }

    fn create_button(&self, window: &Window, cx: &Context<Self>) -> Div {
        let sign = || div().debug_selector(|| "return-creates".into()).child("↩");
        // Otherwise it opens a song, or accepts the new name of a template.
        let return_creates = !self.is_in_list(window) && self.renaming.is_none();
        let button = green_button("choose-project", "Create")
            .h(px(32.))
            .min_w(px(116.))
            .gap(px(14.))
            .when(return_creates, |it| it.child(sign()))
            .on_click(cx.listener(|this, _, _, cx| this.create(cx)));
        // Beside the button, so that nothing moves.
        let message = div()
            .absolute()
            .left_0()
            .right(px(128.))
            .top(px((32. - MESSAGE) / 2.))
            .h(px(MESSAGE))
            .flex()
            .items_center()
            .children(self.message());
        div()
            .relative()
            .flex_none()
            .flex()
            .justify_end()
            .child(message)
            .child(button)
    }

    fn tiles(&self, room: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        let templates = &self.data.templates;
        let tiles = std::iter::once(None).chain(templates.iter().map(Some));
        div()
            .id("templates")
            .debug_selector(|| "templates".into())
            .track_scroll(&self.template_scroll)
            .h(px(tiles_height(templates.len() + 1, room)))
            .min_h_0()
            .overflow_y_scroll()
            .grid()
            .grid_cols(2)
            .gap(px(GAP))
            .children(tiles.enumerate().map(|(i, it)| self.tile(i, it, cx)))
    }

    /// The first one is the empty project.
    fn tile(
        &self,
        i: usize,
        template: Option<&Template>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_chosen = self.template.as_ref() == template;
        let (id, name) = match template {
            Some(template) => ("template", template.name.clone()),
            None => ("template-empty", "Empty".into()),
        };
        let selector = match i {
            0 => id.into(),
            _ => format!("template-{}", i - 1),
        };
        let tile = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(|| selector)
            .relative();
        let tile = widgets::findable(tile, id, name.clone())
            .min_w_0()
            .h(px(TILE))
            .px(px(11.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(7.))
            .bg(theme::capsule())
            .border_1()
            .border_color(theme::divider());
        if let Some((renamed, editor)) = &self.renaming
            && template == Some(renamed)
        {
            return tile.px(px(4.)).child(editor.field.clone());
        }
        let (shape, color) = match template {
            Some(template) => {
                let picture = self.pictures.get(&template.path);
                sign(picture.and_then(|it| it.as_deref().ok()))
            }
            None => (Icon::Plus, soft()),
        };
        let check = icon(Icon::Check, 16., rgb(0xb0e58d).into());
        let clicked = template.cloned();
        let on_menu = template.cloned();
        tile.cursor_pointer()
            .hover(|style| style.bg(theme::control_hover()))
            .when(is_chosen, |tile| {
                tile.border_color(gpui::white().opacity(0.15))
            })
            .font_weight(FontWeight::MEDIUM)
            .tooltip(widgets::tip(name.clone()))
            .child(icon(shape, 18., color))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .when(is_chosen, |tile| tile.child(check))
            .when_some(on_menu, |tile, template| {
                tile.on_any_mouse_down(cx.listener(
                    move |this, event: &MouseDownEvent, window, cx| {
                        if widgets::wants_menu(event) {
                            // The focus stays where the next lines put it.
                            window.prevent_default();
                            this.template = Some(template.clone());
                            this.give_keys(false, window, cx);
                            this.menu =
                                Some((super::Subject::Template(template.clone()), event.position));
                        }
                    },
                ))
            })
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                this.template = clicked.clone();
                this.give_keys(false, window, cx);
                if click.click_count() == 2 {
                    this.create(cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::TrackKind;

    #[test]
    fn tiles_are_cut_only_if_they_do_not_fit() {
        assert_eq!(tiles_height(1, 83.), 35.);
        assert_eq!(tiles_height(4, 83.), 77.);
        assert_eq!(tiles_height(5, 108.), 84. + 35. / 3.);
        assert_eq!(tiles_height(5, 83.), 42. + 35. / 3.);
        assert_eq!(tiles_height(5, 10.), 42. + 35. / 3.);
    }

    #[test]
    fn a_template_looks_like_its_first_track() {
        let mut rig = Rig::new("Sam");
        let shown = |rig: &Rig| {
            let picture = Picture::of(rig.project(), None);
            (sign(Some(&picture)).0.path(), sign(Some(&picture)).1)
        };
        let nothing = (Icon::Tracks.path(), theme::text_dim());
        assert_eq!(shown(&rig), nothing);
        for (kind, colour) in [
            (TrackKind::Instrument, 0x112233),
            (TrackKind::Audio, 0x445566),
        ] {
            rig.edit(|e| {
                let track = e.add_track(kind, "Track", None)?;
                e.set_track_colour(track, Some(colour))
            })
            .unwrap();
        }
        let (icon, color) = shown(&rig);
        assert_eq!(icon, Icon::Keys.path());
        assert_ne!(color, nothing.1);
    }
}
