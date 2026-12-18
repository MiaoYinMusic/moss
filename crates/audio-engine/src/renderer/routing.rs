//! Each copy of a track has a separate fader but reads the same audio history.
use moss_project_model::{Curve, gain_of};

use crate::engine::playback_plan::{
    Compiled, MAX_SENDS, PlanSend, PlanTrack, Tap, TrackKey, same_curve,
};
use crate::renderer::automation::{STEP, Timeline};
use crate::renderer::mixer::{Fader, pan_gains};

pub(crate) struct Routes {
    pub edges: Vec<Route>,
    rate: f64,
    pub meter: Level,
}

pub(crate) struct Route {
    key: Option<TrackKey>,
    pub place: Option<usize>,
    pub send: Option<usize>,
    pub fading: bool,
    /// If an edit reverses the order, fade the last sample. Waiting for
    /// the new downstream track here could close a feedback loop.
    pub held: bool,
    pub last: [f32; 2],
    pub level: Level,
    pub delay: usize,
    pub target: usize,
    pub next: Option<(usize, usize)>,
    pub old_delay: Option<usize>,
}

impl Route {
    fn new(key: Option<TrackKey>, send: Option<usize>, level: Level) -> Self {
        Self {
            key,
            send,
            level,
            place: None,
            fading: true,
            held: false,
            last: [0.0; 2],
            delay: 0,
            target: usize::MAX,
            next: None,
            old_delay: None,
        }
    }
}

impl Routes {
    pub fn new(rate: f64) -> Self {
        Self {
            edges: Vec::with_capacity(2 * (1 + MAX_SENDS)),
            rate,
            meter: Level::new(rate, true),
        }
    }

    pub fn follow(
        &mut self,
        previous: &PlanTrack,
        plan: &mut Compiled,
        place: Option<usize>,
        unheard: bool,
    ) {
        // Put the current edges first. Keep the previous destinations for
        // the duration of a glide, unless that would reintroduce a cycle.
        let mut kept = 0;
        if let Some(i) = place {
            let track = &plan.plan.tracks[i];
            self.meter
                .follow(track, None, previous, None, unheard, false);
            for edge in &plan.graph.nodes[i].edges {
                let key = edge.to.map(|j| plan.plan.tracks[j].key);
                let found = self.edges[kept..]
                    .iter()
                    .position(|r| r.key == key && r.send.is_some() == edge.send.is_some());
                let index = match found {
                    Some(j) => kept + j,
                    None => {
                        if self.edges.len() == self.edges.capacity() {
                            let route = self.displace(kept);
                            if let Some(to) = route.key.and_then(|key| plan.place_of(key)) {
                                let value = route.level.fader.value();
                                for (c, sample) in plan.states[to].residual.iter_mut().enumerate() {
                                    *sample += route.last[c] * value[c];
                                }
                            }
                        }
                        self.edges
                            .push(Route::new(key, edge.send, Level::new(self.rate, unheard)));
                        self.edges.len() - 1
                    }
                };
                self.edges.swap(kept, index);
                let route = &mut self.edges[kept];
                let old_send = route.send.and_then(|s| previous.sends.get(s));
                let send = edge.send.map(|s| &track.sends[s]);
                if send.is_none() && track.output_is_off {
                    route.level.silence(unheard);
                } else {
                    route.level.follow(
                        track,
                        send,
                        previous,
                        old_send,
                        unheard,
                        route.fading || send.is_none() && previous.output_is_off,
                    );
                }
                route.place = edge.to;
                route.send = edge.send;
                route.fading = false;
                route.held = false;
                kept += 1;
            }
        }
        for route in &mut self.edges[kept..] {
            route.fading = true;
            route.place = route.key.and_then(|key| plan.place_of(key));
            let missing = route.key.is_some() && route.place.is_none();
            let backwards = place
                .zip(route.place)
                .is_some_and(|(i, j)| plan.graph.nodes[i].rank >= plan.graph.nodes[j].rank);
            route.held |= backwards;
            route.level.silence(unheard || missing);
        }
        self.prune();
    }

    /// Several complete reroutes can arrive within a single glide. Fold
    /// the oldest fades into the destination instead of cutting them off.
    fn displace(&mut self, kept: usize) -> Route {
        // At most nine routes are current and only one can go to the
        // final mix. There is always an old route to a track here.
        let i = self.edges[kept..]
            .iter()
            .rposition(|r| r.fading && r.key.is_some())
            .map_or(self.edges.len() - 1, |i| i + kept);
        self.edges.swap_remove(i)
    }

    pub fn prune(&mut self) {
        self.edges
            .retain(|r| !r.fading || !r.level.fader.is_silent());
    }

    pub fn leave(&mut self) {
        for route in &mut self.edges {
            route.fading = true;
            route.level.silence(false);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Level {
    fader: Fader,
    automated: bool,
    edited: bool,
    first: bool,
    open: f32,
    mute_step: f32,
}

impl Level {
    pub fn is_silent(&self) -> bool {
        !self.automated && self.fader.is_silent()
    }
    pub fn fade_last(&mut self, last: [f32; 2], left: &mut [f32], right: &mut [f32]) {
        self.fader.add_to(last, left, right);
    }

    fn new(rate: f64, first: bool) -> Self {
        Self {
            fader: Fader::new(rate),
            automated: false,
            edited: false,
            first,
            open: 1.0,
            mute_step: (1.0 / (rate * 0.004)) as f32,
        }
    }

    fn silence(&mut self, jump: bool) {
        self.automated = false;
        if jump {
            self.fader.jump([0.0; 2]);
        } else {
            self.fader.glide([0.0; 2]);
        }
    }

    fn follow(
        &mut self,
        track: &PlanTrack,
        send: Option<&PlanSend>,
        old: &PlanTrack,
        previous: Option<&PlanSend>,
        jump: bool,
        changed: bool,
    ) {
        if track.muted || track.remotes.iter().any(|r| r.muted) || send.is_some_and(|s| s.is_off) {
            self.silence(jump);
            return;
        }
        let a = &track.automation;
        let curves = gain_curves(track, send);
        let post = send.is_none_or(|s| s.tap != Tap::PreFader);
        let automated = track
            .remotes
            .iter()
            .any(|r| r.mute.is_some() || post && r.volume.is_some())
            || a.mute.is_some()
            || curves.iter().any(Option::is_some);
        if automated {
            // Moving a fader must not restart the glide of a pre-fader send.
            let tap = send.map_or(Tap::PostPan, |s| s.tap);
            let settings =
                |s: &PlanSend| (s.to, s.curve.is_none().then_some(s.gain), s.tap, s.is_off);
            self.edited |= !jump
                && (changed
                    || !self.automated
                    || track.remotes.len() != old.remotes.len()
                    || track.remotes.iter().zip(&*old.remotes).any(|(r, b)| {
                        !same_curve(r.mute.as_ref(), b.mute.as_ref())
                            || post
                                && (r.deferred != b.deferred
                                    || r.gain != b.gain
                                    || !same_curve(r.volume.as_ref(), b.volume.as_ref()))
                    })
                    || (tap != Tap::PreFader && a.volume.is_none() && track.gain != old.gain)
                    || (tap == Tap::PostPan && a.pan.is_none() && track.pan != old.pan)
                    || send.map(settings) != previous.map(settings)
                    || !same_curve(a.mute.as_ref(), old.automation.mute.as_ref())
                    || curves
                        .into_iter()
                        .zip(gain_curves(old, previous))
                        .any(|(a, b)| !same_curve(a, b)));
        } else {
            let target = gains(track, send, 0.0);
            if jump {
                self.fader.jump(target);
            } else {
                self.fader.glide(target);
            }
        }
        self.automated = automated;
    }

    pub fn apply(
        &mut self,
        track: &PlanTrack,
        send: Option<usize>,
        timeline: &Timeline,
        delay: usize,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        if !self.automated {
            self.first = false;
            self.fader.apply(left, right);
            return;
        }
        let send = send.map(|s| &track.sends[s]);
        let mut start = 0;
        while start < left.len() {
            let pos = timeline.at(delay, start);
            let count = pos.step.min(left.len() - start);
            let [from, to] = pos.span;
            let a = gains(track, send, from);
            let b = gains(track, send, to);
            let step = [0, 1].map(|c| (b[c] - a[c]) / (STEP - 1) as f32);
            // Interpolate slow moves on the same grid for every buffer size.
            // A one-tick move can begin and end between these two samples.
            let exact = step.iter().any(|v| v.abs() > 0.001)
                || gain_curves(track, send)
                    .into_iter()
                    .flatten()
                    .chain(
                        track
                            .remotes
                            .iter()
                            .filter(|_| send.is_none_or(|s| s.tap != Tap::PreFader))
                            .filter_map(|r| r.volume.as_ref()),
                    )
                    .any(|curve| {
                        let points = curve.points();
                        let i = points.partition_point(|&(t, _)| t as f64 <= from);
                        points.get(i).is_some_and(|&(t, _)| t as f64 <= to)
                    });
            for i in 0..count {
                let frame = start + i;
                let tick = timeline.at(delay, frame).tick;
                let muted = track.muted_at(tick);
                let target = if muted { 0.0 } else { 1.0 };
                if self.first || self.edited {
                    self.open = target;
                }
                self.first = false;
                self.open += (target - self.open).clamp(-self.mute_step, self.mute_step);
                let levels = if exact {
                    gains(track, send, tick)
                } else {
                    [0, 1].map(|c| a[c] + step[c] * (pos.offset + i) as f32)
                };
                let [l, r] = self.fader.automate(
                    levels.map(|v| v * self.open),
                    std::mem::take(&mut self.edited),
                );
                left[frame] *= l;
                right[frame] *= r;
            }
            start += count;
        }
    }
}

fn gain_curves<'a>(track: &'a PlanTrack, send: Option<&'a PlanSend>) -> [Option<&'a Curve>; 3] {
    let a = &track.automation;
    let tap = send.map_or(Tap::PostPan, |s| s.tap);
    [
        a.volume.as_ref().filter(|_| tap != Tap::PreFader),
        a.pan.as_ref().filter(|_| tap == Tap::PostPan),
        send.and_then(|s| s.curve.as_ref()),
    ]
}

fn gains(track: &PlanTrack, send: Option<&PlanSend>, tick: f64) -> [f32; 2] {
    let mut gain = send.map_or(1.0, |s| {
        s.curve.as_ref().map_or(s.gain, |c| gain_of(c.at(tick)))
    });
    let tap = send.map_or(Tap::PostPan, |s| s.tap);
    let a = &track.automation;
    if tap != Tap::PreFader {
        gain *= a
            .volume
            .as_ref()
            .map_or(track.gain, |c| gain_of(c.at(tick)));
        let to = send.map(|s| s.to).or(track.output);
        for r in &*track.remotes {
            if to.is_some_and(|key| r.deferred.contains(&key)) {
                continue;
            }
            gain *= r.volume.as_ref().map_or(r.gain, |c| gain_of(c.at(tick)));
        }
    }
    if !gain.is_finite() {
        return [0.0; 2];
    }
    match tap {
        Tap::PostPan => pan_gains(a.pan.as_ref().map_or(track.pan, |c| c.at(tick) as f32))
            .map(|side| side * gain),
        _ => [gain; 2],
    }
}
