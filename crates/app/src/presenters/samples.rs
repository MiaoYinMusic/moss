//! What the window of a Sampler orders that takes its time: to read files, to find a loop, and to
//! find the keys of samples by their pitch.

use std::path::PathBuf;

use gpui::App;
use moss_project_model::{SlotId, ZoneId};
use moss_project_session::SessionError;
use moss_project_session::{FileImport, SampleSearch, SampleTarget, SampleUse, Session};

use super::effects::Effects;
use crate::effect_panel::{PanelEvent, Running};
use moss_ui_kit::words::Text;

const GONE: Text = n!("Choose a sample that is still in the project.");

/// It goes on if its window closes, and ends with the project.
pub struct Order {
    slot: SlotId,
    /// Without a sample it is for the whole Sampler.
    zone: Option<ZoneId>,
    event: PanelEvent,
    work: Work,
}

enum Work {
    Search(SampleSearch),
    Files(FileImport, SampleUse),
}

impl Order {
    fn start(
        session: &Session,
        event: &PanelEvent,
        files: Vec<PathBuf>,
    ) -> Result<Self, SessionError> {
        let work = match *event {
            PanelEvent::FindLoop(id) => Work::Search(session.find_loop(id, None)?),
            PanelEvent::MapByPitch(slot) => {
                Work::Search(session.map_by_pitch(SlotId::from_raw(slot), None)?)
            }
            PanelEvent::ReplaceSample(id, file) => Work::Files(
                FileImport::start_samples(session, files),
                SampleUse::Instead(id, file),
            ),
            PanelEvent::AddTurns(id) => Work::Files(
                FileImport::start_samples(session, files),
                SampleUse::Turns(id),
            ),
            _ => unreachable!("the window orders only these"),
        };
        let zone = zone_of(event);
        let slot = match *event {
            PanelEvent::MapByPitch(slot) => Some(SlotId::from_raw(slot)),
            _ => zone.and_then(|zone| Some(session.project().zone(zone)?.0)),
        };
        let gone = || SessionError::Say(GONE.0.into());
        Ok(Self {
            slot: slot.ok_or_else(gone)?,
            zone,
            event: event.clone(),
            work,
        })
    }

    fn running(&self) -> Running {
        let done = match &self.work {
            Work::Search(search) => search.progress(),
            Work::Files(files, _) => files.progress(),
        };
        Running {
            event: self.event.clone(),
            percent: (100. * done) as u8,
        }
    }

    /// Nobody has to read why nothing came of it if what it was for is gone.
    fn is_wanted(&self, session: &Session) -> bool {
        let project = session.project();
        match self.zone {
            Some(zone) => project.zone(zone).is_some(),
            None => project.slot(self.slot).is_some(),
        }
    }
}

fn zone_of(event: &PanelEvent) -> Option<ZoneId> {
    match *event {
        PanelEvent::FindLoop(id) | PanelEvent::ReplaceSample(id, _) | PanelEvent::AddTurns(id) => {
            Some(id)
        }
        _ => None,
    }
}

impl Effects {
    /// Begins what this event wants, in the place of what was under way.
    pub fn order(
        &mut self,
        session: &mut Session,
        event: &PanelEvent,
        files: Vec<PathBuf>,
        cx: &mut App,
    ) -> Result<(), SessionError> {
        session.keep_tried()?;
        if let PanelEvent::AddSamples(slot) = *event {
            let target = SampleTarget::Slot(SlotId::from_raw(slot));
            return session.add_zones_from_files(target, &files);
        }
        self.end_order(cx);
        let order = Order::start(session, event, files)?;
        self.show_order(&order, cx);
        self.order = Some(order);
        Ok(())
    }

    /// Whether this is under way. Who wants it a second time wants it to end.
    pub fn is_ordered(&self, event: &PanelEvent) -> bool {
        self.order.as_ref().is_some_and(|it| it.event == *event)
    }

    pub fn end_order(&mut self, cx: &mut App) {
        if let Some(order) = self.order.take() {
            (self.panels).update(cx, |p, cx| p.set_running(order.slot.raw(), None, cx));
        }
    }

    /// After each tick: how far it has come, and its end. Returns why nothing came of it.
    pub fn poll_order(&mut self, session: &mut Session, cx: &mut App) -> Option<SessionError> {
        let order = self.order.as_ref()?;
        let result = match &order.work {
            Work::Search(search) => search.poll(session).map(|result| result.map(drop)),
            Work::Files(files, purpose) => files.poll_samples(session, *purpose),
        };
        let Some(result) = result else {
            self.show_order(order, cx);
            return None;
        };
        let is_wanted = order.is_wanted(session);
        self.end_order(cx);
        result.err().filter(|_| is_wanted)
    }

    fn show_order(&self, order: &Order, cx: &mut App) {
        let (slot, running) = (order.slot.raw(), order.running());
        (self.panels).update(cx, |p, cx| p.set_running(slot, Some(running), cx));
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use gpui::TestAppContext;
    use moss_media_files::{Format, write_wav};
    use moss_project_model::{FileHash, TrackKind, Zone};
    use moss_project_session::{Instrument, JobKind, LoopWay, SAMPLE_RATE};

    use super::*;
    use crate::presenters::effects::panel;
    use crate::presenters::support::Rig;

    fn sampler(rig: &mut Rig) -> SlotId {
        let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
        rig.insert_instrument(track.unwrap(), Instrument::Sampler)
            .unwrap()
    }

    /// Its file is not here.
    fn zone(n: u8) -> Zone {
        Zone::new(FileHash([n; 32]), 48_000)
    }

    #[test]
    fn a_round_robin_reaches_the_window_whole() {
        let mut rig = Rig::new("Anna");
        let slot = sampler(&mut rig);
        let first = Zone {
            root: 48,
            keys: (40, 50),
            ..zone(1)
        };
        let id = rig.add_zone(slot, first).unwrap();
        let other = rig.add_zone(slot, zone(2)).unwrap();
        let add = |n| rig.edit(|e| e.add_round_robin(id, zone(n), "Soft"));
        let turns = [3, 4].map(add).map(Result::unwrap);
        rig.set_loop(turns[1], LoopWay::Both, Some(false)).unwrap();

        let data = panel(&rig, slot).unwrap();
        let ids: Vec<_> = data.zones.iter().map(|it| (it.id, it.turn_of)).collect();
        assert_eq!(ids, [(id, None), (other, None)]);
        assert_eq!(
            (data.zones[0].bounce, data.zones[0].release),
            (false, Some(true))
        );
        let ids: Vec<_> = data.turns.iter().map(|it| (it.id, it.turn_of)).collect();
        assert_eq!(ids, turns.map(|turn| (turn, Some(id))));
        let last = &data.turns[1];
        assert_eq!((last.bounce, last.release), (true, Some(false)));
        // It plays on the keys of the first one, and has a name and a file of its own.
        assert_eq!((last.zone.root, last.zone.keys), (48, (40, 50)));
        assert_eq!((last.name.as_str(), last.zone.file), ("Soft", zone(4).file));

        // The window learns of each of these.
        for way in [LoopWay::Forward, LoopWay::Both] {
            rig.set_loop(turns[1], way, None).unwrap();
            let now = panel(&rig, slot).unwrap();
            assert_eq!(now == data, way == LoopWay::Both);
        }
        rig.set_loop(turns[1], LoopWay::Both, Some(true)).unwrap();
        assert!(panel(&rig, slot).unwrap() != data);
    }

    #[gpui::test]
    fn what_cannot_begin_says_why_and_is_not_under_way(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Anna");
        let slot = sampler(&mut rig);
        let id = rig.add_zone(slot, zone(1)).unwrap();
        cx.update(|cx| {
            let mut effects = Effects::new(cx);
            let mut order = |rig: &mut Rig, event: PanelEvent| {
                let why = effects.order(rig, &event, Vec::new(), cx).unwrap_err();
                assert!(!effects.is_ordered(&event));
                why.to_string()
            };
            let wait = "Wait until the samples have loaded.";
            assert_eq!(order(&mut rig, PanelEvent::FindLoop(id)), wait);
            assert_eq!(
                order(&mut rig, PanelEvent::MapByPitch(slot.raw())),
                "No sample could be read. Check “Sample” and try again."
            );
            rig.remove_zone(id).unwrap();
            for event in [
                PanelEvent::FindLoop(id),
                PanelEvent::AddTurns(id),
                PanelEvent::ReplaceSample(id, zone(1).file),
            ] {
                assert_eq!(order(&mut rig, event), GONE.0);
            }
        });
    }

    /// A Sampler with a tone that can be looped.
    fn pad(rig: &mut Rig) -> (SlotId, ZoneId) {
        let tone = |i: usize| (0.3 * (TAU * 220. * i as f64 / SAMPLE_RATE).sin()) as f32;
        let samples: Vec<_> = (0..3 * SAMPLE_RATE as usize).map(tone).collect();
        let path = rig.folder().join("Pad.wav");
        write_wav(&path, &samples, SAMPLE_RATE, 1, Format::Float32).unwrap();
        let slot = sampler(rig);
        rig.add_zones_from_files(SampleTarget::Slot(slot), &[path])
            .unwrap();
        rig.until("the sample is loaded", |rig| {
            !rig.jobs().iter().any(|job| job.kind == JobKind::Importing)
                && rig
                    .zones(slot)
                    .any(|(_, zone)| rig.frames(zone.file).is_some())
        });
        let id = rig.zones(slot).next().unwrap().0;
        (slot, id)
    }

    fn finish(effects: &mut Effects, rig: &mut Rig, cx: &mut App) -> Option<String> {
        let mut why = None;
        rig.until("the order has ended", |_| true);
        for _ in crate::presenters::support::attempts() {
            rig.tick();
            why = why.or(effects.poll_order(rig, cx));
            if effects.order.is_none() {
                return why.map(|why| why.to_string());
            }
        }
        panic!("it goes on and on");
    }

    #[gpui::test]
    fn a_loop_that_is_searched_for_a_removed_zone_ends_quietly(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Anna");
        let (slot, id) = pad(&mut rig);
        cx.update(|cx| {
            let mut effects = Effects::new(cx);
            let event = PanelEvent::FindLoop(id);
            effects.order(&mut rig, &event, Vec::new(), cx).unwrap();
            assert!(effects.is_ordered(&event));
            rig.remove_zone(id).unwrap();
            assert_eq!(finish(&mut effects, &mut rig, cx), None);
            assert_eq!(rig.zones(slot).count(), 0);
        });
    }

    #[gpui::test]
    fn a_search_keeps_what_a_friend_has_changed(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Anna");
        let (_, id) = pad(&mut rig);
        let now = |rig: &Rig| *rig.project().zone(id).unwrap().1;
        cx.update(|cx| {
            let mut effects = Effects::new(cx);
            let event = PanelEvent::FindLoop(id);
            // Somebody trims it meanwhile.
            effects.order(&mut rig, &event, Vec::new(), cx).unwrap();
            let trimmed = Zone {
                end: 96_000,
                ..now(&rig)
            };
            rig.change_zone(id, trimmed).unwrap();
            let why = finish(&mut effects, &mut rig, cx).unwrap();
            assert!(why.contains("meanwhile"), "{why}");
            assert_eq!(now(&rig), trimmed);

            // Something else of it can change.
            effects.order(&mut rig, &event, Vec::new(), cx).unwrap();
            let louder = Zone {
                gain_db: 3.,
                ..trimmed
            };
            rig.change_zone(id, louder).unwrap();
            assert_eq!(finish(&mut effects, &mut rig, cx), None);
            let looped = now(&rig);
            assert!(looped.sustain.is_some());
            let wanted = Zone {
                sustain: looped.sustain,
                crossfade: looped.crossfade,
                ..louder
            };
            assert_eq!(looped, wanted);

            // Who changes their mind ends it.
            effects.order(&mut rig, &event, Vec::new(), cx).unwrap();
            effects.end_order(cx);
            assert!(!effects.is_ordered(&event));
        });
    }
}
