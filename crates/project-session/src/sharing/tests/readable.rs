//! The server reads changes without the project model. If it took more than Moss can read, nobody
//! could go on, and if it took less, somebody could not share their song.

use std::collections::BTreeSet;
use std::path::Path;

use moss_project_model::demo::SplitMix64;
use moss_project_model::{Device, Plugin, PluginFormat};

use super::*;
use crate::support::effect;

/// Of all songs that released versions have made here for tests, and of one with alternatives.
fn real_changes() -> Vec<Change> {
    let mut all = Vec::new();
    let mut rig = Rig::new("Anna");
    let editor = &mut rig.core.editor;
    for name in ["Slow", "Slower"] {
        let track = editor.add_track(TrackKind::Audio, "Voice", None).unwrap();
        let plugin = Plugin {
            format: PluginFormat::Clap,
            id: "studio.moss.gain".into(),
            ..effect()
        };
        let slot = editor.add_slot(track, Device::Plugin(plugin), None, None);
        slot.unwrap();
        editor.new_alternative(name).unwrap();
    }
    editor.leave_server().unwrap();
    all.extend(editor.unsent().cloned());
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut folders = vec![
        here.join("tests/fixtures"),
        here.join("../project-model/src/tests/fixtures"),
    ];
    let mut songs = 0;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|it| it == "log") {
                songs += 1;
                let copy = rig.folder().join(format!("{songs}.moss"));
                fs::create_dir(&copy).unwrap();
                fs::copy(&path, copy.join("changes.log")).unwrap();
                let (mut editor, _) = Editor::open(&copy, rig.profile.me().clone()).unwrap();
                editor.leave_server().unwrap();
                all.extend(editor.unsent().cloned());
            }
        }
    }
    assert!(songs > 20, "{songs}");
    all
}

/// Whether both of them say the same.
fn compare(id: ChangeId, bytes: &[u8]) -> bool {
    // A later Moss can have made it.
    let is_newer = bytes.first() > Some(&4);
    let is_read = Change::from_bytes(bytes).is_ok_and(|change| change.id == id);
    let sent = moss_sharing::Change {
        id: id.to_bytes(),
        author: [0; 16],
        bytes: bytes.to_vec(),
    };
    let is_taken = moss_sharing::check_change(&sent).is_ok();
    assert_eq!(is_taken, is_newer || is_read, "{id:?} {bytes:?}");
    is_taken
}

#[test]
fn the_server_takes_what_moss_can_read_and_nothing_else() {
    let all = real_changes();
    let mut formats = BTreeSet::new();
    for change in &all {
        let bytes = change.to_bytes();
        formats.insert(bytes[0]);
        assert!(compare(change.id, &bytes), "{change:?}");
    }
    assert_eq!(formats, BTreeSet::from([1, 2, 3, 4]));

    let count = std::env::var("MOSS_SEEDS").ok();
    let count = count.and_then(|text| text.parse().ok()).unwrap_or(100_000);
    let mut random = SplitMix64(1);
    let mut taken = 0;
    for _ in 0..count {
        let mut below = |end: usize| random.below(end as u64) as usize;
        let change = &all[below(all.len())];
        let mut bytes = change.to_bytes();
        for _ in 0..1 + below(3) {
            // Most of what can go wrong stands in front of the values.
            let end = [bytes.len().min(60), bytes.len()][below(2)];
            if end == 0 {
                break;
            }
            let place = below(end);
            match below(6) {
                0 => bytes.truncate(place),
                1 => drop(bytes.remove(place)),
                2 => bytes.insert(place, below(256) as u8),
                3 => bytes[place] ^= 1 << below(8),
                4 => bytes[place] = [0, 1, 0x7f, 0x80, 0xff][below(5)],
                _ => {
                    let other = all[below(all.len())].to_bytes();
                    let from = below(other.len());
                    bytes.truncate(place);
                    bytes.extend(&other[from..]);
                }
            }
        }
        taken += usize::from(compare(change.id, &bytes));
    }
    // Nobody believes a test in which nothing is read, or everything.
    assert!(taken > count / 20 && taken < count - count / 20, "{taken}");
}
