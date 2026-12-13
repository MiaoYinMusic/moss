use gpui::Context;
use moss_model::{Command, Project};

/// The open project and its edit history.
pub struct Document {
    project: Project,
    undo: Vec<Command>,
    redo: Vec<Command>,
}

impl Document {
    pub fn new(project: Project) -> Self {
        Self {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// The only way the UI edits the project. Observers are notified.
    pub fn perform(&mut self, command: Command, cx: &mut Context<Self>) {
        match self.project.apply(command.clone()) {
            // It sets what is there already. That must not cost the redo steps.
            Ok(inverse) if inverse == command => {}
            Ok(inverse) => {
                self.undo.push(inverse);
                self.redo.clear();
                cx.notify();
            }
            Err(error) => eprintln!("edit rejected: {error}"),
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        step(&mut self.project, &mut self.undo, &mut self.redo);
        cx.notify();
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        step(&mut self.project, &mut self.redo, &mut self.undo);
        cx.notify();
    }
}

/// Applies the newest command in `from` and files its inverse in `to`.
fn step(project: &mut Project, from: &mut Vec<Command>, to: &mut Vec<Command>) {
    let Some(command) = from.pop() else { return };
    match project.apply(command) {
        Ok(inverse) => to.push(inverse),
        Err(error) => eprintln!("history step rejected: {error}"),
    }
}
