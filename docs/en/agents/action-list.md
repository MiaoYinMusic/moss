# Action list

[中文](../../zh/agents/action-list.md)

[Read the project](reading.md) first and use [read check](reading.md#read-check) to find problems. Look up action names by category below. Use the [MCP tools](mcp.md#find-actions) for arguments and examples. See how to [group actions in one request](actions.md#one-request).

To audition a take, use [audition_take and stop_audition in transport](mcp.md#local-transport).

| Category | Actions |
| --- | --- |
| [Tracks and sends](editing.md#edit-several-channel-strips-at-once) | `add_track`, `set_strip`, `set_output`, `set_track_inputs`, `monitor_tracks`, `arm_tracks`, `solo_tracks`, `freeze_track`, `unfreeze_track`, `delete_track`, `duplicate_track`, `move_tracks`, `create_track_stack`, `flatten_track_stack`, `convert_folder_stack`, `group_into_bus`, `add_send`, `set_send`, `remove_send`, `add_output_bus`, `remove_output_bus` |
| [Groups](editing.md#groups) | `add_group`, `set_group`, `remove_group` |
| [Effects](editing.md#effects-and-routing) | `add_effect`, `set_effect`, `move_effect`, `replace_effect`, `remove_effect`, `set_parameter`, `take_over`, `set_midi_chord`, `set_midi_pattern`, `apply_midi_effects`, `add_eq_band`, `set_threshold_from_sound`, `match_loudness` |
| [Drums](editing.md#drums) | `set_pad` |
| [Sampler](editing.md#sampler) | `add_zone`, `set_zone`, `add_round_robin`, `slice_zone`, `map_zones`, `map_by_pitch`, `find_loop`, `remove_zone`, `slice_region` |
| [Wave Synth](editing.md#wave-synth), not offered yet | `modulate`, `draw_lfo`, `move_effect_inside` |
| [Presets](editing.md#presets) | `save_preset`, `edit_preset` |
| [Flex Pitch](editing.md#flex-pitch) | `correct_pitch`, `set_pitch`, `move_pitch_notes`, `split_pitch_note`, `join_pitch_notes`, `reset_pitch`, `notes_from_audio` |
| [Automation](editing.md#automation) | `write_automation`, `delete_automation`, `thin_automation` |
| [Write regions](editing.md#write-regions) | `add_audio`, `add_region`, `add_notes` |
| [Notes and controllers](editing.md#notes-and-controllers) | `split_notes`, `join_notes`, `remove_overlaps`, `change_notes`, `delete_notes`, `transpose`, `legato`, `change_speed`, `write_controller`, `delete_controller` |
| [Regions](editing.md#regions) | `capture_midi`, `move_regions`, `copy_regions`, `delete_regions`, `split_regions`, `join_regions`, `trim_region`, `set_region`, `make_independent`, `duplicate_part`, `stretch_midi`, `pack_takes`, `unpack_takes`, `edit_take`, `choose_take`, `comp`, `flatten_takes`, `slice_at_hits`, `reset_flex` |
| [Timing](editing.md#quantize-swing-and-align) | `flex_marker`, `quantize`, `swing`, `align`, `apply_groove`, `humanize` |
| [Tempo and sections](editing.md#tempo-time-signatures-and-sections), [Keys and chords](editing.md#keys-chords-and-colors) | `rename_song`, `set_tempo`, `write_tempo`, `edit_change`, `set_signature`, `set_key`, `add_chord`, `set_chord`, `write_chords`, `copy_chords`, `delete_chords`, `add_marker`, `set_marker`, `delete_marker`, `add_section`, `set_section`, `split_section`, `move_sections`, `copy_sections`, `clear_sections`, `remove_sections` |
| [Files and measurements](editing.md#files-and-measurements) | `import_audio`, `import_midi`, `normalize_regions`, `bounce_in_place`, `export`, `measure`, `save_template` |
