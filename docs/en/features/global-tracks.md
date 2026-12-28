# Global tracks for arrangement sections, markers, tempo, signatures and chords

[中文](../../zh/features/global-tracks.md)

## The five global tracks

- Press **G** or click the button above the track headers to show global tracks below the ruler. They follow Logic’s order of Arrangement, Marker, Tempo, Signature and Chord. Press ⌥G to choose which to show.

  Each person chooses what to see. Everyone shares the contents. The first time you open a project with sections, markers, key changes or chords, Moss shows global tracks so you can see what others have written.
- **Tempo** shows a line with a point at each tempo change. By default the tempo jumps to the next value. You can also draw a ramp and bend it into a curve. The control bar shows the tempo at the playhead. Editing it changes the point at or before the playhead. Without points, one tempo applies to the whole song.
- **Marker** gives a position a name, such as “Chorus starts”.
- **Arrangement** divides the song into sections such as Intro, Verse and Chorus. They start at the beginning and follow one another without gaps.
- Drag a section to move its contents on every track. Later material makes room. Option-drag to copy. Delete clears the contents first. Press it again to remove the section and close the gap.
- **Color** uses the track palette for sections and markers. By default, sections with the same name share a color. Right-click and choose Color to change it.
- **Signature** shows time signatures above key signatures. Each can change independently. See [Key signatures](#key-signatures).
- **Chord** shows the song’s chords at their positions. Everyone sees the same chords. See [Chords](#chords).

## Sections and markers

Unnamed markers and sections appear in time order as Marker 1, Section 1 and so on. Named items count toward the numbers. Copies and splits keep their colors. Unnamed items still take their numbers from their positions.

Dragging a section boundary changes only the lengths on either side. Dragging the last boundary changes only the last section. Splitting also changes only the outline. The right half keeps the original name. If two people drag opposite ends, both edits apply.

Delete first clears regions in the selected sections, including muted regions and loop repetitions. It leaves section outlines, markers, tempo, time signatures and track automation in place. Delete removes the time span only when the section already contains no regions.

Moving, copying or removing a section splits regions and chords that cross its boundaries. A loop cut mid-pass finishes that pass first. Ramps keep the part already played. Moss adds track automation points at a join where they are needed. If the value jumps there, both points have the same time. You can edit copied notes and comps independently.

Tempo, time signatures, key signatures and markers travel with sections too. Each operation takes one undo. Anything your collaborator adds at the same time stays at its original position.

## When the tempo changes

Recording and importing audio leave the project BPM alone. New recordings and imported audio regions start with Follow Tempo off. Turn it on in the region inspector.

MIDI notes follow the beat. With Follow Tempo on, recordings stretch to fit the beat too. With it off, the region starts on the beat and the recording plays at its original speed. Each loop pass occupies the same number of beats. Short recordings leave silence and long ones cut off.

Tempo ramps change once per sixteenth note. If you edit tempo during playback, playback continues from the current beat. Time signature changes move bar lines only. The count-in uses the tempo where recording starts.

## What your collaborator hears in a render

The same melody at different tempos may need separate renders. After a tempo change, your collaborator first hears the previous render stretched to the new tempo. Regions with a pinned version also play at the current tempo. When you listen together, Moss waits for both tempos to sync if they differ.

## Key signatures

Choose a major or minor key from seven flats to seven sharps. You can change the opening key signature but cannot delete it. An unset key displays as C major. Tuning and export still treat it as unset. If you move a section with no key after one with a key, the moved section keeps its key unset.

Time and key signatures can change at different positions. MIDI import and export can include key signatures.

Changing a key signature leaves recordings and MIDI notes unchanged. **Changing the key signature transposes chords** within its range, as in Logic. Clear Transpose Chords in the dialog to turn this off. Chords follow the tonic by the shortest interval. This also applies when switching between major and minor, as from C major to E minor. Relative and parallel keys leave chords in place. Spelling follows the new key, for example F♯ in a sharp key and G♭ in a flat key.

## Chords

Click the plus button to add a tonic chord at the snapped playhead position and open the chord editor. The new chord lasts one bar or until the next chord, whichever comes first. If a chord already starts there, Moss opens it for editing. Double-click empty space, use the Pencil tool or right-click and choose Create Chord to add one where you click. Type in the editor or choose Root, Type, Extensions and Bass.

**Tab** saves the chord and moves to the next one. At the end, Moss proposes another chord immediately after the current one. It lasts one bar, or one grid step if snap is set to beats or divisions. Type a new name and press Tab to write it. Press Tab without a change to extend the previous chord. You can enter an entire song this way. ⇧Tab moves back.

You can use maj7, M7, Δ, -7, ø, °7, ♭ or ♯. C♯ and D♭ keep distinct spellings. To repeat a progression, select several chords and Option-drag or copy and paste.

**Chords never overlap.** A chord you place trims an end it covers, removes a chord it covers completely or splits a chord it lands inside. As in Logic, this applies to moving, copying, dragging boundaries and pasting.

If two people drag opposite ends, or one moves a chord while the other shortens it, both edits apply. Suppose one step creates a chord and moves or resizes an existing one. If someone later moves or resizes that existing chord, you cannot undo or redo the step. Moss also blocks undo if a restored chord would cover or trim a chord someone added later. Changing only the symbol does not block undo.

If one person moves a section while the other edits an existing chord inside it, both changes apply and the chord travels with the section. New chords and key signatures added at the same time stay at their original positions. Moss tells their author which section now occupies that time. See [Collaboration](collaboration.md).

## Current limitations

Moss 0.2.3 and earlier preserve key signatures and chords but leave them behind when moving sections. Both collaborators should update. See [Key commands and mouse gestures](../guide/key-commands.md#current-limitations) for other limits.
