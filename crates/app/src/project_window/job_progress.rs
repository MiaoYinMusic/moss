//! What takes time: a small ring in the control bar, and a list of it all while the
//! pointer is on the ring.

use std::f32::consts::TAU;
use std::time::Duration;

use gpui::{
    AnyView, App, Bounds, Context, Div, Entity, PathBuilder, Pixels, Render, WeakEntity, Window,
    canvas, div, point, prelude::*, px,
};
use moss_project_session::{Job, JobKind};

use crate::project_window::ProjectWindow;
use crate::widgets::Floating;
use crate::{widgets, widgets::theme};

pub const RING: f32 = 18.0;
const LINE: f32 = 2.0;
/// So that something can be seen of a ring that has just begun.
const LEAST: f32 = 0.06;
/// How many have a line of their own in the list.
const LISTED: usize = 8;

/// What the session works on, and how much of it is done since it was last idle.
#[derive(Default)]
pub struct JobProgress {
    jobs: Vec<Job>,
    finished: usize,
}

impl JobProgress {
    pub fn new(jobs: Vec<Job>) -> Self {
        Self { jobs, finished: 0 }
    }

    pub fn set(&mut self, jobs: Vec<Job>) {
        let is_same = |a: &Job, b: &Job| (a.kind, &a.name) == (b.kind, &b.name);
        let is_over =
            |old: &&Job| old.kind != JobKind::Bouncing && !jobs.iter().any(|new| is_same(old, new));
        // A single bounce changes its name at each file.
        let bounces = |list: &[Job]| list.iter().filter(|j| j.kind == JobKind::Bouncing).count();
        self.finished = match jobs.is_empty() {
            true => 0,
            false => {
                self.finished
                    + self.jobs.iter().filter(is_over).count()
                    + bounces(&self.jobs).saturating_sub(bounces(&jobs))
            }
        };
        self.jobs = jobs;
    }

    pub fn is_idle(&self) -> bool {
        self.jobs.is_empty()
    }

    /// A bounce or a freeze was asked for and can be cancelled. Everything else happens
    /// by itself.
    pub fn bounce(&self) -> Option<&Job> {
        let is_asked_for = |job: &&Job| matches!(job.kind, JobKind::Bouncing | JobKind::Freezing);
        self.jobs.iter().find(is_asked_for)
    }

    /// Of everything together, so that it does not start again with each job.
    fn done(&self) -> f32 {
        let parts: f32 = self.jobs.iter().map(done).sum();
        (self.finished as f32 + parts) / (self.finished + self.jobs.len()).max(1) as f32
    }
}

pub fn done(job: &Job) -> f32 {
    job.fraction.unwrap_or(0.0).clamp(0.0, 1.0)
}

pub fn title(job: &Job) -> String {
    let name = &job.name;
    let title = match job.kind {
        JobKind::Loading => t!("Loading {job}", job = name),
        JobKind::Importing => t!("Importing {job}", job = name),
        JobKind::Rendering => t!("Rendering {job}", job = name),
        JobKind::Bouncing => t!("Bouncing {job}", job = name),
        JobKind::Freezing => t!("Freezing “{name}”", name),
        JobKind::Sending => t!("Sending {job}", job = name),
        JobKind::Receiving => t!("Receiving {job}", job = name),
    };
    // Some have no name.
    title.trim_end().to_owned()
}

/// Keeps its place free while there is nothing to wait for, so that the buttons next
/// to it stay where they are.
pub fn ring(busy: &JobProgress, cx: &Context<ProjectWindow>) -> Div {
    let place = div().flex_none().size(px(RING));
    if busy.is_idle() {
        return place;
    }
    let done = busy.done().max(LEAST);
    let arc = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint_arc(bounds, done, window),
    );
    let circle = div()
        .size_full()
        .rounded_full()
        .border(px(LINE))
        .border_color(theme::control());
    let ring = div()
        .id("busy")
        .debug_selector(|| "busy".to_owned())
        .size_full()
        .relative()
        // A border is drawn over what is in its element.
        .child(circle)
        .child(arc.absolute().inset_0())
        .tooltip(list(&cx.entity()))
        .tooltip_show_delay(Duration::from_millis(150));
    let names: Vec<_> = busy.jobs.iter().map(title).collect();
    place.child(widgets::findable(
        ring,
        "busy",
        names.join(t!(", " as list)),
    ))
}

/// Clockwise from the top.
fn paint_arc(bounds: Bounds<Pixels>, done: f32, window: &mut Window) {
    let radius = (bounds.size.width - px(LINE)) / 2.0;
    let at = |part: f32| {
        let (sin, cos) = (part * TAU).sin_cos();
        bounds.center() + point(radius * sin, -radius * cos)
    };
    // A whole circle would end where it begins, which is no arc.
    let end = done.min(0.999);
    let mut path = PathBuilder::stroke(px(LINE));
    path.move_to(at(0.0));
    path.arc_to(point(radius, radius), px(0.0), end > 0.5, true, at(end));
    if let Ok(path) = path.build() {
        window.paint_path(path, theme::accent());
    }
}

/// Everything that takes time, and how far it is. It goes on while it is shown.
pub fn list(shell: &Entity<ProjectWindow>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let shell = shell.downgrade();
    widgets::hide_tip_while_menu_is_open(move |_, cx| {
        let shell = shell.clone();
        cx.new(|cx| {
            if let Some(shell) = shell.upgrade() {
                cx.observe(&shell, |_, _, cx| cx.notify()).detach();
            }
            List(shell)
        })
        .into()
    })
}

struct List(WeakEntity<ProjectWindow>);

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = self.0.upgrade();
        let jobs = shell.map_or(Vec::new(), |shell| shell.read(cx).jobs.jobs.clone());
        let more = jobs.len().saturating_sub(LISTED);
        let percent = |job: &Job| {
            let done = job.fraction?;
            Some(format!("{:.0}%", 100.0 * done.clamp(0.0, 1.0)))
        };
        let line = |job: &Job| {
            let words = div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(title(job)))
                .child(
                    div()
                        .font_features(widgets::even_digits())
                        .text_color(theme::text_dim())
                        .child(percent(job).unwrap_or(t!("Waiting").to_owned())),
                );
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(words)
                .child(widgets::progress(done(job)))
        };
        // As far from the pointer as every other tip.
        div().font(widgets::font()).pt(px(20.0)).child(
            div()
                .debug_selector(|| "busy-list".to_owned())
                .w(px(240.0))
                .px(px(10.0))
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .text_xs()
                .text_color(theme::text())
                .floating()
                .rounded_md()
                .children(jobs.iter().take(LISTED).map(line))
                .children((more > 0).then(|| {
                    let text = t!("and {more} more", more);
                    div().text_color(theme::text_dim()).child(text)
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(name: &str, fraction: Option<f32>) -> Job {
        Job {
            kind: JobKind::Rendering,
            name: name.to_owned(),
            fraction,
        }
    }

    #[test]
    fn changing_files_does_not_finish_a_bounce() {
        let jobs = |name| {
            vec![
                Job {
                    kind: JobKind::Bouncing,
                    ..job(name, None)
                },
                job("Waiting", None),
            ]
        };
        let mut busy = JobProgress::new(jobs("Drums"));
        busy.set(jobs("Bass"));
        assert_eq!(busy.finished, 0);
        busy.set(vec![job("Waiting", None)]);
        assert_eq!(busy.done(), 0.5);
    }

    #[test]
    fn a_freeze_can_be_cancelled_like_a_bounce() {
        let freeze = Job {
            kind: JobKind::Freezing,
            ..job("Bass", Some(0.5))
        };
        assert_eq!(title(&freeze), "Freezing “Bass”");
        let mut busy = JobProgress::new(vec![job("Verse", None), freeze.clone()]);
        assert_eq!(busy.bounce(), Some(&freeze));
        busy.set(vec![job("Verse", None)]);
        assert_eq!(busy.finished, 1);
        assert!(busy.bounce().is_none());
    }

    #[test]
    fn the_ring_goes_on_from_one_job_to_the_next() {
        let mut busy = JobProgress::new(vec![job("A", Some(0.5)), job("B", None)]);
        assert_eq!(busy.done(), 0.25);
        busy.set(vec![job("B", Some(0.0))]);
        assert_eq!(busy.done(), 0.5);
        busy.set(vec![job("B", Some(0.5))]);
        assert_eq!(busy.done(), 0.75);
        // After a rest, it starts at the beginning.
        busy.set(vec![]);
        assert!(busy.is_idle());
        busy.set(vec![job("C", None)]);
        assert_eq!(busy.done(), 0.0);
    }
}
