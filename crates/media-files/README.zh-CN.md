# moss-media-files

[English](README.md)

把录音存进项目，生成波形数据，并在 Moss 与其他软件之间交换音频和 MIDI 文件。

- [lib.rs](src/lib.rs) 列出文件操作，[file_store.rs](src/file_store.rs) 按内容哈希存取文件。
- [decode_audio.rs](src/decode_audio.rs) 把音频解码成立体声，[peaks.rs](src/peaks.rs) 提取绘制波形用的峰值，两个声道不同时各有一份。
- [record_and_export.rs](src/record_and_export.rs) 写入 CAF 录音和 WAV 文件，[write_m4a.rs](src/write_m4a.rs) 在 Mac 上写 M4A，[resample.rs](src/resample.rs) 把做好的歌转成 44.1 kHz，[midi_file.rs](src/midi_file.rs) 读写 MIDI。
- [tests.rs](src/tests.rs) 检查正常文件和损坏文件的处理结果。
