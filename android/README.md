# Nocturne for Android

The Android app: the same egui window as the desktop, in an APK for 64-bit ARM phones and
tablets with Android 8 (API 26) or later.

## How it is put together

- **No Java code.** The APK's activity is Android's own `android.app.NativeActivity`
  ([`AndroidManifest.xml`](AndroidManifest.xml)). It loads `libnocturne_android.so`, built from
  this crate, and calls its `android_main` ([`src/activity.rs`](src/activity.rs)).
- **The window** is eframe's native-activity backend drawing with wgpu (Vulkan, or OpenGL ES 3).
  It runs `NocturneApp` from `crates/ui-egui`, unchanged. Narrower than 600 points the window uses
  the phone layout ([`crates/ui-egui/src/compact.rs`](../crates/ui-egui/src/compact.rs)).
- **Storage** ([`src/storage.rs`](src/storage.rs)): settings and logs in the app's internal
  storage; notebooks in `Android/data/io.github.antimajorana.nocturne/files/Nocturne`, which can
  be copied off the device over USB.
- **The Welcome notebook** ([`src/welcome.rs`](src/welcome.rs)): both editions travel in one APK
  asset, are unpacked into internal storage once per version, and the first-use wizard copies the
  chosen edition into the notebooks folder, as on the desktop.
- **Back** closes a dialog, the File screen, the Tags Summary or the page templates, then turns a full-window page back
  into the notebooks list.
- **The soft keyboard** opens while a block of the page has the caret, and for text boxes.
- **Unsafe code:** one attribute. Android finds `android_main` by its unmangled name, and
  `#[unsafe(no_mangle)]` counts as unsafe code. The crate denies unsafe code and allows it on that
  one function ([`Cargo.toml`](Cargo.toml) says why).

What is missing (system document pickers, the system clipboard, folders outside the app's storage, composing
input, the screen reader) is listed under Android in [`docs/gaps.md`](../docs/gaps.md).

## Transfer files

Launch Nocturne once on a device with external app storage. Connect it to a computer
in USB file transfer mode and locate `Android/data/io.github.antimajorana.nocturne/files`.
Some devices restrict access to this folder even over USB.

1. Copy your PDF, image or attachment into `Inbox` directly. Wait for the transfer to finish.
2. In Nocturne, choose the library's document or picture import action. For an existing
   page, close the source pane and choose PDF, picture or file insertion under
   **Notebook tools**.
3. Tap **Refresh** and select the file. The list shows 12 files at a time. PDF and picture
   actions filter by file type. **Attach file** accepts other types, including Office files.
   Office rendering is unavailable on Android. A selected file is copied into the notebook.
   The original remains in `Inbox`. Back closes the chooser without importing anything.
4. To save an image from a note, choose **Save picture as** from the image menu.
   Look in `Exports` beside `Inbox`. Repeated exports use numbered filenames.

Nocturne skips subfolders, hidden files, symbolic links and files over the attachment limit
of 512 MiB. The PDF renderer has its own limits. Inbox and Exports are part of the app's
storage, so copy important files elsewhere before uninstalling. A device without external
app storage can still use internal notebooks. This workflow requires access to the app
folder and does not provide a system document picker or access to other apps' files.

## Build

Set up once with [`SKILLS/nc-devx/scripts/setup.android.sh`](../SKILLS/nc-devx/scripts/setup.android.sh)
(Linux or WSL2), then from the repository root:

```bash
bash android/build.sh   # dist/android/nocturne-<version>-android-arm64.apk
bash android/test.sh    # checks the APK
```

`build.sh` signs with the key in `ANDROID_KEYSTORE` when it is set, and otherwise with a key made
for that build only (see [`docs/releasing.md`](../docs/releasing.md), Android signing).
[`ci-setup.sh`](ci-setup.sh) prepares a GitHub runner; the CI workflow runs clippy for the arm64
target and the Packaging workflow builds, checks and uploads the APK, which the nightly release
publishes.

## Run on a device

```bash
adb install -r dist/android/nocturne-<version>-android-arm64.apk
adb shell am start -n io.github.antimajorana.nocturne/android.app.NativeActivity
adb logcat -s Nocturne
```

More in [`SKILLS/nc-devx/references/android.md`](../SKILLS/nc-devx/references/android.md).
