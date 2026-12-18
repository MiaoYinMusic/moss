# moss-media-files

[中文](README.zh-CN.md)

Store recordings in the project, prepare waveforms and exchange audio and MIDI files with other software.

- [lib.rs](src/lib.rs) lists file operations. [file_store.rs](src/file_store.rs) stores files by content hash.
- [decode_audio.rs](src/decode_audio.rs) decodes audio to stereo samples. [peaks.rs](src/peaks.rs) extracts waveform peaks.
- [record_and_export.rs](src/record_and_export.rs) writes CAF recordings and WAV files. [midi_file.rs](src/midi_file.rs) reads and writes MIDI.
- [tests.rs](src/tests.rs) checks valid and damaged files.
