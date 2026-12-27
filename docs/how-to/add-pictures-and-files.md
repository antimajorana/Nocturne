# Add pictures and files

Drag a file from your file manager onto an open page. Nocturne asks what to do with it, the
way you are used to:

- **Insert the picture** (or the video, or the recording, depending on the file): a copy goes
  into the page's `assets` folder and the page links to it with a relative path. The notebook
  carries it everywhere.
- **Attach the file**: the same copy, shown as a link rather than a picture.
- **Link to the file where it is**: nothing is copied. The page gets a `file:` link to the
  original. The link breaks if the file moves.

On an open page, choose **More… > All commands > Insert**, then **Picture** or **File** to
open a picker. **File Printout** inserts a PDF or Office document as one picture per page.

## Where they go

```text
project-x/
  index.html
  assets/
    diagram.png
    budget.xlsx
```

Names are made safe: no path parts, only letters, digits, `.`, `-` and `_`, at most 80
characters, never a name Windows reserves. Two files never share a name, ignoring case, so
`pic.png` and a second `pic.png` become `pic.png` and `pic-2.png`. A file over 512 MB is
refused.

Anything you drop into an `assets` folder yourself is an attachment too; Nocturne lists what it
finds under the page.


## Pasting from another app

Copying a table out of another note taking app and pasting it here keeps the table: the
clipboard carries the rows as text with a tab between cells, and Nocturne turns that back
into a grid. If the richer HTML flavour reaches it, that is used instead, which keeps the
marks inside the cells. Several lines without tabs become several paragraphs.

If the clipboard offers a picture, **Paste** inserts it as a page asset. If the picture does
not come through, save it and choose **All commands > Insert > Picture**.

## Printouts

Every page of a PDF or Office document is rendered to a picture on the page, while the original
file is kept as an attachment. PDF rendering is built into Nocturne through the native Rust
renderer. LibreOffice is still needed to convert Office documents to an intermediate PDF. If a
renderer is unavailable, Nocturne reports the problem and does not insert a partial printout.
