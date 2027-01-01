//! Which function of the window carries out which command.

use std::collections::BTreeMap;

use gpui::prelude::*;
use gpui::{Action, App, Context, Div, Focusable, InteractiveElement, Window};
use moss_project_model::{TrackKind, UndoScope};

use crate::commands::*;
use crate::presenters::audio::{self, Cuts};
use crate::project_window::ProjectWindow;
use crate::project_window::control_bar_input::Subject;
use crate::project_window::layout::{Lower, Side};
use crate::project_window::workspace::Workspace;
use crate::timeline::Timeline;
use crate::timeline::automation::Extent;
use crate::timeline::global_tracks::GlobalTrack;
use crate::timeline::grid::Snap;

/// One press of a zoom key.
const ZOOM_STEP: f64 = 1.25;

impl ProjectWindow {
    pub fn with_actions(&self, root: Div, window: &Window, cx: &Context<Self>) -> Div {
        // Nothing that is open may keep somebody from going off the air.
        let root = root.on_action(in_shell::<ToggleCallMicrophone>(cx, |this, cx| {
            (this.document).update(cx, Workspace::toggle_call_microphone);
        }));
        if crate::file_dialogs::is_asking(window, cx) {
            return root;
        }
        // Even where the menus are in reach above a dialog, the song behind it stays as it is.
        if self.has_dialog(cx) {
            // The Share dialog tells people to choose Save As.
            return root.when(self.share_dialog.is_some(), |root| {
                root.on_action(in_window::<SaveAs>(cx, Self::save_as))
            });
        }
        let root = self.alternative_actions(root, cx);
        if self.entry.is_some() {
            return root;
        }
        let root = self.midi_actions(root, cx);
        let root = self.audio_file_actions(root, cx);
        let root = self.with_transport(root, cx);
        let root = self.with_window(root, cx);
        let root = self.with_markers(root, cx);
        let root = self.with_regions(root, window, cx);
        self.with_tracks(root, cx)
    }

    fn with_transport(&self, root: Div, cx: &Context<Self>) -> Div {
        root.on_action(in_shell::<PlayOrStop>(cx, Self::play_or_stop))
            .on_action(in_shell::<PlayFromSelection>(cx, Self::play_from_selection))
            .on_action(in_shell::<Record>(cx, Self::record))
            .on_action(in_shell::<CaptureRecording>(cx, Self::capture_recording))
            .when(
                self.document.read(cx).session().transport().recording,
                |root| root.on_action(in_shell::<DiscardRecording>(cx, Self::discard_recording)),
            )
            .on_action(cx.listener(|s, action: &SetOverlappingAudio, window, cx| {
                s.close_menus(window, cx);
                s.set_overlapping_audio(action.overlapping, cx);
            }))
            .on_action(cx.listener(|s, action: &SetOverlappingMidi, window, cx| {
                s.close_menus(window, cx);
                s.set_overlapping_midi(action.overlapping, cx);
            }))
            .on_action(in_shell::<ToggleAutoInputMonitoring>(
                cx,
                Self::toggle_auto_input,
            ))
            .on_action(in_shell::<KeyboardTransposeUp>(cx, |this, cx| {
                this.transpose_keyboard(1, cx);
            }))
            .on_action(in_shell::<KeyboardTransposeDown>(cx, |this, cx| {
                this.transpose_keyboard(-1, cx);
            }))
            .when(self.keyboard_transpose(cx) != 0, |root| {
                root.on_action(in_shell::<ResetKeyboardTranspose>(cx, |this, cx| {
                    this.set_keyboard_transpose(0, cx);
                }))
            })
            .on_action(in_shell::<ToggleCountIn>(cx, Self::toggle_count_in))
            .on_action(in_shell::<ToggleMetronome>(cx, Self::toggle_metronome))
            .on_action(in_shell::<GoToEndOfLastRegion>(
                cx,
                Self::go_to_end_of_last_region,
            ))
            .on_action(in_window::<GoToPosition>(cx, |this, window, cx| {
                #[cfg(target_os = "macos")]
                crate::macos::consume_field_opener(window);
                this.open_entry(Subject::Position, true, window, cx);
                #[cfg(target_os = "linux")]
                crate::app_menu::consume_field_opener("/", window, cx);
            }))
            .on_action(in_timeline::<GoToBeginning>(cx, |t, cx| t.go_to(0, cx)))
            .on_action(in_timeline::<Rewind>(cx, Timeline::go_to_previous_bar))
            .on_action(in_timeline::<Forward>(cx, Timeline::go_to_next_bar))
            .on_action(in_timeline::<ToggleCycle>(cx, Timeline::toggle_cycle))
            .on_action(in_timeline::<ToggleAutopunch>(
                cx,
                Timeline::toggle_autopunch,
            ))
            .on_action(in_timeline::<SetPunchIn>(cx, |t, cx| {
                t.set_punch_locator(true, cx);
            }))
            .on_action(in_timeline::<SetPunchOut>(cx, |t, cx| {
                t.set_punch_locator(false, cx);
            }))
            .when(
                !self.document.read(cx).selection().regions.is_empty()
                    || self.timeline.read(cx).globals.has_boxes_selected(),
                |root| {
                    root.on_action(in_timeline::<SetRoundedLocators>(cx, |t, cx| {
                        t.set_locators(true, cx);
                    }))
                    .on_action(in_timeline::<SetLocators>(cx, |t, cx| {
                        t.set_locators(false, cx);
                    }))
                },
            )
    }

    fn with_markers(&self, root: Div, cx: &Context<Self>) -> Div {
        let w = self.document.read(cx);
        let root = root
            .on_action(in_timeline::<CreateMarker>(cx, |t, cx| {
                t.new_marker(Some(Snap::Bar), cx);
            }))
            .on_action(in_timeline::<CreateMarkerWithoutRounding>(cx, |t, cx| {
                t.new_marker(None, cx);
            }))
            .when(!w.selection().regions.is_empty(), |root| {
                root.on_action(in_timeline::<CreateMarkerForRegions>(
                    cx,
                    Timeline::new_marker_for_regions,
                ))
            });
        if w.project().markers().is_empty() {
            return root;
        }
        root.on_action(in_timeline::<DeleteMarker>(
            cx,
            Timeline::delete_marker_at_playhead,
        ))
        .on_action(without_drag::<RenameMarker>(cx, Timeline::rename_marker))
        .on_action(in_timeline::<GoToPreviousMarker>(cx, |t, cx| {
            t.go_to_marker(-1, cx);
        }))
        .on_action(in_timeline::<GoToNextMarker>(cx, |t, cx| {
            t.go_to_marker(1, cx);
        }))
        .on_action(in_timeline::<CycleMarker>(cx, |t, cx| {
            t.cycle_marker(0, cx)
        }))
        .on_action(in_timeline::<CyclePreviousMarker>(cx, |t, cx| {
            t.cycle_marker(-1, cx);
        }))
        .on_action(in_timeline::<CycleNextMarker>(cx, |t, cx| {
            t.cycle_marker(1, cx);
        }))
    }

    /// Files, panels and the view. What works without a project is in `application`.
    fn with_window(&self, root: Div, cx: &Context<Self>) -> Div {
        root.on_action(|_: &CloseProject, _, cx| cx.defer(crate::application::close_project))
            .on_action(in_shell::<Save>(cx, Self::save))
            .on_action(in_window::<SaveAs>(cx, Self::save_as))
            .on_action(in_shell::<ImportAudio>(cx, Self::choose_audio))
            .on_action(in_window::<SaveAsTemplate>(cx, Self::save_as_template))
            .on_action(in_window::<Bounce>(cx, Self::open_bounce))
            .on_action(in_window::<Share>(cx, Self::open_share))
            .on_action(in_shell::<ToggleInspector>(cx, Self::toggle_inspector))
            .on_action(in_window::<ToggleMixer>(cx, |this, window, cx| {
                this.toggle_lower(Lower::Mixer, window, cx);
            }))
            .on_action(in_window::<TogglePianoRoll>(cx, |this, window, cx| {
                this.toggle_lower(Lower::Editor, window, cx);
            }))
            .on_action(in_window::<ToggleEditor>(cx, |this, window, cx| {
                this.toggle_lower(Lower::Editor, window, cx);
            }))
            .on_action(in_window::<ToggleUndoHistory>(cx, |this, window, cx| {
                this.toggle_side(Side::History, window, cx);
            }))
            .on_action(in_window::<ToggleProjectAudio>(cx, |this, window, cx| {
                this.toggle_side(Side::Audio, window, cx);
            }))
            .on_action(in_window::<SearchProjectAudio>(cx, Self::search_audio))
            .on_action(in_window::<SearchPresets>(cx, |this, window, cx| {
                (this.effects.panels).update(cx, |panels, cx| panels.search(window, cx));
            }))
            .on_action(in_shell::<PlayProjectAudio>(cx, Self::play_audio))
            .on_action(in_window::<TogglePeople>(cx, |this, window, cx| {
                this.toggle_side(Side::People, window, cx);
            }))
            .on_action(in_window::<ToggleMessages>(cx, |this, window, cx| {
                this.toggle_side(Side::Messages, window, cx);
            }))
            .on_action(in_window::<ToggleMusicalTyping>(cx, Self::toggle_typing))
            .on_action(in_shell::<TogglePluginWindows>(
                cx,
                Self::toggle_plugin_windows,
            ))
            .on_action(in_timeline::<ToggleSnap>(cx, Timeline::toggle_snap))
            .on_action(in_timeline::<ToggleCatch>(cx, Timeline::toggle_catch))
            .on_action(in_timeline::<ToggleGlobalTracks>(
                cx,
                Timeline::toggle_globals,
            ))
            .on_action(in_timeline::<ConfigureGlobalTracks>(
                cx,
                Timeline::configure_globals,
            ))
            .on_action(in_timeline::<ToggleArrangementTrack>(cx, |t, cx| {
                t.toggle_global_track(GlobalTrack::Arrangement, cx);
            }))
            .on_action(in_timeline::<ToggleMarkerTrack>(cx, |t, cx| {
                t.toggle_global_track(GlobalTrack::Marker, cx);
            }))
            .on_action(in_timeline::<ToggleTempoTrack>(cx, |t, cx| {
                t.toggle_global_track(GlobalTrack::Tempo, cx);
            }))
            .on_action(in_timeline::<ToggleSignatureTrack>(cx, |t, cx| {
                t.toggle_global_track(GlobalTrack::Signature, cx);
            }))
            .on_action(in_timeline::<ToggleChordTrack>(cx, |t, cx| {
                t.toggle_global_track(GlobalTrack::Chord, cx);
            }))
            .on_action(in_timeline::<CreateChord>(cx, Timeline::new_chord))
            .on_action(in_timeline::<ZoomToFit>(cx, Timeline::zoom_to_fit))
            .on_action(in_timeline::<ZoomIn>(cx, |t, cx| t.zoom_by(ZOOM_STEP, cx)))
            .on_action(in_timeline::<ZoomOut>(cx, |t, cx| {
                t.zoom_by(1.0 / ZOOM_STEP, cx);
            }))
            .on_action(in_timeline::<ZoomVerticalIn>(cx, |t, cx| {
                t.zoom_tracks_by(ZOOM_STEP as f32, cx);
            }))
            .on_action(in_timeline::<ZoomVerticalOut>(cx, |t, cx| {
                t.zoom_tracks_by(1.0 / ZOOM_STEP as f32, cx);
            }))
    }

    fn with_regions(&self, root: Div, window: &Window, cx: &Context<Self>) -> Div {
        let w = self.document.read(cx);
        let session = w.session();
        let editor = session.editor();
        let panels = self.effects.panels.read(cx);
        let can_undo = session.slot_tried().is_some()
            || panels.is_coming(cx)
            || panels.has_hand(cx)
            || session.transport().recording
            || !session.recording().is_empty()
            || editor.undo_label(UndoScope::Edits).is_some();
        let can_redo =
            session.can_redo_recording() || editor.redo_label(UndoScope::Edits).is_some();
        let root = root
            .when(can_undo, |root| {
                root.on_action(in_shell::<Undo>(cx, |this, cx| {
                    // What a hand still pulls in a window of a device is the newest change.
                    if (this.effects.panels).update(cx, |p, cx| p.give_up_hand(cx)) {
                        return;
                    }
                    this.timeline.update(cx, Timeline::cancel_before_history);
                    // A chosen preset that is not heard yet is given up before the song changes.
                    let was_coming = (this.effects.panels).update(cx, |p, cx| p.cancel_coming(cx));
                    let is_tried = this.document.read(cx).session().slot_tried().is_some();
                    if !was_coming || is_tried {
                        let before = this.document.read(cx).session().editor().history_len();
                        this.document.update(cx, |document, cx| document.undo(cx));
                        this.timeline
                            .update(cx, |t, cx| t.follow_history(before, cx));
                    }
                }))
            })
            .when(can_redo, |root| {
                root.on_action(in_shell::<Redo>(cx, |this, cx| {
                    (this.effects.panels).update(cx, |p, cx| p.give_up_hand(cx));
                    this.timeline.update(cx, Timeline::cancel_before_history);
                    let before = this.document.read(cx).session().editor().history_len();
                    this.document.update(cx, |document, cx| document.redo(cx));
                    this.timeline
                        .update(cx, |t, cx| t.follow_history(before, cx));
                }))
            });
        // Menus dispatch actions directly, without checking key contexts.
        let t = self.timeline.read(cx);
        let audio = self.audio.focus_handle(cx);
        let is_here = [&self.focus, &t.focus, &audio].map(|focus| focus.is_focused(window));
        if !is_here.contains(&true) {
            return root;
        }
        let ids = &w.selection().regions;
        // Each view owns its snapshot. A note copy supersedes any saved regions.
        let can_paste = !self.roll.read(cx).has_clipboard()
            && (!t.globals.copied_chords.is_empty()
                || !t.globals.copied.is_empty()
                || !(t.clipboard.is_empty() && t.automation.copied.is_empty())
                    && w.selection().track.is_some());
        let can_copy = !ids.is_empty() || t.automation.has_selection() || t.globals.can_copy();
        let can_delete = can_copy || t.globals.has_selection();
        let root = root
            .when(can_paste, |root| {
                root.on_action(in_timeline::<Paste>(cx, |t, cx| t.paste(cx)))
            })
            .when(can_delete, |root| {
                root.on_action(in_timeline::<DeleteSelection>(
                    cx,
                    Timeline::delete_selected,
                ))
            })
            .when(can_copy, |root| {
                root.on_action(in_timeline::<Cut>(cx, |t, cx| t.copy(true, cx)))
                    .on_action(in_timeline::<Copy>(cx, |t, cx| t.copy(false, cx)))
            });
        // The frame of a section, and not what is in it.
        let splits_section = t.can_split_section(cx);
        let root = root.when(splits_section, |root| {
            root.on_action(in_timeline::<Split>(cx, Timeline::split_section))
        });
        let root = root.when(
            t.globals.has_chords_selected() || w.project().clips().len() != 0,
            |root| root.on_action(in_timeline::<SelectAll>(cx, Timeline::select_all)),
        );
        if w.project().clips().len() == 0 {
            return root;
        }
        let root = root
            .on_action(in_timeline::<PreviousRegion>(cx, |t, cx| {
                t.neighbor(false, cx)
            }))
            .on_action(in_timeline::<NextRegion>(cx, |t, cx| t.neighbor(true, cx)))
            // With something else selected, nobody expects all tracks to be cut.
            .when(w.can_split() && !t.globals.has_any_selected(), |root| {
                root.on_action(in_timeline::<Split>(cx, |t, cx| {
                    t.split(t.playhead(cx), cx)
                }))
            });
        if ids.is_empty() {
            return root;
        }
        let is_there = |kind| w.selected_regions().any(|c| c.kind == kind);
        let (midi, audio) = (is_there(TrackKind::Instrument), is_there(TrackKind::Audio));
        let project = w.project();
        let has_markers = audio && ids.iter().any(|id| audio::has_markers(project, *id));
        let is_flexed = audio && ids.iter().any(|id| audio::is_flexed(project, *id));
        let mut tracks: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for clip in w.selected_regions() {
            tracks.entry(clip.track).or_default().push(clip);
        }
        let can_join = !tracks.is_empty()
            && (tracks.values()).all(|clips| clips.len() > 1 || clips[0].repeats());
        let can_pack = audio && tracks.len() == 1 && tracks.values().all(|clips| clips.len() > 1);
        let has_takes = w.selected_regions().any(|clip| clip.chosen.is_some());
        let has_audio_takes = w.has_audio_takes();
        let with_takes = |root: Div| {
            root.on_action(in_timeline::<ToggleTakes>(cx, |t, cx| t.toggle_takes(cx)))
                .on_action(in_timeline::<PreviousTake>(cx, |t, cx| t.step_take(-1, cx)))
                .on_action(in_timeline::<NextTake>(cx, |t, cx| t.step_take(1, cx)))
                .on_action(without_drag::<RenameTake>(cx, Timeline::rename_chosen_take))
                .on_action(in_timeline::<DeleteTake>(cx, |t, cx| {
                    if let Some(choice) = t.chosen_take(cx) {
                        t.delete_take(choice, cx);
                    }
                }))
                .on_action(in_timeline::<FlattenTakes>(cx, |t, cx| t.flatten_takes(cx)))
                .on_action(in_timeline::<FlattenAndMerge>(cx, |t, cx| t.join(true, cx)))
                .on_action(in_timeline::<UnpackTakes>(cx, |t, cx| {
                    t.unpack_takes(false, cx);
                }))
        };
        let with_audio_takes = |root: Div| {
            root.on_action(in_timeline::<ToggleQuickSwipe>(cx, |t, cx| {
                t.toggle_quick_swipe(cx);
            }))
            .on_action(in_timeline::<NewComp>(cx, |t, cx| t.new_comp(cx)))
            .on_action(without_drag::<UnpackTakesToTracks>(cx, |t, _, cx| {
                t.unpack_takes(true, cx);
            }))
        };
        let root = root.when(can_join, |root| {
            root.on_action(in_timeline::<Join>(cx, |t, cx| t.join(false, cx)))
        });
        root.on_action(in_timeline::<Repeat>(cx, |t, cx| t.repeat(cx)))
            .on_action(in_timeline::<MuteRegions>(cx, |t, cx| t.mute_regions(cx)))
            .on_action(in_timeline::<LoopRegions>(cx, |t, cx| t.loop_regions(cx)))
            .when(ids.iter().any(|id| w.is_alias(*id)), |root| {
                root.on_action(in_timeline::<Independent>(cx, |t, cx| {
                    t.edit_selection(cx, |e, ids| e.make_independent(ids));
                }))
            })
            .on_action(in_timeline::<MoveToPlayhead>(cx, |t, cx| {
                t.move_to_playhead(cx);
            }))
            .on_action(in_shell::<Quantize>(cx, Self::quantize))
            .when(audio, |root| {
                root.on_action(in_shell::<SliceAtTransients>(cx, |this, cx| {
                    this.slice(Cuts::Transients, cx);
                }))
            })
            .when(has_markers, |root| {
                root.on_action(in_shell::<SliceAtFlexMarkers>(cx, |this, cx| {
                    this.slice(Cuts::FlexMarkers, cx);
                }))
            })
            .when(is_flexed, |root| {
                root.on_action(in_shell::<ResetFlex>(cx, Self::reset_flex))
            })
            .when(can_pack, |root| {
                root.on_action(in_timeline::<PackTakes>(cx, |t, cx| t.pack_takes(cx)))
            })
            .when(has_takes, with_takes)
            .when(has_audio_takes, with_audio_takes)
            .when(midi, |root| {
                root.on_action(in_shell::<TransposeUp>(cx, |this, cx| {
                    this.transpose(1, cx);
                }))
                .on_action(in_shell::<TransposeDown>(cx, |this, cx| {
                    this.transpose(-1, cx);
                }))
                .on_action(in_shell::<TransposeOctaveUp>(cx, |this, cx| {
                    this.transpose(12, cx);
                }))
                .on_action(in_shell::<TransposeOctaveDown>(cx, |this, cx| {
                    this.transpose(-12, cx);
                }))
            })
            .on_action(in_timeline::<NudgeLeft>(cx, |t, cx| t.nudge(-1, cx)))
            .on_action(in_timeline::<NudgeRight>(cx, |t, cx| t.nudge(1, cx)))
            .on_action(without_drag::<RenameRegions>(cx, Timeline::rename_regions))
    }

    /// Makes the instruments mine that keep me from changing the selected regions.
    fn take_over(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let slots = w.instruments_of_others();
            w.change(cx, |session| session.take_over_plugins(&slots));
        });
    }

    fn with_tracks(&self, root: Div, cx: &Context<Self>) -> Div {
        let root = root
            .on_action(in_timeline::<FollowTrackStacks>(cx, |t, cx| {
                t.document.update(cx, |w, cx| {
                    let on = !w.session().follows_stacks();
                    w.session_mut().follow_stacks(on);
                    cx.notify();
                });
            }))
            .on_action(without_drag::<NewTracks>(cx, Timeline::new_tracks))
            .on_action(without_drag::<NewInstrument>(cx, |t, _, cx| {
                t.add_track(TrackKind::Instrument, cx);
            }))
            .on_action(without_drag::<NewAudio>(cx, |t, _, cx| {
                t.add_track(TrackKind::Audio, cx);
            }));
        let w = self.document.read(cx);
        let root = root.when(w.can_take_over(), |root| {
            root.on_action(in_shell::<TakeOver>(cx, Self::take_over))
        });
        let selected = w.session().selected_tracks();
        let audio_ids = w.session().audio_tracks(&selected);
        let session = w.session();
        let root = root
            .when(!session.can_freeze(&selected).is_empty(), |root| {
                root.on_action(in_shell::<FreezeTrack>(cx, |this, cx| {
                    this.document.update(cx, Workspace::freeze_selected);
                }))
            })
            .when(!session.can_unfreeze(&selected).is_empty(), |root| {
                root.on_action(in_shell::<UnfreezeTrack>(cx, |this, cx| {
                    this.document.update(cx, Workspace::unfreeze_selected);
                }))
            })
            .when(!session.changed_since_freeze().is_empty(), |root| {
                root.on_action(in_shell::<FreezeChangedTracks>(cx, |this, cx| {
                    this.document.update(cx, Workspace::freeze_changed);
                }))
            });
        let root = root.when(audio::flex_track(w).is_some(), |root| {
            root.on_action(in_shell::<ToggleFlex>(cx, Self::toggle_flex))
        });
        let root = root
            .on_action(in_timeline::<ToggleAutomation>(
                cx,
                Timeline::toggle_automation,
            ))
            .on_action(in_timeline::<DeleteAllAutomation>(cx, |t, cx| {
                t.delete_automation(Extent::Everything, cx);
            }))
            .on_action(in_timeline::<ThinAutomation>(cx, Timeline::thin_automation));
        let Some(track) = w.selection().track.and_then(|id| w.project().track(id)) else {
            return root;
        };
        let root = root
            .on_action(in_timeline::<ToggleAutomationLanes>(cx, |t, cx| {
                if let Some(track) = t.document.read(cx).selection().track {
                    t.toggle_selected_lanes(track, cx);
                }
            }))
            .on_action(in_timeline::<PointAtBorders>(cx, |t, cx| {
                t.points_at_borders(false, cx);
            }))
            .on_action(in_timeline::<PointsAtBorders>(cx, |t, cx| {
                t.points_at_borders(true, cx);
            }))
            .on_action(in_timeline::<DeleteVisibleAutomation>(cx, |t, cx| {
                if t.document.read(cx).session().selected_tracks().len() > 1 {
                    t.clear_selected_automation(true, cx);
                } else {
                    t.delete_automation(Extent::Visible, cx);
                }
            }))
            .on_action(in_timeline::<DeleteTrackAutomation>(cx, |t, cx| {
                if t.document.read(cx).session().selected_tracks().len() > 1 {
                    t.clear_selected_automation(false, cx);
                } else {
                    t.delete_automation(Extent::Track, cx);
                }
            }));
        let root = root
            .on_action(in_timeline::<ExtendUp>(cx, |t, cx| t.extend_tracks(-1, cx)))
            .on_action(in_timeline::<ExtendDown>(cx, |t, cx| {
                t.extend_tracks(1, cx)
            }));
        if track.kind == TrackKind::Output && selected.len() == 1 {
            return root.on_action(in_timeline::<MuteTrack>(cx, |t, cx| t.mute_track(cx)));
        }
        let target = w.stack_target();
        let root = root.on_action(without_drag::<CreateTrackStack>(cx, Timeline::stack_dialog));
        root.on_action(without_drag::<CreateFolderStack>(cx, |t, _, cx| {
            t.stack_selected_tracks(moss_project_model::StackKind::Folder, cx);
        }))
        .on_action(without_drag::<CreateSummingStack>(cx, |t, _, cx| {
            t.stack_selected_tracks(moss_project_model::StackKind::Summing, cx);
        }))
        .when(target.is_some(), |root| {
            root.on_action(without_drag::<FlattenTrackStack>(cx, |t, _, cx| {
                t.change_stack(false, cx)
            }))
        })
        .when(
            target.is_some_and(|id| {
                w.project().stack_kind(id) == Some(moss_project_model::StackKind::Folder)
            }),
            |root| {
                root.on_action(without_drag::<ConvertFolderStack>(cx, |t, _, cx| {
                    t.change_stack(true, cx)
                }))
            },
        )
        .on_action(without_drag::<DuplicateTrack>(cx, |t, _, cx| {
            t.duplicate_track(cx);
        }))
        .on_action(without_drag::<DeleteTrack>(cx, |t, _, cx| t.ask_delete(cx)))
        .on_action(without_drag::<RenameTrack>(
            cx,
            Timeline::rename_selected_track,
        ))
        .on_action(in_timeline::<RenderTrack>(cx, |t, cx| t.render_track(cx)))
        .on_action(in_timeline::<PreviousTrack>(cx, |t, cx| {
            t.step_track(-1, cx);
        }))
        .on_action(in_timeline::<NextTrack>(cx, |t, cx| t.step_track(1, cx)))
        .on_action(in_timeline::<MuteTrack>(cx, |t, cx| t.mute_track(cx)))
        .on_action(in_timeline::<SoloTrack>(cx, |t, cx| t.solo_track(cx)))
        .when(!audio_ids.is_empty(), |root| {
            root.on_action(in_timeline::<MonitorTrack>(cx, |t, cx| t.monitor_track(cx)))
        })
        .when(
            selected.iter().any(|&id| {
                w.project().track(id).is_some_and(|t| t.kind.has_clips())
                    || w.project().stack_kind(id).is_some()
            }),
            |root| root.on_action(in_timeline::<ArmTrack>(cx, |t, cx| t.arm_track(cx))),
        )
    }
}

/// A listener that carries out an action with a method of [`ProjectWindow`].
fn in_shell<A: Action>(
    cx: &Context<ProjectWindow>,
    run: fn(&mut ProjectWindow, &mut Context<ProjectWindow>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    in_window(cx, move |shell, _, cx| run(shell, cx))
}

/// The same, for a method that needs the window, for example to move the focus.
fn in_window<A: Action>(
    cx: &Context<ProjectWindow>,
    run: impl Fn(&mut ProjectWindow, &mut Window, &mut Context<ProjectWindow>) + 'static,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(move |shell, _: &A, window, cx| {
        shell.close_menus(window, cx);
        run(shell, window, cx);
    })
}

/// A listener that carries out an action with a method of [`Timeline`].
fn in_timeline<A: Action>(
    cx: &Context<ProjectWindow>,
    run: fn(&mut Timeline, &mut Context<Timeline>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    in_window(cx, move |shell, _, cx| shell.timeline.update(cx, run))
}

/// The same for dialogs about the tracks and for all that changes which tracks there are. They would
/// take from the pointer what is being dragged, so they wait for the release. What only changes the
/// view goes on, as scrolling does, and Undo has a rule of its own in the timeline.
fn without_drag<A: Action>(
    cx: &Context<ProjectWindow>,
    run: fn(&mut Timeline, &mut Window, &mut Context<Timeline>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    in_window(cx, move |shell, window, cx| {
        if shell.is_free_of_drags(cx) {
            shell.timeline.update(cx, |t, cx| run(t, window, cx));
        }
    })
}
