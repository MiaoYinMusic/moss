//! Writes what somebody has done to the controllers of a region in the Piano Roll.

use std::collections::BTreeSet;

use moss_project_model::{Clip, ControlId, ControlKind, EditError, Editor, NewControl};
use moss_ui_kit::words::Text;

use crate::piano_roll::ControlEdit;
use crate::piano_roll::controllers::name;

/// How far apart two values may be that thinning out takes for the same, of the whole
/// travel. A wheel that trembles by one step does not.
const REDUNDANT: f64 = 0.01;

const OUTSIDE: Text =
    n!("this is outside of the region. Move the playhead into it, or choose an earlier place");

/// What the history says about it, such as “Draw Sustain”. The verb comes from the Piano Roll.
fn label(verb: &str, kind: ControlKind) -> String {
    let controller = name(kind);
    match verb {
        "Add" => n!("Add {controller}" as label, controller = controller),
        "Copy" => n!("Copy {controller}" as label, controller = controller),
        "Cut" => n!("Cut {controller}" as label, controller = controller),
        "Delete" => n!("Delete {controller}" as label, controller = controller),
        "Delete All" => n!("Delete All {controller}", controller = controller),
        "Draw" => n!("Draw {controller}" as label, controller = controller),
        "Move" => n!("Move {controller}" as label, controller = controller),
        "Paste" => n!("Paste {controller}" as label, controller = controller),
        "Thin Out" => n!("Thin Out {controller}", controller = controller),
        _ => n!("Change {controller}" as label, controller = controller),
    }
}

/// Returns the events that are selected afterwards.
pub fn edit(
    editor: &mut Editor,
    clip: &Clip,
    verb: &str,
    kind: ControlKind,
    edit: &ControlEdit,
) -> Result<Vec<ControlId>, EditError> {
    let source = clip.source;
    let label = label(verb, kind);
    let is_inside = |tick: i64| (clip.source_start..clip.source_end).contains(&tick);
    let check = |tick| match is_inside(tick) {
        true => Ok(()),
        false => Err(EditError::Impossible(OUTSIDE.0)),
    };
    editor.group(&label, |editor| match edit {
        ControlEdit::Add(new) => {
            let Some((first, last)) = new.first().zip(new.last()) else {
                return Ok(Vec::new());
            };
            check(first.tick)?;
            check(last.tick)?;
            let replaced: Vec<_> = (editor.project().controls(source).iter())
                .filter(|c| c.kind == kind && (first.tick..=last.tick).contains(&c.tick))
                .map(|c| c.id)
                .collect();
            editor.delete_controls(source, &replaced)?;
            editor.add_controls(source, new)
        }
        ControlEdit::Place(controls) => {
            editor.place_controls(source, controls, &label)?;
            Ok(controls.iter().map(|c| c.id).collect())
        }
        ControlEdit::Draw { range, steps } => {
            check(range.start)?;
            let ids = |editor: &Editor| -> BTreeSet<_> {
                let controls = editor.project().controls(source);
                controls.iter().map(|c| c.id).collect()
            };
            let old = ids(editor);
            editor.draw_controls(source, kind, range.clone(), steps)?;
            Ok(ids(editor).difference(&old).copied().collect())
        }
        ControlEdit::Delete { ids, up } => {
            editor.delete_controls(source, ids)?;
            if let Some(tick) = *up {
                editor.add_controls(source, &[NewControl::new(tick, kind, 0.0)])?;
            }
            Ok(Vec::new())
        }
        ControlEdit::ThinOut(range) => {
            editor.thin_controls_in(source, kind, range.clone(), REDUNDANT)?;
            Ok(Vec::new())
        }
    })
}
