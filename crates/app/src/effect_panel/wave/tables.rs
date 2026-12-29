//! The menu of the tables: a column for each category, and a small picture of each table.

use super::stage::curve;
use super::*;
use moss_project_session::wave_synth::{CATEGORIES, table_sketch};
use widgets::{MenuKey, MenuKeys};

/// The knobs that choose a table.
pub(in crate::effect_panel) const TABLES: &[u16] = &[4101, 4131];

/// One column, and one line of it.
const COLUMN: f32 = 172.;
const LINE: f32 = 26.;

pub(in crate::effect_panel) struct TableMenu {
    id: u16,
    /// Of the cells, row by row.
    keys: MenuKeys,
    pictures: Vec<std::rc::Rc<[f32]>>,
}

fn names() -> &'static [&'static str] {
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
fn cells() -> Vec<Option<usize>> {
    let last = (0..names().len()).map(cell).max().unwrap_or(0);
    let mut cells = vec![None; last + 1];
    (0..names().len()).for_each(|table| cells[cell(table)] = Some(table));
    cells
}

impl Panel {
    pub(in crate::effect_panel) fn open_tables(&mut self, id: u16, cx: &mut Context<Self>) {
        let tables = names().len();
        // One that only a newer Moss has is not in the menu.
        let table = (self.value(id, cx) as usize).min(tables - 1);
        self.tables = Some(TableMenu {
            id,
            keys: MenuKeys::at(cell(table)),
            pictures: (0..tables)
                .map(|table| table_sketch(table, 50., 32).into())
                .collect(),
        });
        cx.notify();
    }

    pub(in crate::effect_panel) fn close_tables(&mut self, cx: &mut Context<Self>) {
        if self.tables.take().is_some() {
            cx.notify();
        }
    }

    /// Returns false if the menu is not open.
    pub(in crate::effect_panel) fn tables_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = &self.tables else {
            return false;
        };
        let cells = cells();
        let enabled: Vec<_> = cells.iter().map(Option::is_some).collect();
        match menu
            .keys
            .press_in_columns(event, &enabled, CATEGORIES.len())
        {
            Some(MenuKey::Choose(cell)) => {
                if let Some(table) = cells[cell] {
                    self.choose_table(table, cx);
                }
            }
            Some(MenuKey::Close) => self.close_tables(cx),
            None => cx.notify(),
        }
        true
    }

    fn choose_table(&mut self, table: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.tables.take() {
            let choose = |p: &mut Parameters, cx: &mut Context<_>| p.choose(menu.id, table, cx);
            self.parameters.update(cx, choose);
        }
        cx.notify();
    }

    /// The menu of this knob, if it is open.
    pub(super) fn table_menu(&self, id: u16, cx: &Context<Self>) -> Option<Div> {
        let menu = self.tables.as_ref().filter(|menu| menu.id == id)?;
        let chosen = self.value(id, cx) as usize;
        let rows = cells().len().div_ceil(CATEGORIES.len());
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
            let key = format!("wavetable-{table}");
            let line = widgets::findable(div().relative(), key.clone(), name)
                .size_full()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(color)
                .id(key.clone())
                .debug_selector(move || key.clone())
                .role(gpui::Role::MenuItem)
                .aria_label(name)
                .child(sketch.w(px(44.)).h(px(16.)))
                .child(div().truncate().child(name))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, _, _, cx| p.choose_table(table, cx)),
                );
            let (x, y) = (6. + COLUMN * column as f32, 32. + LINE * row as f32);
            area(x, y, COLUMN - 4., LINE - 1.).child(menu.keys.line(cell(table), line))
        });
        // Below its button, over the whole oscillator.
        Some(
            area(24., 246., size.0, size.1)
                .occlude()
                .bg(theme::panel())
                .rounded(px(8.))
                .border_1()
                .border_color(theme::outline())
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|p, _, _, cx| p.close_tables(cx)))
                .children(titles)
                .children(lines),
        )
    }
}
