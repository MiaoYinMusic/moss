# moss-media-files

[中文](README.zh-CN.md)

Store recordings in the project, prepare waveforms and exchange audio and MIDI files with other software.

- [lib.rs](src/lib.rs) lists file operations. [file_store.rs](src/file_store.rs) stores files by content hash.
- [decode_audio.rs](src/decode_audio.rs) decodes audio to stereo samples. [peaks.rs](src/peaks.rs) extracts waveform peaks, of each channel if the two differ.
- [record_and_export.rs](src/record_and_export.rs) writes CAF recordings and WAV files, [write_m4a.rs](src/write_m4a.rs) M4A files on a Mac. [resample.rs](src/resample.rs) converts a finished song to 44.1 kHz. [midi_file.rs](src/midi_file.rs) reads and writes MIDI.
- [tests.rs](src/tests.rs) checks valid and damaged files.
