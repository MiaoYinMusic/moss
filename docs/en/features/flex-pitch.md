# Flex Pitch for individual notes in a recording

[中文](../../zh/features/flex-pitch.md)

As in Logic, choose **Flex Pitch** as the Flex mode on an audio track. For recordings with one note at a time, such as a voice, bass or wind instrument, the Audio Editor shows individual notes much like the Piano Roll. Drag up or down to change pitch, left or right to move a note, or drag an edge to change its length. Split notes with the Scissors tool and join them with ⌘J.

Each note has six handles. Across the top are Drift In, Fine Pitch and Drift Out. Across the bottom are Gain, Vibrato and Formant. Select several notes and drag Fine Pitch, or hold Option-Shift and drag the notes vertically. Moss adds or subtracts the same number of cents from each note’s own correction. You can also see and edit notes in the Tracks area if you make the track tall enough.

If Moss finds no notes in chords or drums, the display stays empty. Use the region’s Transpose setting to [transpose the whole region](#transpose-the-whole-region).

## Tune and split notes

Moss commits changes when you release the mouse. Right-click to correct pitch, restore the original pitch, remove vibrato or convert notes to MIDI. Delete resets selected notes. Switch to another Flex mode and Moss saves your corrections. You hear them again when you return to Flex Pitch.

After a split, the left note keeps the initial pitch drift and the right note keeps the final drift. Joining uses the first note’s settings. A breath can separate the notes you join. Another note cannot. If one person changes pitch while the other changes gain on the same note, Moss keeps both edits.

Consonants and breath sounds stay intact. Pitch changes between adjacent notes take about 20 ms. Gain changes span 5 ms on each side of the boundary.

## Move and stretch notes

**Moving or resizing a note uses flex markers.** You can see them in Flex Time. Tempo following and loops still work. If a note crosses a trimmed region boundary, the boundary stays put and only the end inside the region moves.

Moss also adds markers to the neighboring notes. Quantization ignores markers that anchor only note ends. Those ends move in proportion to the surrounding note starts. Where one note ends exactly as the next starts, Moss counts one start.

If a mic track in a Quantize Locked group uses Flex Pitch, timing edits keep that mode. Pitch corrections elsewhere still sound as before.

## Transpose the whole region

Transpose moves in semitones up to two octaves either way. Fine Tune adjusts pitch by up to 100 cents either way. Both work on any sound, preserve formants and work alongside Flex Pitch.

## Copy and render

- When you copy a regular audio region, the clipboard captures its pitch corrections, flex markers, Transpose and Fine Tune. Pasting onto another track uses that track’s Flex mode. Each window has its own clipboard. The pasted region and corrections sync with the project.
- In the Tracks area, ⌘J can join audio regions with different Transpose or Fine Tune settings. The new recording includes the pitch corrections and tuning you hear. Consecutive halves of one recording with matching settings and no audible fade between them need no new file. Press ⌘Z to edit them separately again.
- To pack regions into a take folder, match Transpose and Fine Tune first. Each take keeps its corrections. Unpacking to new tracks keeps the original track’s mode. Pasting a folder reuses its takes. If a take is missing or its tuning has changed, Moss asks you to copy again or flatten first.
- Audio export, bounce in place, dragging to a sampler and converting to a sampler track all include audible corrections and transposition in the file. If you change tuning while a bounce waits or renders, Moss keeps the source regions and lets you know. MIDI extraction applies Transpose and Fine Tune, rounds to the nearest key and includes gain in velocity. Drift, vibrato and formants stay with the recording.

## Current limitations

While dragging, you can see values but cannot audition changes. Older versions of Moss treat Flex Pitch as Polyphonic and play without individual note corrections.
