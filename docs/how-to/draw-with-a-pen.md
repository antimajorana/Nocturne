# Draw with a pen

Tap the round pen to open the floating pencil case. Pick a pen and write anywhere on the
page. A stylus can draw over text, pictures or open space.

## Write on it

- A **pen** swells as you press. At a light touch it is a quarter of its width.
- A **pencil** varies less, the way a pencil does.
- A **fountain pen** answers pressure more than a pen: a hairline at a touch, broad when
  pressed.
- A **brush pen** has the widest range of all, nearly nothing until you lean on it.
- A **highlighter** is see-through and does not thin at all, because a chisel tip lays down
  its whole width however you hold it.

Choose **Eraser** to remove ink. Select it again to choose the eraser size and switch
between erasing whole strokes or only the ink you touch. Both follow your sweep,
including bends between screen refreshes. **Undo** restores a whole sweep.
To draw with your finger, turn on **Tool settings > Draw with finger**.

## Turn a sketch into a shape

To start with a precise outline, choose **Shapes** in the pencil case, pick a shape and
drag across the page. Choose **Rounded** for a rectangle with round corners.

To tidy a sketch as you draw, use **one stroke** and pause for two seconds with the tip
still down. Nocturne recognises lines, arrows, triangles, squares,
rectangles with sharp or rounded corners, diamonds,
regular pentagons and hexagons, five-pointed stars, circles and ellipses.

- Close an outline near its starting point. For a star, trace the outline or draw five
  connected lines that cross the middle.
- For an arrow, draw the shaft to the tip, draw back along one side of the head, return
  to the tip and finish the other side.
- If a small mark stays freehand, draw it larger or zoom in before drawing.
- Move the end of a straightened line before lifting to aim it. **Undo** once restores
  the original stroke.

Turn off **Hold 2 seconds to snap a shape** in **Tool settings** to keep every stroke
freehand. You can still tidy a shape after lifting the pen.

### Snap a shape after drawing

1. Use **Select** for one stroke or **Lasso** for a group of sides.
2. Tap **Rotate selection** (the circular arrow), then **Snap to shape**.
3. The fitted outline stays selected. Tap the page to let go, or choose **Undo** once
   to recover the original strokes.

Use the same pen settings for up to six strokes. Select just the shape.

- For an arrow, draw a shaft and add a V at the tip. You can draw each barb separately.
- For a rectangle, draw two L shapes whose ends meet, or draw the four sides in any
  order. This also works for triangles, squares, diamonds, regular pentagons and
  hexagons, and five-pointed stars.

Large gaps, ambiguous corners or extra marks can prevent a match. If that happens,
the sketch stays as drawn. Ungroup grouped ink before snapping a shape.

## Picking ink up

- Choose **Select** and tap a stroke. Drag inside the box to move it, drag a corner
  to stretch it, or tap **Delete** to remove it. Tap the bare page to let go.
- Choose **Lasso** and draw a loop to pick up every stroke wholly inside it. A long stroke
  crossing the loop stays in place.
- Choose **Text** to return to writing with the caret.

Ink moves independently of the words beneath it. These controls work on handwriting
and shapes drawn in ink.

### Rotate or flip a selection

Drag the circular arrow around the centre of the selection. The preview shows the angle
and snaps near multiples of 15°. Lift to apply the rotation. If the selection is cut off
or the handle would cover the controls, use the circular arrow in the selection bar.

Tap the circular arrow for more precise adjustments.

- Choose **−90°**, **+90°** or **180°** for an immediate turn.
- Drag the slider or edit the degree value, check the preview and tap **Rotate**.
  Positive angles turn clockwise. **Cancel** discards the preview.
- Tap **Flip Horizontal** to swap left and right or **Flip Vertical** to swap top and bottom.

The selected strokes move together around their shared centre. One **Undo** restores
the whole group.

### Turn a picture

Tap a picture, then the sliders beside **Rotate Right 90°**, or right-click
the picture. Set **Rotation angle** and tap **Rotate**. The picture menu also
offers a quarter turn in either direction and both flips. An angled picture
gets a new PNG with transparent corners. The original file stays in the page
folder, so **Undo** restores it. Ink above the picture stays where you drew it.

### Arrange, group or lock ink

Tap **Arrange ink** (the overlapping squares) on the selection bar.

- **Group ink** keeps a diagram together. Selecting a member picks up the whole
  group, even after reopening the page. Rotate, flip, stretch or move it as one.
  **Ungroup ink** makes each stroke independent again.
- **Lock ink** protects the selection from changes and erasing. Use **Select**
  to tap a protected stroke and choose **Unlock ink**. If a lasso surrounds both
  editable and locked ink, it picks up only the editable ink.
- **Bring to front** or **Send to back** moves the selection above or below
  the other ink. Selected strokes keep their order relative to one another.
- With two or more strokes or groups, align their edges or centres. With three
  or more, distribute their centres horizontally or vertically. The two outer
  centres stay in place.
- Tap an arrow to move the selection by one page point. Tap again to keep moving,
  then tap outside the menu to close it. Zoom in to see small changes clearly.

Each action can be undone. Groups are flat, so grouping several groups creates
one group. Pasting makes an independent, unlocked copy. Locks prevent accidental
edits in Nocturne and provide no security against changes in other apps.

## Arranging the rack

The rack is yours to arrange, and it is remembered between runs.

Open **Tool settings > Pens and colours** to select a pen, change its colour or thickness,
or add and remove colours for a tool. Select the pen already in hand in the pencil case to open
its controls directly. To rearrange the full rack, use **More… > All commands > Draw** and
right-click a tool.

Drag the folded pen or the expanded grip to move the case. Tap the grip to set the position
in **Workspace layout**. See [Make it yours](make-it-yours.md#controls-around-the-page).

## Sensitivity

In **Tool settings > Pens and colours**, select a pen and adjust **Pressure sensitivity**.
**Stroke stabilization** smooths small deviations behind the tip while keeping the first
and last points and the pressure readings.

Higher sensitivity makes a lighter touch produce a broader line. The selected thickness is
the full-pressure width at the middle setting. Each pen keeps its own sensitivity.

Your pen's own readings are kept whatever this is set to, so a stroke drawn at one setting
can be re-weighted later rather than having to be drawn again.

Each stroke is written the moment you lift the pen. Ink does not wait for the page to save.

## Find handwriting with search

Handwriting recognition is optional. Configure and enable a recognition service in **Tool settings**. Lasso the saved strokes and choose **Convert to text** or **Convert to LaTeX**. Review and edit the result, then choose **Index and keep ink** to make the transcription searchable on this device while keeping the strokes. A cloud recognition service receives the selected ink. The downloadable local math model runs on this device when available. In **Notebook tools**, choose **Forget ink transcriptions** to remove the page's saved search transcriptions.

## Where the ink lives

In `ink.svg`, in the page's own folder, beside `index.md` or `index.html`. A page nobody has
drawn on has no such file, and a page rubbed clean loses it again. The ink travels, syncs
and backs up with the page because it is another file in the same place.

A page with ink names it, at the end of its words:

```markdown
![Ink](ink.svg)
```

That line is how the page's source and the page itself stay in step, and how another
program opening the folder finds your handwriting at all. Nocturne does not draw it as a
picture in the middle of the words; it draws the ink as a layer over the whole page, so
the line takes no room here. The line appears the first time you draw and goes when the
page is rubbed clean.

## Pressure

If you draw with a pen that reports pressure, the stroke swells and thins as you press.
A mouse draws an even line, which is the right answer for a mouse.

Pressure depends on what the device and platform report. See the [platform limits](../gaps.md).
The desktop diagnostic shows the readings your pen sends.

```sh
cargo run -p nocturne --example pen_check
```

## What is in the file

Two things, in one file:

- **The drawing**, as filled outlines. SVG has no variable-width stroke, so every editor
  draws a pressure stroke as a filled shape, and so do we. Any browser opens the file and
  shows your handwriting.
- **The pen's own readings**, in a namespace of ours (`nc:dabs`), on the same shapes. Other
  programs ignore them. Nocturne reads them back, which is what lets it rub out one stroke
  of an old drawing, or redraw it at another size, long after it was made.

**More… > All commands > Draw > Save picture** writes a plain copy of the ink beside the
page as `ink-picture.svg`. The editable strokes stay in the page. In the browser, it also
downloads the SVG. Exporting again uses a new filename and keeps earlier pictures.
