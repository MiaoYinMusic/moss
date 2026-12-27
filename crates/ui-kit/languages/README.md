# Languages of the window

English stands in the code. Every other language is one file here, in the `.po` format of gettext, which programs for translators open. Until every window is translated, only a driven Moss can start in another language, with `--language zh-Hans`.

What Moss saves, shares, logs or tells an agent stays in English in every language. The history is translated only where the window shows it.

## Add a text

1. Mark it in the code. `t!("Save")` looks it up where it is drawn. `t!("Delete {name}", name)` has a value, and `t!(count, "{n} file" | "{n} files")` counts. `t!("Key" as sampler)` has a context, for an English word that means several things. `n!("Save")` marks a text in a table, which `words::text` or `words::say` looks up later. See [words](../src/words/mod.rs).
2. Never build a sentence from pieces. Other languages order the words differently.
3. Run `python3 scripts/check-words.py`. It prints the missing entries, ready to paste into each file here.
4. Translate them and put them where they belong in the order of the English texts. A wrong place, a lost value or an empty translation ends the build with the line.

Crates below the window know no languages. They return finished English, and the window passes it to `words::say`, which finds the entry again. A text there only needs its entry, with a name for each value: `{file} is gone`.

An id must not be a translated text. Whatever goes into the song, a file or an answer to an agent must not be one either.

If the check takes something for a text that nobody reads in the window, add its line to `scripts/words-never.txt` as the check prints it. `scripts/words-later.txt` names the files that are not translated yet. Mark all texts of a file, then delete its line. The list may only get shorter.

## See it in the window

`MOSS_DRIVE_LANGUAGE=test scripts/test-all.sh stories` plays the [stories](../../../docs/en/development/ui-tests.md#texts-in-other-languages) with invisible marks around each text that was looked up. A story fails if marks reach an id, the song, a file or an agent. `unmarked.txt` beside its pictures lists what the window showed without marks. With `long`, texts are 40% longer. Look at the pictures for words that are cut off.

## Add a language

1. Copy `zh-Hans.po` to a file with the code of the language, such as `de.po`, and empty the translations.
2. Fill in the first entry. `Plural-Forms` is the rule from the manual of gettext. `X-Stop` is the full stop, if it is another one than in English.
3. Translate. One message can have several forms, `msgstr[0]` and so on, as the rule says.
4. If a language changes a value by its place in the sentence, write `{what:dative}` and add entries with the context `dative` for the values.

A `# comment` above an entry is for the next translator. The build reads every file in this folder by itself.

## Chinese

Write as a musician would say it, short, and not word by word. Say `你`, not `您`. Put a space between Chinese and Latin letters or numbers, and also around a value: `{who} 还在编辑`. It goes away if the value is Chinese. Quote names with `“”`. A sentence ends with `。`, a label without it. The same English with the same meaning gets the same Chinese, so look into the file first.

Where Apple’s Logic Pro has a word, use it. These have been decided:

| English | Chinese |
| --- | --- |
| project | `项目` |
| region | `片段` |
| take, comp | `分段`, `合成` |
| bounce | `并轨` |
| bounce in place | `原位并轨` |
| Share | `共享` |
| Autopunch | `自动插入` |
| reverse | `倒转` |
| normalize | `正常化` |
| group | `组` |
| preset | `预置` |
| key command | `键盘命令` |
| Smart, as a snap value | `敏捷` |
| Folder Stack, Summing Stack | `文件夹堆栈`, `总和堆栈` |
| Save, Copy, Discard | `保存`, `拷贝`, `放弃` |
| Go to, Toggle | `跳到`, `开关` |
| Rename Track… | `给轨道重新命名…` |
| automation lane | `自动化主道` |
| Play Surface | `弹奏表面` |
| Key and Time in the control bar | `调`, `拍号` |
| Div and Division in the control bar | `等份` for both |

These stay in English: Moss, Flex, MIDI, Track Stack and the names of effects and instruments, such as Compressor.
