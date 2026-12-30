# Control protocol

Last reviewed: 2026-10-17.

A running Nocturne window can be driven by scripts and tools over a loopback port. This is
how the UI tests, the headless screenshot runner and any later automation talk to the app. It
follows the control channel of the other Craft apps, so the same tools can drive them.

## Starting it

```bash
nocturne --control 0
```

`0` picks a free port. A console launch prints the listening port and the path to the key file.
Read the key from that file. The channel is off unless you set `--control` or `NOCTURNE_CONTROL_PORT`.

## Security

- The listener binds `127.0.0.1` only.
- Every connection must present the window's key. The key is 256 random bits (64 hex
  characters), written to `control-key.local-PORT` next to the settings file, and removed when
  the window closes. On Unix the file is mode 0600. On Windows it relies on the user folder's
  permissions (assumed, not verified here).
- Keys are compared without early exit.
- A line is at most 1 MiB. A connection idle for 30 seconds is dropped. Junk, a wrong key or an
  over-long line gets one error reply and the connection closes.
- The window answers within 30 seconds or the caller gets an error.

## Wire format

JSON lines over TCP: one request object per line, one reply line per request.

```json
{"id": 1, "key": "<key>", "method": "ui.inspect", "params": {}}
```

The key is needed on the first request of a connection (or on a `method: "auth"` request, which
returns `{}`); later requests on the same connection may leave it out. Replies:

```json
{"id": 1, "ok": true, "result": {}}
{"id": 1, "ok": false, "error": "unknown method 'x'"}
```

## Methods

| Method | Params | Result |
|---|---|---|
| `auth` | none | `{}` |
| `engine.commands` | none | every command: `id`, `label`, `params`, `changesTree` |
| `engine.execute` | `command`, `params` (object) | the command output, with UI actions applied by the window. `ui.recovery`, `ui.research` and `ui.citations` open the corresponding panel. |
| `ui.inspect` | none | visible tree rows, open page, canvas `viewOffset` in screen points, `scrollY`, `effectiveScrollY` (`scrollY - viewOffset[1]`), `contentHeight`, `viewHeight`, `horizontalBar` and `horizontalThumb` (the page's sideways scroll bar and its thumb as `[left, top, right, bottom]` in screen points, or null when the page fits the view) (the caret: its block, text, `at` and `anchor` in characters; `containers`: the boxes the blocks are arranged in; `across`: a selection dragged across more than one block, as the block and byte at each end, or null; `selectedContainer`: the index of the box that is selected, or null; `nav` (`back` and `forward` counts and the `current` page), `quickAccess` (which of Back, Forward, Undo and Redo are shown, `below`, `hidden`); `windowFrame` (`own` when the band across the top is the title bar, `system` when the system draws it); and `history`: how many steps of undo the page is keeping, where in them it is, and whether undo and redo have anywhere to go), theme, window size, `pageDiagrams` (the same counts for the Mermaid diagrams of the page as it is drawn, `found`, `drawn`, `drawing`, `failed`), `panes` (whether the side panel is split into organisers and pages, and whether the organisers column is showing), `tagsSummary` (while Home > Find Tags is open: its `scope`, `page`, `section`, `notebook` or `all`, whether it shows only `unchecked` To Do items, and the `lines` it lists, each with its `tag`, `text`, `done` (for a To Do), `page` and `section`; null while it is closed), `paper` (the rule lines behind the pages, by id) and `pen` (see below) |
| `ui.open` | `path` (relative to the notebooks folder) | the same as `ui.inspect`, or an error |
| `ui.expandAll`, `ui.collapseAll` | none | `{}` |
| `ui.back`, `ui.forward` | none | `{}`; the page before or after in the pages opened, skipping any that are gone |
| `ui.undo`, `ui.redo` | none | `{}`; the page's words and boxes, or the last stroke if the pen came last |
| `ui.theme` | `mode` (`light`, `dark`, `system`), `accent` | `{theme, modePref}` |
| `ui.click` | `x`, `y`, `button`, `count`, `alt`, `ctrl`, `shift` | `{}` (events are queued one per frame) |
| `ui.move`, `ui.press`, `ui.release` | `x`, `y`, `button` | `{}` |
| `ui.key` | `key` (an egui key name), modifiers, `raw` (optional bool) | `{}` (`Ctrl+C` / `Ctrl+X` and `Copy` / `Cut` are delivered as egui `Copy` / `Cut` events, as the native window does, unless `raw: true`) |
| `ui.text` | `text` | `{}` (typed into the focused widget) |
| `ui.paste` | `text` | `{}` (pasted, so a tab-separated table becomes a table) |
| `ui.scroll` | `y` (required), `x`, `shift` | `{}` (scrolls the canvas; negative `y` moves down it, and `shift: true` maps vertical wheel movement to horizontal canvas movement) |
| `ui.resize` | `width`, `height` | `{}` |
| `ui.screenshot` | `path` (optional, confined to the notebooks folder) | the PNG saved to `path` inside the notebooks folder, or returned as base64 |
| `app.quit` | none | `{}` (saves first) |

Coordinates are in points, not pixels. Middle-button drag pans the canvas in both directions.
Ordinary wheel movement scrolls vertically; Shift+wheel scrolls horizontally and stops at the ends
of the content. When the page's content reaches past the sides of the view, a scroll bar along the
bottom of the page moves the canvas sideways too; it stops at the ends of the content.
`engine.execute` saves the open page before it runs and reloads it afterwards if the command changed
its file (or refreshes attachments for `page.attach` / `page.detach`), so a command sees what the
user sees and the open editor never overwrites disk changes. Paths in replies from the headless
runner are redacted.

### Reading, handwriting and PDF commands

Use `engine.execute` with the command IDs below. [The command list](commands.md) documents the parameters.

- `ui.writing_options` returns the four device preferences for handedness, hiding tools, history taps and edge swipes. Send only the booleans to change.
- `page.pdf_text` returns an array of the original PDF sheets linked to a notebook page. Each entry contains `src`, `number`, `headings`, `text`, a revision `key` and `highlights`. Pass the current key and a half-open range of Unicode character indices to `page.pdf_highlight`. The reader stores the ranges on this device.
- `page.index_ink` associates confirmed words with saved strokes. `search.query` also searches confirmed captions, equations and text in linked PDFs. Searching never starts recognition.
- `page.annotated_pdf` requires the full set of printout frames in reading order. Frame and note positions are in page points. The optional `png` for a typed note is a hexadecimal grayscale PNG with black text on white, accompanied by the rendered `height`. Supply this for Unicode text. The export path identifies a new file in the notebooks folder.

### What `pen` reports

`{"seen": false, "pressure": 1.0, "hardest": 0.0, "readings": 0}` until a device reports a
pressure to this window; after that, `seen` is true and the three numbers are the pressure
now, the hardest press so far and how many readings have arrived. A mouse always reads 1.0
with `seen` false.

Nothing draws with this yet. It is here so the question "does a pen reach Nocturne on this
machine" can be answered without a person in front of the window. On Windows the pressure is
real: measured on 2026-10-18 at a hardest press of 0.930 over 1223 readings (winit reads
`WM_POINTER`). On macOS, Linux and Wayland winit drops the tablet fields, so a pen there
reports nothing. Tilt and the eraser end are not available on any platform.
`crates\ui-egui\src\stylus.rs` has the detail, and
`cargo run -p nocturne --example pen_check` opens a sheet to scribble on.

## Headless use

`ui_shot` runs the same methods against a window drawn off screen, so no real window opens:

```bash
cargo run -p nocturne-ui-egui --example ui_shot -- script.jsonl
```

A script is JSON lines. Control requests are sent as they are. Extra lines: `{"shot": "/abs/out.png"}`,
`{"steps": n}`, `{"wait": ms}`, and options (`width`, `height`, `scale`, `empty`, `theme`,
`notebook`) before the first other line. `notebook` names a notebook folder to copy into the
window's temporary notebooks folder, for example `docs/demo/DemoNotebook`; the original is not
touched. The README pictures are made this way: `scripts/readme-screens.jsonl` and
`cargo xtask screenshots`.

## Tests

`control.rs` tests the transport with a stand-in window: key required, key file lifetime, junk,
over-long line, busy port. `tests/ui.rs` drives the real window in process and over a real TCP
connection.
