# Back up and recover notes

On the canvas, tap the save indicator beside **…**. In the library or on narrow
screens, choose **… > Notebook Safety > Backups and recovery**. The top of the panel shows the open page's local save status.
If a save fails, keep Nocturne open, check free space and folder access, then
tap **Save**. Check the notebook name before making a backup.

## Restore a deleted notebook

Open **Trash** in the library sidebar or choose **File > Open > Trash**. Find the
notebook under **Deleted notebooks** and tap **Restore**. Your attachments, page
history, local backups and deleted pages return together. If another folder now
occupies the original location, move it somewhere safe before trying again.

Trash belongs to the current library on this device. Removing a notebook opened
from elsewhere from the recent list leaves its files in place. If automatic sync
is active, wait for the transfer to finish and review outstanding conflicts before
moving a notebook to Trash. A shared copy of the notebook may still exist in Drive.

## Recover a page

- For an accidental deletion, open **Trash** in the library or **… > Deleted pages** on the canvas. Find the page under its
  original notebook and tap **Restore**. Restore a missing parent first.
- For an earlier edit, open the page and choose **… > Page versions**. Tap
  **Preview** to check the time, text and handwriting. Tap **Back** to compare
  another version. **Restore** saves the current version first.
- A new version includes editable handwriting, even when the saved page has no
  strokes. Restoring that version can clear newer ink. Versions from older builds
  restore the text alone. Attachments and other assets stay as they are. For a
  previous attachment, [inspect a notebook backup](#recover-one-page-or-file).

Page history usually saves a checkpoint before a change at most once every five
minutes. Erasing ink, restoring a version or replacing text or editable ink during
sync can add a checkpoint sooner.
Each page keeps up to 50 versions within a 128 MiB budget.

## Make a notebook backup

In **Backups**, tap **Back up now**. Wait for the verification message. You can
close the panel and keep using the app while it works. If Nocturne detects a change
during the backup, let the edits finish saving and retry.

To opt in for this notebook, enable **Back up daily while open**. Nocturne checks
the active notebook while idle, once per UTC day, and keeps its seven most recent
automatic backups. Manual backups stay until you remove them or permanently delete the notebook.
A damaged archive stays available for inspection outside the app. It does not
count toward the seven. If you delete today's automatic backup or **Refresh**
reveals damage, Nocturne checks again when you close the dialog and leave this
notebook open and idle. Switch off daily backups first if you want to stop them.

**Restore as a copy** creates a separate notebook in the same parent folder.
The copy has new IDs. Internal links carrying an ID follow the restored pages.
Check older path-only links before deleting anything.

**Keep a separate copy.** Local backups live inside the notebook. Permanently
deleting the notebook from Trash removes them too. Choose **Export ZIP** and pick a new filename on
desktop. On iPad the file is saved under **Files > On My iPad > Nocturne > Backups**.
Move it somewhere private on a different device or in Drive. Anyone with the ZIP
can read your notes. Android supports local backups and restore. Export to a chosen
destination is available on desktop and iPad.

The ZIP holds pages, editable ink and attachments for one notebook. It omits
hidden folders, history, deleted pages, settings and the device's reference library.
The total uncompressed file limit is 2 GiB and the entry limit is 100,000.
To use an exported copy independently, extract the ZIP into a new folder and
open the folder as a notebook. Keep that folder outside the original synced
library because the raw files retain the original IDs. Use **Restore as a copy**
for a second notebook alongside the first one.

## Recover one page or file

1. Under **Backups**, check the notebook and date, then tap **Inspect backup**.
   Nocturne checks every file against the snapshot's recorded size and SHA-256
   checksum. A damaged snapshot cannot be restored. Choose another date if
   verification fails.
2. Search by page title, filename or folder. **Attachments only** filters to
   the contents of the pages' `assets` folders. Use **Next** and **Previous**
   for more results.
3. Choose **Recover page** for a page with its own ink and attachments. Subpages
   are separate choices. Choose **Recover file** for a single file as a linked
   attachment, up to 512 MiB. For larger files, restore the whole notebook.
4. Tap **Open** to see the new page. It appears at the top level of the selected
   notebook with a fresh ID. You can move it to any section afterwards. Existing
   pages and files stay in place, and the recovered page participates in sync.

For a previous attachment, choose a backup from before the file changed. Page
versions alone do not preserve older attachment bytes. Inspection verifies the
archive's contents against its own index. Only use backups you trust.

## Review a sync conflict

1. Open **Cloud Sync > Review sync conflicts**, or select **Conflicts** in
   **Backups and recovery**. Choose the notebook.
2. Tap **Compare** to inspect the current file and the conflict copy. Text previews
   are limited. Some attachments show file details instead.
3. For a recoverable page, drawing or attachment, choose **Save copy as a new page**.
   The new page has its own identity and contains the selected revision with the
   page's other files. Subpages remain with the original.
4. **Mark reviewed** hides a copy from this device's review list. Both files stay
   on disk. **Show reviewed** brings the entry back. If the file changes, it needs
   review again.

Use **Notebook check** for a read-only report on duplicate IDs, missing metadata,
ambiguous page files, and naming or path problems. Review flagged files before
making changes. The check does not repair notes or validate every attachment.

## If a move between drives is interrupted

Pause sync and make separate copies of both notebooks, including hidden files.
Check both locations for the page and its attachments. If it is missing from
both locations, show hidden files in the original section. A folder named
`.nocturne-move-…-source` holds the original folder under its own name. With
Nocturne closed, move that inner folder back into the original section only if
its name is still free. Reopen the notebook and check the page, subpages, ink
and attachments before resuming sync. Keep any matching `.nocturne-move-…-copy`
folder separate until verification is complete. If both notebooks already show
the page, keep both backups and compare the copies before making more changes.
