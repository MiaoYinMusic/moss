# CLAP

Use the CLAP headers and Apple's command line tools. Save the example as plugin.c and create Contents/Info.plist as shown below before signing.
`git clone --depth 1 --branch 1.2.11 https://github.com/free-audio/clap`

A `.clap` on macOS is a folder: `Name.clap/Contents/Info.plist` and `Name.clap/Contents/MacOS/Name`.

```sh
mkdir -p Name.clap/Contents/MacOS
xcrun --sdk macosx cc -std=c11 -O2 -Wall -fvisibility=hidden -arch arm64 -arch x86_64 -mmacosx-version-min=11.0 \
   -I clap/include -bundle -o Name.clap/Contents/MacOS/Name plugin.c
codesign --force --sign - Name.clap
```
Keep `xcrun --sdk macosx`: with plain `cc` or `clang` the linker can fail on the system libraries ("unknown architecture").
(C++: `xcrun --sdk macosx c++ -std=c++20`, and `extern "C"` around clap_entry. Rust, Zig and others can export the same symbol.) Info.plist:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Name</string>
<key>CFBundleIdentifier</key><string>com.example.name</string>
<key>CFBundleName</key><string>Name</string>
<key>CFBundlePackageType</key><string>BNDL</string>
<key>CFBundleShortVersionString</key><string>1.0.0</string>
<key>CFBundleVersion</key><string>1.0.0</string>
</dict></plist>
```

## A complete plug-in

```c
EXAMPLE
```

## An instrument
- Features: `CLAP_PLUGIN_FEATURE_INSTRUMENT` and `CLAP_PLUGIN_FEATURE_SYNTHESIZER`. No audio input: `port_count` returns 0 for inputs, and `process` starts with silence instead of `audio_inputs`.
- Extension `CLAP_EXT_NOTE_PORTS` with one input port: `supported_dialects` CLAP and MIDI, `preferred_dialect` CLAP. Then notes come as `clap_event_note_t`, and wheel, pedal and other controllers as `clap_event_midi_t` on channel 0 in Moss.
- `CLAP_EVENT_NOTE_ON` has a key (60 is middle C, C3 in Moss) and a velocity from 0 to 1. `NOTE_OFF` starts the release, `NOTE_CHOKE` ends at once. In both, -1 for key, channel or port means all. Find the voice by key and channel, as `note_id` can be -1.
- A fixed number of voices (16, for example), allocated in advance. If all are busy, take the oldest one with a fade of a few milliseconds.
- When a voice has ended, push `CLAP_EVENT_NOTE_END` with the same key, channel, port and note_id to `out_events`.
- Extension `CLAP_EXT_TAIL`, or go on with `CLAP_PROCESS_CONTINUE` until the last release has ended.
- Several outputs (drums): up to 16 stereo ports, each with a name.

## Notes in and out of an effect
- An effect with an input note port hears the notes of an instrument track, as an instrument does.
- With an output note port, it decides what the effects after it hear, from the first note that it sends after each start of playback. Push `NOTE_ON`, `NOTE_OFF` and `clap_event_midi_t` for port 0 to `out_events` in the order of time, and pass on what you do not change, such as the pedal. Release every key that you press, also when playback stops. All channels become one.
- One that only makes notes has the feature `CLAP_PLUGIN_FEATURE_NOTE_EFFECT` and no audio ports. The sound of the track then passes by it, and the effects after it hear only its notes. One that finds notes in the sound has one input port for audio.

## More
- A switch or a list: flags `CLAP_PARAM_IS_STEPPED`, for a list also `CLAP_PARAM_IS_ENUM`, whole numbers as range, and names from `value_to_text`.
- A side chain: a second stereo input port without the main flag. It is silent if nothing is connected.
- Latency: `CLAP_EXT_LATENCY`. It may change only in `activate`, so call `host->request_restart` first.
- A parameter that the plug-in itself moves: push `GESTURE_BEGIN`, `PARAM_VALUE` and `GESTURE_END` to `out_events`. Use stable ids so Moss can track the edit.
- A window: `CLAP_EXT_GUI` with `CLAP_WINDOW_API_COCOA`. `set_parent` gets an `NSView`, and sizes are in points. Names of Objective-C classes must be unique to your plug-in. Without a window Moss and you can still set writable controls. Begin without one.
- If your plug-in changes its own values, for example because it loads settings or a preset, call `rescan` with `CLAP_PARAM_RESCAN_VALUES` on the main thread. `get_value` must return the new ones at once.
- Samples and presets go into `Contents/Resources`. The path in `entry_init` is that of the bundle. Read them in `init` or `activate`, never in `process`.

## More tests
`clap-validator validate Name.clap --only-failed` (github.com/free-audio/clap-validator, releases) finds violations of the interface. The example fails none of its tests. Build once with `-fsanitize=address,undefined` in a small program of your own that calls `clap_entry`, as such a build does not load into Moss.
