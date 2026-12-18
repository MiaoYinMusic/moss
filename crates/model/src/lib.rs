//! The project: tracks, regions, notes, plug-ins, and everybody's edits.
//!
//! ```text
//!  Editor ── one gesture ──► Change ──► Document ──► Project ──► app, engine
//!                              │      (merged table)  (what people see)
//!                              └──► disk, other computers
//! ```
//!
//! * [`Editor`] is an open project. It has one function for each gesture, undo,
//!   the history, and the folder on disk. Nothing else changes a project.
//! * [`Change`] is what one gesture wrote. It is what is stored and sent.
//! * [`Document`] merges changes. All computers that have the same changes have
//!   the same document, whatever the order in which they arrived.
//! * [`Project`] is computed from the document, and is what everybody reads.
//!
//! Everything has a stable id. Musical time is an integer number of ticks, so
//! replicas can never disagree because of rounding. A clip shows a part of a
//! [`Source`], in time of the source; see [`Clip`].

mod arrange;
mod bars;
mod change;
mod chord;
mod crossing;
mod curve;
pub mod demo;
mod edit;
mod editor;
mod feel;
mod flex;
mod folder;
mod history;
mod id;
mod key;
mod midifx;
mod mixing;
pub use midifx::{
    MAX_MIDI_FX, MidiChain, MidiEffect, MidiInput, MidiKnob, MidiPlayer, MidiScore, chord_start,
};
mod play;
mod print;
mod project;
pub mod project_file;
mod recipe;
mod refresh;
mod stacks;
pub use stacks::StackKind;
mod table;
mod takes;
mod tempo;
mod time;
mod value;
mod zones;
pub use zones::Zone;

pub use arrange::{Marker, SongSection};
pub use bars::{Bar, Bars, Beat};
pub use change::{Agent, Author, Change, ChangeError, ChangeKind, NEWEST_FORMAT};
pub use chord::{Chord, ChordKind, ChordSpan, Extension, Extensions};
pub use crossing::{Crossing, Outcome};
pub use curve::{Curve, Motion, fader_decibels, fader_position, gain_of, thinned};
pub use edit::{
    Apart, AutomationPass, ClipTarget, MAX_SENDS, Moves, NO_CUT, NewControl, NewNote, NewRecording,
    NewTake, NewTakes, NewVersion, OutOfStep, PITCH_VERSION, PitchEdit, PitchNote, PitchScale,
    PitchTarget, QuantizeOptions, Retimed, Retiming, Step, Stroke, passed_controls,
};
pub use editor::{Clock, EditError, Editor};
pub use feel::{Anchors, Groove, GrooveStep, Onset, SwingGrid};
pub use flex::{FlexMap, FlexMode, FlexPoint, RegionPitch, SAME_HIT, flex_room};
pub use folder::{FolderError, InputChannels, Local, ProjectFolder};
pub use history::{HistoryEntry, HistoryObject, HistoryWrites, LeftOut, UndoScope};
pub use id::{
    ChangeId, ChordId, ClipId, CompId, ControlId, FileHash, FlexId, MarkerId, NoteId, ObjectId,
    ParseHashError, PersonId, PointId, PrintId, SendId, SlotId, SongSectionId, SourceId,
    TakeFolderId, TakeId, TrackId, VersionId, ZoneId,
};
pub use key::{KeySignature, Keys, NoteName};
pub use mixing::{BusSend, Point};
pub use play::{AudioSpan, Performance, PlayControl, PlayNote};
pub use print::{NewPrint, Passage, PassageSound, Print, PrintJob, PrintRecipe, Printed, Segment};
pub use project::{
    Clip, Control, Dirty, DragMode, FadeType, MAX_CLIP_GAIN_DB, MAX_FADE_MS, MAX_VOLUME_DB,
    MIN_VOLUME_DB, Note, Person, Project, Recipe, Recording, Slot, Source, SourceKind, TempoPoint,
    Track, Version,
};
pub use recipe::{Fit, RenderJob};
pub use table::Document;
pub use takes::{Choice, Chosen, Comp, CompPart, Section, Take, TakeFolder};
pub use tempo::TempoMap;
pub use time::{
    Bpm, MAX_TIME, SAMPLE_RATE, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, Ticks,
    TimeSignature,
};
pub(crate) use value::Placement;
pub use value::{
    Automated, BuiltIn, ControlKind, Device, Field, Loop, Plugin, PluginFormat, PluginKey, Tap,
    TrackKind, Value,
};

#[cfg(test)]
mod tests;
