# Read and edit a project with actions

[中文](../../zh/agents/actions.md)

This reference is for agents and client authors who have [connected over MCP](mcp.md). Call `look` for short IDs, then [`read`](reading.md) to check your targets. Choose an action from the [action list](action-list.md). See [Edit a project](editing.md) for the arguments.

## One request

Group related synchronous edits in one `do` request with up to 500 actions. This request adds swing to the whole song, then creates a track and a region.

```json
{"label": "Swing the whole song",
 "actions": [
   {"do": "swing", "regions": "all", "grid": "1/16", "amount": 60},
   {"do": "add_track", "kind": "instrument", "name": "Pad", "as": "pad"},
   {"do": "add_region", "track": "pad", "at": "17", "length": "1 bar", "notes": [["17.1", "4 beats", "C3", 80]]}]}
```

- **A synchronous request that changes the project gets one row in history.** It names the agent and the person who granted access. That person can undo the step separately in the history window. The agent can undo it too. The person’s ⌘Z skips agent edits so they can undo their own playing safely. See [Undo and history](../features/collaboration.md#undo-and-history). If any action fails, the whole request fails. Only the [actions that prepare a recording](editing.md#edit-several-channel-strips-at-once) at its end are different.
- Later actions can use objects that earlier actions create. Use `as` to give an object a name for this request. The name must contain more than whitespace. You can’t use an assigned lowercase ID. Moss also reserves `all`, `selected`, `next`, `off`, `No Output` and `Stereo Out` in any combination of upper and lower case. If you misspell an argument, the error lists the available fields.
- Moss reads before it writes. It runs slow tasks such as finding transients and measuring loudness in the background, then applies the edits together. If someone edits the project while you wait, Moss uses the updated project.
- If the request is too large to sync in one go, Moss rejects it and explains how to split it up.
- While the project stays open, all connections share the last 100 successful replies to requests with an `id`. After reconnecting, send the same ID, label and actions for the same person under the same agent name. Moss adds `repeated` to the reply to say it skipped the duplicate. For a synchronous request, you get the original reply.

Two agents with the same name can trigger this rule too. Give each new request a fresh ID. Each connection also keeps its own last 100 IDs. Check history before retrying an older request or retrying after reopening the project. For a completed job, Moss returns the result or error while it still has it. See [Check or cancel a job](mcp.md#check-or-cancel-a-job) for what a retry returns after that.

Use a fresh ID to rerun a failed or cancelled job. Moss doesn’t reserve an ID for a rejected request. Reusing an ID for a different request on the same connection gives an error. A new connection can use that ID for a different request. If you undo a step, resending its original request ID gives an error. Use a new ID to run it again.

## Objects and IDs

| | How to specify it |
| --- | --- |
| Tracks, regions, plug-ins and buses | Use short IDs such as `t3`, `r12` and `s5`. Sends use `b1`, markers `m1`, arrangement sections `a1`, chords `h1`, groups `g1` and zones `z1`. Moss assigns IDs on first mention. All connections share them while the project stays open. IDs are lowercase. `A1` is a name. Moss checks tracks, regions, markers, sections and groups for name conflicts. If an ID exactly matches the name of another object of the same kind, Moss rejects the action and lists both IDs. After deletion or undo, a missing ID gives an error. Moss never falls back to a name. Restore the object and the ID works again. You can also name tracks, sections and markers. Use IDs for duplicate names |
| Project audio file | Give `add_audio` the `recording` ID from [read audio](reading.md#project-audio). Files can have the same name |
| Position | Use bar.beat.sixteenth.tick, as in `"17"`, `"17.3"` or `"17.3.2.120"`. Ticks can include fractions, as in `"1.4.4.240.9375"`. Reads preserve fractions. Writes round to the nearest 1/16 tick. Beats, sixteenths and ticks start at 1 and must fit in the bar, beat and sixteenth respectively. Ticks must be below 241. In 4/4, write `2` for the next bar. `1.5` is invalid |
| Length | Use `"2 bars"`, `"3 beats"`, `"1/16"`, `"1/8T"`, `"1/4."` or `"30 ms"`. Moss reports whole bars only when both ends fall on bar lines. Fractional ticks work too. Moss converts milliseconds from the start of the interval, following tempo changes along the way. A `grid` accepts only note values, beats, bars and ticks. In `move_regions`, `change_notes`, `flex_marker` and `move_pitch_notes`, a negative `by` such as `"-30 ms"` counts back from the original position |
| Pitch | Use `"C3"` for middle C, as in Logic Pro, or a number from 0 to 127 |
| Multiple regions | `"all"`, `{"track": "Bass"}`, `{"from": "17", "to": "25"}`, `["r3", "r4"]` or `"selected"` |
| Knob | Use its name and unit, as in `{"Threshold": "-18 dB"}` |

Use list numbers for notes, takes, comps, transients and Flex Pitch notes. Each number refers to the item this connection last saw in a `read` or `do` reply. The selected notes in `look` count too. It still refers to that item after someone inserts or deletes others. Moss combines pages as you read them.

If you haven’t read that list for a region, Moss uses the order at the start of the request. Earlier actions in the request can’t shift later numbers. If an item is gone, Moss rejects the request and names the person who deleted it if that information is available. It accepts an unseen number only if every item you saw is still in place. Otherwise, read the list again. If a request has to wait, for example for the length of an audio file, and its numbers get another meaning meanwhile, Moss rejects it.

If two reads disagree on the numbering, the new numbers replace the old ones. Each connection remembers up to 50,000 entries. Moss forgets the least recently used lists first. Read those lists again. After reconnecting under the same agent name, reread any lists the earlier connection used. Short IDs still work while the project stays open. When the person opens [another alternative](mcp.md#when-the-person-opens-another-alternative), the numbers no longer count, but short IDs do.

A region matches a range if its right edge falls after `from` and its left edge falls before `to`. Include loops and muted regions. Ignore tails beyond the edges.

## Results and skipped items

`done` lists results in request order. You get an undo number, `step`, only if the project changes.

**How you select objects matters.** If Moss can’t edit a region you name, the entire request fails. This also applies to `selected`. With a selection like “all”, Moss skips objects it can’t edit and explains why. For example, your collaborator may own the instrument on r4. For skipped regions, each entry in `left_out` gives the ID, name, reason and owner in `region`, `name`, `reason` and `owner`.

| What the person asks | What the agent does |
| --- | --- |
| “Fade the chords out gradually before the chorus.” | Write a volume curve over that range |
| “Give the vocal a little reverb. Keep it fairly dry.” | Create a bus, insert Reverb and add a send |
| “The bass and kick clash. Can you fix it?” | Read loudness and spectrum for both tracks and adjust EQ |
| “This track has too many automation points.” | Read the curve and remove redundant points |

## Where action arguments come from

The same Rust types define action arguments and descriptions. Use `find_actions` for arguments and examples in the running version. Tests can call actions directly without a window. MCP and test scripts read the same list of names, arguments and descriptions.

## Background jobs

Send a separate request for each bounce, freeze, import (including sample files), slice to Sampler, `find_loop`, `map_by_pitch`, `match_loudness`, `set_threshold_from_sound`, normalization, export, measurement or template. Also send [`join_regions`](editing.md#regions) alone without `as` when it makes a new recording. Always send [`flatten_takes` with `merge:true`](editing.md#takes-and-comps) alone, even for a whole take that finishes at once.

If you get a `job` number, use it to [check or cancel the job](mcp.md#check-or-cancel-a-job). When `finished` is true, read `result` or `error`. You can read the last 100 completed results again. Moss applies job edits only when they finish. It uses the original agent and label.

For jobs that edit the project, find the step number in `result.step`. See [Files and measurements](editing.md#files-and-measurements) for arguments.
