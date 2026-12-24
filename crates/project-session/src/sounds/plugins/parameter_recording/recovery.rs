//! A ride can still be in hand when the note log is saved. Each line replaces
//! just the end of one ride, starting at a pass and a point within that pass.

use std::fmt::Write;

use super::{
    Automated, AutomationMode, Editor, MAX_TIME, Pass, RecordedAutomation, Ride, SlotId, Ticks,
};
use crate::sounds::Sounds;
use crate::sounds::plugins::live_instance::Phase;

pub(super) struct Logged {
    number: usize,
    pub pass: usize,
    pub point: usize,
}

impl RecordedAutomation {
    pub fn write_down(
        &mut self,
        live: Option<&mut Sounds>,
        text: &mut String,
        pass: usize,
        tick: Ticks,
    ) {
        for ride in &mut self.finished[self.saved..] {
            ride.log(&mut self.next, text, pass, tick);
        }
        self.saved = self.finished.len();
        let Some(sounds) = live else { return };
        for slot in &mut sounds.slots.live {
            if slot.track == self.track
                && let Phase::Running(running) = &mut slot.phase
            {
                for ride in running.parameters.hands.rides.values_mut() {
                    ride.log(&mut self.next, text, pass, tick);
                }
            }
        }
    }

    pub fn repeat<'a>(
        &mut self,
        mut fields: impl Iterator<Item = &'a str>,
        editor: &Editor,
    ) -> Option<()> {
        let number: usize = fields.next()?.parse().ok()?;
        let slot = SlotId::from_raw(u128::from_str_radix(fields.next()?, 16).ok()?);
        let of = Automated::Parameter(slot, fields.next()?.parse().ok()?);
        let mode = match fields.next()? {
            "touch" => AutomationMode::Touch,
            "latch" => AutomationMode::Latch,
            "write" => AutomationMode::Write,
            _ => return None,
        };
        let fixed = amount(fields.next()?)?;
        let start: Ticks = fields.next()?.parse().ok()?;
        let end: Ticks = fields.next()?.parse().ok()?;
        let index: usize = fields.next()?.parse().ok()?;
        let from: usize = fields.next()?.parse().ok()?;
        let began = editor.begin_automation();
        let mut passes = Vec::new();
        while let Some(first) = fields.next() {
            let tick = time(first)?;
            let mut pass = Pass::new(began, tick, amount(fields.next()?)?);
            while let Some(tick) = fields.next() {
                if tick == "|" {
                    break;
                }
                pass.points.push((time(tick)?, amount(fields.next()?)?));
            }
            passes.push(pass);
        }
        let value = passes.last()?.points.last()?.1;
        if number == self.finished.len() && index == 0 && from == 0 {
            self.finished
                .push(Ride::new(editor, self.track, of, mode, Some(fixed)));
        }
        let ride = self.finished.get_mut(number)?;
        if ride.of != of || index > ride.passes.len() {
            return None;
        }
        let mut passes = passes.into_iter();
        if from > 0 {
            let old = ride.passes.get_mut(index)?;
            if from > old.points.len() {
                return None;
            }
            old.points.truncate(from);
            old.points.extend(passes.next()?.points);
            ride.passes.truncate(index + 1);
        } else {
            ride.passes.truncate(index);
        }
        ride.passes.extend(passes);
        ride.fixed = Some(fixed);
        ride.cycle = (start < end).then_some((start, end));
        ride.value = Some(value);
        Some(())
    }
}

fn time(text: &str) -> Option<Ticks> {
    text.parse()
        .ok()
        .filter(|tick| (0..MAX_TIME).contains(tick))
}

fn amount(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

impl Ride {
    fn log(&mut self, next: &mut usize, text: &mut String, pass: usize, tick: Ticks) {
        let Automated::Parameter(slot, id) = self.of else {
            return;
        };
        let Some(first) = self.passes.first() else {
            return;
        };
        let mode = match self.mode {
            AutomationMode::Read => return,
            AutomationMode::Touch => "touch",
            AutomationMode::Latch => "latch",
            AutomationMode::Write => "write",
        };
        let logged = self.logged.get_or_insert_with(|| {
            let number = *next;
            *next += 1;
            Logged {
                number,
                pass: 0,
                point: 0,
            }
        });
        let fixed = self.fixed.unwrap_or(first.points[0].1);
        let (start, end) = self.cycle.unwrap_or_default();
        // Moss 0.2.10 checks the note pass and tick even for an unknown line.
        let _ = write!(
            text,
            "ride = {pass} {tick} {} {:032x} {id} {mode} {fixed} {start} {end} {} {}",
            logged.number,
            slot.raw(),
            logged.pass,
            logged.point
        );
        for (index, part) in self.passes.iter().enumerate().skip(logged.pass) {
            if index != logged.pass {
                text.push_str(" |");
                logged.point = 0;
            }
            for &(at, value) in &part.points[logged.point..] {
                let _ = write!(text, " {at} {value}");
            }
            // Pass::note may still move or replace the final point.
            logged.pass = index;
            logged.point = part.points.len() - 1;
        }
        text.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::Rig;
    use moss_project_model::{TICKS_PER_QUARTER, TrackId};

    #[test]
    fn ten_minutes_of_motion_write_each_new_point_once() {
        let rig = Rig::new("Player");
        let track = TrackId::from_raw(1);
        let of = Automated::Parameter(SlotId::from_raw(2), 7);
        let mut ride = Ride::new(rig.editor(), track, of, AutomationMode::Touch, Some(0.5));
        ride.passes.push(Pass::new(ride.began, 0, 0.));
        let mut text = String::new();
        let mut next = 0;
        let mut bytes = 0;
        let mut recovered = RecordedAutomation::new(track);
        for second in 0..600 {
            let start = second * 100;
            for n in start + 1..=start + 100 {
                let value = (n as f64 * 0.01).sin() * 0.5 + 0.5;
                ride.passes[0].note(n * TICKS_PER_QUARTER / 50, value);
            }
            let now = ride.passes[0].last();
            text.clear();
            ride.log(&mut next, &mut text, 0, now);
            bytes += text.len() + format!("now = 0 {now}\n").len();
            assert!(text.len() < 4096);
            let fields = text.trim_end().split(' ').skip(4);
            recovered.repeat(fields, rig.editor()).unwrap();
        }
        assert_eq!(
            ride.passes[0].points,
            recovered.finished[0].passes[0].points
        );
        eprintln!("{bytes} bytes");
        assert!(bytes < 2_000_000, "{bytes}");
    }
}
