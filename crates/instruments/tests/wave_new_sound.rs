//! Check that a Wave Synth gets a new sound in one moment. A file of its own, because the table
//! of that sound must be one that nothing in this process has built yet.

mod player;

use player::{Player, RATE, on};
use std::{sync::mpsc, thread, time::Duration};

/// The table takes some milliseconds. If the new Level were there before it, the old sound would
/// play with it for that long. Here the old one is soft, the new one is silent, and only the old
/// one with the new Level is loud.
#[test]
fn nothing_of_a_new_sound_is_heard_before_its_table_is_there() {
    let mut player = Player::at(RATE, &[(4000, -40.), (4115, 100.)]);
    player.block = 32;
    let controls = player.controls.clone();
    let (is_sounding, sounds) = mpsc::channel();
    let (is_turned, turned) = mpsc::channel::<()>();
    let peaks = thread::scope(|scope| {
        let audio = scope.spawn(move || {
            let mut peaks = Vec::new();
            let mut events = &[on(0, 60)][..];
            while turned.try_recv().is_err() {
                let sound = player.left(32, events);
                events = &[];
                peaks.push(sound.iter().fold(0_f32, |most, x| most.max(x.abs())));
                if peaks.len() == 100 {
                    is_sounding.send(()).unwrap();
                }
                thread::sleep(Duration::from_micros(50));
            }
            peaks
        });
        sounds.recv().unwrap();
        // Level, Table (Sync Saw) and Level of Osc A.
        controls.set_all(&[(4000, 0.), (4101, 9.), (4115, 0.)]);
        is_turned.send(()).unwrap();
        audio.join().unwrap()
    });
    assert!(peaks[..100].iter().any(|peak| *peak > 0.001));
    let loud = peaks.iter().filter(|peak| **peak > 0.05).count();
    // One, if the player looks between two of these knobs.
    assert!(loud < 3, "{loud} of {} blocks", peaks.len());
}
