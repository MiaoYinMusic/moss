# Motion in the window

[中文](../../zh/development/motion.md)

These rules are for everybody who designs or builds a window or a control of Moss. They say how something moves if it moves. They do not list what moves today.

We follow two sources. **Apple decides how motion feels and behaves,** because Moss is first of all a Mac app and follows Logic Pro: the pages on [motion](https://developer.apple.com/design/human-interface-guidelines/motion) and [accessibility](https://developer.apple.com/design/human-interface-guidelines/accessibility) in the Human Interface Guidelines, and the talks [Animate with springs](https://developer.apple.com/videos/play/wwdc2023/10158/) and [Designing Fluid Interfaces](https://developer.apple.com/videos/play/wwdc2018/803/). **[Impeccable](https://impeccable.style/docs/animate/) gives the ranges of time and the way to check** ([its text for agents](https://github.com/pbakaus/impeccable/blob/627cccb231eb9d83bd38ef8bcdbbae0fca7d3048/skill/reference/animate.md)), about which Apple says little. Where the two differ, Apple goes first.

## Does it have to move?

Most things in Moss do not. People work with it for hours while they listen, and what is pressed all the time, such as Play, Record, Mute, Solo, a tool or a key command, changes in the next frame.

Something may move if it does one of these jobs:

- It answers an action.
- It shows where something went, or what has changed its state.
- It leads the eye to something that matters now.

A window that opens has no entrance, nobody waits for a motion, and nothing moves as decoration. Motion is also never the only sign: each state is clear in a still picture, and by more than its color.

## How long it takes

| Time until it looks finished | For |
| --- | --- |
| 100–150 ms | The answer to an action |
| 150–300 ms | An ordinary change of state, such as a switch or a tab |
| 300–500 ms | A panel, a dialog or another layout |

Make nothing slower than that. A long way and a rare action may take longer than a short way and a frequent one. Leaving is a little quicker than coming.

## How it moves

- **The action counts at the click.** Sound, sharing and the next click never wait for the picture.
- **It can turn round at any moment,** from where it is and with the speed that it has. So use a spring and no fixed curve for everything that moves by a click, a key or an edit of somebody else.
- **It does not overshoot.** Only what a hand has thrown may bounce a little.
- **One thing moves.** Words and neighbors stay where they are, and nothing moves away under the pointer.
- **Only a change moves.** What appears for the first time, a narrower window, a longer name or another language is in its place at once.
- **Text stays readable** on every color on the way.
- **What follows the hand or the sound has no motion of its own.** Faders, knobs, regions and dividers stay under the pointer. Meters and the playhead show what is heard now.
- **At rest, no frame is drawn.** While something moves, look at what a frame costs in a full song.

## Springs to begin with

Apple describes a spring by its response in seconds and its damping, where 1.0 means that it does not overshoot. Our ways are short, so these are about half as long as Apple’s usual 0.5 seconds. They are a beginning: change them while you look at the running window. A spring looks finished when 2% of the way is left. GPUI goes on drawing frames until 0.1% is left, which is 367 ms for the second row.

| Case | Response | Damping | Looks finished after |
| --- | --- | --- | --- |
| A small part turns or appears | 0.20 | 1.0 | 186 ms |
| A mark goes to another tab or to the other side of a switch | 0.25 | 1.0 | 232 ms |
| A panel opens, or rows make room | 0.35 | 1.0 | 325 ms |
| Something was thrown | 0.30 | 0.8 | 179 ms |

For the second row, use `widgets::glide` (`widgets/motion.rs`). It says how far something is on its way from 0 to 1. It turns round with the speed it has, knows Reduce Motion and asks for no frames at rest. For a part that is not always drawn, use `glide_if`, or it asks for frames in which nothing changes. From that number, work out place, width and color, so that they arrive together. If a hand or a friend can choose any place, as at the edges of the range in the Bounce window, use `glide_to` with the place itself. With Reduce Motion it is there at once.

For another spring, GPUI wants stiffness and damping instead. With a mass of 1, this gives the same one:

```rust
fn spring(response: f32, damping: f32) -> SpringConfig {
    let speed = std::f32::consts::TAU / response;
    SpringConfig::new(speed * speed, 2.0 * damping * speed, 1.0)
}
```

- Use `with_spring` with `SpringAnimation::new(config).to(target)`. Its ID holds place and speed. If the target changes, it goes on from there, so it can pass a nearer target a little. What is drawn for the first time stands at its target.
- Let a `bool` be the target, and work out place, width and color from the phase that you get. Then they arrive together. For `Pixels`, set `.with_epsilon(0.1)`, or the spring asks for frames long after anybody can see a difference.
- Mix colors as `Rgba`. `Hsla` goes round the color wheel and passes through other colors.
- `with_animation` runs for a fixed time and knows no speed. It is only for signs that repeat, such as one for waiting.

## Reduce Motion

Some people get dizzy from things that move. If they have turned on Reduce Motion, nothing travels, grows or turns: the end shows at once or fades in briefly, and what has changed is still clear.

Moss asks macOS and Windows for this setting twice a second and hands it to GPUI. On Linux it cannot ask yet, so there everything moves. Read it with `cx.reduce_motion()`. `widgets::glide` goes on counting then, for a fade: change a color with it and no place. `with_spring` and single animations of GPUI stand at their end at once.

## How to check it

1. Take pictures of single frames: before, the first one that moves, the middle, the last one that moves, and at rest. An impression is not enough. A [script](ui-tests.md) sees no motion until it says `motion on`; then `shot` and `wait 0.016` take one frame after the other.
2. Do it again with Reduce Motion.
3. Click again in the middle, click ten times quickly, use the keyboard, and let somebody else make the change.
4. Look for a jump between two frames, at the beginning and at the end, also of shadows and colors. Nothing may be cut off, and nothing covered that was visible before.
5. Show the frames to somebody who has not built it.
6. Ask what would be missing without the motion. If the answer is nothing, take it out.

## What a design says

For each thing that moves: its job, from where to where, the spring with its numbers, what happens if it changes in the middle, what Reduce Motion shows and what a frame costs. And it names what stays still.

## An example

When somebody switches between Alone and Together, one light slides from one half to the other. Its job is to show which half counts now, also for those who only follow. `presenters/together.rs` draws it and works out both of its edges from the widths of the halves in this frame, so a face that comes or a narrower window moves it at once. The words stay where they are, and the light carries a copy of them in the color that is easier to read. Only what stands after the green ring, a face or the number of further people, makes room for it: 6 points at most, with the same spring. With Reduce Motion, one half fades out while the other fades in. The tests in `ui_tests/together.rs` move the clock by hand and look at the way, at a turn in the middle and at the rest.
