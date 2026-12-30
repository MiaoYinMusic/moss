//! Exercise Audio Units in plugin processes.

use super::*;

mod component;
pub(super) use component::register;

fn load(info: &PluginInfo, offline: bool) -> Rig {
    assert!(info.id.format == moss_plugin_host::Format::AudioUnit);
    if &info.id.class[8..12] != b"appl" {
        assert_eq!(
            info.id.class,
            component::id(info.id.class[4..8].try_into().unwrap()),
            "never instantiate a third-party unit"
        );
    }
    let (process, processor) = if offline {
        wait_for(PluginProcess::load_offline(info, CONFIG), LONG)
    } else {
        wait_for(PluginProcess::load(info, CONFIG), LONG)
    }
    .unwrap()
    .unwrap();
    Rig {
        process,
        processor,
        input: 0.,
    }
}

pub(super) fn apple(_: &Plugins) {
    let units = moss_plugin_host::audio_units();
    for code in [b"aumudls ", b"aufxdely", b"aufxdcmp", b"aufxnbeq"] {
        let info = units
            .iter()
            .find(|p| &p.id.class[..8] == code && &p.id.class[8..12] == b"appl")
            .expect("required Apple unit");
        let mut live = load(info, false);
        let list = wait_for(live.process.parameters(), LONG).unwrap().unwrap();
        assert!(!list.is_empty());
        let id = list[0].id;
        let text = wait_for(live.process.text_of(id, list[0].default_normalized), LONG)
            .unwrap()
            .unwrap();
        assert!(!text.trim().is_empty());

        let set = if info.is_instrument() { 0.55 } else { 0.25 };
        wait_for(live.process.set_parameter(id, set), LONG)
            .unwrap()
            .unwrap();
        let value = wait_for(live.process.parameter_values(&[id]), LONG)
            .unwrap()
            .unwrap();
        assert!((value[0] - set).abs() < 0.001, "{} {:?}", info.name, value);
        let state = wait_for(live.process.save_state(), LONG).unwrap().unwrap();
        assert!(state.windows(8).any(|s| s == b"bplist00"));
        let mut offline = load(info, true);
        wait_for(offline.process.load_state(state), LONG)
            .unwrap()
            .unwrap();
        let after = wait_for(offline.process.parameter_values(&[id]), LONG)
            .unwrap()
            .unwrap();
        assert!(
            (value[0] - after[0]).abs() < 0.001,
            "{} {:?}",
            info.name,
            after
        );
        let mut on = note(60, true);
        on.offset = 71;
        let mut blocks = Vec::new();
        for rig in [&mut live, &mut offline] {
            rig.input = if info.is_instrument() { 0. } else { 0.25 };
            let mut signal = Vec::new();
            for i in 0..16 {
                let events = if i == 0 {
                    vec![on]
                } else if i == 8 && code == b"aufxdely" {
                    vec![point(71, id, 1.)]
                } else {
                    vec![]
                };
                let (left, _) = rig.block(Instant::now() + LONG, &events);
                signal.extend(left);
            }
            let first = signal.iter().position(|s| s.abs() > 0.000001).unwrap();
            if info.is_instrument() {
                // The attack of the sampled piano starts a few frames after note-on.
                assert!((71..90).contains(&first));
            } else {
                assert_eq!(first, rig.process.latency() as usize);
            }
            if code == b"aufxdely" {
                let change = 8 * FRAMES + 71;
                assert!(signal[change - 1] > 0.1);
                assert_eq!(signal[change], 0.);
            }
            blocks.push(signal);
        }
        assert!(blocks[0].iter().any(|s| s.abs() > 0.00001));
        if !info.is_instrument() {
            assert!(blocks[0] == blocks[1]);
        }
    }
}

/// Whatever the Mac speaks, as the names of parameters go into the shared song.
pub(super) fn plugins_speak_english(_: &Plugins) {
    let rig = load(&fixture_unit(*b"lang"), false);
    let list = wait_for(rig.process.parameters(), LONG).unwrap().unwrap();
    assert_eq!(list[0].title, "en");
}

/// Its process makes the workgroup by itself, so it has one again after a restart. It plays
/// before that, too.
pub(super) fn a_playing_plugin_is_in_a_workgroup(_: &Plugins) {
    let is_inside = |rig: &mut Rig| rig.block(Instant::now() + LONG, &[]).0;
    let unit = fixture_unit(*b"wkgp");
    let mut render = load(&unit, true);
    for _ in 0..2 {
        let mut live = load(&unit, false);
        wait_until("the workgroup", || is_inside(&mut live) == [1.; FRAMES]);
        live.process.kill();
        live.wait_for_health(|h| matches!(h, Health::Ended(_)));
        assert_eq!(is_inside(&mut render), [0.; FRAMES]);
    }
}

pub(super) fn fixture_unit(code: [u8; 4]) -> PluginInfo {
    PluginInfo {
        id: moss_plugin_host::PluginId::audio_unit(component::id(code)),
        clap_id: String::new(),
        path: "au:fixture".into(),
        name: "Fixture".into(),
        vendor: "Moss".into(),
        version: "1".into(),
        categories: if &code == b"tone" { "Instrument" } else { "Fx" }.into(),
    }
}

pub(super) fn fixture(_: &Plugins) {
    use component::LEVEL;
    let mut rig = load(&fixture_unit(*b"gain"), false);
    assert_eq!(rig.process.latency(), 48);
    assert_eq!(rig.process.tail_frames(), 1200);
    assert!(wait_for(rig.process.open_editor(), LONG).unwrap().is_err());
    assert!(!rig.process.is_editor_open());
    let list = wait_for(rig.process.parameters(), LONG).unwrap().unwrap();
    assert_eq!((list[0].id, list[0].title.as_str()), (LEVEL, "Gain"));
    wait_for(rig.process.set_parameter(LEVEL, 0.75), LONG)
        .unwrap()
        .unwrap();
    assert_eq!(rig.process.latency(), 96);
    assert_eq!(
        wait_for(rig.process.value_of(LEVEL, "1.5"), LONG)
            .unwrap()
            .unwrap(),
        0.75
    );
    assert!(
        wait_for(rig.process.parameter_values(&[LEVEL + 1]), LONG)
            .unwrap()
            .is_err()
    );
    let state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    assert!(matches!(
        wait_for(rig.process.load_state(state), LONG).unwrap(),
        Err(PluginError::Refused(_))
    ));
    rig.input = 0.5;
    let points = [
        point(20, LEVEL, 1.),
        point(4, LEVEL, 0.),
        point(4, LEVEL, 0.5),
    ];
    let (left, right) = rig.block(Instant::now() + LONG, &points);
    assert_eq!(left, right);
    assert_eq!(
        (left[3], left[4], left[12], left[20]),
        (0.75, 0.5, 0.75, 1.)
    );
    assert_eq!(rig.block(Instant::now() + LONG, &[]).0, [1.; FRAMES]);
    use moss_plugin_host::ParameterEdit::*;
    rig.process.take_edits();
    wait_for(rig.process.set_parameter(LEVEL, 0.125), LONG)
        .unwrap()
        .unwrap();
    let mut gestures = Vec::new();
    wait_until("AU gesture", || {
        gestures.extend(rig.process.take_edits().into_iter().map(|e| e.edit));
        gestures.contains(&Released(LEVEL))
    });
    assert_eq!(
        gestures,
        [Touched(LEVEL), Moved(LEVEL, 0.125), Released(LEVEL)]
    );
    let before = rig.process.parameter_revision();
    wait_for(rig.process.set_parameter(LEVEL, 0.375), LONG)
        .unwrap()
        .unwrap();
    wait_until("AU list changed", || {
        rig.process.parameter_revision() != before
    });
    let mut mono = load(&fixture_unit(*b"mono"), true);
    mono.input = 0.25;
    assert_eq!(
        mono.block(Instant::now() + LONG, &[]),
        ([0.25; FRAMES], [0.25; FRAMES])
    );
    for code in [*b"tone", *b"midi"] {
        let mut rig = load(&fixture_unit(code), false);
        let mut on = note(69, true);
        on.offset = 21;
        let mut off = note(69, false);
        off.offset = 89;
        let (left, _) = rig.block(Instant::now() + LONG, &[on, off]);
        assert_eq!(left.iter().position(|s| *s != 0.), Some(21));
        assert_eq!(left[89..], [0.; FRAMES - 89]);
        rig.block(Instant::now() + LONG, &[on]);
        rig.processor.reset();
        assert_eq!(rig.block(Instant::now() + LONG, &[]).0, [0.; FRAMES]);
    }
    // A file can wait for a unit that is busy with itself. Playback cannot.
    for (code, offline, refused) in [
        (*b"busy", true, 0),
        (*b"busy", false, 0),
        (*b"late", true, 1),
    ] {
        let mut rig = load(&fixture_unit(code), offline);
        rig.input = 0.5;
        let blocks = [0; 4].map(|_| rig.block(Instant::now() + LONG, &[]).0);
        let waits = &code == b"busy" && offline;
        let third = if waits { 0.5 } else { 0. };
        let expected = [0.5, 0.5, third, 0.5].map(|level| [level; FRAMES]);
        assert!(blocks == expected, "{}", code.escape_ascii());
        assert_eq!(rig.process.timing().refused, refused);
    }
    for code in [*b"boct", *b"fwrd"] {
        busy_octave(code);
    }
    let mut octave = load(&fixture_unit(*b"octv"), false);
    assert!(octave.process.takes_notes() && octave.process.sends_notes());
    assert!(!octave.processor.only_makes_notes());
    // The point divides the block, and the notes keep their place in it.
    let notes = [
        super::at(7, note(60, true)),
        point(100, LEVEL, 0.5),
        control(100, 64, 1.),
        super::at(200, note(60, false)),
    ];
    octave.input = 0.5;
    let (left, _) = octave.block(Instant::now() + LONG, &notes);
    assert_eq!((left[99], left[100]), (0.5, 0.5));
    let sent = [
        super::at(7, note(72, true)),
        control(100, 64, 1.),
        super::at(200, note(72, false)),
    ];
    assert_eq!(octave.processor.sent_notes(), sent);
    octave.block(Instant::now() + LONG, &[]);
    assert_eq!(octave.processor.sent_notes(), []);
    let mut plain = load(&fixture_unit(*b"gain"), false);
    assert!(!plain.process.takes_notes() && !plain.process.sends_notes());
    plain.block(Instant::now() + LONG, &[note(60, true)]);
    assert_eq!(plain.processor.sent_notes(), []);
    let mut crashed = load(&fixture_unit(*b"exit"), false);
    assert_eq!(
        crashed.play_within(Duration::from_millis(100), &[]).0,
        (0., 0.)
    );
    crashed.wait_for_health(|h| matches!(h, Health::Ended(_)));
    let mut hung = load(&fixture_unit(*b"hang"), false);
    hung.input = 0.5;
    assert_eq!(hung.play_within(Duration::from_millis(50), &[]).0, (0., 0.));
    assert_eq!(hung.process.timing().late, 1);
    hung.wait_for_health(|h| *h == Health::NotResponding);
    hung.process.kill();
    hung.wait_for_health(|h| matches!(h, Health::Ended(_)));
}

pub(super) fn a_wrapped_view_fills_its_window(_: &Plugins) {
    let rig = load(&fixture_unit(*b"view"), false);
    wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
    let shown = || {
        let text = wait_for(rig.process.text_of(component::LEVEL, 0.), LONG);
        text.unwrap().unwrap()
    };
    assert_eq!(
        shown(),
        "1014 x 804 at 0, 0 of 1014 x 804 in 1014 x 804, told 1014 x 804"
    );
    wait_for(rig.process.set_parameter(component::LEVEL, 0.5), LONG)
        .unwrap()
        .unwrap();
    wait_until("the window follows", || shown().contains("of 700 x 500"));
    assert_eq!(
        shown(),
        "700 x 500 at 0, 0 of 700 x 500 in 700 x 500, told 700 x 500"
    );
}

fn busy_octave(code: [u8; 4]) {
    for offline in [true, false] {
        for split in [false, true] {
            let mut rig = load(&fixture_unit(code), offline);
            assert!(rig.process.takes_notes() && rig.process.sends_notes());
            rig.input = 0.5;
            rig.block(Instant::now() + LONG, &[note(60, true)]);
            assert_eq!(rig.processor.sent_notes(), [note(72, true)]);
            rig.block(Instant::now() + LONG, &[]);
            assert_eq!(rig.processor.sent_notes(), []);

            let mut notes = vec![at(7, note(62, true)), at(40, note(62, false))];
            if split {
                notes.push(point(100, component::LEVEL, 0.5));
            }
            notes.extend([
                at(100, note(64, true)),
                at(150, note(60, false)),
                at(200, note(64, false)),
            ]);
            let sound = rig.block(Instant::now() + LONG, &notes);
            let expected = [if offline { 0.5 } else { 0. }; FRAMES];
            assert_eq!(sound, (expected, expected));
            assert_eq!(
                rig.processor.sent_notes(),
                [
                    at(7, note(74, true)),
                    at(40, note(74, false)),
                    at(100, note(76, true)),
                    at(150, note(72, false)),
                    at(200, note(76, false)),
                ]
            );
            assert_eq!(rig.block(Instant::now() + LONG, &[]).0, [0.5; FRAMES]);
            assert_eq!(rig.processor.sent_notes(), []);
            let timing = rig.process.timing();
            assert_eq!((timing.refused, timing.late), (0, 0));
        }
    }
}
