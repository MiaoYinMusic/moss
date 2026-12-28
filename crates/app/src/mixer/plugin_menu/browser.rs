//! How the menu looks and what it lists for the instrument of a new track. There is no
//! slot, so there are no commands: only instruments, Favorites and the groups.

use std::{
    ops::{Range, RangeInclusive},
    rc::Rc,
};

use gpui::{
    BoxShadow, Context, Div, FontWeight, HighlightStyle, MouseButton, MouseDownEvent, Pixels,
    SharedString, Size, Stateful, StyledText, Window, canvas, div, fill, point, prelude::*, px,
    rgb, rgba,
};
use moss_project_session::Instrument;

use super::{PluginCatalog, PluginChoice, PluginMenu, Purpose, Row, matches_query};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::TextField;
use crate::widgets::{self, theme};

const GAP: Pixels = px(8.);
/// Of the thumb beside the list, with the space before it.
const RAIL: Pixels = px(10.);
const SEARCH: Pixels = px(30.);
const FILTERS: Pixels = px(27.);
/// How many rows it shows at once, and how few are still a list.
const ROWS: RangeInclusive<usize> = 5..=9;
/// Where a longer name can be cut, it is said beside the pointer.
const LONG_NAME: usize = 20;

impl PluginMenu {
    /// `chosen` is `None` for an empty track.
    pub fn for_new_track(
        chosen: Option<&PluginChoice>,
        catalog: Rc<PluginCatalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chosen = chosen.map(|choice| choice.key.clone());
        let field = cx.new(|cx| TextField::new(t!("Search Plug-ins"), cx).bare());
        let rows = *ROWS.end();
        Self::with(
            Purpose::NewTrack { chosen, rows },
            field,
            catalog,
            window,
            cx,
        )
    }

    /// Ends the list before the lower edge of the window, if there is so much `room` down
    /// to that. `false` says that hardly anything would be left. It needs another place.
    pub fn fit_into(&mut self, room: Pixels) -> bool {
        let frame = (px(1.) + GAP) * 2. + SEARCH + FILTERS + GAP * 2.;
        let fitting = ((room - frame) / self.purpose.row_height()).max(0.) as usize;
        let fits = fitting >= self.all_rows().min(*ROWS.start());
        if let Purpose::NewTrack { rows, .. } = &mut self.purpose {
            *rows = if fits { fitting } else { usize::MAX }.min(*ROWS.end());
        }
        fits
    }

    /// Without a search or a group.
    fn all_rows(&self) -> usize {
        let choices = self.catalog.choices.iter();
        1 + choices.filter(|p| self.purpose.fits(p)).count()
    }

    // ---- what it lists -----------------------------------------------------

    /// Each one once: Moss's own, the starred ones, the others. What is found, or is in a
    /// group, begins with the starred ones.
    pub(super) fn instruments(&self, query: &str) -> Vec<Row> {
        let favorites = &self.catalog.favorites;
        let is_everything = self.folder.is_none() && query.is_empty();
        let is_listed = |p: &PluginChoice| match &self.folder {
            None => matches_query(p, query),
            Some(Row::Group(name)) => {
                (favorites.group(name)).is_ok_and(|group| group.contains(&p.key))
            }
            Some(_) => favorites.is_starred(&p.key),
        };
        let choices = self.catalog.choices.iter().enumerate();
        let choices = choices.filter(|(_, p)| self.purpose.fits(p) && is_listed(p));
        let empty = [
            Row::Empty.name(&self.catalog),
            Row::Empty.label(&self.catalog),
        ];
        let empty = empty.map(|word| word.to_lowercase().contains(query));
        let empty = (self.folder.is_none() && empty.contains(&true)).then_some(Row::Empty);
        let mut rows: Vec<_> = (empty.into_iter())
            .chain(choices.map(|(i, _)| Row::Plugin(i)))
            .collect();
        rows.sort_by_cached_key(|row| {
            let choice = row.choice(&self.catalog);
            // They stay as they are in the catalogue.
            if is_everything && choice.is_none_or(PluginChoice::comes_with_moss) {
                return (false, false, String::new());
            }
            let is_starred = choice.is_some_and(|choice| favorites.is_starred(&choice.key));
            (true, !is_starred, row.name(&self.catalog).to_lowercase())
        });
        rows
    }

    pub(super) fn chosen_row(&self) -> Option<usize> {
        let Purpose::NewTrack { chosen, .. } = &self.purpose else {
            return None;
        };
        let key = |row: &Row| row.choice(&self.catalog).map(|choice| &choice.key);
        self.rows.iter().position(|row| key(row) == chosen.as_ref())
    }

    /// All, Favorites, and the groups that have an instrument.
    fn filters(&self) -> Vec<Option<Row>> {
        let choices = self.catalog.choices.iter();
        let groups = self.catalog.favorites.groups().iter();
        let groups = groups.filter(|group| {
            (choices.clone()).any(|p| self.purpose.fits(p) && group.contains(&p.key))
        });
        let mut filters = vec![None, Some(Row::Favorites)];
        filters.extend(groups.map(|group| Some(Row::Group(group.name().into()))));
        // Its last instrument can have left it.
        if !filters.contains(&self.folder) {
            filters.push(self.folder.clone());
        }
        filters
    }

    fn filter(&mut self, folder: Option<Row>, cx: &mut Context<Self>) {
        self.folder = folder;
        if !self.field.read(cx).text().is_empty() {
            (self.field).update(cx, |field, cx| field.set_value(String::new(), false, cx));
        }
        self.refresh(cx);
    }

    /// Also if there are more groups than have room.
    pub(super) fn show_filter(&self) {
        let filters = self.filters();
        let chosen = filters.iter().position(|folder| *folder == self.folder);
        self.filter_scroll.scroll_to_item(chosen.unwrap_or(0));
    }

    /// The one beside it, and round again.
    pub(super) fn next_filter(&mut self, to_the_right: bool, cx: &mut Context<Self>) {
        let mut filters = self.filters();
        let now = filters.iter().position(|folder| *folder == self.folder);
        let step = if to_the_right { 1 } else { filters.len() - 1 };
        let next = (now.unwrap_or(0) + step) % filters.len();
        self.filter(filters.swap_remove(next), cx);
    }

    // ---- drawing -----------------------------------------------------------

    pub(super) fn browser(&self, size: Size<Pixels>, cx: &Context<Self>) -> Div {
        // As high as with all of them, so that it does not jump while somebody types.
        let rows = self.all_rows().min(self.purpose.rows_in_view());
        let height = self.purpose.row_height() * rows as f32;
        let height = height.min(size.height - px(100.));
        let list = div().relative().h(height).pr(RAIL);
        let list = match self.rows.is_empty() {
            true => {
                let nothing = match &self.folder {
                    Some(Row::Favorites) => {
                        t!("Click the star of a plug-in to add it here.")
                    }
                    _ => t!("No matching plug-ins"),
                };
                list.child(
                    widgets::text("no-plugins", nothing)
                        .p(px(24.))
                        .text_center()
                        .text_color(rgb(0xc9cdce)),
                )
            }
            false => list
                .child(self.list(cx).size_full())
                .children(self.rail(height, cx)),
        };
        div()
            .debug_selector(|| "browser".into())
            .w(px(340.).min(size.width))
            .p(GAP)
            .gap(GAP)
            .rounded(px(11.))
            .border_1()
            .border_color(rgba(0xffffff30))
            .bg(theme::capsule())
            .shadow(vec![
                BoxShadow::new(px(0.), px(1.), rgba(0x000000aa).into()).blur_radius(px(3.)),
                BoxShadow::new(px(0.), px(12.), rgba(0x00000099).into()).blur_radius(px(28.)),
            ])
            .child(self.search_box(cx))
            .child(self.filter_row(cx))
            .child(list)
    }

    fn search_box(&self, cx: &Context<Self>) -> Div {
        let grey = rgb(0xafb3b5).into();
        let clear = div()
            .id("clear-search")
            .debug_selector(|| "clear-search".into())
            .relative()
            .flex_none()
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.filter(None, cx)))
            .child(icon(Icon::Close, 16., grey));
        div()
            .h(SEARCH)
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme::accent())
            .bg(rgb(0x141617))
            .text_size(px(12.))
            .text_color(gpui::white())
            .child(icon(Icon::Search, 15., grey))
            .child(div().flex_1().min_w_0().h_full().child(self.field.clone()))
            .when(!self.field.read(cx).text().is_empty(), |row| {
                row.child(widgets::findable(clear, "clear-search", t!("Clear")))
            })
    }

    fn filter_row(&self, cx: &Context<Self>) -> Stateful<Div> {
        let filters = self.filters().into_iter().enumerate();
        div()
            .id("filters")
            .debug_selector(|| "filters".into())
            .flex_none()
            .h(FILTERS)
            .flex()
            .gap(px(4.))
            .overflow_x_scroll()
            .track_scroll(&self.filter_scroll)
            .children(filters.map(|(index, folder)| self.filter_button(index, folder, cx)))
    }

    fn filter_button(
        &self,
        index: usize,
        folder: Option<Row>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let all = n!("All");
        let (name, label) = match &folder {
            Some(folder) => (folder.name(&self.catalog), folder.label(&self.catalog)),
            None => (all.0, all.look_up()),
        };
        let (name, label) = (name.to_owned(), label.to_owned());
        let is_chosen = folder == self.folder;
        let star = (folder == Some(Row::Favorites)).then(|| {
            let colour = if is_chosen { 0xe6b840 } else { 0xc9cdce };
            icon(Icon::StarFilled, 15., rgb(colour).into())
        });
        let group = match &folder {
            Some(Row::Group(name)) => Some(name.clone()),
            _ => None,
        };
        let button = div()
            .id(("filter", index))
            .debug_selector(|| format!("filter-{name}"))
            .relative()
            // They share the row, as long as there is more room than they need.
            .flex_grow(1.)
            .flex_shrink_0()
            .max_w(px(180.))
            .px(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded(px(6.))
            .border_1()
            .text_size(px(12.))
            .cursor_pointer()
            .map(|button| match is_chosen {
                true => button
                    .border_color(rgba(0xffffff19))
                    .bg(rgb(0x494c4e))
                    .text_color(gpui::white()),
                false => button
                    .border_color(rgba(0xffffff09))
                    .bg(theme::panel())
                    .text_color(rgb(0xcfd2d3))
                    .hover(|button| button.bg(rgb(0x404345))),
            })
            .on_click(cx.listener(move |this, _, _, cx| this.filter(folder.clone(), cx)))
            .when_some(group, |button, group| {
                button.on_any_mouse_down(cx.listener(
                    move |this, event: &MouseDownEvent, window, cx| {
                        if widgets::wants_menu(event) {
                            let subject = this.group_subject(&group);
                            this.open_context(subject, event.position, window, cx);
                        }
                    },
                ))
            })
            .children(star)
            .child(div().min_w_0().truncate().child(label.clone()));
        widgets::findable(button, "plugin-filter", label)
    }

    fn group_subject(&self, group: &str) -> crate::favorites::Subject {
        let shown = self
            .filters()
            .into_iter()
            .filter_map(|filter| match filter {
                Some(Row::Group(name)) => Some(name),
                _ => None,
            });
        crate::favorites::Subject::Group(group.to_owned(), shown.collect())
    }

    pub(super) fn instrument_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let choice = self.rows[index].choice(&self.catalog);
        let is_marked = index == self.selected;
        let name = choice.map_or(t!("Empty"), PluginChoice::plain_name);
        let highlight = HighlightStyle {
            color: Some(gpui::white()),
            font_weight: Some(FontWeight(750.)),
            ..Default::default()
        };
        let found = found_in(name, &self.query(cx));
        let tip = (name.chars().count() > LONG_NAME).then(|| widgets::tip(name.to_owned()));
        let name = StyledText::new(SharedString::from(name.to_owned()))
            .with_highlights(found.into_iter().map(|range| (range, highlight)));
        let (shape, size) = shape(choice);
        let badge = div()
            .flex_none()
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(rgba(0xffffff0c))
            .bg(theme::panel())
            .child(icon(shape, size, rgb(0xc9cdce).into()));
        let format = div()
            .flex_none()
            .w(px(64.))
            .text_right()
            .text_size(px(11.))
            .text_color(rgb(if is_marked { 0xd7e7cd } else { 0xafb3b5 }))
            .child(choice.map_or("", PluginChoice::format_label));
        let tick = div().flex_none().w(px(20.)).flex().justify_center();
        let tick = tick.when(self.chosen_row() == Some(index), |tick| {
            tick.child(icon(Icon::Check, 16., rgb(0xacf080).into()))
        });
        let star = self.star(index, 18., cx);
        self.row_frame(index, cx)
            .pl(GAP)
            .pr(px(4.))
            .rounded(px(6.))
            .text_size(px(12.))
            .when(is_marked, |row| row.text_color(gpui::white()))
            .when(!is_marked, |row| row.hover(|row| row.bg(rgba(0xffffff0e))))
            .when_some(tip, |row, tip| row.tooltip(tip))
            .child(badge)
            .child(
                div()
                    .ml(GAP)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    // What is found is bolder than GPUI measures it, and needs some of this.
                    .pr(GAP)
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(format)
            .child(tick.ml(GAP))
            .child(
                div()
                    .flex_none()
                    .w(px(26.))
                    .flex()
                    .justify_center()
                    .children(star),
            )
    }

    // ---- the thumb beside the list -----------------------------------------

    /// How far the list can scroll, and how high the thumb is.
    fn travel(&self, height: Pixels) -> Option<(Pixels, Pixels)> {
        let all = self.purpose.row_height() * self.rows.len() as f32;
        (all > height).then(|| (all - height, height * (height / all)))
    }

    /// macOS can hide its own, so this one is always there.
    fn rail(&self, height: Pixels, cx: &Context<Self>) -> Option<Div> {
        let (range, thumb) = self.travel(height)?;
        let list = self.scroll.0.borrow().base_handle.clone();
        // The list scrolls to the marked row when it is laid out, just before this.
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let done = (-list.offset().y / range).clamp(0., 1.);
                let mut place = bounds;
                place.origin.y += (height - thumb) * done;
                place.size.height = thumb;
                window.paint_quad(fill(place, rgb(0x787c7e)).corner_radii(px(4.)));
            },
        );
        let view = cx.weak_entity();
        let track = widgets::pointer_tracker(move |position, _, cx| {
            let _ = view.update(cx, |this, cx| match position {
                Some(position) => this.drag_thumb(position.y, height, cx),
                None => {
                    this.grip = None;
                    cx.notify();
                }
            });
        });
        let rail = div()
            .debug_selector(|| "rail".into())
            .absolute()
            .top_0()
            .right_0()
            .w(px(5.))
            .h(height)
            .rounded(px(4.))
            .bg(rgba(0x10111299))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.drag_thumb(event.position.y, height, cx);
                }),
            )
            .child(drawing.size_full())
            .when(self.grip.is_some(), |rail| rail.child(track));
        Some(rail)
    }

    fn drag_thumb(&mut self, y: Pixels, height: Pixels, cx: &mut Context<Self>) {
        let Some((range, thumb)) = self.travel(height) else {
            return;
        };
        let list = self.scroll.0.borrow().base_handle.clone();
        let (y, room) = (y - list.bounds().top(), height - thumb);
        let top = room * (-list.offset().y / range);
        // A press beside the thumb brings its middle there.
        let grip = *(self.grip).get_or_insert(match (top..top + thumb).contains(&y) {
            true => y - top,
            false => thumb / 2.,
        });
        let done = ((y - grip) / room).clamp(0., 1.);
        list.set_offset(point(px(0.), -range * done));
        cx.notify();
    }
}

/// With its size, as some fill their grid and others have a margin in it.
fn shape(choice: Option<&PluginChoice>) -> (Icon, f32) {
    match choice.map(|choice| choice.native) {
        None => (Icon::Plus, 18.),
        Some(Some(Instrument::Synth | Instrument::WaveSynth)) => (Icon::Sine, 16.),
        Some(Some(Instrument::Drums)) => (Icon::Pads, 16.),
        Some(Some(Instrument::Sampler)) => (Icon::Wave, 18.),
        Some(None) => (Icon::Keys, 18.),
    }
}

/// Where the words of a search are in a name, from the left to the right.
fn found_in(name: &str, query: &str) -> Vec<Range<usize>> {
    // With the other letters the places could be different.
    let name = name.to_ascii_lowercase();
    let mut found: Vec<_> = (query.split_whitespace())
        .filter_map(|word| name.find(word).map(|at| at..at + word.len()))
        .collect();
    found.sort_by_key(|range| range.start);
    found.dedup_by(|next, last| {
        let overlaps = next.start <= last.end;
        if overlaps {
            last.end = last.end.max(next.end);
        }
        overlaps
    });
    found
}

#[test]
fn what_is_found_is_marked_without_overlaps() {
    let marked = |name: &'static str, query| -> Vec<&str> {
        let found = found_in(name, query).into_iter();
        found.map(|range| &name[range]).collect()
    };
    assert_eq!(marked("Amber Piano", "pi"), ["Pi"]);
    assert_eq!(marked("Amber Piano", "piano am vst3"), ["Am", "Piano"]);
    assert_eq!(marked("Pianissimo", "ani pia"), ["Piani"]);
    assert_eq!(marked("Übung Orgel", "org"), ["Org"]);
}

#[gpui::test]
fn a_long_list_begins_at_what_is_chosen_and_the_thumb_moves_it(cx: &mut gpui::TestAppContext) {
    use gpui::Modifiers;
    let mut catalog = PluginCatalog::default();
    let plugin = |number: u8| PluginChoice {
        key: moss_plugin_host::PluginId::from([number; 16]).to_string(),
        name: format!("Organ {number} (VST3)"),
        vendor: "Test".into(),
        category: "Other".into(),
        instrument: true,
        built_in: None,
        midi: None,
        native: None,
    };
    catalog.choices.extend((10..50).map(plugin));
    let chosen = plugin(40);
    let (_, cx) = cx.add_window_view(|window, cx| {
        PluginMenu::for_new_track(Some(&chosen), Rc::new(catalog), window, cx)
    });
    cx.simulate_resize(gpui::size(px(400.), px(600.)));
    let is_shown = |cx: &mut gpui::VisualTestContext, row| cx.debug_bounds(row).is_some();
    assert!(is_shown(cx, "menu-Organ 40 (VST3)") && !is_shown(cx, "menu-Empty"));
    let rail = cx.debug_bounds("rail").unwrap();
    let none = Modifiers::default();
    let drag = |cx: &mut gpui::VisualTestContext, from, to| {
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
    };
    // A press beside the thumb brings it there.
    let middle = rail.center();
    drag(cx, middle, middle - point(px(0.), px(200.)));
    assert!(is_shown(cx, "menu-Empty") && !is_shown(cx, "menu-Organ 40 (VST3)"));
    let thumb = rail.origin + point(px(2.), px(10.));
    drag(cx, thumb, thumb + point(px(0.), px(300.)));
    assert!(is_shown(cx, "menu-Organ 49 (VST3)"));
    // The pointer has let go of it.
    cx.simulate_mouse_move(thumb, None, none);
    assert!(is_shown(cx, "menu-Organ 49 (VST3)"));
}
