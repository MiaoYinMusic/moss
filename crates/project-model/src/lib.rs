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

mod alternatives;
mod change;
mod conflicts;
pub mod demo;
mod edit;
mod editor;
pub mod file_name;
#[path = "../../file_sync.rs"]
mod file_sync;
mod history;
mod midi_effects;
mod project_folder;
mod template;
pub use midi_effects::{
    CHORD_KEYS, DrawnSteps, EchoEnd, EchoRow, MAX_MIDI_FX, MIDI_STEPS, MidiChain, MidiEffect,
    MidiInput, MidiKnob, MidiLight, MidiLightKind, MidiLights, MidiLines, MidiPage, MidiPlayer,
    MidiPreset, MidiScore, StepLane, chord_start, echo_row, touch,
};
mod playback;
mod project;
pub mod project_file;
pub use project::stacks::StackKind;
mod change_table;
mod time;
pub use project::sampler_zones::{
    MIN_SLICE, MOST_TURNS, SliceEdit, SliceMapping, SliceSets, Sound, TURNS_FULL, Zone,
    clean_slice_frames, free_slice_keys, slice_mapping, slice_set,
};

pub use alternatives::{AllSongs, Alternative};
pub use change::{
    Agent, Author, Change, ChangeError, ChangeKind, NEWEST_FORMAT, newest_format,
    offer_stack_regions,
};
pub use change_table::Document;
pub use conflicts::{EditConflict, Outcome};
pub use edit::{
    Apart, AutomationPass, ClipTarget, FilePlace, MAX_SENDS, Moves, NO_CUT, NewControl,
    NewMidiTake, NewNote, NewRecording, NewTake, NewTakes, NewVersion, NoteCopies, OutOfStep,
    OverlappingAudio, OverlappingMidi, PITCH_VERSION, PitchEdit, PitchNote, PitchScale,
    PitchTarget, QuantizeOptions, RegionAutomation, Retimed, Retiming, SavedMidiTake, Standing,
    Step, Stroke, begins_behind, passed_controls,
};
pub use editor::{
    Clock, EditError, Editor, Kept, Landed, Look, ProjectCopy, ReadAlternative, Settled, ToSettle,
    WrittenProject,
};
pub use history::{
    HistoryEntry, HistoryObject, HistorySlot, HistoryWrites, LeftOut, MixerEdit, StepAction,
    UndoScope,
};
pub use playback::freeze_key::{FreezeKey, LONGEST_TAIL_SECONDS};
pub use playback::instrument_renders::{Fit, RenderJob};
pub use playback::print_until::{PRINT_RINGS_ON, PrintUntil};
pub use playback::track_renders::{
    NewPrint, Passage, PassagePrints, PassageSound, Print, PrintJob, PrintRecipe, Printed, Segment,
};
pub use playback::{AudioSpan, Performance, PlayControl, PlayNote};
pub use project::arrangement::{Marker, SongSection};
pub use project::audio_files::AudioFile;
pub use project::automation_curve::{
    Bend, Curve, Motion, fader_decibels, fader_position, gain_of, thinned,
};
pub use project::flex::{FlexMap, FlexMode, FlexPoint, RegionPitch, SAME_HIT, flex_room};
pub use project::id::{
    ChangeId, ChordId, ClipId, CompId, ControlId, FileHash, FlexId, MarkerId, NoteId, ObjectId,
    ParseHashError, PersonId, PointId, PrintId, SendId, SlotId, SongSectionId, SourceId,
    TakeFolderId, TakeId, TrackId, VersionId, ZoneId,
};
pub use project::mixing::{BusSend, Point};
pub use project::takes::{Choice, Chosen, Comp, CompPart, Section, Take, TakeFolder};
pub(crate) use project::value::Placement;
pub use project::value::{
    Automated, BuiltIn, ControlKind, Device, Field, Loop, Plugin, PluginFormat, PluginKey, Tap,
    TrackKind, Value,
};
#[cfg(any(test, feature = "clip-visits"))]
pub use project::{CLIP_VISITS, LOOP_REFRESHES};
pub use project::{
    Clip, Control, Dirty, DragMode, FadeType, Hold, MAX_CLIP_GAIN_DB, MAX_FADE_MS, MAX_VOLUME_DB,
    MIN_VOLUME_DB, Note, Person, Placed, Project, Recording, RenderFingerprint, Slot, Source,
    SourceKind, TempoPoint, Track, Version,
};
pub use project_folder::{
    Flush, FolderError, FolderLock, Glance, InputChannels, Local, ProjectFolder,
};
pub use template::{Snapshot, bring_back};
pub use time::bars::{Bar, Bars, Beat};
pub use time::chord::{Chord, ChordKind, ChordSpan, Extension, Extensions};
pub use time::groove::{Anchors, Groove, GrooveStep, Onset, SwingGrid};
pub use time::key::{KeySignature, Keys, NoteName};
pub use time::tempo::TempoMap;
pub use time::{
    Bpm, MAX_TIME, SAMPLE_RATE, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, Ticks,
    TimeSignature, Weight,
};

#[cfg(test)]
mod tests;
