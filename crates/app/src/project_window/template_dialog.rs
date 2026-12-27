//! File > Save as Template: the name, and what may be in the way.

use gpui::{
    Context, DismissEvent, Entity, EventEmitter, Focusable, MouseButton, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use moss_project_session::{Template, TemplateCopy};
use moss_ui_kit::words;

use crate::project_window::ask_to_wait;
use crate::project_window::workspace::Workspace;
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{application, file_dialogs, widgets, widgets::theme};

pub struct TemplateDialog {
    document: Entity<Workspace>,
    name: Entity<TextField>,
    problem: Option<SharedString>,
    /// A question that is on the screen.
    asking: Option<Task<()>>,
    _field: Subscription,
}

impl EventEmitter<DismissEvent> for TemplateDialog {}

impl TemplateDialog {
    /// Proposes the name of the project.
    pub fn new(document: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = document.read(cx).project().name().to_owned();
        let name = cx.new(|cx| TextField::with_value(name, cx));
        name.focus_handle(cx).focus(window, cx);
        let field = cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Changed => {
                this.problem = None;
                cx.notify();
            }
            TextFieldEvent::Confirmed => this.confirm(window, cx),
            TextFieldEvent::Cancelled => cx.emit(DismissEvent),
        });
        Self {
            document,
            name,
            problem: None,
            asking: None,
            _field: field,
        }
    }

    fn complain(&mut self, problem: impl ToString, cx: &mut Context<Self>) {
        self.problem = Some(words::say(&problem.to_string()).into());
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        let session = self.document.read(cx).session();
        let template = match session.template(self.name.read(cx).text()) {
            Ok(template) => template,
            Err(problem) => return self.complain(problem, cx),
        };
        let Some(template) = template.existing() else {
            return self.copy(&template, false, window, cx);
        };
        let question = t!("Replace the template “{name}”?", name = template.name);
        let detail = t!("Projects that began with the old one stay as they are.");
        let buttons = &[n!("Replace"), n!("Cancel")];
        let answer = file_dialogs::ask(&question, Some(detail), buttons, window, cx);
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.asking = None;
                if answer == Some(0) {
                    this.copy(&template, true, window, cx);
                }
            });
        }));
    }

    /// Takes the project as it is in this moment.
    fn copy(
        &mut self,
        template: &Template,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let copy = self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.copy_for(template))
        });
        let copy = match copy {
            Ok(copy) => copy,
            Err(problem) => return self.complain(problem, cx),
        };
        let files = copy.missing();
        if files == 0 {
            return self.save(copy, replace, false, cx);
        }
        let detail = t!(
            "Without them, their regions stay silent in the template for good. \
             Moss can wait, and then save the template by itself."
        );
        let answer = ask_to_wait(files, detail, window, cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Some(0) => this.save(copy, replace, true, cx),
                    Some(1) => this.save(copy, replace, false, cx),
                    _ => {}
                }
            });
        }));
    }

    fn save(&self, copy: TemplateCopy, replace: bool, wait: bool, cx: &mut Context<Self>) {
        application::save_template(copy, replace, wait, self.document.clone(), cx);
        cx.emit(DismissEvent);
    }
}

impl Render for TemplateDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = t!(
            "It has everything that the project has now, and none of its history. \
             Find it in File > New from Template."
        );
        let dialog = div()
            .debug_selector(|| "template".into())
            .occlude()
            .w(px(400.0))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .floating()
            .key_context("TextField")
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t!("Save as Template")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_color(theme::text_dim()).child(t!("Name")))
                    .child(div().flex_1().min_w_0().child(self.name.clone())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(match self.problem {
                        Some(_) => theme::alarm(),
                        None => theme::text_dim(),
                    })
                    .child(self.problem.clone().unwrap_or(hint.into())),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        widgets::button("template-cancel", t!("Cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    )
                    .child(
                        widgets::primary("template-ok", t!("Save"))
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::shade())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(dialog)
    }
}
