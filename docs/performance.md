# Large notebooks and handwriting

## Reproduce the checks

Run each fixture in its own process from the repository root. The tests use
temporary files, create their own notebooks and previews, and clean them up
when they finish. The tests assert behaviour and print timings without a
machine-specific pass threshold.

```sh
cargo test -p nocturne-ui-egui --test performance -- --exact large_notebook_and_dense_ink --nocapture --test-threads=1
cargo test -p nocturne-ui-egui --test performance -- --exact printout_previews --nocapture --test-threads=1
```

The first fixture creates a section with 2,000 HTML pages, saves 400
favourites plus one overlapping older path entry, and reopens the notebook.
It checks the order, then measures listing favourites and painting the top
of the section at 1,180 × 820 logical points. The grid time includes finding
favourites. The fixture also writes an editable SVG with 8,000 strokes and
64,000 samples, reloads it and passes successively longer prefixes of its
stroke bounds to the minimap. An outlying stroke keeps the map scale stable
while the other strokes accumulate. Each timed operation has 10 warmups and
80 samples. The frame measurements include egui layout and shape generation.
They exclude fixture creation, SVG loading, GPU rendering, stylus input and
display latency.

The second fixture opens 320 distinct Markdown pages with PNG printouts of
200 × 240 pixels through the thumbnail cache. On Linux, both fixtures report
the process high-water mark from `/proc/self/status`, including setup and
the test harness. Run them separately because this counter never decreases
within the process.

## Larger fixtures

Set `NOCTURNE_STRESS=1` for a 10,000-page section, 400 favourites and
100,000 editable strokes across five pages. Each page reloads separately.
The timed minimap runs on the last page at the 20,000-stroke storage limit.
The thumbnail check opens 1,000 PNG previews and verifies the cache holds
128. A separate PDF test generates 1,000 sheets, selects the second occurrence
of a word on both end sheets and exports in reverse order. It checks annotation
placement on rotated raster and vector sheets and compares the source bytes.

```sh
NOCTURNE_STRESS=1 cargo test -p nocturne-ui-egui --test performance -- --nocapture --test-threads=1
NOCTURNE_STRESS=1 cargo test --workspace --exclude nocturne-ui-egui --lib -- reordered_long_pdf_places_the_selected_occurrence
```

## Host results

These local measurements used an x86-64 Linux worker with an AMD EPYC
9V74 CPU, a four-core CPU quota and rustc 1.99.1. The workspace test profile
uses optimisation level 1 for the app and 2 for dependencies. The same
fixtures ran against an earlier local build and the updated build after
the full test run, with no overlapping builds. Each fixture ran in its own
process three times per build. The order was previous then updated, updated
then previous, and previous then updated. The table shows the median of
the three medians and the median of the three 95th percentiles.

| Timed operation | Previous median | Updated median | Previous p95 | Updated p95 |
| --- | ---: | ---: | ---: | ---: |
| Resolve 400 favourites | 6.141 ms | 0.353 ms | 9.863 ms | 1.466 ms |
| Paint the 2,000-page grid | 7.269 ms | 1.037 ms | 11.439 ms | 2.697 ms |
| Add a stroke to the dense minimap | 0.482 ms | 0.095 ms | 0.990 ms | 0.547 ms |

| Memory measurement | Previous | Updated |
| --- | ---: | ---: |
| Notebook and ink test, median peak RSS | 24.7 MiB | 24.7 MiB |
| Printout test, median peak RSS | 70.2 MiB | 34.7 MiB |
| Printout previews retained after opening 320 pages | 320 | 128 |

The grid's per-run medians ranged from 6.095 to 7.857 ms before and 0.646
to 1.527 ms after. Building the 320 printout previews took a median of
874 ms before and 770 ms after, with overlapping ranges. Under concurrent
build load, an earlier comparison saw worse minimap tail latency after
the change (0.694 to 1.038 ms at p95). Timing is sensitive to host load.
These measurements do not predict frame rates or battery use on an iPad.

## What changed

- Resolving favourites indexes IDs and older saved paths once per listing.
  If both match a page, the first saved position wins. The grid borrows
  labels from the tree and checks the resolved set of favourite paths for
  visible stars. Split view borrows the same page list until selection.
- The minimap compares the previous bounds with the current prefix, then
  groups only newly appended marks when the scale is unchanged. An edit,
  erase, shorter drawing or scale change rebuilds the groups. Comparing
  bounds and computing the content extent still scale with stroke count.
- The preview cache keeps the 128 most recently used pages, expanding when
  necessary to fit an unusually tall viewport. Evicted previews rebuild on
  demand. Reducing the number of retained previews can increase disk reads
  when revisiting pages after a long scroll.

## Dense ink editing

The canvas uses cached bounds in chunks of 64 strokes to narrow picking and
erasing to nearby ink. When a stroke moves or stretches, only the affected
chunks need new stroke bounds. Moving existing strokes also invalidates
the minimap overview. An eraser cut remaps stroke indices while retaining
the original meshes for untouched strokes. A cut still has to walk the list
to preserve drawing order and update the index. The test
`dense_erase_and_drag_reuse_geometry_and_keep_pick_bounds_current` checks
mesh sharing, picking, bounds and undo on 2,048 strokes. The timing table
above predates these editing changes.

## Repeat on a physical iPad

Use a private test library and the same release profile for both builds.
Record the iPad and Pencil models, iPadOS version, refresh rate, brightness,
battery level, power settings, temperature, window size and build revision.
Keep the same device, notebook, zoom, pen, mode and brightness for both
builds. Let the device cool between runs. Alternate builds over three rounds.

1. In Instruments, attach **Allocations** and **VM Tracker** to Nocturne.
   Open a large library, scroll through printout previews, open a page
   with several thousand strokes, write, then return to the library.
   Record the peak physical footprint and the footprint after 60 seconds
   idle. Repeat the same loop twice to check whether memory levels off.
2. Use **Animation Hitches** during scrolling, paging and drawing. Record
   the number of hitches per minute alongside the display refresh rate.
   Repeat with the minimap folded and expanded.
3. For Pencil latency, film the tip and screen together with an external
   high-speed camera. Count the frames from tip contact to the first
   visible mark at least 30 times, including after an idle period. Multiply
   each count by 1,000 and divide by the camera frame rate to obtain
   milliseconds. Report the median, 95th percentile and camera resolution
   in milliseconds per frame. A screen recording cannot capture tip contact.
4. For energy, disconnect charging and run the same ten-minute writing
   and scrolling sequence, followed by five minutes idle. Record the
   energy instrument and battery-level change for both intervals, starting
   at similar charge levels. Repeat with **Save battery** enabled. Keep
   sync disabled for this comparison, then measure a separate sync run.
   Short battery readings can be coarsely rounded.
5. Check the [iPad input and accessibility scenarios](../ios/README.md)
   with the software keyboard, a hardware keyboard and Apple Pencil. Open
   the same wide note in Split View before repeating selection and drawing.

### Drive and recovery on two devices

Use an empty Drive folder with a new test ZIP and separate test libraries.
Wait for the Files provider to finish each transfer. Record the local file
and provider completion times separately.

- Create a page with ink and an attachment on device A. Sync, open on B,
  move it across notebooks and sync back. Verify one page with both items
  after closing and reopening each app.
- Return to A within 30 seconds of the previous sync. Keep it foregrounded
  through the cooldown. Confirm that the pending check happens once.
- Delete the page on A. Edit it on B, sync and return to A. Verify that
  Nocturne asks to restore the page, then follow the
  [recovery steps](how-to/google-drive.md#resolve-a-sync-problem).
- Make different offline edits on both devices. Sync in turn. Compare the
  conflict copy, recover it, and confirm the two versions by reopening them.
  Repeat with the connection interrupted during a transfer. Verify that
  the original files remain readable before retrying.
