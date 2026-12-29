# 从想法到 main

[English](../../en/development/how-we-work.md)

这一页写给修改 Moss 的人和智能体，讲一次修改怎样从第一眼看代码走到 `main`。每一步都要守的规则，以及改了什么该跑哪些检查，见 [AGENTS.md](../../../AGENTS.md)（英文）。

## 小修小补不用太多

原因清楚，只改一个 crate 里的几行，Moss 存盘和发送的内容都没有变，这时只要四样：

1. 一句话说清原因。
2. 一个测试，不修就通不过。
3. 跑过这个 crate 的测试和 `scripts/test-all.sh format docs clippy`。
4. 一个几句话的 pull request，并且有别人看过这次修改。其余的检查由 [GitHub](ui-tests.md#在-github-上) 来跑。

不用写计划，也不用先开 issue。只改文档里的错误时，第二条也免了，跑 `scripts/test-all.sh docs` 就够。是否合并由维护者决定。

## 动手之前

### 什么时候要写计划

符合下面任何一条，就先写计划：

- 要分好几步做，或者牵涉好几个 crate。
- 会往歌里写新的内容，或者把新的内容发给别人。
- 会动到音频线程、修改的合并，或者录音的保护。
- 做完以后，用户的操作方式会变。

半页就够。写在 issue 里，有不同意见的人可以在做完之前说出来。

| 部分 | 写什么 |
| --- | --- |
| 现状 | 现在怎样工作，在代码的哪里，用户看到什么。如果是故障，写出重现的步骤 |
| 目标 | 做完以后人或智能体能做什么，哪些保持不变 |
| 已定的 | 每个选择、理由，以及否决了什么。还没定的问题，由谁来回答 |
| 假设 | 你相信但没有亲眼见过的事，哪一步能查明，错了怎么办 |
| 步骤 | 改什么，先写哪个测试，凭什么算做完。每一步有自己的提交，做完一步，Moss 照常能用 |
| 实际试用 | 打算在窗口里做什么，一步一步写出来 |
| 风险 | 旧版本、共享的歌、速度、其他系统 |
| 不包括 | 别人可能以为有、其实这次不做的 |

先想数据：有哪些对象和字段，谁来写，两个人同时写会怎样。这一步想对了，代码大多就顺着出来了。

`main` 随时可能发布。所以还没做完、又会往歌里写内容的功能，在发布版里不能让人用到。

### 自己决定还是先问

能反悔的事自己决定，写下理由。[只由维护者决定的事](../../../AGENTS.md#what-only-the-maintainers-decide)要先问。等回答的时候，不受影响的部分接着做。

### 新的外观

新窗口，或者外观要变的旧窗口，先画至少两张图。两张图的思路要不同，不能只是换个颜色。用什么工具画都行，反正画完就扔。图里用像真的一样的名字和一首排满的歌，窄窗口也画一张。维护者选定一张之后，再开始写代码。

## 先有一个失败的测试

先让故障重现，再从它露面的地方往回找，找到最先出错的那一处，在那里写测试。测试在修复之前提交，这样谁都能亲眼看到它失败。

- 测用户或调用方能察觉的结果，不测代码内部怎么写。
- 看清测试为什么失败。原因应该是那个故障，而不是缺了文件，或者某个名字还不存在。
- 新加的每个检查、拒绝和重置都拿掉一次试试。拿掉以后没有测试失败，就是少了一个测试。在 [#100](https://github.com/MiaoYinMusic/moss/pull/100) 里，90 处有 32 处拿掉了也没有测试变红。
- 如果正确的结果真的变了，就改测试，并在 pull request 里说明。
- 随机测试找到的故障，把种子留在一个单独的测试里。
- 时好时坏的测试，要固定事情发生的先后，或者同时跑好几份，直到它每次都失败。修好以后把故障放回去一次，看测试还能不能发现。

## 修了两次都不行

两次修复都基于同一个猜测，又都不成功，多半是猜错了。别再修第三次。把这个猜测写成一句话，找一个最短的测试来推翻它。

[#130](https://github.com/MiaoYinMusic/moss/pull/130) 的早期版本要猜：从模板新建的歌里，一段录音的音乐从哪里开始。结果有些歌少了几小节。最后的办法是不再猜。

## 什么算证据

| 算 | 不算 |
| --- | --- |
| 用故事照用户的做法操作一遍，并且看过截图 | “编译通过了”“测试全过了” |
| 亲眼见它失败过的测试 | 从一开始就是绿的测试 |
| 在要交出去的那个提交上跑检查，看退出码 | 最后一次修改之前跑的结果 |
| 歌能共享时，开两个窗口，两边都改 | 只开一个窗口 |
| 存了新内容时，用正式版 Moss 打开过这首歌，或者用正式版写出来的歌试过 | 凭记忆说那个版本会怎样 |
| 发布版测出的数字，写明提交、跑了几次、相差多少 | 只测了一次 |

隐藏的故事通过 GPUI 发送按键和点击，看不到 macOS 自己做的事，例如移动窗口、全屏、菜单栏和声卡。在 #100 里，用真的鼠标才发现，快速拖动时窗口不会跟着走。如果你的修改碰到这些，就要有人在看得见的窗口里试一试。没有人试过，就照实写。

猜的就说是猜的。对下一个读的人来说，“很可能，但没有证实”比一口咬定更有用。

## 请别人来看

把目标和 diff 交给看的人，不要告诉他你为什么觉得自己是对的。他从头到尾读两遍：

1. 找错误的行为：每一种状态、撤销、两个人同时用、旧版本、丢数据。
2. 找多余的东西：没人要的选项、只有一处在用的中间层、早就有的函数。

别人指出的问题只是一种说法。先到代码里核对再动手，最好写成一个测试。测试失败了，就修。没有失败，就写明这条为什么不成立。每一条都在原处回复，修了的附上提交。“没发现问题”同样不能证明什么，所以要写明看过哪些地方。

看完以后，把最新的 `main` 合并进你的分支，就在这个提交上跑完整的测试 `scripts/test-all.sh`。小修小补跑前面说的那几项就够。两个修改各自都能通过，合在一起仍可能失败。

## 写 pull request

最多四十行左右。没参与的人也要看得懂，所以不写工作经过，也不写中间说过什么。

- **Why** 写原来哪里不对，或者缺了什么。第一句写用户会注意到什么。
- **What changed** 用自己的话说改了什么，不要逐个文件罗列。
- **Scope** 写改到哪里为止。如果往歌里写了新内容，把它放在最前面，并写明旧版本遇到时会怎样。
- **Tradeoffs** 写什么变差了，什么和以前不一样，还有哪种做法试过又放弃了。
- **Verification** 写哪些测试在修改前失败过，在窗口里做了什么，在哪些系统上跑过，还有什么没人试过。

pull request 用英文写。下面是缩短了的 [#118](https://github.com/MiaoYinMusic/moss/pull/118)：

```text
Put selected notes above the others in the Piano Roll

Why
Two notes of the same pitch can overlap. The later one was always on top, also when the
earlier one was selected. So the earlier one could not be shortened with the mouse.

What changed
- Selected notes are drawn above the others, and a click gets the note that one sees.
- A shorter note inside a selected longer one stays above it.
- The guide says so in both languages.

Scope
Only the Piano Roll. Nothing in the song, in its sound or for agents changes.

Tradeoffs
Where a shorter note shares an end with the selected longer one, the drag of that end
changes the longer one.

Verification
- Two new tests. The first one failed before the change: the drag moved the later note.
- Tried in the hidden app: selected the first of two overlapping notes and shortened it.
- All 1,219 tests of the app, Clippy, format and docs.
```

这个例子还缺两样：在哪些系统上试过，还有什么没人试过。

## 收尾

- 看到了但没有修的故障，开一个 issue，写上重现的步骤。
- 同样的错误出现第二次，就把它变成测试、检查或脚本。程序查不出来的，提议在 AGENTS.md 里加一句。
- 修改让别的页面不对了，就在同一个 pull request 里改过来。用改过的名字在 `docs` 里搜一遍。
