# Moss on Linux

[中文](../../zh/guide/linux.md)

Linux support is early. You build Moss from source. It opens and saves songs, plays the built-in instruments and effects, and lets you enter notes with the mouse or the computer keyboard.

Some features are not available on Linux yet: audio-file import, recording audio, Bounce in Place, MIDI keyboards, voice calls, plug-ins, moving projects and templates to the Trash, and sharing a project with a Mac. To delete a project or template, choose **Show in Files** and delete its folder there. You can record notes with Musical Typing.

Moss writes audio files on Linux but cannot read them yet. Recordings and samples in a song from a Mac are silent, and Project Audio shows them as **Can't be read yet**. That does not mean that a file is damaged, so do not replace it. You can bounce a song or a track to a file. After Bounce in Place, though, the new region is silent, and what it was made from is muted. A frozen track stays frozen only until you close the song.

GNOME on Wayland leaves it to each program to draw its title bar, and Moss does not draw one yet. There, a window of Moss has no bar to move or close it with.

## Build Moss

Moss plays sound through PipeWire and draws with Vulkan. You need a Wayland or X11 desktop, a running PipeWire and a Vulkan driver for your graphics card. On Debian or Ubuntu, install the build packages.

```sh
sudo apt install libasound2-dev libpipewire-0.3-dev libclang-dev libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libx11-xcb-dev
```

Install rustup. The repository pins the [Rust version](../../../rust-toolchain.toml), and rustup installs it on first use. Do not override it. Then build and run Moss at the repository root. `MOSS_COMMIT` adds the commit to `moss --version`. For a quicker debug build, leave out `--release` and run `target/debug/moss`.

```sh
MOSS_COMMIT=$(git rev-parse --short HEAD) cargo build --release -p moss
target/release/moss
```

To try Moss without touching your usual settings, give it a separate profile folder, such as `target/release/moss --profile /tmp/moss-try`. Moss quits with a message when it finds no Wayland or X11 desktop, or only a Vulkan driver that draws on the CPU.

`scripts/test-all.sh` runs the tests, also on Linux. The [README](../../../README.md#build-on-linux) says what it needs and what it leaves out.

## Build the release your collaborator runs

Copies of Moss built from different versions may refuse to work together. Ask your collaborator which version they run. Moss shows it in **Settings → General**, as in "This is Moss 0.2.14". `moss --version` prints the version and the commit. Then check out that release before you build, for example `git checkout v0.2.14`.

Releases up to and including 0.2.6 do not build on Linux. The menus in the window and the Linux keys came with 0.2.14. Sharing a project with a Mac is not available on Linux yet.

## Real-time audio priority

Moss asks the system to run its audio thread at real-time priority, so that the thread gets the processor ahead of other programs. If the system refuses, Moss still plays. Under load, such as a busy desktop or a large song, the sound may drop out or crackle. **Settings → Audio** shows a note that links here.

On a desktop Linux, Moss gets this priority through RealtimeKit (`rtkit`), a small system service. It grants the priority to programs that run in a login session on this computer. Check that it is installed and running.

```sh
sudo apt install rtkit
systemctl status rtkit-daemon
```

Start Moss from your desktop session, from its terminal or a launcher. A program started outside a login session, for example by a system service, may be refused. After Moss starts playing, `journalctl -u rtkit-daemon` shows a line such as "Successfully made thread ... RT at priority 10."

PipeWire itself also needs real-time priority to keep up. It uses its real-time module, which asks RealtimeKit too, or uses the limits in `/etc/security/limits.d/25-pw-rlimits.conf`. That file grants real-time priority to members of the `pipewire` group. To use it, add yourself to the group, then log out and back in. This helps PipeWire, not Moss's own audio thread.

```sh
sudo usermod -aG pipewire "$USER"
```

## No output device

Without an output, Moss still opens the song. The control bar and **Settings → Audio** show "There is no audio output. Connect one, and Moss will use it." Moss checks again every second. Connect a device or pick another one in **Settings → Audio**, and the sound returns.

Moss warns the same way when PipeWire has only a microphone and no output, and when the output you play through disappears.

Some setups have WirePlumber create a placeholder output called **Dummy Output** when no real one is left. It accepts sound and discards it. Moss cannot tell it from a real output, so playback runs but stays silent. If you hear nothing, run `wpctl status` and look under **Sinks**. If only **Dummy Output** is listed, connect a device or choose another output in your desktop's sound settings.

## Menus

The menus are in a row at the top of the window. Click one, or press F10 and use the arrow keys, Enter and Esc. What a Mac shows in a submenu stands in the menu itself, with the name of the submenu in front, such as **Takes > Show/Hide Takes**. The other keys are in [Key commands](key-commands.md).

Where these pages quote “this Mac”, Moss on Linux says “this computer”.

## Command-click is Super-click

Mouse gestures that use Command on a Mac use the Super key (the Windows or logo key) on Linux. Moss does not move them to Ctrl, because Ctrl-click already means something else in Moss.

- Super-click a track header or a channel strip name to add it to the selection or remove it.
- In the Piano Roll, Super-click empty space to draw a note. Hold Super to switch between Pencil and Pointer.

Many desktops reserve Super for their own shortcuts, so these gestures may not reach Moss. Use Shift-click to select a range, and choose Pencil in the Piano Roll toolbar to draw.

## Held keys on X11

X11 does not tell Moss that a held key repeats. Keys that type a character, such as R for Record or Space for Play, act again as long as you hold them, so press them briefly. On Wayland, they act once. Ctrl+Shift+H and Ctrl+Shift+G make one track stack on both.

## Check by hand

These checks cover what the automatic tests on Linux cannot. Run them after you build a new version.

1. The window opens, draws and responds to the mouse.
2. Create a project, add a note, quit Moss, start it again and reopen the project. The note is still there.
3. Play a software instrument track and hear it through your output.
4. Leave only one output: under **Sinks**, `wpctl status` lists no other sink and no **Dummy Output**. While Moss plays, unplug that output. Moss warns that there is no output. Plug it back in or pick another one in **Settings → Audio**, then play again and hear sound. If another sink is left, PipeWire moves the sound there and Moss does not warn.
5. Start Moss with no output device connected. The song opens with the no-output warning.
6. Key commands with Shift and a punctuation key work. For example, select a marker and press Shift+' to rename it.
