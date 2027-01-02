# Install and try Nocturne

[Download the latest build](https://github.com/antimajorana/Nocturne/releases/latest) and check its installation notes before opening it. Anyone can download Nocturne. Releases numbered 0.x are public beta builds. There is no Nocturne account or invitation code.

## Choose a download

| Device | Package | Before installing |
|---|---|---|
| iPad or iPhone | iOS arm64 IPA | Use SideStore, AltStore or Sideloadly to sign and install the app. A free Apple ID normally requires refreshing the signature every seven days. |
| Windows x64 | MSI or portable ZIP | Read the signing notice and check the publisher and checksum before opening it. |
| macOS | DMG for Apple Silicon or Intel | Check the architecture, signing notice and checksum. |
| Linux | AppImage, DEB, RPM or archive | Choose x86_64 or aarch64 to match your device. |
| Android | arm64 APK | Check the signing notice for this build. If Android asks you to uninstall a previous build, copy the notebooks off your device first. Uninstalling can delete them. |

Each release includes SHA256SUMS.txt. If a checksum differs, discard the download and try again from the release page. Keep a separate copy of important notebooks before upgrading, changing sync settings or reinstalling.

## First ten minutes

1. Open a sample notebook. Make two sections and a handwritten page with a subpage.
2. Use **… > Move page**. Check both sections and choose **Undo page operation**. Reopen the notebook and check that one copy remains.
3. Tap the save indicator beside **…**. Check that the page is saved locally. Create a backup and export a ZIP to a separate location. On smaller screens, use **… > Notebook Safety > Backups and recovery**.
4. Try [writing, reading and study tools](ipad.md). With a sample PDF, compare an annotated export against the original.
5. If you use [Google Drive](google-drive.md), start with a test notebook and a separate sync file. Finish syncing one device before editing on another. Google Drive shares edits and moves. Deletions stay local. Drive keeps its copy, and a shared edit can bring it back after permanent deletion. Keep independent backups.

## Help, updates and compatibility

Open the library menu and choose **Help & feedback**, or press **F1** on the canvas.
You can try a stroke and undo it in the guide without writing to a page. The same practice
area is available at the end of first-time setup.

Open **Settings > Updates** or **Help & feedback > Updates**. On desktop and iPad,
**Notify me of updates once a day** checks GitHub while the app runs. Tap a notice
to review the release. You can also use **Check for updates** at any time. The
request sends no notebook data.

- **Installed desktop apps** can also **Download updates automatically**. This turns
  on daily checks. Turning notifications off disables future downloads too. Tap
  **Install update** when you are ready to close Nocturne. Without automatic
  downloads, choose **Download and install**. Either action saves your work,
  checks open notebooks and verifies the release again. Linux DEB and RPM packages
  open in your system installer. If the download stops, choose **Check for updates**
  again. Nocturne discards interrupted transfers on retry and verifies any cached
  package before using it. A damaged cache requires a fresh download. If Nocturne
  does not reopen after installation, launch it manually and check the version.
  If necessary, reinstall from the release page after backing up your notebooks.
- **iPad and iPhone** can open the Nocturne update source in **SideStore** or
  **AltStore**. Choose the installer you already use. If it does not open, tap
  **Copy link** and add it under **Sources** in your installer. Finish the update
  there using the same account and app identity to keep your local data. App
  updates and refreshing a personal signature are separate operations.
- **Other builds** use the current release on GitHub. Back up your notebooks
  outside the app before replacing it or changing installers.

**Check notebooks** runs a read-only scan of open notebooks, including those outside
the default folder. It flags missing or ambiguous page files, unsupported metadata
and unreadable text. A clean scan cannot guarantee compatibility with future file
formats, so keep a separate backup.

## Limits and feedback

Pencil hover, squeeze, touch gestures and screen readers depend on the device and operating system. Android has limitations with external files, system clipboard and accessibility. The browser demo can lose its data when the tab closes. Read the [known gaps](../gaps.md) before relying on a device for important notes.

Use **Help & feedback > Feedback** to write a report. You can opt in to remembering the app
version on a Rust panic and erase that record later. Some failures, including the operating
system closing an app, leave no record. The preview includes your message, the app version,
operating system and processor architecture. It excludes logs and notebook contents. Copy
the preview, open the public GitHub form, then paste only what you want to share.

[Send feedback](https://github.com/antimajorana/Nocturne/issues/new?template=beta.yml) with the version, device, steps and expected result. The issue tracker is public. Reproduce the problem with sample content and remove personal information. If a page seems missing, pause sync and keep both copies. Check **Deleted pages**, **Page versions** and [Backups and recovery](recovery.md) before changing files.
