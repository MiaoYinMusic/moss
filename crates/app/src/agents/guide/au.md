# Audio Units

Moss runs Audio Units version 2 (`.component`). Logic Pro takes only Audio Units.

To wrap a CLAP, see topic vst3 and include `AUV2` in PLUGIN_FORMATS. With Apple's AudioUnitSDK (github.com/apple/AudioUnitSDK), use `AUEffectBase` for an effect or `MusicDeviceBase` for an instrument. Manage the voices yourself.

- Three codes of four characters identify it: type (`aufx` effect, `aumu` instrument), subtype, and manufacturer with at least one capital letter. They are in songs and never change.
- `Info.plist` has an array `AudioComponents` with `type`, `subtype`, `manufacturer`, `name` ("Vendor: Name"), `version` as an integer (0x00010000 is 1.0.0), `factoryFunction` and `sandboxSafe`. All must agree with the code.
- Parameters have plain values with a range and a unit. Their numbers never change.
- `ClassInfo` has the settings. Call the base class first, then add your own keys.
- An effect of the type `aumf` hears the notes of an instrument track. If it has `kAudioUnitProperty_MIDIOutputCallbackInfo`, the effects after it hear what it sends to the callback of Moss while it renders, on output 0.
- Moss gives Audio Units no side chain and only the first output. Use CLAP or VST3 for those.

The usual installation folders are `~/Library/Audio/Plug-Ins/Components` and `/Library/Audio/Plug-Ins/Components`. Moss tests and uses yours from its own copy, but Logic Pro and `auval -v aufx Gain Exmp` need it there. Putting it there is the decision of the person. Use your own three codes with `auval` and check for PASS.
