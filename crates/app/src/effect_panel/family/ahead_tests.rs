//! Pictures that are made behind the window, because they take longer than a frame.

use super::*;
use gpui::{TestAppContext, VisualTestContext};
use live::{Job, Live, Made, Picture};
use std::sync::{Arc, Mutex};

const SIZE: u16 = 1;

/// Each job is the number that it was made for, and each result comes with its thing.
#[derive(Default)]
struct Waves {
    begun: Arc<Mutex<Vec<f64>>>,
    arrived: Arc<Mutex<Vec<(u128, f64)>>>,
}

impl Alive for Waves {
    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }

    fn ahead(&self, shown: &Shown) -> Option<Job> {
        let about = shown.open.chosen?;
        let size = shown.values[&SIZE];
        let begun = self.begun.clone();
        let make = move || -> Made {
            begun.lock().unwrap().push(size);
            Box::new((about, size))
        };
        Some(Job {
            about,
            of: vec![size],
            make: Box::new(make),
        })
    }

    fn arrive(&mut self, made: Made) {
        let made = *made.downcast().expect("what `ahead` makes");
        self.arrived.lock().unwrap().push(made);
    }
}

static WAVES: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    stage: |panel, _, cx| {
        let arrived = panel.own::<Waves>(cx).arrived.lock().unwrap().len();
        div().child(
            div()
                .size_full()
                .debug_selector(move || format!("arrived-{arrived}")),
        )
    },
    cards: |_, _, _| div(),
    notes: |_| BTreeMap::new(),
    live: || Box::new(Waves::default()),
    ..stand::EMPTY
};

struct Desk<'a> {
    panels: Entity<Panels>,
    begun: Arc<Mutex<Vec<f64>>>,
    arrived: Arc<Mutex<Vec<(u128, f64)>>>,
    cx: &'a mut VisualTestContext,
}

impl<'a> Desk<'a> {
    /// A window that shows thing 1, in which a job for the size 50 runs.
    fn new(cx: &'a mut TestAppContext) -> Self {
        let (panels, cx) = cx.add_window_view(|_, cx| {
            let mut panels = Panels::default();
            panels.open_as(data("Hall"), Some(&WAVES), cx);
            panels
        });
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
        let (begun, arrived) = cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            let own = panel.own::<Waves>(cx);
            (own.begun.clone(), own.arrived.clone())
        });
        let mut desk = Self {
            panels,
            begun,
            arrived,
            cx,
        };
        desk.set(50.);
        desk.choose(1);
        assert!(desk.begun().is_empty() && desk.has_job());
        desk
    }

    fn set(&mut self, size: f64) {
        let values = BTreeMap::from([(SIZE, size)]);
        self.panels
            .update(self.cx, |p, cx| p.set_values(7, &values, cx));
        self.draw();
    }

    fn choose(&mut self, thing: u128) {
        let panel = self.panel();
        panel.update(self.cx, |p, cx| {
            let chosen = Some(thing);
            p.show(Open { chosen, ..p.open }, cx);
        });
        self.draw();
    }

    fn panel(&self) -> Entity<Panel> {
        (self.cx).read(|cx| self.panels.read(cx).get(7).unwrap().panel.clone())
    }

    /// A picture while the job behind the window goes on.
    fn draw(&mut self) {
        self.cx.update(|w, cx| w.draw(cx).clear(cx));
    }

    fn has_job(&self) -> bool {
        let panel = self.panel();
        self.cx.read(|cx| {
            let (_, live) = panel.read(cx).family.as_ref().unwrap();
            live.read(cx).job.is_some()
        })
    }

    fn begun(&self) -> Vec<f64> {
        self.begun.lock().unwrap().clone()
    }

    fn arrived(&self) -> Vec<(u128, f64)> {
        self.arrived.lock().unwrap().clone()
    }
}

fn data(preset: &str) -> PanelData {
    let device = Face::Fx(Effect::Reverb);
    let sound = Sound {
        device: Some(device),
        name: preset.into(),
        ..Sound::default()
    };
    stand::data(device, 7, sound)
}

#[gpui::test]
fn ten_wishes_while_a_job_runs_lead_to_one_more_job(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for step in 1..=10 {
        desk.set(50. + f64::from(step));
    }
    desk.cx.run_until_parked();
    assert_eq!(desk.begun(), [50., 60.]);
    assert_eq!(desk.arrived(), [(1, 50.), (1, 60.)]);
    assert!(!desk.has_job(), "an idle window has none");
    desk.set(60.);
    desk.choose(1);
    assert!(!desk.has_job(), "nothing is made again");
}

/// A grip or a name can stand where the wave ends.
#[gpui::test]
fn the_controls_are_drawn_with_a_result(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    assert!(desk.cx.debug_bounds("arrived-0").is_some());
    desk.cx.run_until_parked();
    assert_eq!(desk.arrived(), [(1, 50.)]);
    assert!(desk.cx.debug_bounds("arrived-1").is_some());
}

#[gpui::test]
fn a_result_for_a_closed_window_is_dropped(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    desk.panels.update(desk.cx, |p, cx| p.close(7, cx));
    desk.cx.run_until_parked();
    assert_eq!(desk.arrived(), []);
    // The next time it begins anew.
    desk.panels
        .update(desk.cx, |p, cx| p.open_as(data("Hall"), Some(&WAVES), cx));
    desk.cx.run_until_parked();
    assert!(!desk.has_job());
}

#[gpui::test]
fn an_old_result_never_draws_over_a_new_one(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.choose(2);
    assert_eq!(desk.arrived(), []);
    desk.cx.run_until_parked();
    assert_eq!(desk.arrived(), [(2, 50.)], "that of thing 1 is let go");

    desk.set(70.);
    assert!(desk.has_job());
    let hall = desk.arrived();
    desk.panels
        .update(desk.cx, |p, cx| p.set_data(vec![data("Room")], cx));
    desk.draw();
    desk.cx.run_until_parked();
    let room: Vec<_> = desk.arrived().split_off(hall.len());
    assert_eq!(
        room.len(),
        1,
        "that of the other preset is let go: {room:?}"
    );
    assert!(!desk.has_job());
}

/// Back at the thing whose result was let go, it is made once more.
#[gpui::test]
fn what_was_let_go_is_made_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.choose(2);
    desk.cx.run_until_parked();
    desk.choose(1);
    desk.cx.run_until_parked();
    assert_eq!(desk.arrived(), [(2, 50.), (1, 50.)]);
}

#[gpui::test]
fn what_was_let_go_between_two_pictures_is_made_again(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    let panel = desk.panel();
    let live = (desk.cx).read(|cx| panel.read(cx).family.as_ref().unwrap().1.clone());
    let values = (desk.cx).read(|cx| panel.read(cx).parameters.read(cx).values().clone());
    let data = data("Hall");
    live.update(desk.cx, |live, cx| {
        let show = |live: &mut Live, thing, cx: &mut Context<Live>| {
            let open = Open {
                chosen: Some(thing),
                ..Open::default()
            };
            live.follow(&values, &data, false, open, false, cx);
        };
        show(live, 2, cx);
        live.arrive(&("Hall".into(), 1), Box::new((1_u128, 50.)), cx);
        show(live, 1, cx);
    });
    desk.cx.run_until_parked();
    assert_eq!(desk.arrived(), [(1, 50.)]);
}
