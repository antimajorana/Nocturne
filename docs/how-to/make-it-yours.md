# Make it yours

## Themes

Open **… > Settings > Theme**. In the first row, try **Notion** for a quiet white workspace with compact controls, or **Obsidian** for dark graphite panels with violet highlights and rounder controls. These are independent Nocturne designs inspired by the two apps. The floating tools stay in place as you switch.

All 13 palettes have light and dark versions. Choosing a swatch sets that mode. Turn on **Follow the system light or dark setting** to switch modes automatically. See [theme contrast checks](../themes.md).

## Paper for a single page

Open **… > Page colour and template**. Try **White** with a dark interface, or choose **Custom colour** and enter `#FEF8E8` for warm paper. You can also use the colour field and the RGB sliders. Tap **Apply colour**. Tap **Default paper** to follow the current theme again.

Change the pattern or select **… > Page colour and template > Canvas layout**. US Letter and A3 each have portrait and landscape options. Square sheets suit sketches and widescreen sheets suit presentation planning. **Infinite canvas** removes the sheet outlines. Changing guides preserves the positions of text, images and handwriting.

A page's colour, ruling and layout travel with its file. The interface theme stays on your device. Use **… > Settings > Workspace layout** to choose header and map positions for portrait, landscape and Split View. Set the pen dock and floating position in **… > Settings > Tool settings**.

## Controls around the page

Folio's floating header has controls for adding pages and searching. Tap the stacked
pages icon to open **Notebook tools**.
Open **… > All commands** to show the full command panel at the bottom of the window.
**Ctrl+F1** on Windows and Linux or **Cmd+F1** on Mac toggles that panel.

The pencil case floats by default. Drag the round pen or the open case's handle to any edge. Use the chevron to fold the case and tap the pen to reopen it.
Tap the handle or open **… > Settings > Tool settings**. Choose **Floating** to use a bottom corner across portrait, landscape and split view. Existing dock positions stay in effect until you choose a new position.
Expand **Tools on the bar** to show, hide or reorder tools. Choose **Pens and colours** to edit your pens.

## Settings hub

Open **… > Settings** and search for a control by name. Try **undo** to jump to the header shortcuts or **warm** to change how you read PDFs.

- **Workspace layout** includes **Header quick actions**. Choose which shortcuts stay on the canvas.
- **Reading and accessibility** includes **PDF appearance**. Choose a reading colour and tap **Save**.
- **General settings** changes the language and interface size immediately. Tap **Back** to return to the settings list or **File options** for recognition, updates and diagnostics.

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

The library opens as a grid. On the canvas, choose **… > View > Use notebook tree**.
Choose **… > View > Use library grid** to switch back. Nocturne remembers your choice.

## Opening where you left off

Nocturne reopens the page you closed on, with the sections above it expanded.

## Which version is this

Open **… > File > About** to find the version, licence information, and a link to the
source code. [Nocturne on GitHub](https://github.com/antimajorana/Nocturne)

## Settings on disk

The paper colour, ruling and canvas layout travel with each page. The interface theme and
window preferences stay on your device. The desktop settings file is
`%APPDATA%\Nocturne\settings.toml` on Windows and `~/.config/nocturne/settings.toml` elsewhere.
Set `NOCTURNE_SETTINGS` to put it somewhere else, which is what the tests do.
