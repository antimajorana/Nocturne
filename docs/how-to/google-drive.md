# Sync notebooks with Google Drive

Use one dedicated Nocturne sync document for a library. Nocturne saves your changes on the device first. Files on iPad and Google Drive for desktop handle the connection to Google. Nocturne never needs a Google password or permission to browse your whole Drive account.

## Start with the device that has your notes

1. On iPad, sign in to the Google Drive app. In **Files**, tap **Browse**, open the menu, choose **Edit**, then enable **Drive**. On a computer, make sure your Drive folder is available and syncing.
2. Open a page in Nocturne. Tap **… > Cloud Sync > Google Drive**.
3. Choose **Create sync file** and save a new ZIP document in a private folder on Drive, outside your notebooks folder. Use a new name. Replacing an existing document in Files can erase its contents.
4. On iPad, tap **Open sync file** and choose the file you just saved in Drive. This grants access for future syncs. On a computer, the new file is already selected.
5. Wait for the file check, then choose **Sync Now**. Wait for Nocturne to finish and for Google Drive to upload the file.

On each other device, select **Open sync file**, choose the **same ZIP document**, then choose **Sync Now**. The first sync combines notebook files from both devices. Keep a separate backup before combining libraries.

Choose **Sync automatically** to sync on launch, when you return to Nocturne and after edits while the app is running. If you return during the 30-second cooldown, Nocturne schedules a check for the end of that interval. Keep the app in the foreground for the check. Wait for Drive to finish uploading before switching devices.

With a sync file connected, **Saved locally. Sync pending.** means the device has edits to send or a transfer to finish. This reminder survives reopening Nocturne. Choose **Sync Now** when you are online. Changes made during a transfer may need another sync.

### If a transfer stops

Keep the same sync file connected. Reopen Nocturne and choose **Sync Now**.
The pending reminder covers download-only transfers too. Nocturne checks the
staged files before moving pages and verifies each file's size and checksum as
it installs it. A failed transfer can leave completed files or moves in place.
Retrying uses the last completed sync history and reuses matching conflict copies.

If the save indicator offers **Review sync conflicts**, you can inspect the copies
already on this device before retrying. To see the text or editable ink from
before a synced replacement, open the page and choose **… > Page versions**.
For previous attachments, [inspect a local notebook backup](recovery.md#recover-one-page-or-file).

## Open an existing PDF or picture

Use the PDF, image or attachment action in **Notebook tools**. In the file chooser, browse to Drive and select your file. Nocturne imports a copy into the notebook. The original on Drive stays unchanged. Export the annotated PDF separately if you want to share a copy.

## Move or delete a page

Update both devices and sync the original page first. Tap **… > Move page**, choose a section and tap **Move**. Nocturne uses the page ID to keep the ink, attachments and subpages together. **Copy** creates a separate page. If an earlier build left two copies, review both before removing either one.

A page at the top level of a notebook can move into a section or to another notebook and back. This includes pages created by **Recover page** and **Recover file**.

Use **Undo page operation** in the move confirmation to put the page back. When the original folder is occupied, Nocturne asks before restoring the page beside it. Sync again to publish the return move.

Deletions stay local. While a previously synced page, section or notebook is in **Trash**, the unchanged copy in Drive stays out of this device's library. Other devices can still use it. If someone edits or moves the shared item, restore it from **Trash** before syncing again.

**Delete permanently** removes the local copy. With the same Drive document connected, Nocturne remembers a previously synced item it can identify and skips its unchanged copy on this device. This includes the files inside the folder. The Drive document keeps the data. Use a private folder and keep independent backups.

A shared item can reappear when someone edits it, adds an attachment, or moves it. Sync also checks for new data when you restore a local backup, change sync documents, or reset the device's sync history. Items deleted before a first sync, items with ambiguous identities and files removed outside Nocturne can return. If a sync is running, wait until it finishes before choosing **Delete permanently**.

## Resolve a sync problem

- **A notebook changed in Trash.** Open **Trash > Deleted notebooks**, restore the notebook, then choose **Sync Now**. Review any conflicts before deciding what to keep.
- **A deleted page changed or moved on another device.** Sync pauses and names the item to restore. Open **Trash** in the sidebar, find the item under its original notebook, tap **Restore**, then choose **Sync Now**. Restore a missing parent first.
- **A different folder occupies a section or notebook location.** This can happen when two devices independently create notebooks with the same folder name or one device uses a page name for a section. Move the new local folder to another unused location before syncing again. This keeps the shared files separate from the local notebook or section.
- **Different pages use the same folder.** Sync pauses before their ink or attachments can mix. This includes a previously identified page whose local copy has lost its ID. Move the local page to a different section, then choose **Sync Now**. If the other page is in **Deleted pages**, restore it when you want it back.
- **The same page moved to two places.** Sync lists both locations and each device keeps its version of the page. Move the local page to the notebook location listed for Drive, then choose **Sync Now**. For overlapping moves on one device, undo them, then move and sync each page separately.
- **An item blocks a download.** Move the item away from the path named in the error, then choose **Sync Now**. A page may already be in its new folder when you retry. Sync can reuse the incoming conflict copy it saved before an interruption.
- **The same file changed on both devices.** Nocturne keeps the local version and writes a sibling file with `.conflict-` in the name. The save indicator flags new conflicts until you review them, even after restarting Nocturne. Tap it to open the affected notebook, or use **Cloud Sync > Review sync conflicts** to [compare or recover the other version](recovery.md).
- **A download changed or was interrupted.** Check free space and access to the sync file. Choose **Sync Now** to download a fresh copy.
- **The local sync history is damaged or incomplete.** Preserve both your local notebooks and the shared document. Restore a known good copy of the device's sync history if available. Otherwise, make a separate backup on each device, compare the libraries and create a fresh sync document from the device with the notes you want to keep. Connecting a new document starts a first sync.
- **Drive changed during sync.** Wait for Drive to finish uploading, then try **Sync Now** again. Nocturne can see another device's changes only after Drive delivers them. Avoid editing or renaming the sync document during sync.
- **The sync file was replaced, looks older or has a different history.** Nocturne stops before merging. It remembers the previous 768 versions by their checksums. If a device falls further behind or the histories diverge, keep copies of both libraries and create a fresh sync file on the device with the newest notes.

## What to expect

- The sync document contains the local library, including pages, drawings and attachments. It is an ordinary, unencrypted ZIP with a Nocturne identifier. Anyone with access to it can read the notes. Keep the Drive folder private.
- The limit is 100,000 files and 2 GiB for both the ZIP and its unpacked contents. Allow room for staging and a replacement ZIP. Each sync can transfer the entire document.
- **Disconnect Drive** stops sync on this device. Both your local notebooks and the Drive document stay in place. Saving settings for another provider switches the active connection.
- This workflow requires a writable file provider. On Android and in the web build, the native Drive document picker is unavailable.
