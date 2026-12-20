# moss-ui-kit

[中文](README.zh-CN.md)

Moss windows share [buttons, menus and other controls](src/lib.rs), icons, colors and drawing tools. The [text field](src/text_field/mod.rs) handles selection, input methods and undo. With `drive`, scripts can find controls by name.

## Start a panel

Follow the [Bell panel](examples/bell.rs). List the parameters and make one [Parameters](src/parameters/mod.rs) entity per panel. Pass in the current values and the IDs with automation. Lay out knobs, switches, choices, tabs and small value fields in rows and cards. Give the envelope card four IDs in attack, decay, sustain and release order.

Watch the entity for redraws. Wrap the layout with `panel` for menus and drag tracking. Listen for `Edit` to get changes, resets and menu requests.

Use `sync` for a full set of values and `update_values` for changes. A handle holds only the axes you move. Call `finish_hidden` before hiding controls and take the last change with `finish` before closing the panel. The app adds the slot and handles undo.

Keep the timeline, project commands and screen capture in the app. Add a part only when at least two places use it.

Use this kit for Moss’s own windows. Its GPUI windows cannot be embedded in another host’s window.
