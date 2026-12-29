# From an idea to main

[中文](../../zh/development/how-we-work.md)

This page is for people and agents who change Moss. It follows a change from the first look at the code to `main`. The rules that hold at every step, and the checks for each kind of change, are in [AGENTS.md](../../../AGENTS.md).

## A small repair needs little

If the cause is clear, the change is a few lines in one crate, and nothing changes in what Moss saves or sends, you need four things:

1. The cause, in one sentence.
2. A test that fails without the repair.
3. The tests of that crate and `scripts/test-all.sh format docs clippy`.
4. A pull request of a few sentences, and somebody else who has read the change. [GitHub](ui-tests.md#on-github) runs all other checks.

You need no plan and no issue. For a mistake in a document, the second point goes away, too, and `scripts/test-all.sh docs` is enough. A maintainer decides whether it is merged.

## Before you build

### When a plan is needed

Write a plan if one of these is true:

- The change has several steps, or touches several crates.
- It writes something new into songs, or sends it to others.
- It touches the audio thread, the merging of edits, or how a recording is kept safe.
- People will work in another way afterward.

Half a page is enough. Put it into the issue, so that somebody can object before the work is done.

| Part | What it says |
| --- | --- |
| Today | How it works now, with the places in the code, and what a person sees. For a fault, the steps that show it |
| Goal | What a person or an agent can do afterward, and what stays as it is |
| Decided | Each choice, its reason and what you have rejected. Open questions, and who answers them |
| Assumptions | What you believe but have not seen, which step finds out, and what you do if it is wrong |
| Steps | What changes, which test comes first and what shows that the step is done. Each step has commits of its own, and Moss works after it |
| Tried for real | What you will do in the window, click by click |
| Risks | Older versions, shared songs, speed, other systems |
| Not part of it | What somebody could expect but does not get |

Begin with the data: which objects and fields there are, who writes them, and what becomes of them if two people write at once. If that is right, most of the code follows from it.

`main` can be released at any time. So what is not finished and would write into songs stays out of reach in a released build.

### Decide or ask

Decide what can be taken back, and write down why. Ask a maintainer about the points in [What only the maintainers decide](../../../AGENTS.md#what-only-the-maintainers-decide). Go on with everything that does not depend on the answer.

### A new look

Make at least two pictures of a new window, or of an old one that will look different. They should differ in the idea and not only in the colors. A sketch in any program will do, because it is thrown away. Show the window with likely names and a full song, and also narrow. A maintainer chooses one, and only then does the code begin.

## The first failing test

Make the fault happen again. Then go back from where it shows to the first place that goes wrong, and test that place. Commit the test before the repair, so that anybody can see it fail.

- Test what a person or a caller can notice, not how the code is built.
- Look at why the test fails. It should be the fault, not a missing file or a name that does not exist yet.
- Take out each new check, refusal and reset once. If no test fails, one is missing. In [#100](https://github.com/MiaoYinMusic/moss/pull/100), 32 of 90 could go without a red test.
- If the right result is another one now, change the test and say so in the pull request.
- If a random test has found the fault, keep its seed in a test of its own.
- If a test fails only now and then, force the order of events, or run several copies at once until it fails every time. After the repair, put the fault back in once to see that the test still finds it.

## When two repairs have failed

If two repairs rest on the same guess and both fail, the guess is probably wrong. Do not try a third. Write the guess down as a sentence, and find the shortest test that could disprove it.

Earlier states of [#130](https://github.com/MiaoYinMusic/moss/pull/130) guessed where the music of a recording begins in a song from a template. In some songs, bars were missing afterward. The repair was to stop guessing.

## What counts as evidence

| Counts | Does not count |
| --- | --- |
| A story in which you do what a person would do, and pictures that you have looked at | “It compiles”, “all tests pass” |
| A test that you have seen failing | A test that was green from the beginning |
| The exit code of a check on the commit that you hand in | A run before the last change |
| Two windows in which both people edit, if the song can be shared | One window |
| A song that a released Moss opens or has written, if something new is saved | What you remember about that version |
| A number from a release build, with its commit, the count of runs and how far they lie apart | One measurement |

Hidden stories send keys and clicks through GPUI. They do not see what macOS does itself, such as moving a window, full screen, the menu bar and sound devices. In #100, only a real mouse showed that a quick drag did not move the window. If your change touches these things, somebody has to try them in a visible window. Otherwise write that nobody has.

Call a guess a guess. “Very likely, not proven” helps the next reader more than a certain tone.

## Review by somebody else

The reader gets the goal and the diff, but not your reasons for thinking that it is right, and reads everything twice:

1. For wrong behavior: every state, undo, two people, older versions, lost data.
2. For what is not needed: options that nobody asked for, layers with one user, a function that exists already.

A finding is a claim. Look it up in the code before you act on it, and best make a test of it. If the test fails, repair the fault. If not, write why the finding is wrong. Every finding gets an answer where it was written, with the commit that repairs it. “Nothing found” proves nothing either, so say what was looked at.

After the review, merge the newest `main` into your branch and run the whole test, `scripts/test-all.sh`, on exactly that commit. For a small repair, the short checks are enough. Two changes can pass alone and fail together.

## The pull request

It is about 40 lines long or shorter. Somebody who was not there has to understand it, so leave out how the work went and what was said on the way.

- **Why** says what was wrong or missing. Its first sentence is about what a person notices.
- **What changed** says it in words, not file by file.
- **Scope** says where the change ends. If it writes anything new into songs, this comes first, with what older versions do with it.
- **Tradeoffs** names what gets worse, what behaves differently now, and which other way you have tried and dropped.
- **Verification** says which tests failed before the change, what you did in the window, on which systems, and what nobody has tried.

This is [#118](https://github.com/MiaoYinMusic/moss/pull/118), shortened:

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

Two things are missing here: on which systems it was tried, and what nobody has tried.

## What is left over

- A fault that you have seen but not repaired becomes an issue, with the steps that show it.
- A mistake that comes a second time becomes a test, a check or a script. If no program can notice it, propose a sentence for AGENTS.md.
- If the change makes another page wrong, correct that page in the same pull request. Search `docs` for the names that you have changed.
