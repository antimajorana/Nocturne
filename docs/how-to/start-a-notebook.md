# Start a notebook

## Where notebooks live

Nocturne keeps every notebook in one folder. By default that is `Documents\Nocturne` on
Windows and `~/Documents/Nocturne` elsewhere. To use another one:

```sh
nocturne --notebooks "D:\Notes"
```

or set `NOCTURNE_NOTEBOOKS` once and forget it. The folder is shown at the bottom right of the
window and on the File screen.

## The first notebook

The first time Nocturne starts on an empty notebooks folder it adds one for you: **Welcome to
Nocturne**, a tour of the app written as an ordinary notebook, and opens it on its start page.
It is yours to change or delete. **File**, then **New**, then **Add the welcome notebook**
brings it back, or opens it if it is still there.

For a notebook of your own, click **New notebook** above the notebook list, or **File**, then **New**.
Give it a name.

Like the app you are coming from, a new notebook is not empty: it gets a section called "New Section 1" with one
page called "Untitled page" inside it, and the page carries the date you started it.
Tap or click a page card or its title once to open it. To change the title, choose **Rename**
from the card's **…** menu. Use the section's menu to rename the section.

On disk:

```text
Notes/
  my-first-notebook/
    _node.toml
    new-section-1/
      _node.toml
      untitled-page/
        index.html
        assets/
```

## Sections, groups and pages

Hover a row in the tree and click **+**, or right-click it and choose **Add inside**.

- A **notebook** can hold section groups, sections and pages.
- A **section group** holds sections, for notebooks that grow.
- A **section** holds pages.
- A **page** can hold more pages. That is how sub-pages work, and there is no limit on the
  depth. Other apps stop at three.

Everything is a folder, so you can also make one in your file manager: create the folder, put a
`_node.toml` in it (or an `index.md` for a page) and Nocturne picks it up the next time it
reads the tree.

## Save a search

In the library grid, type a phrase in **Search all pages** and choose **Save search**.
Your query appears under **Saved searches** in the sidebar. On a narrow screen, open
**Notebooks** first. Select a saved phrase to search the current library again. For
example, a search for *field survey* can include new notes as you create them.
The grid lists up to 100 matches. Add words to narrow a longer list.

Use **Clear search** to return to the previous section. To delete a shortcut, open
the search and choose **Remove saved search**. Your pages stay in place. This device
stores up to 16 search phrases, each up to 160 characters, in its local settings.

## Organize several pages at once

Choose **Select pages** and tap the cards you want. **Select all shown** selects
the full list in the current view, including results below the screen. **Deselect shown**
removes that list from the selection. Check the selected count before applying an action.
It includes any pages you selected in another section.

Choose **Add to favourites** to mark the whole selection in one step. If all selected
pages are already favourites, **Remove from favourites** becomes available.
Use **Cancel selection** to leave without changing your pages.

## Moving and deleting

Move a notebook, section or page by moving its folder. The page keeps its pictures because they
live inside it.

Delete from the right-click menu. Nocturne asks first and tells you how many items go with it.
Deleted pages, sections and section groups go to their notebook's recycle bin. In the Studio
library, choose **Trash** in the sidebar or the **More** menu. On a narrow screen, open
**Notebooks** to see the sidebar. Find the item under its notebook and choose **Restore** to put it
back in its original location. If you also deleted its parent section or page, restore that first.

Deleting a library notebook moves it to **Trash > Deleted notebooks** on this device.
**Restore** returns the whole folder, including its local backups and deleted pages.
You can also find Trash under **File > Open**. **Delete permanently** requires a
separate confirmation and removes all local copies inside that folder. Keep an
[exported backup](recovery.md) somewhere else.

## Colours

Right-click a notebook, group or section, choose **Colour**, and pick one of nine. The colour
shows on the icon and on the edge of the row, the way a notebook cover or a
section tab, and it is written into `_node.toml` as `color = "teal"`.
