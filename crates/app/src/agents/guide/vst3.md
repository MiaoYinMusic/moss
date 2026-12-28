# VST3

Two ways. Both need CMake, and a download that the person has to allow.

## From a CLAP
Write the plug-in as in topic clap, then let clap-wrapper (MIT) make the other formats from the same source: github.com/free-audio/clap-wrapper, example in `tests/clap-first-example`.
- Put the code into a static library with the three functions of the entry, and the line with `clap_entry` into a small C++ file of its own.
- `make_clapfirst_plugins(TARGET_NAME name IMPL_TARGET name-impl OUTPUT_NAME "Name" ENTRY_SOURCE entry.cpp BUNDLE_IDENTIFIER com.example.name BUNDLE_VERSION 1.0.0 PLUGIN_FORMATS CLAP VST3 AUV2 AUV2_MANUFACTURER_NAME "Example" AUV2_MANUFACTURER_CODE "Exmp" AUV2_SUBTYPE_CODE "Gain" AUV2_INSTRUMENT_TYPE "aufx" ASSET_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/out)`
- Configure with `-DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES="arm64;x86_64" -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DCLAP_WRAPPER_DOWNLOAD_DEPENDENCIES=ON`. It then gets the SDKs of VST3, CLAP and Audio Units by itself. Name a tag of clap-wrapper, not its main branch.
- The class id of the VST3 is made from the id of the CLAP, so that one must never change.

## With Steinberg's SDK
github.com/steinbergmedia/vst3sdk, with submodules, MIT since version 3.8. The name VST has rules of its own: see their usage guidelines before publishing.
- Start from `public.sdk/samples/vst/again` or the project generator. A `SingleComponentEffect` is enough for most. Otherwise the processor and the controller are two classes that talk only through parameters and messages.
- New random class ids (`uuidgen`) for both classes, once, and never again. `kDistributable` only if the two halves share no memory.
- Parameters are normalized from 0 to 1 everywhere in the interface. The plain value is yours to compute, and `toPlain` and text must agree with it.
- Values arrive in `data.inputParameterChanges` with sample offsets, also in blocks with zero samples while nothing plays. `data.numSamples` can be 0 and buffers can then be null.
- `getState` and `setState` of the component have everything. `setComponentState` of the controller reads the same bytes, or windows and values disagree after loading.
- `getLatencySamples`, and `restartComponent(kLatencyChanged)` if it changes. `getTailSamples`.
- `setBusArrangements` accepts stereo in and out, and returns `kResultFalse` for what you cannot do.
- Notes: `addEventInput` lets an effect hear those of an instrument track. With `addEventOutput`, the effects after it hear what you add to `data.outputEvents`: note events of bus 0, and controllers as `kLegacyMIDICCOutEvent`. Pass on what you do not change.
- Run the SDK validator after each build and read its report.

A bundle contains `Name.vst3/Contents/MacOS/Name` with `bundleEntry`, `bundleExit` and `GetPluginFactory`, Info.plist as in topic clap, and `Contents/PkgInfo` with `BNDL????`. Give the bundle to Moss in the same way as a CLAP.
