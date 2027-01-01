# Sync notebooks with Google Drive

Use one dedicated Nocturne sync document for a library. Nocturne saves your changes on the device first. Files on iPad and Google Drive for desktop handle the connection to Google. Nocturne never needs a Google password or permission to browse your whole Drive account.

## Start with the device that has your notes

1. On iPad, sign in to the Google Drive app. In **Files**, tap **Browse**, open the menu, choose **Edit**, then enable **Drive**. On a computer, make sure your Drive folder is available and syncing.
2. Open a page in Nocturne. Tap **… > Cloud Sync > Google Drive**.
3. Choose **Create sync file** and save a new ZIP document in a private folder on Drive, outside your notebooks folder. Use a new name. Replacing an existing document in Files can erase its contents.
4. On iPad, tap **Open sync file** and choose the file you just saved in Drive. This grants access for future syncs. On a computer, the new file is already selected.
5. Wait for the file check, then choose **Sync Now**. Wait for Nocturne to finish and for Google Drive to upload the file.

On each other device, select **Open sync file**, choose the **same ZIP document**, then choose **Sync Now**. The first sync combines notebook files from both devices. Keep a separate backup before combining libraries. Choose **Sync automatically** to sync on launch, on return to Nocturne and after edits while the app is running.

## Open an existing PDF or picture

Use the PDF, image or attachment action in **Notebook tools**. In the file chooser, browse to Drive and select your file. Nocturne imports a copy into the notebook. The original on Drive stays unchanged. Export the annotated PDF separately if you want to share a copy.

## What to expect

- The sync document contains the local library, including pages, drawings and attachments. It is an ordinary, unencrypted ZIP with a Nocturne identifier. Anyone with access to it can read the notes. Keep the Drive folder private.
- Allow Drive to finish uploading before starting work on a different device. File providers can have delayed updates. Avoid simultaneous editing or renaming the sync document. Nocturne checks the local provider copy. It cannot see another device's upload until Drive delivers it. If the file changes during sync, wait for Drive, then try **Sync Now** again.
- If the document was replaced, looks older, or has a different history, Nocturne stops before merging. It remembers the previous 768 versions by their checksums. If a device falls further behind or the histories diverge, keep copies of both libraries and create a fresh sync file on the device with the newest notes.
- To move a page, tap **… > Move page**, choose a section and tap **Move**. Once both devices have synced the original page, Drive sync follows its ID to the new location, including ink, attachments and subpages. **Copy** creates a separate page. Update both devices before moving pages. If an earlier build left two copies, review both before removing either one. Use **Undo page operation** in the move confirmation to put the page back. When the original folder is occupied, Nocturne asks before restoring the page beside it. Sync again to publish the return move.
- If two devices moved the same page to different folders, sync lists both locations and each device keeps its version of the page. On the device showing the error, move the page to the notebook location listed for Drive, then choose **Sync Now**. If sync reports overlapping moves on one device, undo them, then move and sync each page separately.
- If a folder or another item blocks a download, move the item away from the path named in the error, then choose **Sync Now**. A page may already be in its new folder when you retry. Sync can reuse the incoming conflict copy it already saved before an interruption.
- If the same file changed on both devices, Nocturne keeps the local version and writes a sibling file with `.conflict-` in the name. Open **Cloud Sync > Review sync conflicts** to [compare or recover the other version](recovery.md). Deletions stay local. While an entry is in Deleted pages, an unchanged copy already known to this device stays out of the notebook. An edit on the other device brings the page back, including its files. If you permanently delete the local entry, the shared copy can return at the next sync. Other missing files are restored from the other device.
- The limit is 100,000 files and 2 GiB for both the ZIP and its unpacked contents. Allow room for staging and a replacement ZIP. Each sync can transfer the entire document.
- **Disconnect Drive** stops sync on this device. Both your local notebooks and the Drive document stay in place. Saving settings for another provider switches the active connection.
- This workflow requires a writable file provider. On Android and in the web build, the native Drive document picker is unavailable.
