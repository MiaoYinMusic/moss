//! The menu of the tables: a column for each category, and a small picture of each table. The one of
//! the drawings that an LFO can begin with, and those of the Matrix.

use super::lfo::DRAWINGS;
use super::stage::curve;
use super::*;
use gpui::{Deferred, deferred};
use moss_project_session::wave_synth::{CATEGORIES, table_sketch};
use widgets::{MenuKey, MenuKeys};

/// The knobs that choose a table.
pub(in crate::effect_panel) const TABLES: &[u16] = &[4101, 4131];

/// One column, and one line of it.
const COLUMN: f32 = 180.;
const LINE: f32 = 26.;

/// What a menu is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Of {
    /// The knob of a table.
    Table(u16),
    /// The shape of an LFO, for its drawings.
    Drawing(u16),
    /// What the Matrix chooses, and where the menu is.
    Matrix(matrix::Cell, Pos),
}

pub(in crate::effect_panel) struct WaveMenu {
    pub(super) of: Of,
    /// Of the cells, row by row.
    pub(super) keys: MenuKeys,
    pictures: Vec<std::rc::Rc<[f32]>>,
}

pub(super) fn names() -> &'static [&'static str] {
    parameter(TABLES[0]).items().unwrap_or_default()
}

/// The place of the category of a table.
pub(super) fn category(table: usize) -> usize {
    let found = CATEGORIES.iter().rposition(|(_, first)| *first <= table);
    found.unwrap_or(0)
}

/// Where a table is: its column and its row.
fn place(table: usize) -> (usize, usize) {
    let column = category(table);
    (column, table - CATEGORIES[column].1)
}

fn cell(table: usize) -> usize {
    let (column, row) = place(table);
    row * CATEGORIES.len() + column
}

/// The table in each cell. The columns are not equally long.
fn tables() -> Vec<Option<usize>> {
    let last = (0..names().len()).map(cell).max().unwrap_or(0);
    let mut cells = vec![None; last + 1];
    (0..names().len()).for_each(|table| cells[cell(table)] = Some(table));
    cells
}

impl Panel {
    /// The tables of this knob.
    pub(in crate::effect_panel) fn open_tables(&mut self, id: u16, cx: &mut Context<Self>) {
        // One that only a newer Moss has is not in the menu.
        let table = (self.value(id, cx) as usize).min(names().len() - 1);
        self.open_menu(Of::Table(id), Some(cell(table)), cx);
    }

    /// With a mark on this cell.
    pub(super) fn open_menu(&mut self, of: Of, marked: Option<usize>, cx: &mut Context<Self>) {
        let count = match of {
            Of::Table(_) => names().len(),
            _ => 0,
        };
        self.menu = Some(WaveMenu {
            of,
            keys: marked.map_or_else(MenuKeys::default, MenuKeys::at),
            pictures: (0..count)
                .map(|table| table_sketch(table, 50., 32).into())
                .collect(),
        });
        cx.notify();
    }

    pub(in crate::effect_panel) fn close_wave_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    /// Returns false if no menu is open.
    pub(in crate::effect_panel) fn wave_menu_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = &self.menu else {
            return false;
        };
        let (cells, columns) = match menu.of {
            Of::Table(_) => (tables(), CATEGORIES.len()),
            Of::Drawing(_) => ((0..DRAWINGS.len()).map(Some).collect(), 1),
            Of::Matrix(cell, _) => cell.items(),
        };
        let enabled: Vec<_> = cells.iter().map(Option::is_some).collect();
        match menu.keys.press_in_columns(event, &enabled, columns) {
            Some(MenuKey::Choose(cell)) => {
                if let Some(item) = cells[cell] {
                    self.choose_item(item, cx);
                }
            }
            Some(MenuKey::Close) => self.close_wave_menu(cx),
            None => cx.notify(),
        }
        true
    }

    fn choose_item(&mut self, item: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else { return };
        match menu.of {
            Of::Table(id) => (self.parameters).update(cx, |p, cx| p.choose(id, item, cx)),
            Of::Drawing(id) => {
                let mut lfos = sources::ENVELOPES..sources::TILES;
                if let Some(lfo) = lfos.find(|source| sources::first_id(*source) == id) {
                    self.refused = None;
                    self.draw_lfo(lfo, lfo::drawing(item), cx);
                }
            }
            Of::Matrix(cell, _) => self.choose_cell(cell, item, cx),
        }
        cx.notify();
    }

    pub(super) fn menu_box(&self, frame: Frame, cx: &Context<Self>) -> Div {
        placed(frame)
            .occlude()
            .bg(theme::panel())
            .rounded(px(8.))
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|p, _, _, cx| p.close_wave_menu(cx)))
    }

    pub(super) fn menu_line(
        &self,
        id: String,
        name: impl Into<gpui::SharedString>,
        item: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (selector, name) = (id.clone(), name.into());
        widgets::findable(div().relative(), id.clone(), name.clone())
            .size_full()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(4.))
            .cursor_pointer()
            .id(gpui::SharedString::from(id.clone()))
            .debug_selector(move || selector.clone())
            .accessibility_id(id)
            .role(gpui::Role::MenuItem)
            .aria_label(name)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, _, cx| p.choose_item(item, cx)),
            )
    }

    /// The drawings for the LFO with this shape, below their button in a card so wide.
    pub(super) fn drawing_menu(&self, id: u16, width: f32, cx: &Context<Self>) -> Option<Deferred> {
        let menu = self
            .menu
            .as_ref()
            .filter(|menu| menu.of == Of::Drawing(id))?;
        let lines = DRAWINGS.iter().enumerate().map(|(n, name)| {
            let name = words::text("drawing", name.0);
            let line = self.menu_line(format!("drawing-{n}"), name, n, cx);
            let line = menu.keys.line(n, line.child(name));
            area(5., 5. + LINE * n as f32, 118., LINE - 1.).child(line)
        });
        let height = LINE * DRAWINGS.len() as f32 + 11.;
        let frame = (width - 142., 38., 130., height);
        Some(deferred(self.menu_box(frame, cx).children(lines)))
    }

    /// The menu of this knob, if it is open.
    pub(super) fn table_menu(&self, id: u16, cx: &Context<Self>) -> Option<Deferred> {
        let menu = self.menu.as_ref().filter(|menu| menu.of == Of::Table(id))?;
        let chosen = self.value(id, cx) as usize;
        let rows = tables().len().div_ceil(CATEGORIES.len());
        let size = (
            COLUMN * CATEGORIES.len() as f32 + 12.,
            LINE * rows as f32 + 40.,
        );
        let titles = CATEGORIES.iter().enumerate().map(|(column, (name, _))| {
            let title = area(16. + COLUMN * column as f32, 8., COLUMN - 20., 20.);
            let title = title.text_size(px(11.)).text_color(theme::text_dim());
            title.child(words::text("", name))
        });
        let lines = names().iter().enumerate().map(|(table, name)| {
            let (column, row) = place(table);
            let name = words::text("", name);
            let picture = menu.pictures[table].clone();
            let color = match table == chosen {
                true => theme::accent(),
                false => theme::text(),
            };
            let sketch = canvas(
                |_, _, _| (),
                move |b: Rect, (), w, _| {
                    let last = (picture.len() - 1) as f32;
                    let place = |(i, y): (usize, &f32)| {
                        let (x, y) = (i as f32 / last, 0.5 - 0.42 * y);
                        b.origin + point(b.size.width * x, b.size.height * y)
                    };
                    let points: Vec<_> = picture.iter().enumerate().map(place).collect();
                    if let Some((path, color)) = curve(&points, 1.2, color) {
                        w.paint_path(path, color);
                    }
                },
            );
            let line = self
                .menu_line(format!("wavetable-{table}"), name, table, cx)
                .text_color(color)
                .child(sketch.w(px(44.)).h(px(16.)))
                .child(div().truncate().child(name));
            let (x, y) = (6. + COLUMN * column as f32, 32. + LINE * row as f32);
            area(x, y, COLUMN - 4., LINE - 1.).child(menu.keys.line(cell(table), line))
        });
        // Below its button, over the whole oscillator.
        let frame = (24., 246., size.0, size.1);
        Some(deferred(
            self.menu_box(frame, cx).children(titles).children(lines),
        ))
    }
}
