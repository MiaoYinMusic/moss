//! The other tests compare sounds. So the fakes must sound the same each time, and
//! differently when they should.

mod support;

use std::task::{Context, Poll, Waker};
use std::time::Duration;

use moss_audio_engine::{AudioProcessor, Plan, PlanNote, PlanTrack, render_offline};
use moss_project_model::{Plugin, TICKS_PER_QUARTER};
use moss_project_session::{AudioConfig, LoadedPlugin, PluginHost, Reply, SAMPLE_RATE};
use support::{FakePlugins, Rig, difference, effect, instrument, peak, until};

fn now<T>(mut reply: Reply<T>) -> T {
    match reply.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(answer) => answer.unwrap(),
        Poll::Pending => panic!("the fake answers at once"),
    }
}

fn load(
    host: &FakePlugins,
    plugin: &Plugin,
    state: &[u8],
) -> (Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>) {
    let config = AudioConfig {
        sample_rate: SAMPLE_RATE,
        buffer_frames: 256,
    };
    let (plugin, processor) = now(host.load(&plugin.clone().into(), config, true));
    now(plugin.load_state(state.to_vec()));
    (plugin, processor)
}

/// A quarter note that begins `start` ticks before the second beat, rendered from
/// there.
fn render(start: i64, key: u8, knob: u8, gain: u8) -> Vec<f32> {
    let start = TICKS_PER_QUARTER - start;
    let note = PlanNote {
        start,
        end: start + TICKS_PER_QUARTER,
        key,
        velocity: 0.8,
    };
    let plan = Plan {
        tracks: vec![PlanTrack {
            key: 1,
            is_instrument: true,
            notes: [note].into(),
            ..PlanTrack::default()
        }],
        ..Plan::default()
    };
    let host = FakePlugins::default();
    let (_organ, organ) = load(&host, &instrument(), &[1, knob, 1]);
    let (_gain, gain) = load(&host, &effect(), &[2, gain, 2]);
    let processors = vec![(1, 0, organ), (1, 1, gain)];
    let range = 0..4 * TICKS_PER_QUARTER;
    let rendered = render_offline(&plan, processors, range, SAMPLE_RATE, |_| true);
    let from = plan.tempo.frames_at(start as f64) as usize;
    rendered.samples[2 * from..][..48_000].to_vec()
}

#[test]
fn the_fake_sounds_as_its_notes_and_settings_say() {
    let sound = render(0, 60, 0, 0);
    assert!(peak(&sound) > 0.05);
    // The same at another place, where blocks are cut differently. This is 100
    // samples earlier.
    assert_eq!(difference(&sound, &render(64, 60, 0, 0)), 0.0);
    assert!(difference(&sound, &render(0, 61, 0, 0)) > 0.05);
    assert!(difference(&sound, &render(0, 60, 200, 0)) > 0.05);
    assert!(peak(&render(0, 60, 0, 128)) < 0.6 * peak(&sound));
    assert_eq!(peak(&render(0, 60, 0, 255)), 0.0);
}

#[test]
fn two_people_tick_in_real_time() {
    let (mut a, mut b) = (Rig::new("Anna"), Rig::new("Ben"));
    assert_ne!(a.editor().me(), b.editor().me());
    let start = std::time::Instant::now();
    a.play();
    until([&mut a, &mut b], "Anna plays for a moment", |[a, _]| {
        a.playhead() > TICKS_PER_QUARTER as f64 / 10.0
    });
    assert!(start.elapsed() >= Duration::from_millis(40));
    assert_eq!(b.playhead(), 0.0);
}
