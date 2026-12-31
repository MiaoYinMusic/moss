# Track stacks

[中文](../../zh/features/track-stacks.md)

To control several tracks together, first decide whether their signals should pass through a common bus.

Select tracks and press ⇧⌘D to open Create Track Stack. ⇧⌘H creates a Folder Stack and ⇧⌘G a Summing Stack without the dialog. ⇧⌘U flattens a stack. The Track menu and the track header shortcut menu offer Create Track Stack…, Convert Folder Stack to Summing Stack and Flatten Track Stack. Select a main track or subtrack for the last two commands. Apple’s page omits ⇧⌘U. See [Commands to verify](logic-pro.md#still-to-check).

## The Create Track Stack dialog

The dialog has a card for each type. Summing Stack is chosen when it opens.

- Press F or S to create a Folder Stack or a Summing Stack at once. Or choose a card with a click, ← or →, then press Return or click Create. A double-click on a card also creates the stack. Esc closes the dialog.
- Name shows in gray what Moss calls the stack if you leave the field empty. Press Tab to go there and back to the cards.
- With the first color, the arrow, Moss picks one. You can still change the name and the color later.
- At the bottom you see the tracks that go into the stack. They stay the ones you selected before you opened the dialog. If a collaborator deletes one of them, it leaves the list.
- If Stereo Out is selected too, Create is off and the dialog says why.

## Compare the two types

| | Folder Stack | Summing Stack |
| --- | --- | --- |
| Main track | No audio passes through it. Its fader, mute and solo control the tracks inside | A bus that receives the output of the tracks inside |
| Main track controls | Name, color, volume, mute, solo, automation and groups | All bus controls, including effects, sends, pan and output |
| Subtrack outputs | Follow the default destination unless you chose another output | Channel strips placed directly inside feed the main track. You can reroute them individually later |
| Allowed contents | Audio tracks, instruments, buses and either kind of nested stack | Same as a Folder Stack |

Stereo Out must stay outside stacks.

A track’s **default destination** is the bus of the nearest enclosing Summing Stack, or Stereo Out if there is none. Tracks follow this destination unless you choose another output.

## Operations

Each operation takes one row in History and one undo. Use ⌘Z for a manual edit. Undo an agent’s edit separately in History.

| Operation | Result |
| --- | --- |
| Create | The stack takes the position and level of the top selected track. Nonadjacent tracks come together in their original order. Selecting a main track and its subtracks counts only the main track. Names start at Folder 1 and Sum 1 and use the first free number. A Summing Stack feeds its default destination. Channel strips directly inside feed its main track |
| Move in | Drop between subtracks. Moving directly into a Summing Stack routes the output to its bus |
| Move out | Outputs that still feed the old bus switch to the new default destination. Other chosen outputs stay put |
| Move a main track | The contents come along. Outputs inside that fed the old default destination switch to the new one |
| Convert Folder to Summing | A new bus takes the name, color, position, groups and subtracks. Moss removes the old main track. Normally the bus inherits volume, mute and automation curves too. If a controlled strip has sends, Moss merges those settings into the subtracks as when flattening and starts the bus at 0 dB. This preserves post-fader send levels |
| Flatten a Folder Stack | Subtracks move up one level in place. Moss removes the main track and **preserves the sound where possible**. It adds the main volume to the controlled faders and merges volume and mute automation into their curves. If the audible sum would exceed +6 dB, Moss refuses and tells you which fader to lower first |
| Flatten a Summing Stack | Subtracks move up one level. Moss removes the bus and restores default routing if the bus has no processing (no effects, 0 dB, centered pan, mute off, no automation), no sends, no side chains and no tracks outside the stack using it. Otherwise the bus stays and the strips that fed it keep it as an explicit output |
| Delete a main track | The contents go too. One undo restores everything. Tracks your collaborator adds at the same time stay outside |
| Duplicate a main track | Moss copies the contents and reconnects internal outputs (including extra instrument output pairs), sends and side chains to the copies |
| Create a track | The new track goes below the selection at the same level. For an expanded main track it goes after the whole stack |

The usual undo rules apply. If undo would remove someone else’s later work, Moss refuses and tells you who did what. You cannot undo stack creation after someone else adds a track to it.

## In the window

- Click the triangle on the left of a track header to expand or collapse a stack. Option-click to expand or collapse all stacks. Subtracks indent to the right. The color bar on the left of the main track extends to the last subtrack.
- Drag a track header and watch the drop line indent to the target level. Drop between subtracks or in the middle of a collapsed main track to move in. Drop below the last subtrack or above the main track to move out. The bottom edge of the last subtrack has two targets. The right one is inside and the left one outside. Dropping in place changes nothing.
- Tracks you drag and their descendants cannot serve as targets. If your collaborator reorders tracks, the line follows the track above the target.
- A collapsed main track shows an overview of all regions inside. Regions that touch or overlap in time form a block. Click a block to select every region under it. Shift-click to add or remove it, right-click for the region menu or double-click to expand the stack.
- Move, copy, delete, split and mute as usual. If the selection you drag includes a block, the whole selection can move only horizontally.
- When pasting, Moss counts the rows between tracks as if all stacks were open. Paste onto the original collapsed main track to return each region to its own subtrack.
- ↑↓, Select All, zoom and marquee selection use visible rows only. ←→ selects one block at a time on a collapsed main track. Collapsing a stack with focus inside moves focus to the main track. It also shows collaborators’ cursors and recording indicators there.
- In the mixer, the subtrack channel strips follow the main track. A matching triangle and a shared border identify the stack. View → Follow Track Stacks starts on, so the mixer expands and collapses stacks with the Tracks area. Turn it off to expand and collapse stacks separately in the mixer. A Folder Stack strip has only group, automation mode, fader, M, S and name. It has no meter.
- Clicking R on a main track toggles record enable for every recordable subtrack. If only some are enabled, the first click enables all.
- With no tracks record-enabled, select a Summing Stack’s main track. Your MIDI keyboard plays every instrument inside that you have permission to play. Recording follows the usual rules for multiple instrument tracks. Each gets a separate region.

Moss saves each person’s expanded and collapsed stacks in local window settings, outside History. New stacks appear expanded. Standalone buses still come last in the mixer.

## Faders and solo

**Remote fader control.** A Folder Stack controls the first level of channel strips that carry audio. At a nested Summing Stack, it controls only the bus. Volumes add in decibels. Individual faders stay put and their automation remains active. Pull any level all the way down for silence.

If one Folder Stack controls both a source track and a downstream bus, its volume applies once at the last strip it controls, even with other buses between them. Post-fader sends depend on their destination. Sends outside the stack still follow the folder volume. Pre-fader sends ignore it. Mute affects every strip, including pre-fader sends and side chains. Individual mute settings stay intact.

**What nobody hears is gray.** A muted track turns gray, and a muted stack turns gray with everything in it, in the Tracks area and in the mixer. A bright blue M shows where the mute is. A blue letter M marks a track that is silent for another reason, such as the stack around it or a solo elsewhere. In a muted Summing Stack, a track that can still be heard through another output or a send keeps its color.

**Solo** on a Folder Stack’s main track solos every track it controls. Solo on a Summing Stack’s main track solos the bus. Each person has independent solo settings.

## Flatten and bounce

Flattening uses the active curves on the main track. If the main track has automation and a subtrack has automation off, Moss asks you to enable it first. A bus with extra inputs or a custom output stays in place. Exporting a Folder Stack produces separate files at the first level of strips that carry audio. Each Summing Stack there produces one mixed file. Measurement combines the folder’s signals, respects mutes and counts audio passing through the same bus only once.

Bounce in place creates a track next to the first source track. When you combine sources and a Folder Stack around the first track controls only some sources, the new track goes outside that stack. Faders and mutes that still control the new track stay out of the file. Moss includes the rest along with their automation.

When bouncing a bus in place with other tracks, choose one file per track. Moss keeps the originals if the bus has outside inputs or the file omits a subtrack. If a subtrack also sends to an outside bus, Moss blocks bounces that mute or delete sources and names the bus. A new send at −∞ does not count.

In that case you can bounce subtracks separately, export the main track or keep the sources. If you keep the sources of a stack with such an outside send, Moss mutes the new regions so the original dry sound and sends still play. Recording still allows one track per audio input. MIDI export favors selected regions. Select only the main track to export all MIDI regions inside, separately by subtrack.

Compare [Logic’s behavior](logic-pro.md#tracks-and-mixer) with Apple’s [overview](https://support.apple.com/guide/logicpro/lgcp9bc4b63d/mac), [creation and editing guide](https://support.apple.com/guide/logicpro/lgcp5bafa811/mac) and [mixer guide](https://support.apple.com/guide/logicpro/lgcp1af4dc6b/mac).
