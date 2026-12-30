# Make it yours

## Themes

Open **… > View > Theme**. The **light and dark** modes each offer eleven accents for 22 combinations. Choose Default, Red, Green, Yellow, Blue, Gray, Purple, Ivory, Glacier, Midnight or Graphite.

A swatch picks that mode: clicking a dark swatch gives you a dark window even if Nocturne was
following the system. The switch at the bottom, **Follow the system light or dark setting**, is
the way back.

Every colour in every theme is checked against its background by a test, so no theme can ship
text you cannot read. [docs/themes.md](../themes.md) lists the targets.

## Controls around the page

Folio's floating header has controls for adding pages and searching. Tap the stacked
pages icon to open **Notebook tools**.
Open **… > All commands** to show the full command panel at the bottom of the window.
**Ctrl+F1** on Windows and Linux or **Cmd+F1** on Mac toggles that panel.

Drag the round pen or the open case's handle to any edge. Use the chevron to fold the case and tap the pen to reopen it.
Tap the handle to open **Tool settings**. Choose **Floating** to return to the bottom right.
Expand **Tools on the bar** to show, hide or reorder tools. Choose **Pens and colours** to edit your pens.

## Colours for notebooks and sections

Right-click a notebook, section group or section, then **Colour**. Nine colours, shown on the
icon and on the edge of the row. It is saved as `color = "teal"` in the node's `_node.toml`,
so it travels with the folder.

## The page's own view

| Control | What it does |
|---|---|
| **… > View > Show the page source** | Opens the page's files in the code view |
| **Search all pages** in the floating header | Opens search. Press **Ctrl+F** or **Cmd+F** from the page to focus it |
| **… > Focus** | Hides the controls while you write. Pause to reveal them, then choose **Exit focus** or press **Escape** |

Choose **… > View**. Use **-** or **+** to adjust the zoom. Tap the percentage to reset to 100%.
**Page Width** and **Fit all content** are in the same view.
Use **All commands > View** for more page appearance choices, including rule lines and hiding
the title. Zoom scales the page while keeping the controls at their usual size.

## Browse the library as a grid or a tree

The library opens as a grid. To change it, open **Tool settings > Library view** and choose
**Notebook tree** or **Library grid**. Nocturne remembers your choice.

## Opening where you left off

Nocturne reopens the page you closed on, with the sections above it expanded.

## Which version is this

Open **… > File > About** to find the version, licence information, and a link to the
source code. [Nocturne on GitHub](https://github.com/antimajorana/Nocturne)

## Settings on disk

Everything above is a line in a small settings file outside your notebooks:
`%APPDATA%\Nocturne\settings.toml` on Windows, `~/.config/nocturne/settings.toml` elsewhere.
Set `NOCTURNE_SETTINGS` to put it somewhere else, which is what the tests do.
