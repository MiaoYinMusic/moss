# Measurements from the first prototype

[中文](../../zh/development/prototype.md)

This report explains the early performance tests and the choices they informed. See [Architecture](architecture.md) for the current implementation. The numbers, limits and open questions describe the prototype on 2026-12-12. They do not describe Moss today.

2026-12-12, Apple M1 Max, macOS 27.0.1, Rust 1.100.1, GPUI 0.3.0.

## Findings

We tested how fast the prototype could draw the timeline and how much it cost to run plug-ins in separate processes.

1. **GPUI can draw a DAW timeline at speed.** With 1000 regions and continuous scrolling and zooming, the display held 120 Hz. The median frame interval was 8.33 ms. Of 1195 frames, 11 were late.
2. **Rust can load real VST3 plug-ins, pass audio through them and show their editors.** We picked 44 plug-ins that passed the scan for a deeper test. Of these, 41 ran without crashes, hangs or errors.

We chose GPUI, cpal and our own VST3 host. Each plug-in runs in a separate process. If it crashes or hangs, the app keeps playing and can restart the plug-in with its previous settings. In the prototype this cost about 23 µs per audio block and added no latency.

## Timeline

The timeline has 8 tracks and 200 regions by default. It shows waveforms, a bar grid, track headers, a playhead and an FPS counter. It supports scrolling, zooming, dragging between tracks and undo.

All tests used a release build at 2880×1600 pixels. Scrolling and zooming ran for 5 seconds each.

**Actual frame intervals on the built-in 120 Hz display**

| Regions | Action | Frame interval p50 / p95 / p99 / max | Timeline drawing p50 / p99 | Late frames |
| --- | --- | --- | --- | --- |
| 200 | Scroll | 8.34 / 9.33 / 9.88 / 12.28 ms | 1.3 / 5.1 ms | 0 / 601 |
| 200 | Zoom | 8.33 / 9.48 / 10.92 / 14.78 ms | 1.3 / 4.8 ms | 3 / 600 |
| 1000 | Scroll | 8.33 / 9.61 / 12.45 / 14.56 ms | 1.3 / 4.7 ms | 6 / 598 |
| 1000 | Zoom | 8.34 / 9.75 / 12.23 / 14.59 ms | 1.3 / 4.7 ms | 5 / 597 |

An interval over 12.5 ms counts as late. Other tasks ran in the background. System load was about 15.

**Work per frame at a system load of about 5**

| Regions | Quads per frame | CPU, whole frame p50 / p99 / max | GPU p50 / p99 | Late frames at 120 Hz |
| --- | --- | --- | --- | --- |
| 200 | 12 100 | 2.4 / 3.1 / 4.3 ms | 0.5 / 2.7 ms | 0 / 1202 |
| 1000 | 12 100 | 2.5 / 3.3 / 4.8 ms | 0.5 / 1.2 ms | 0 / 1202 |
| 5000 | 12 100 | 2.6 / 3.9 / 5.5 ms | 0.5 / 1.3 ms | 0 / 1202 |

- Offscreen timings include layout, painting, text and GPU rendering. They exclude handing frames to the window server and waiting for display refresh.
- Adding regions makes the project longer. Usually only about 30 are visible at once, so all three rows have the same quad count. A separate run at minimum zoom with about 750 visible regions drew 15 800 quads per frame. CPU p99 was 3.3 ms.
- Screen width determines the cost of drawing waveforms, but each frame still scans all regions. In another run, median CPU time rose from 1.9 ms for 200 regions to 5.5 ms for 100,000.
- Neither test played audio or loaded plug-ins.

## Audio

- Output went to the built-in speakers at 44.1 kHz. The default buffer held 256 frames.
- Callback-to-speaker latency was 20.5 ms at 128 frames, 23.4 ms at 256 and 29.3 ms at 512. These figures include 14.5 ms of stream latency that CoreAudio reports and AVAudioEngine omits. We have yet to check the figures with a microphone. Playhead compensation could be off by 14.5 ms.
- The audio clock drives the playhead, which subtracts this latency.
- Our audio callback code allocates no memory and takes no locks. Debug builds count allocations. The count stayed at zero for all 9 plug-ins we ran in the app. This counter cannot detect allocations or locks inside plug-ins.

## Plug-ins

During scanning, Moss allowed 15 seconds for each plug-in to load. None crashed. Some timed out waiting for licensing services or other processes. Intel-only plug-ins need replacements that support Apple silicon.

The deeper test loads a plug-in, sends notes or audio, saves and restores its default state, opens the editor and shuts down. It does not check whether changed parameters survive. Five plug-ins passed but produced no sound, possibly because they had no preset loaded. Three failed as follows.

| Stage | Observation |
| --- | --- |
| Closing the editor | One crash in 15 runs. A background thread accessed a destroyed lock |
| Opening the editor | A license prompt waited for user confirmation and the test stalled |
| Quitting | The system terminated the process once in 21 runs for unknown reasons |

We also verified loading, playback and clean shutdown for 9 plug-ins in the app.

## Separate plug-in processes

The deeper tests above ran plug-ins inside the app process. We repeated the tests after moving each plug-in to its own process.

- **All 44 plug-ins passed.** We ran each only once and left editors closed. This does not establish that the two intermittent failures went away.
- We also opened editors for a sample of 12. All worked. We did not retest the editor that required manual license confirmation.

**Overhead** with `plugin-probe` at 48 kHz, 256 frames, 5333 µs per block and system load around 25–80

| | Mean per block | Maximum for one block | Timeouts |
| --- | --- | --- | --- |
| 44 plug-ins | 19–32 µs, median 23 µs | 69 µs | 0 |

During playback in the app at 44.1 kHz

| Plug-in | Buffer | Mean overhead per block | Maximum for one block | Timeouts |
| --- | --- | --- | --- | --- |
| Instrument A | 256 frames | 25 µs | 89 µs | 0 / 9796 |
| Effect B running alongside instrument A | 256 frames | 15 µs | 40 µs | 0 / 7430 |
| Instrument C | 128 frames | 20 µs | 84 µs | 0 / 6499 |
| Instrument C | 64 frames | 17 µs | 84 µs | 0 / 12765 |

At 64 frames each callback has 1451 µs. Overhead takes about 1% of that time. The audio thread in the plug-in process must request real-time priority. Without it, the slowest block in the prototype took an extra 3.1 ms.

**Failure tests during playback**

| Action | Result |
| --- | --- |
| Terminate the plug-in process with `kill -9` | Missed 5 blocks. The app kept playing at 120 fps and reported the crash |
| Click Restart | The plug-in reloaded and restored changed settings byte for byte (verified with our test plug-in) |
| Suspend the process with `kill -STOP` | Moss reported it unresponsive after 3 seconds. It recovered automatically after `kill -CONT` |
| Click Stop | The process exited. Restart and removal were available |
| Plug-in shows a dialog for 4 seconds while restoring settings | No false report of a hang (verified with the test plug-in) |
| Restart one plug-in while another hangs during loading | Neither interfered with the other. We could cancel the stalled load |
| Run `kill -9` on the app | All plug-in processes exited on their own within 0.2–0.5 seconds |

## Where the prototype differed from the plan

| Assumption | What we found |
| --- | --- |
| Start with CLAP | We tested the host directly with VST3. The pure Rust bindings in `vst3` 0.3 need no C++ SDK |
| Use `gpui-component` | Its dependency `gpui-pre` has types incompatible with official GPUI. We left it out |
| Require the full Metal compiler | Enabling `runtime_shaders` removes this requirement |
| Use cpal’s latency estimate directly | It counts the buffer and safety offset twice and omits stream latency. We query CoreAudio ourselves |

## Difficulties with GPUI

- **No custom shaders.** GPUI offers quads, paths, images and text. We draw waveforms with one quad per pixel column. Paths cost about 4 times as much CPU time. The prototype measurements suggest a limit of about 100,000 quads per frame at 120 Hz.

  For custom shaders, you could embed a `CAMetalLayer` using `NativeView`. We got this running but could not verify the image with a screenshot.
- **Frames stop entirely when another window completely covers Moss or the screen locks.** Animations and benchmarks cannot count on a steady stream of frames.
- **Unfocused windows drop to 30 fps by default.** Opening a plug-in editor triggers this. Set `inactive_frame_interval: None`.
- **Plug-ins conflict with borrowing rules.** A plug-in can run its own event loop during any call. If GPUI state is still borrowed, the app aborts. Moving plug-ins into separate processes solved this.

- **We did not try embedding plug-in editors.** Each editor uses an `NSWindow` in the plug-in process. We knew of no public macOS API for embedding a view from another process with mouse and keyboard input. That leaves separate windows for separate processes.

## Known limits at the time

Plug-ins

- Loading has no timeout because some plug-ins wait for user input in a license window. The UI shows elapsed seconds and lets you cancel.
- After a crash, click Restart. Moss only recovers the last settings it saved successfully. Closing the editor triggers autosave even if the plug-in reports no changes.
- Each plug-in takes the memory of an extra process. A nearly empty test plug-in used 19 MB in the prototype.

- Once in an early prototype, the saved state did not reflect a change to a macro knob. We have yet to retest it.

## What we had yet to verify

- Whether windows that plug-ins open come to the front in Moss itself. We checked only in the test program with the screen locked.
- Audible output. All automated tests ran muted. Only meters and the spectrum displays in plug-ins confirmed the signal.
- Disconnecting or switching audio devices during playback. We only simulated this in test code.
- Resizing a plug-in window by dragging with the mouse.
- What macOS reports when a plug-in actually crashes. Tests used `kill -9`, which produces no alert. Since both processes use the same executable, an alert might say the app crashed.
- Changing settings in a real plug-in editor, crashing and restarting. Only our test plug-in verified byte-for-byte recovery.
