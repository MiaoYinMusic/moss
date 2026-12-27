# moss-ui-kit

[中文](README.zh-CN.md)

Moss windows share [buttons, menus and other controls](src/lib.rs), icons, colors and drawing tools. The [text field](src/text_field/mod.rs) handles selection, input methods and undo. With `drive`, scripts can find controls by name.

Write each text of the interface with [`t!`](src/words/mod.rs), such as `t!("Save")`. It is looked up in the language of the window. The languages are in [`languages`](languages), and a mistake in one of these files stops the build.

## Start a panel

Follow the [Bell panel](examples/bell.rs). List the parameters and make one [Parameters](src/parameters/mod.rs) entity per panel. Pass in the current values and the IDs with automation. Lay out knobs, switches, choices, tabs and small value fields in rows and cards. Give the envelope card four IDs in attack, decay, sustain and release order. The plot and value row take a fixed 419 × 102 pixels. The headless example needs GPUI’s `test-support` feature.

Give each parameter a unique ID. Use finite numbers with min < mid < max. Keep the default in range, including the ends. A choice needs at least two items and a valid zero-based index as its default.

Watch the entity for redraws. Wrap the layout with `panel` for menus and drag tracking. Listen for `Edit` to get changes, resets and menu requests.

Use `sync` for a full set and `update_values` for changes. Call `cx.notify()` when either returns true. Envelopes hold only the axes you move. Use `Handle::held` to hold IDs from the press. Apply the edit from `finish_hidden` before changing modes. Always apply the edit from `finish` before closing.

Keep the timeline, project commands and screen capture in the app. Add a part only when at least two places use it.

Use this kit for Moss’s own windows. Its GPUI windows cannot be embedded in another host’s window.
