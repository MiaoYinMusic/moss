# Languages of the window

English stands in the code. Every other language is one file here, in the `.po` format of gettext, which programs for translators open. Moss starts in the language that Settings → General names, or else in that of the computer.

What Moss saves, shares, logs or tells an agent stays in English in every language. The history is translated only where the window shows it.

## Add a text

1. Mark it in the code. `t!("Save")` looks it up where it is drawn. `t!("Delete {name}", name)` has a value, and `t!(count, "{n} file" | "{n} files")` counts. `t!("Key" as sampler)` has a context, for an English word that means several things. `n!("Save")` marks a text in a table, and `look_up()` translates it where it is drawn. See [words](../src/words/mod.rs).
2. Never build a sentence from pieces. Other languages order the words differently.
3. Run `python3 scripts/check-words.py --add`. It puts the missing entries into each file here.
4. Translate them. An empty translation or a lost value ends the build with the line.

A value stays as it is, so a track with the name Record is never translated. Only if its name is also a context, such as `{who}`, is it looked up there. So hand it over in English, marked with `n!("{name} is gone" as why, name = name)` if it comes from the window itself. And give no context the name of a value that people name, such as `{template}`.

`{error}`, `{label}`, `{reason}` and `{why}` are always texts of Moss, so any other entry is found there, too. A text with such a context needs a reason: it is no whole sentence, as `incomplete`, or it has too few letters of its own, as `Undo {label}`.

What the computer in front of the user is called is the value `{computer}`: “Mac”, but “computer” on Linux. In the window that is `t!("Only on this {computer}", computer = computer!())`, and where a literal has to be whole `n!(concat!("Only on this ", computer!()))`. The entry is the same for both, `仅在这台 {computer} 上`. `computer!(Title)` is for a name such as “This Computer only”. See [wording](../../project-session/src/wording.rs). Where a real Mac is meant, such as one that has an Audio Unit, the text says “Mac”.

What a change is called in the history goes to `words::label`. It is a verb with its object, `移动片段`, without `了`. With a number it is a second text, `Move Region` and `Move {n} Regions`, and both stand in full in the code. If a name follows the verb, as in `Add {name}`, the entry has the context `label`, unless a menu shows the same text, such as `Thin Out {controller}`. Merging compares the English, so change no letter of it. Old projects keep a label that Moss no longer uses, so name it with `n!` in `history_lines`, as `Move Regions`. What an agent called its change stays as the agent wrote it: `撤销“Quieter drums”`. A notice about it goes to `words::say_except` for that.

Crates below the window know no languages. They return finished English, and the window passes it to `words::say`, which finds the entry again. A text there only needs its entry, with a name for each value: `{file} is gone`. `{n}` stands for a number only, so `Parameter {n}` takes no other sentence for a parameter. For a label without values, `words::text("", label)` is fast enough while drawing. If fewer than six letters stand beside the values, as in `Input {n}`, the window needs a `t!` of its own.

So write whole sentences in those crates, each in one literal, and join finished ones with a space. Everything else that the window cannot take apart again stays half English:

- A part that is one of a few, such as how a plug-in ended, is a value whose name is a context: `It {how} in a render.` The names in `CLOSED` in [words](../src/words/mod.rs) always have an entry there. A thing that `Editor::describe` names, such as `the marker`, needs an entry with `thing` and one with `kind`, for `the marker “Verse”`.
- `SessionError::Io("The file could not be saved", error)` needs an entry for its first part only. Errors of the system that people really meet have an entry, too, with their number: `No space left on device (os error {n})`. All others stay English.
- Why an undo is not possible begins with who did something. A literal that starts with `has`, `uses` or `moved` needs two entries: `{who} has changed {thing} since` and `You have changed {thing} since`.
- A list, such as `“{name}”, {items}`, has no letters. That is fine with a context.

`cargo test -p moss-ui-kit` fills in every entry, also as a value in another one, and fails if one of them does not find itself. Then two entries differ only in the names of their values, or one takes in the end of another.

An id must not be a translated text. Whatever goes into the song, a file or an answer to an agent must not be one either.

If the check takes something for a text that nobody reads in the window, add a line with the file and the text to `scripts/words-never.txt`, such as `crates/ui-kit/src/text_field/mod.rs "Composing"`.

What macOS asks in the name of Moss, such as for the microphone, stands in `scripts/bundle.sh`. The check reads it there, and `scripts/app-languages.py` puts the translations into the app.

## See it in the window

A driven Moss speaks English, whatever the computer or its profile says, so that no story depends on them. `--language zh-Hans` starts it in one language, and `--language settings` in that of its profile.

`MOSS_DRIVE_LANGUAGE=test scripts/test-all.sh stories` plays the [stories](../../../docs/en/development/ui-tests.md#texts-in-other-languages) with invisible marks around each text that was looked up. A story fails if marks reach an id, the song, a file or an agent. `unmarked.txt` beside its pictures lists what the window showed without marks. If one of these texts has a translation, the story fails, too, and `stderr.log` names it. A name of Moss’s own effects and instruments, such as Gain, does not fail it. With `long`, texts are 40% longer. Look at the pictures for words that are cut off.

## Add a language

1. Copy `zh-Hans.po` to a file with the code of the language, such as `de.po`, and empty the translations.
2. Fill in the first entry:
   - `Plural-Forms` is the rule from the manual of gettext.
   - `X-Name` is what the language calls itself. The settings show it so in every language.
   - `X-System` says which computers get it: how the names of their languages begin, such as `zh yue` for `zh-Hant-TW`. The longest one counts if two files fit.
   - `X-Stop` is the full stop, if it is another one than in English.
   - `X-Fonts` names fonts of macOS, if it takes some letters from the font of another language, such as Chinese ones from a Japanese font. Moss uses them only on a Mac that has Japanese or Korean in its list, with no Chinese before it.
3. Translate. One message can have several forms, `msgstr[0]` and so on, as the rule says.

Some places have only the room that English and Chinese need: the half Together and the other words of the control bar, the bubble below it, the cards of Create Track Stack and the sort button of Project Audio. Start Moss with `--language long` to see them. If your words are longer, give them more room in the code.

A translation can ask for a value in another context, `{what:dative}`. So far this works only for values that come from below the window in English.

A `# comment` above an entry is for the next translator. The build reads every file in this folder by itself, and so do the settings and the app for macOS.

## Chinese

Write as a musician would say it, short, and not word by word. Say `你`, not `您`. Put a space between Chinese and Latin letters or numbers, and also around a value: `{who} 还在编辑`. It goes away if the value is Chinese or begins with a quotation mark. Quote names with `“”`. A sentence ends with `。`, a label without it. The same English with the same meaning gets the same Chinese, so look into the file first.

Where Apple’s Logic Pro has a word, use it. These have been decided:

| English | Chinese |
| --- | --- |
| project | `项目` |
| Project Alternatives, alternative | `项目备选`, `备选` |
| Main, the first alternative | `主版本` |
| region | `片段` |
| take, comp | `分段`, `合成` |
| bounce | `并轨` |
| bounce in place | `原位并轨` |
| Share | `共享` |
| session, a shared project on a server | `共享项目` |
| Alone, Together (two halves of one switch) | `单独`, `一起` |
| Play Together, Play Alone | `一起播放`, `单独播放` |
| people in the project | `成员` |
| invitation, sharing server | `邀请`, `共享服务器` |
| call | `通话` |
| Join, Rejoin a shared project | `加入`, `重新加入` |
| Leave a shared project | `离开` |
| server key | `服务器密钥` |
| agent, client | `智能体`, `客户端` |
| bundle, build of a plug-in | `插件包`, `构建版本` |
| Allow, Decline, Not Now | `允许`, `拒绝`, `以后` |
| Settings → Sharing, in a sentence | `“设置 > 共享”` |
| Maker of a plug-in | `生产企业` |
| Software Monitoring | `软件监听`, like the other kinds of monitoring |
| Recent Projects | `最近使用的项目` |
| Empty, in the list of templates | `空项目` |
| Autopunch | `自动插入` |
| reverse | `倒转` |
| normalize | `正常化` |
| Fade In, Fade Out | `渐强`, `渐弱` |
| extensions of a chord | `延伸` |
| tail of an effect | `尾音` |
| group | `组` |
| preset | `预置` |
| key command | `键盘命令` |
| Smart, as a snap value | `敏捷` |
| Folder Stack, Summing Stack | `文件夹堆栈`, `总和堆栈` |
| Choose a file, menu, button or option; select what is in the song | `选取`; `选择` |
| Save, Copy, Discard | `保存`, `拷贝`, `放弃` |
| Go to, Toggle | `跳到`, `开关` |
| Rename Track… | `给轨道重新命名…` |
| automation lane | `自动化主道` |
| Play Surface | `弹奏表面` |
| Key and Time in the control bar | `调`, `拍号` |
| Div and Division in the control bar | `等份` for both |
| Favorites, of plug-ins | `个人收藏` |
| Attack, Decay, Sustain, Release | `起音`, `衰减`, `延音`, `释音` |
| Filter, Cutoff, Resonance | `滤音器`, `截频`, `共振` |
| Amp, the envelope of the volume | `振幅` |
| Threshold | `阈值` |
| Sampler, as a category of plug-ins only | `采样器` |
| Bass, of a chord and as a category | `低音`, `贝斯` |
| Voice, of a synthesizer or a chord | `声部` |
| slice (also Slicing), transient | `切片`, `瞬变` |
| tick | `音位` |
| Tune and Tone of a drum | `音高`, `音色` |
| Latch of the Arpeggiator | `保持`. As an automation mode it stays English |
| Poly, Mono, Legato: how a synthesizer plays notes | `复音`, `单音`, `连奏` |
| section of the Arrangement track | `段落` |
| tempo point, ramp | `速度点`, `渐变` |
| Expression, Channel Pressure | `表达式`, `通道压力` |
| Vibrato, Formant | `颤音`, `共振峰` |
| Scale Quantize, Pitch Correction | `音阶量化`, `音高修正` |
| Bypassed, Frozen, Late | `已旁通`, `已冻结`, `超时` |
| Thin Out | `精简` |
| Undo X, Keep X, Take Back X | `撤销“X”`, `保留“X”`, `收回“X”` |
| Hand Over, Take Over a plug-in | `移交`, `接手` |
| freeze, unfreeze | `冻结`, `解冻` |
| join regions, flatten, pack, unpack | `接合`, `展平`, `打包`, `解开` |
| alias, loop | `替身`, `循环` |
| record enable, input monitoring | `录音启用`, `输入监听` |
| interrupted or unfinished recording | `未完成的录音` |
| punch range, cycle range | `插入范围`, `循环范围` |
| listen to a take or a file | `试听` |
| side chain, pre-fader send | `侧链`, `推子前发送` |
| render, print of a track | `渲染`, `并轨结果` |
| clipped, peak | `削波`, `峰值` |
| a newer Moss | `更高版本的 Moss` |
| marker, signature, key of the song | `标记`, `拍号`, `调号` |

These stay in English: Moss, Flex, MIDI, Track Stack and the names of effects and instruments, such as Compressor. Their entries with the context `search` are only what a search in the plug-in menu finds, too. Several words can stand there.
