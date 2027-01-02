# Commands

Generated from the command registry. Do not edit by hand: run
`UPDATE_DOCS=1 cargo test -p nocturne-engine commands_doc` to refresh it.
Every front end (window, `nocturne-cli run`, the control channel) uses these ids.

## `notebook.create`

New notebook (changes the tree).

Parameters:

- name (required): the notebook's title
- format (optional): html or cmgfm; default: the global setting
- empty (optional): true to leave the notebook empty instead of creating the first section and page

## `node.create`

New section group, section or page (changes the tree).

Parameters:

- parent (required): path of the notebook, group, section or page to add to
- kind (required): section-group, section or page
- title (required for section-group and section; optional for page, which is created untitled if left out)
- blank (optional): true to start an untitled page without a printed date
- format (optional): html or cmgfm. For a page, its format; for a group or section, the default for pages below

## `node.demote`

Make a page a subpage of its preceding sibling (changes the tree).

Parameters:

- path (required): the page to make a subpage

## `node.promote`

Promote a subpage to its parent's level (changes the tree).

Parameters:

- path (required): the subpage to promote

## `node.move`

Move a page, section or section group into another notebook, section group, section or page (changes the tree).

Parameters:

- path (required): the page, section or section group to move
- to (required): where it goes; it is put last there
- new_section (optional): when moving a page to a notebook or section group, create a section with this title to receive it

## `node.copy`

Copy a page, section or section group into another notebook, section group, section or page (changes the tree).

Parameters:

- path (required): the page, section or section group to copy
- to (required): where the copy goes; it is put last there, and every node in it gets a new id
- new_section (optional): when copying a page to a notebook or section group, create a section with this title to receive it

## `page.templates`

List the page templates, built in and saved: one line each, with the id, the category and the name, separated by tabs.

No parameters.

## `page.from_template`

A new page started from a template (changes the tree).

Parameters:

- parent (required): the section (or page, for a subpage) the new page goes in, last
- template (required): the template's id, as page.templates lists it (builtin:meeting-notes, saved:lab-report)

## `page.save_template`

Keep a page as a template.

Parameters:

- path (required): the page; its words, boxes, ink, files, paper and colour are kept, not its subpages
- name (required): the template's name

## `page.remove_template`

Take away a page saved as a template.

Parameters:

- template (required): the saved template's id (saved:...). Built-in templates cannot be removed

## `node.move_up`

Move a page up among its siblings (changes the tree).

Parameters:

- path (required): the page to move up

## `node.renumber`

Renumber the pages of a section or page ten apart, keeping their order (changes the tree).

Parameters:

- path (required): the section or page whose child pages are renumbered

## `node.move_down`

Move a page down among its siblings (changes the tree).

Parameters:

- path (required): the page to move down

## `node.color`

Colour a notebook, section group or section (changes the tree).

Parameters:

- path (required): the notebook, group or section
- color (required): purple, blue, teal, green, yellow, orange, red, magenta, gray, or none for the theme's own colour

## `node.format`

Set the default page format for a notebook, section group or section (changes the tree).

Parameters:

- path (required): the notebook, group or section
- format (required): html, cmgfm, or none to inherit the parent or global format

## `node.delete`

Move a page, section or group into its notebook's recycle bin (changes the tree).

Parameters:

- path (required): the page, section or group to recycle
- receipt: set true to return the recycle-bin id instead of the node count

## `notebook.trash`

Move a library notebook, its backups and deleted pages to Trash (changes the tree).

Parameters:

- path (required): a notebook directly in the library

## `notebook.trashed`

List deleted notebooks in this library.

No parameters.

## `notebook.restore`

Restore a notebook from Trash (changes the tree).

Parameters:

- id (required): a receipt returned by notebook.trashed

## `notebook.purge`

Permanently remove a deleted notebook and its local backups (changes the tree).

Parameters:

- id (required): a receipt returned by notebook.trashed

## `recycle.list`

List recycled items in a notebook.

Parameters:

- notebook (required): the notebook whose recycle bin to list

## `recycle.restore`

Restore an item from a notebook's recycle bin (changes the tree).

Parameters:

- notebook (required)
- id (required): an id returned by recycle.list

## `recycle.purge`

Permanently delete an item from a notebook's recycle bin (changes the tree).

Parameters:

- notebook (required)
- id (required): an id returned by recycle.list

## `node.title`

Rename the title of a node (changes the tree).

Parameters:

- path (required)
- title (required)

## `page.load`

Open a page.

Parameters:

- path (required): the page

## `page.favourite`

Add or remove pages from the local favourites list.

Parameters:

- path (optional): the page, required unless paths is supplied
- paths (optional): JSON array of page paths instead of path
- enabled (optional): true or false for multiple pages, also toggle (default) for one page

## `page.save`

Save a page.

Parameters:

- path (required): the page
- body (required): the editable part (inside of the HTML body, or the Markdown after the front matter)

## `page.versions`

List saved page versions.

Parameters:

- path (required): the page

## `page.version.preview`

Preview saved page text and handwriting without restoring them.

Parameters:

- path (required): a page in an open notebook
- id (required): the saved version id from page.versions

## `page.version.restore`

Restore a saved page version.

Parameters:

- path (required): the page
- id (required): the saved version id from page.versions

## `page.direction`

Which way a page reads.

Parameters:

- path (required): the page
- dir (optional): rtl, ltr, or auto to let every line decide; without it the current setting is reported

## `page.containers`

How a page's blocks are arranged in boxes.

Parameters:

- path (required): the page
- boxes (optional): x,y,width,blocks per container, separated by semicolons. The counts must add up to the page's blocks. They are written into the page's text as elements around the blocks; empty puts the page back in one column. Without it, the current arrangement is reported

## `page.canvas_layout`

Choose the canvas layout for a page.

Parameters:

- path (required): the page
- layout (optional): infinite, portrait, landscape, letter-portrait, letter-landscape, a3-portrait, a3-landscape, square, or widescreen. Omit to read the current layout

## `page.paper`

The paper a page is drawn on, the colour behind it and the colour of its lines.

Parameters:

- path (required): the page
- paper (optional): none (inherit), blank, dots, narrow, college, standard, wide, grid-small, grid-medium, grid-large, grid-huge, craft-lines, craft-grid
- color (optional): purple, blue, teal, green, yellow, orange, red, magenta, gray, #RRGGBB for an exact paper colour, or none for the theme
- rules (optional): the colour of the rule and grid lines, one of the named colours, or none for the theme's own grey. Without paper or color, the page's own are reported, followed by the lines' colour when it has one

## `page.columns`

How wide the columns of a page's tables are, which tables have their borders hidden, and how their cells are aligned and shaded.

Parameters:

- path (required): the page
- widths (optional): block:w,w,w per table, separated by semicolons, with a ! after the widths (or on its own, as in 3:!) for a table whose borders are hidden, and block@row.column=a,row.column=a for cells aligned l(eft), c(enter) or r(ight) and shaded with ~ and a colour (purple, blue, teal, green, yellow, orange, red, magenta or gray), as in 2@1.0=c~yellow, with the heading as row 0; empty puts every table back to the usual width, borders, alignment and shading. Without it, the current layout is reported

## `page.justify`

Which paragraphs of a page are stretched to fill the column.

Parameters:

- path (required): the page
- blocks (optional): the justified paragraphs' positions among the page's blocks, separated by commas, each with an optional strength after a colon (low, medium or high; a number on its own is medium), as in '4, 11:high'; empty draws every paragraph ragged. Without it, the page's own are reported

## `page.attach`

Attach a file to a page.

Parameters:

- path (required): the page
- source (required): a file to copy into the page's assets folder

## `page.detach`

Take a file out of a page's folder.

Parameters:

- path (required): the page
- name (required): the file in the page's assets folder, as page.load reports it. The file is deleted; a line that linked to it is left alone

## `settings.default_format.get`

Show the global default format.

No parameters.

## `settings.default_format.set`

Set the global default format.

Parameters:

- format (required): html or cmgfm

## `page.pdf_text`

Read the text and outline of PDF printouts on a page.

Parameters:

- path (required): a notebook page

## `page.pdf_highlight`

Mark a passage in the local PDF text reader.

Parameters:

- path (required): notebook page
- key (required): text revision from page.pdf_text
- start (optional): first character
- end (optional): exclusive last character
- remove (optional): true to erase only the specified range
- clear (optional): true to forget all marks on this sheet

## `page.index_ink`

Make a handwriting transcription searchable without replacing its ink.

Parameters:

- path (required): page with ink
- strokes (optional): JSON array of stroke indices
- text (optional): confirmed transcription
- clear (optional): true to forget all of this page's transcriptions

## `search.saved`

List, save or remove local library searches.

Parameters:

- q (optional): phrase of 1 to 160 characters, omit all parameters to list saved searches
- enabled (optional): required with q, true to save or false to remove

## `search.query`

Search all pages.

Parameters:

- q (required): text to find
- limit (optional): at most this many hits (default 40, at most 500)

## `page.backlinks`

Find pages linking to a page.

Parameters:

- path (required): the target page

## `page.equations`

List display equations in open pages.

No parameters.

## `page.equation_reference`

Create a link to a display equation.

Parameters:

- path (required): the equation's page
- key (required): the equation key from page.equations

## `tags.find`

Find tagged notes.

Parameters:

- scope (optional): a page, section, section group or notebook to look in, relative to the notebooks folder; every open notebook when left out
- page (optional): true to look in the scope page alone, without its subpages
- tag (optional): only this tag, by its id (todo, important, question and the rest)
- unchecked (optional): true for only the To Do items not yet ticked
- limit (optional): at most this many lines (default 500, at most 2000)

## `notebook.open`

Open a notebook or initialize an empty folder (changes the tree).

Parameters:

- path (required): a notebook folder anywhere on this machine, or an empty folder to initialize as a notebook named after the folder. The notebooks already open stay open, and this one is opened again next time

## `open.page`

Find the page to show for a notebook, section group, section or page (changes the tree).

Parameters:

- path (required): relative to the notebooks folder, or a full path. A page is itself; anything else gives its first page. A notebook kept somewhere else is opened first, and one that was put away is opened again

## `notebook.close`

Put away a notebook without deleting it (changes the tree).

Parameters:

- path (required): the notebook's folder. Nothing is deleted

## `notebook.check`

Check a notebook against the folder rules.

Parameters:

- path (required): the notebook

## `backup.create`

Create a verified local snapshot of one open notebook.

Parameters:

- path (required): the root folder of an open notebook
- automatic (optional): true for a retained daily snapshot, false for a manual snapshot (default)

## `backup.list`

List verified local snapshots and report damaged archives.

Parameters:

- path (required): the root folder of an open notebook

## `backup.inspect`

Verify a snapshot and list its pages, attachments and other files.

Parameters:

- path (required): the root folder of an open notebook
- id (required): a snapshot id from backup.list

## `backup.restore_item`

Recover one page or file as a new page in the notebook (changes the tree).

Parameters:

- path (required): the root folder of an open notebook
- id (required): a snapshot id from backup.list
- digest (required): the snapshot digest from backup.inspect
- entry (required): a file path from backup.inspect. Pages include ink and assets. Other files become attachments
- title (required): a title for the new page, up to 200 characters

## `backup.restore`

Restore a snapshot into a new sibling notebook and open it (changes the tree).

Parameters:

- path (required): the root folder of an open notebook
- id (required): a snapshot id from backup.list; the source notebook is preserved

## `backup.delete`

Permanently remove exactly one local notebook snapshot.

Parameters:

- path (required): the root folder of an open notebook
- id (required): a snapshot id from backup.list

## `tree.read`

List the notebooks, sections and pages.

Parameters:

- path (optional): start at this node instead of listing every notebook

## `tree.refresh`

Reload the tree from disk.

No parameters.

## `view.zoom_lock`

Lock or unlock canvas zoom gestures.

Parameters:

- enabled (optional): true, false or toggle (default)

## `view.minimap`

Collapse, expand or hide the canvas minimap.

Parameters:

- mode (required): collapsed, expanded or hidden

## `view.tablet_tools`

Minimize or expand the Tablet Studio tools.

Parameters:

- minimized (required): true or false

## `ink.toggle_eraser`

Toggle eraser.

Parameters:

- mode (optional): toggle, eraser, or pen; default: toggle

## `ink.finger_drawing`

Toggle finger drawing.

Parameters:

- enabled (optional): true, false, or toggle; default: toggle

## `ink.eraser_mode`

Choose what the eraser takes.

Parameters:

- mode (optional): object (the whole stroke), pixel (only what is under the eraser), or toggle; default: toggle

## `ink.eraser_width`

Set the eraser's size.

Parameters:

- width: xs, s, m, l, xl, xxl, xxxl, or points across from 2 to 80

## `ink.hold_to_straighten`

Snap a hand-drawn line or shape when the pen is held still.

Parameters:

- enabled (optional): true, false, or toggle; default: toggle

## `ink.math_ocr_toggle`

Turn handwritten equation recognition on or off.

Parameters:

- enabled (optional): true, false, or toggle; default: toggle

## `ink.handwriting_ocr_toggle`

Turn general handwriting-to-text recognition on or off.

Parameters:

- enabled (optional): true, false, or toggle; default: toggle

## `ink.math_ocr_configure`

Choose the service that reads handwritten equations, and give it its key.

Parameters:

- provider (optional): apple_vision, local_model, anthropic, gemini, openai, mathpix, or custom
- endpoint (optional): the service's address, https only unless it is on this machine; default for the service's own
- model (optional): the model to ask; default for the service's own
- key (optional): the service's key, kept outside the settings file and never shown
- app_id (optional): the app id Mathpix needs beside its key
- clear_key (optional): true forgets the key
- without parameters, reports the settings

## `ink.math_ocr_convert`

Read a page's handwritten equation or text (sends a picture of the ink to the chosen service).

Parameters:

- path (required): the page
- strokes (optional): which strokes, by position, comma separated; default: all of them
- mode (optional): math (default) or handwriting

## `ink.math_ocr_remove_model`

Remove the downloaded on-device math recognition model files.

No parameters.

## `ink.configure_tools`

Choose the tools on the Tablet Studio tool bar.

Parameters:

- tools (optional): the tools in order, comma separated, a minus before one to hide it (write, pens, eraser, lasso, select, shapes, picture, math_ocr, history); without it, reports the list

## `ui.rotate_picture`

Rotate one local picture on the active page and preserve the original file.

Parameters:

- block (required): zero-based picture block index; degrees (required): whole degrees clockwise from -180 to 180, excluding zero

## `ui.rotate_ink`

Rotate the current ink selection in the active window.

Parameters:

- degrees (required): whole degrees clockwise from -180 to 180, excluding zero

## `ui.arrange_ink`

Group, lock, layer, align, distribute or nudge selected ink in the active window.

Parameters:

- operation (required): group, ungroup, lock, unlock, front, back, left, center, right, top, middle, bottom, distribute_x, distribute_y, nudge_left, nudge_right, nudge_up or nudge_down

## `ui.flip_ink`

Flip the current ink selection in the active window.

Parameters:

- axis (required): horizontal or vertical

## `ui.fit_ink`

Snap selected ink to one editable shape, including multi-stroke arrows and polygons.

No parameters.

## `ui.undo_page_operation`

Undo the most recent page move, rename or deletion.

No parameters.

## `ui.canvas_settings`

Open canvas preferences.

No parameters.

## `ui.pencil_wheel`

Open the Pencil shortcut wheel.

No parameters.

## `ui.smart_zoom`

Toggle smart zoom.

No parameters.

## `ui.study`

Start or finish studying the current page.

Parameters:

- action (optional): open, cover, reveal, reset, remove or exit

## `ui.cover`

Edit the selected notebook cover.

No parameters.

## `ui.pdf_search`

Find text or a sheet in the current printout.

Parameters:

- query (required): text or # followed by a sheet number, up to 180 characters

## `ui.pdf_excerpt`

Insert a linked quote or figure from a PDF.

Parameters:

- kind (optional): text or figure

## `ui.folio`

Read or update device canvas and reading preferences.

Parameters:

- header, map (optional): top_left, top_right, bottom_left or bottom_right
- paper (optional): auto, original, warm or night
- smart_zoom, low_power, reduce_motion, opaque, peek_links, adaptive, quick_undo, quick_redo, quick_fit, quick_settings (optional): true or false
- layouts (optional): JSON array of three placements for portrait, landscape and split view, with optional header, map and pens keys. Pens: top, bottom, left or right
- reset (optional): true alone to restore defaults

## `ui.default_paper`

Read or update the device's default page colour.

Parameters:

- colour (optional): theme, #RRGGBB, purple, blue, teal, green, yellow, orange, red, magenta or gray. Omit to read the current preference

## `ui.beta_help`

Open the interactive guide and feedback panel.

No parameters.

## `ui.beta_updates`

Review updates and notebook compatibility or set the daily update preference.

Parameters:

- mode? (off|notify|download)

## `ui.recovery`

Open the recovery tools in the active window.

No parameters.

## `ui.research`

Open the research navigator in the active window.

Parameters:

- view (optional): concepts, dependencies, annotations, or graph

## `ui.math_symbols`

Open the math symbol palette.

No parameters.

## `ui.matrix`

Create or edit a matrix in the equation palette.

No parameters.

## `ui.copy_page_latex`

Copy the current page as LaTeX source.

No parameters.

## `ui.align_equation`

Align the active display equation at its equals signs.

No parameters.

## `ui.proof_fold`

Collapse or expand a proof under its heading.

Parameters:

- block (optional): zero-based proof heading block index (defaults to the caret's block)

## `ui.citations`

Open the references and citations library in the active window.

No parameters.

## `ui.writing_options`

Read or change handedness, auto-hide and canvas gestures.

Parameters:

- left_handed, auto_hide, tap_gestures, swipe_recents (optional): true or false

## `ui.toolbar_dock`

Move the floating pencil case to one edge across all window layouts.

Parameters:

- edge: top, bottom, left, right, or floating to reset to automatic placement

## `ui.library_view`

Choose how Tablet Studio shows the notebooks and pages.

Parameters:

- view (optional): studio_grid, classic_tree, or toggle; without it, reports the current view

## `ui.layout_mode`

Report the Tablet Studio interface layout.

Parameters:

- mode (optional): tablet_studio, tablet, or a legacy layout name; all accepted values report Tablet Studio

## `page.annotated_pdf`

Export all printout sheets with ink and typed notes to a new PDF in the notebooks folder.

Parameters:

- path (required): page
- sheets (required): JSON array of printout frames in page points with src, x, y, width, height
- notes (optional): JSON array of text, x, y, width, size and optional png and height
- margin (optional): extra writing space on each side as a percentage of page width, 0 to 100, default 20

## `view.canvas`

Read a page's local view and bookmarks, remember its position, or manage named views.

Parameters:

- path (required): page
- action (optional): get, remember, bookmark, jump or remove
- name (for bookmark, jump and remove): bookmark name
- view (for remember and bookmark): JSON object with zoom, pan_x, pan_y, scroll and fit_width

## `view.workspace`

Resolve a canvas action for a window, or change the recent tabs preference.

Parameters:

- action (required): tabs, focus, split, unsplit, pin, unpin, last_stroke, scratchpad, save_scratchpad or discard_scratchpad
- enabled (for tabs and focus): true or false
- path (for split, pin and last_stroke): page

## `sync.conflicts`

List incoming sync conflict copies in one open notebook.

Parameters:

- path (required): the root folder of an open notebook

## `sync.conflict.preview`

Preview current and incoming conflict content without changing files.

Parameters:

- path (required): the root folder of an open notebook
- digest (required): the exact conflict identifier from sync.conflicts

## `sync.conflict.recover`

Recover an incoming conflict as a new independent page (changes the tree).

Parameters:

- path (required): the root folder of an open notebook
- digest (required): the exact conflict identifier from sync.conflicts
- title (required): a title of 1 to 200 characters for the new page; originals and conflict copies are preserved

## `sync.status`

Show the active cloud sync provider, settings and last sync summary.

No parameters.

## `sync.configure`

Configure Google Drive file sync or Infomaniak kDrive sync (changes the tree).

Parameters:

- provider (optional): google_drive, kdrive or off. Selecting off keeps the files on both sides
- sync_file (Google Drive): absolute path to a Nocturne sync document or the system file picker reference
- endpoint (optional): kDrive API base URL (default https://api.infomaniak.com)
- drive_id (optional): numeric kDrive ID, or auto to detect automatically
- remote_path (optional): folder path inside kDrive (default The Oracle/Nocturne)
- auto_sync (optional): true or false
- markdown_default (optional): true or false; when true, sets global default_format to cmgfm
- propagate_deletes (optional): true or false; default false
- token (optional): Personal API Token with drive scope, stored only in the secret store
- clear_token (optional): true to remove the stored token
- convert_notebooks_to_markdown (optional): true to set _node.toml format = cmgfm on existing user notebooks

## `sync.now`

Run a two-way sync for the notebooks folder using the active provider (changes the tree).

No parameters.

