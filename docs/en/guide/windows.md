# Moss on Windows

[中文](../../zh/guide/windows.md)

Windows support is early. There is no installer yet, so you build Moss from source. It opens and saves songs, plays the built-in instruments and effects, and lets you enter notes with the mouse or the computer keyboard. You can record notes with Musical Typing and bounce a song or a track to a WAV file.

Some features are not available on Windows yet: audio-file import, recording audio, Bounce in Place, MIDI keyboards, voice calls, plug-ins and moving a project to the Recycle Bin. The tests of sharing pass on Windows, but nobody has shared a song between two computers there yet.

Moss writes audio files on Windows but cannot read them yet. Recordings and samples in a song from a Mac are silent, and Moss marks them with **Can't be read yet**. That does not mean that a file is damaged, so do not replace it.

## Menus, keys and mouse

The menus are in a row at the top of the window. Click one, or press Alt or F10 and use the arrow keys, Enter and Esc. Alt with the underlined letter opens a menu at once, such as Alt+F for File. What a Mac shows in a submenu stands in the menu itself, with the name of the submenu in front, such as **Takes > Show/Hide Takes**.

Most keys are those of a Mac with Ctrl for Command and Alt for Option. Some are the usual ones of Windows: Ctrl+Y also redoes, F2 renames, F11 turns full screen on and off, the Menu key opens the shortcut menu of the selection, Alt+F4 closes the window, and Alt+Space opens the system menu of the window. In a text field, Ctrl+Left and Ctrl+Right go by words, and Ctrl+Backspace and Ctrl+Del delete one. The menus show the key of each command, and [Key commands](key-commands.md) lists them all with the mouse gestures.

If a key does nothing, another program may hold it for the whole computer, as AMD Software does with Ctrl+Shift+I and Ctrl+Shift+E. The command is in the menus, too.

Where these pages quote “this Mac”, Moss on Windows says “this computer”.

## Build Moss

You need Windows 11 on a 64-bit Intel or AMD processor and a graphics card with Direct3D 11. Install [Build Tools for Visual Studio](https://visualstudio.microsoft.com/downloads/) with **Desktop development with C++**, then [rustup](https://rustup.rs/). The repository pins the [Rust version](../../../rust-toolchain.toml), and rustup installs it on first use. Do not override it.

Then build and run Moss at the repository root in PowerShell. `MOSS_COMMIT` adds the commit to `moss --version`. For a quicker debug build, leave out `--release` and run `target\debug\moss.exe`.

```powershell
$env:MOSS_COMMIT = git rev-parse --short HEAD
cargo build --release -p moss
target\release\moss.exe
```

If you start Moss from File Explorer, a console window opens beside it. Closing that window ends Moss. To try Moss without touching your usual settings, give it a separate profile folder, such as `target\release\moss.exe --profile C:\moss-try`.

`scripts/test-all.sh clippy app` runs the checks of the app in Git Bash. Run `cargo fetch --locked` once before it. It leaves out the tests listed in [linux-skips.txt](../../../scripts/linux-skips.txt) and [windows-skips.txt](../../../scripts/windows-skips.txt).

Copies of Moss built from different versions may refuse to work together. Ask your collaborator which version they run and [check out the same release](linux.md#build-the-release-your-collaborator-runs).

## Check by hand

These checks cover what the automatic tests on Windows cannot. Run them after you build a new version.

1. The window opens, draws and responds to the mouse.
2. Create a project, add a note, close Moss with Alt+F4, start it again and reopen the project. The note is still there.
3. Play a software instrument track and hear it through your output.
4. Tap Alt. The first menu is marked, and a second tap closes the menus. Drag a region with Alt held and let go: the region is copied, and no menu opens. Switch to another program with Alt+Tab and back: no menu opens.
5. Undo with Ctrl+Z, redo with Ctrl+Y, rename a region with F2 and delete it with Del.
6. Type a name with signs that need AltGr on your keyboard, such as @ or €, and with your input method, if you use one.
7. Press F11 twice. The window fills the screen and comes back to its old size.
