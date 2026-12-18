# Audio Units

Moss runs Audio Units version 2 (`.component`). Logic Pro takes only Audio Units.

The shortest way is a CLAP that clap-wrapper turns into an Audio Unit: topic vst3, first part, with `AUV2` in PLUGIN_FORMATS. Directly: Apple's AudioUnitSDK (github.com/apple/AudioUnitSDK, Apache 2.0), with `AUEffectBase` for an effect, `AUMIDIEffectBase` for an effect that hears notes, and `AUInstrumentBase` for an instrument.

- Three codes of four characters identify it: type (`aufx` effect, `aumf` effect with notes, `aumu` instrument), subtype, and manufacturer with at least one capital letter. They are in songs and never change.
- `Info.plist` has an array `AudioComponents` with `type`, `subtype`, `manufacturer`, `name` ("Vendor: Name"), `version` as an integer (0x00010000 is 1.0.0), `factoryFunction` and `sandboxSafe`. All must agree with the code.
- Parameters have plain values with a range and a unit. Their numbers never change.
- `ClassInfo` has the settings. Call the base class first, then add your own keys.
- Moss gives Audio Units no side chain and only the first output. Use CLAP or VST3 for those.

macOS finds Audio Units only in `~/Library/Audio/Plug-Ins/Components` and `/Library/Audio/Plug-Ins/Components`. Moss tests and uses yours from its own copy, but Logic Pro and `auval -v aufx Gain Exmp` need it there. Putting it there is the decision of the person. Afterwards `auval` must say PASS, or Logic Pro refuses it.
