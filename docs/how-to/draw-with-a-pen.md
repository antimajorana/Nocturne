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
between erasing whole strokes or only the ink you touch. Use **Undo** to take back an edit.
To draw with your finger, turn on **Tool settings > Draw with finger**.

## Turn a sketch into a shape

Draw in **one stroke** and pause for two seconds with the tip still down. Nocturne
recognises lines, rectangles, squares, diamonds, triangles, circles, ellipses and arrows.
Close an outline near its starting point. For an arrow, draw the shaft to the tip, draw
back along one side of the head, return to the tip and finish the other side. Draw a
larger shape or zoom in if a small mark stays freehand.

Move the end of a straightened line before lifting to aim it. **Undo** once restores the
original stroke. To keep every stroke freehand, switch off **Hold 2 seconds to snap a
shape** in **Tool settings**.

## Picking ink up

Ink is its own thing on the page, not part of any paragraph, so it is picked up on its own.

- **Select** then click a stroke to hold it. Drag inside the box to move it, drag a corner
  to stretch it, and press Delete to throw it away. Clicking bare page lets go.
- Choose **Lasso** and draw a loop to pick up every stroke wholly inside it. A long stroke
  crossing the loop stays in place.
- Tap **Rotate selection** (the circular arrow) for a quarter turn in either direction or a half turn.
  For another angle, drag the slider or edit the degree value. Check the preview and
  tap **Rotate**. Positive angles turn clockwise. **Cancel** leaves the ink alone.
  A group rotates about its shared centre. One **Undo** restores the whole group.
- Choose **Text** to return to writing with the caret.

Moving a paragraph does not move ink that happens to sit near it, and moving ink does not
disturb the words under it. They are two layers on one sheet.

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
