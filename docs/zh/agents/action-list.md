# 操作清单

[English](../../en/agents/action-list.md)

先[读取项目](reading.md)，用 [read check](reading.md#read-check) 找出问题，再按类别查操作名。参数和例子可用 [MCP 工具](mcp.md#查找操作)查询，组合方式见[一次请求](actions.md#一次请求)。

试听分段用 [transport 的 audition_take 和 stop_audition](mcp.md#本机走带)。

| 类别 | 操作 |
| --- | --- |
| [轨道与发送](editing.md#同时改几条通道条) | `add_track`、`set_strip`、`set_output`、`set_track_inputs`、`monitor_tracks`、`arm_tracks`、`solo_tracks`、`freeze_track`、`unfreeze_track`、`delete_track`、`duplicate_track`、`move_tracks`、`create_track_stack`、`flatten_track_stack`、`convert_folder_stack`、`group_into_bus`、`add_send`、`set_send`、`remove_send`、`add_output_bus`、`remove_output_bus` |
| [混音组](editing.md#混音组) | `add_group`、`set_group`、`remove_group` |
| [效果器](editing.md#效果器和路由) | `add_effect`、`set_effect`、`move_effect`、`replace_effect`、`remove_effect`、`set_parameter`、`take_over`、`set_midi_chord`、`set_midi_pattern`、`apply_midi_effects`、`add_eq_band`、`set_threshold_from_sound`、`match_loudness` |
| [Drums](editing.md#drums) | `set_pad` |
| [Sampler](editing.md#sampler) | `add_zone`、`set_zone`、`add_round_robin`、`slice_zone`、`map_zones`、`map_by_pitch`、`find_loop`、`remove_zone`、`slice_region` |
| [Wave Synth](editing.md#wave-synth)，目前还不提供 | `modulate`、`draw_lfo`、`move_effect_inside` |
| [预置](editing.md#预置) | `save_preset`、`edit_preset` |
| [Flex Pitch](editing.md#flex-pitch) | `correct_pitch`、`set_pitch`、`move_pitch_notes`、`split_pitch_note`、`join_pitch_notes`、`reset_pitch`、`notes_from_audio` |
| [自动化](editing.md#自动化) | `write_automation`、`delete_automation`、`thin_automation` |
| [写入片段](editing.md#写入片段) | `add_audio`、`add_region`、`add_notes` |
| [音符与控制器](editing.md#音符与控制器) | `split_notes`、`join_notes`、`remove_overlaps`、`change_notes`、`delete_notes`、`transpose`、`legato`、`change_speed`、`write_controller`、`delete_controller` |
| [片段](editing.md#片段) | `capture_midi`、`move_regions`、`copy_regions`、`delete_regions`、`split_regions`、`join_regions`、`trim_region`、`set_region`、`make_independent`、`duplicate_part`、`stretch_midi`、`pack_takes`、`unpack_takes`、`edit_take`、`choose_take`、`comp`、`flatten_takes`、`slice_at_hits`、`reset_flex` |
| [时间](editing.md#量化摇摆和对齐) | `flex_marker`、`quantize`、`swing`、`align`、`apply_groove`、`humanize` |
| [速度和段落](editing.md#速度拍号和段落)、[调号和和弦](editing.md#调号和弦和颜色) | `rename_song`、`set_tempo`、`write_tempo`、`edit_change`、`set_signature`、`set_key`、`add_chord`、`set_chord`、`write_chords`、`copy_chords`、`delete_chords`、`add_marker`、`set_marker`、`delete_marker`、`add_section`、`set_section`、`split_section`、`move_sections`、`copy_sections`、`clear_sections`、`remove_sections` |
| [文件与测量](editing.md#文件与测量) | `import_audio`、`import_midi`、`normalize_regions`、`bounce_in_place`、`export`、`measure`、`save_template` |
