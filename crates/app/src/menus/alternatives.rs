//! The menu of a tab in the title row, and the one with the alternatives that have no tab.

use super::*;

/// One that also needs the window.
fn act(
    label: impl Into<SharedString>,
    run: impl Fn(&mut ProjectWindow, &mut Window, &mut Context<ProjectWindow>) + 'static,
) -> Item {
    Item {
        run: Rc::new(run),
        ..choice(label, false, |_, _| {})
    }
}

impl ProjectWindow {
    pub(super) fn alternative_items(&self, id: ChangeId, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let open = self.document.read(cx).session().editor().alternative();
        let rename = match id {
            ChangeId::MAIN => dimmed("Rename"),
            _ => act("Rename", move |shell, window, cx| {
                shell.rename_tab(id, window, cx);
            }),
        };
        let delete = match id == open || id == ChangeId::MAIN {
            true => dimmed("Delete"),
            false => choice("Delete", false, move |shell, cx| {
                (shell.document).update(cx, |w, cx| {
                    w.change(cx, |session| session.delete_alternative(id))
                });
            }),
        };
        vec![
            vec![rename, delete],
            vec![command::<EditAlternatives>(false)],
        ]
    }

    pub(super) fn more_alternatives(&self) -> Vec<Item> {
        let rest = self.title_row.rest.iter().cloned();
        rest.map(|it| match it.needs_update {
            true => dimmed(it.name),
            false => act(it.name, move |shell, window, cx| {
                shell.open_tab(it.id, window, cx);
            }),
        })
        .collect()
    }
}
