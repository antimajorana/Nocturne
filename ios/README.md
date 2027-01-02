# Nocturne for iPadOS / iOS

Native `egui` + `wgpu` Metal build of Nocturne packaged as a universal iPhone/iPad IPA
(`io.github.antimajorana.nocturne`, iPadOS / iOS 15.0+).

## Bundle highlights

- **Native iPad Air 4th gen resolution (`2360x1640`)**: [`Info.plist.in`](Info.plist.in) sets
  `UILaunchScreen` (`<dict/>`) so iPadOS runs at native screen geometry rather than legacy
  320x480 letterboxed compatibility mode.
- **iPadOS multitasking and indirect input**: `UIRequiresFullScreen` is `false` (Split View,
  Slide Over, and Stage Manager), all four orientations are enabled, and
  `UIApplicationSupportsIndirectInputEvents` enables trackpad and mouse support alongside touch and
  Apple Pencil.
- **Touch ergonomics and native UIKit bridges**: finger-only `UIPanGestureRecognizer` and
  `UIPinchGestureRecognizer` (`15%` to `250%` zoom, [`src/gestures.rs`](src/gestures.rs),
  [`touch_ux.rs`](../crates/ui-egui/src/touch_ux.rs)), Tablet Studio top bar + Apple Pencil tool
  pill + collapsible infinite-canvas minimap, Apple Pencil direct draw &
  `UIPencilInteraction` double-tap/squeeze eraser toggle ([`src/pencil.rs`](src/pencil.rs)),
  native `UITextInput`/Scribble responder ([`src/text_input.rs`](src/text_input.rs)),
  `UIEditMenuInteraction` Copy/Paste menu ([`src/edit_menu.rs`](src/edit_menu.rs)), docked
  above-keyboard formatting bar & frame avoidance ([`KeyboardObserver`](src/keyboard.rs)),
  built-in Infomaniak kDrive sync (`NSURLSession` + Keychain token storage, [`src/http.rs`](src/http.rs),
  [`src/keychain.rs`](src/keychain.rs)), and `Cmd+V` paste through `UIPasteboard`
  ([`src/clipboard.rs`](src/clipboard.rs), [`src/app.rs`](src/app.rs)).
- **Files app integration and diagnostics**: `UIFileSharingEnabled` and
  `LSSupportsOpeningDocumentsInPlace` expose `<HOME>/Documents/Nocturne` under
  **Files > On My iPad > Nocturne**, alongside exported runtime diagnostics at
  `nocturne-diagnostics.log` ([`src/diagnostics.rs`](src/diagnostics.rs)).
- **Files and Photos**: Tablet Studio opens the system Files picker for attachments and PDF
  printouts. Choose **Files** or **Photos** to add a picture. The system Photos picker supplies
  the image you select without requesting access to the rest of your library.
- **Document import**: Nocturne registers PDF, Markdown, HTML, and OneNote document types
  for the system Share / Open In action. A PDF opens as an annotatable printout with its source
  attached ([`src/inbox.rs`](src/inbox.rs)).
- **Quick Note widget**: A tap opens a new page in **Quick Notes > Handwritten** with the pen
  ready. The widget is included in simulator bundles and device bundles built with the signing
  profiles described below.
- **Opaque RGB icons**: [`generate_icons.py`](generate_icons.py) composites any RGBA icon onto an
  opaque `#12164A` RGB canvas (`mode="RGB"`, no alpha channel) so iOS, Sideloadly, SideStore, and
  AltStore accept all six required `AppIcon*.png` sizes (including `167x167` for iPad Air 4th gen).
- **Minimal entitlements**: [`entitlements.plist`](entitlements.plist) uses `<dict/>` for ad-hoc
  `codesign` and free-Apple-ID re-signing via Sideloadly, SideStore, or AltStore.

---

## 1. Building an IPA from Windows via GitHub Actions (no Mac required)

The [`ios-ipa.yml`](../.github/workflows/ios-ipa.yml) workflow runs on `macos-15`, compiles
`nocturne-ios` for `aarch64-apple-ios`, runs [`build.sh`](build.sh) and [`test.sh`](test.sh),
and uploads `dist/ios/*` as the `nocturne-ios-arm64` workflow artifact.

1. Push your branch to GitHub (automatic triggers fire on pushes and pull requests touching
   `ios/**`, `crates/ui-egui/**`, `apps/nocturne-setup/**`, `Cargo.*`, or
   `.github/workflows/ios-ipa.yml`), **or** trigger a manual build from any branch:
   - **GitHub web UI**: open **Actions > iOS IPA > Run workflow**, choose your branch, optionally
     fill in `custom_icon_path`, and click **Run workflow**.
   - **GitHub CLI (from Windows PowerShell / Terminal)**:
     ```powershell
     gh workflow run ios-ipa.yml --ref <your-branch>
     ```
2. Wait for the `iPadOS / iOS arm64 IPA` job to finish green.
3. Download the `nocturne-ios-arm64` artifact zip (via the GitHub Actions run page or
   `gh run download <run-id> -n nocturne-ios-arm64`).
4. Extract the artifact zip to obtain:
   - `nocturne-<version>-ios-arm64.ipa`
   - `nocturne-<version>-ios-arm64.ipa.sha256`

You can verify the download checksum on Windows in PowerShell:

```powershell
Get-FileHash .\nocturne-0.0.10-ios-arm64.ipa -Algorithm SHA256
Get-Content .\nocturne-0.0.10-ios-arm64.ipa.sha256
```

---

### TestFlight delivery

The [iOS TestFlight workflow](../.github/workflows/testflight.yml) builds and uploads the App
Store IPA after a maintainer manually dispatches it from `main`. Use a published GitHub release
such as `v0.1.0` and enter its numeric version `0.1.0`. The workflow resolves the tag to a commit on
`main` or a nightly release commit based on `main`, checks the tagged Cargo version and builds the
exact commit with the iOS 26 SDK or newer. The tag must contain the App Store packaging scripts.

1. Register the explicit iOS bundle IDs `io.github.antimajorana.nocturne` and
   `io.github.antimajorana.nocturne.QuickNoteWidget` with the same Apple Developer team. Create the
   Nocturne iOS app record in App Store Connect and select the main app ID.
2. Export an **Apple Distribution** signing identity and its private key as a password-protected
   `.p12`. Create separate **App Store Connect** distribution provisioning profiles for the app and
   the widget, both authorizing that certificate.
3. Create an App Store Connect **team** API key with upload access, and save the `.p8`, key ID and
   issuer ID. In GitHub, create the `ios-testflight` Actions environment, restrict deployments to
   `main` and add a required reviewer. Put these values in that environment's secrets.

| Secret | Value |
| --- | --- |
| `IOS_TEAM_ID` | Apple Developer team ID |
| `IOS_DISTRIBUTION_P12_BASE64` | Base64-encoded Apple Distribution `.p12` |
| `IOS_DISTRIBUTION_P12_PASSWORD` | Password for the `.p12` export |
| `IOS_APP_PROFILE_BASE64` | Base64-encoded App Store `.mobileprovision` for Nocturne |
| `IOS_WIDGET_PROFILE_BASE64` | Base64-encoded App Store `.mobileprovision` for Quick Note |
| `ASC_KEY_ID` | App Store Connect API key ID |
| `ASC_ISSUER_ID` | App Store Connect team API issuer ID |
| `ASC_PRIVATE_KEY_BASE64` | Base64-encoded App Store Connect `.p8` |

Use `base64 < path/to/file | tr -d '\n'` when placing binary files or the `.p8` in GitHub secrets.
Keep the original credentials in secure storage. Dispatch explicitly with `gh workflow run
testflight.yml --ref main -f version=0.1.0`, or choose **Actions > iOS TestFlight > Run workflow**.
The workflow verifies the Welcome notebook, IPA checksum and contents, both distribution signatures
and both embedded provisioning profiles. It runs Apple's validation before uploading only to App
Store Connect. The run summary records the release, commit, and transmitted IPA checksum.

The App Store build includes the app's [`PrivacyInfo.xcprivacy`](PrivacyInfo.xcprivacy) at the root
of `Nocturne.app`. `ios/test.sh --app-store` checks the packaged file against the audited declarations.

| Required-reason API category | Reason | Audited use |
| --- | --- | --- |
| File timestamps | `DDA9.1` | Invalidate picture and page thumbnail caches when files in the Nocturne container change. |
| System boot time | `35F9.1` | Measure elapsed intervals for autosave, sync scheduling and iOS network timeouts. |
| User defaults | `CA92.1` | Save and resolve security-scoped Drive bookmarks in Nocturne's own defaults. |

Quick Note uses the current wall-clock date for its WidgetKit timeline and opens a Nocturne URL.
Its source audit found no required-reason API calls. The account owner should review the final linked
app and widget, any required third-party SDK manifests, and the App Store Connect privacy answers
for data collection and tracking, including the feedback and sync flows. Confirm the privacy policy
and export-compliance answers for the App Store Connect record before submitting.
[Apple's required-reason API reference](https://developer.apple.com/documentation/bundleresources/privacy_manifest_files/describing_use_of_required_reason_api)

The bundle build number comes from the release version (`0.1.0` gives `1000`). Before rerunning an
upload, check whether App Store Connect already received that build. Confirm processing, handle any
App Store Connect compliance questions, select the internal tester group and perform a clean
TestFlight install on an iPad before recording beta availability. External testers require Apple's
Beta App Review. The regular iOS IPA workflow continues to produce the SideStore/AltStore download.

## 2. Sideloading onto an iPad via Sideloadly, SideStore, or AltStore

### Option A: Sideloadly (Windows or macOS over USB-C, 7-day refresh)

1. **Install Sideloadly**: install Sideloadly on Windows or macOS (on Windows, also ensure Apple
   Devices or iTunes USB drivers are installed so your PC sees the iPad over USB-C).
2. **Connect and sign**:
   - Plug your iPad into your PC/Mac over USB-C and tap **Trust** on the iPad if prompted.
   - Open Sideloadly, drag `nocturne-<version>-ios-arm64.ipa` into the IPA slot, enter your Apple
     ID, and click **Start** to re-sign and install.
3. **Trust the certificate (first install only)**:
   - On the iPad, open **Settings > General > VPN & Device Management**, tap your Apple ID
     developer profile, and tap **Trust**.
4. **7-day refresh**: free Apple IDs issue a 7-day signing certificate (up to 3 active sideloaded
   apps). Once every 7 days, reconnect over USB-C (or use Sideloadly's automatic Wi-Fi refresh) and
   re-sign with the same bundle ID (`io.github.antimajorana.nocturne`). iPadOS preserves
   `<HOME>/Documents/Nocturne` across refreshes.

### Option B: SideStore (recommended; installs and updates directly on the iPad)

1. **One-time SideStore setup**: install SideStore on your iPad using your Windows PC or Mac to
   generate the pairing file, enable the SideStore WireGuard loopback VPN, and sign in with your
   Apple ID inside SideStore (free Apple IDs allow up to 3 active sideloaded apps and a 7-day
   signing window).
2. **Add the official Nocturne source feed (recommended for 1-tap updates)**:
   - Make sure the SideStore WireGuard VPN is enabled.
   - Open **SideStore > Sources > `+`**, paste:
     ```text
     https://github.com/antimajorana/Nocturne/releases/latest/download/altstore-source.json
     ```
     (always use the `/releases/latest/download/altstore-source.json` URL rather than a
     version-pinned `/releases/download/vX.Y.Z/...` asset link so future releases show up).
   - Tap **Add Source**, open **Sources > Nocturne**, and tap **FREE** / **INSTALL** on Nocturne.
   - *Manual `.ipa` fallback (branch/CI artifacts)*: if you sideload a raw `.ipa` via
     **My Apps > `+`**, SideStore does not link that install to the source feed; switch to the
     source install above when you want in-app release updates.
3. **Updating to a new Nocturne release in SideStore**:
   - SideStore does not auto-refresh feeds in the background, and SideStore's **My Apps > Updates**
     section has a known upstream bug (`SideStore#975`) where new source versions may not list there.
   - To update: enable the WireGuard VPN, open **SideStore > Sources > Nocturne > View All Apps**
     (or **My Apps**), **pull down to refresh**, then tap **Nocturne** to open its App Detail screen
     and tap **UPDATE** (preserving `<HOME>/Documents/Nocturne` in place).
4. **Trust the certificate (first install only)**:
   - Open **Settings > General > VPN & Device Management**, tap your Apple ID developer profile,
     and tap **Trust**.
5. **Keep it signed**: refresh Nocturne inside SideStore once every 7 days over Wi-Fi (SideStore
   preserves `<HOME>/Documents/Nocturne` across updates and refreshes).

### Option C: AltStore (tethered to AltServer)

1. Install **AltServer** on Windows or macOS and **AltStore** on your iPad over USB-C.
2. Copy `nocturne-<version>-ios-arm64.ipa` into the iPad **Files** app.
3. With AltServer running on the host (USB-C or same Wi-Fi), open **AltStore > My Apps > `+`** on
   the iPad and select the `.ipa`.

---

## 3. Touch, Apple Pencil, and Keyboard Navigation

- **Default finger scroll vs. "Finger drawing" toggle & pinch zoom**: by default, 1-finger or
  2-finger dragging inside the page canvas pans/scrolls smoothly via UIKit's finger-only
  `UIPanGestureRecognizer`, while pinching with two fingers zooms (`50%` to `250%`) via
  `UIPinchGestureRecognizer` ([`src/gestures.rs`](src/gestures.rs),
  [`touch_ux.rs`](../crates/ui-egui/src/touch_ux.rs)). Finger drawing is off by default and is
  remembered in `settings.toml`. Enable **Draw with finger** under **… > Settings > Tool settings**.
  With it on, one finger draws and two fingers still pan or
  pinch to zoom. Tapping text enters text editing.
- **Apple Pencil direct draw & `UIPencilInteraction` tool toggle**: Apple Pencil touches
  (`UITouchTypePencil`) bypass native pan/pinch recognizers and draw immediately with palm
  separation. [`PencilBridge`](src/pencil.rs) listens to `UIPencilInteraction` double-tap (and
  squeeze on iPadOS 17.5+) to dispatch `ink.toggle_eraser`, switching between the eraser and the
  active/previous writing tool.
- **Native `UITextInput`/Scribble & `UIEditMenuInteraction` menus**: [`TextInputBridge`](src/text_input.rs)
  hosts a non-touch-blocking `UITextInput` + `UIKeyInput` + `UIIndirectScribbleInteraction`
  responder (`NocturneTextInputView`) for software keyboard popup, Scribble handwriting input, and
  autocorrect. The [geometry bridge](src/text_input/geometry.rs) uses the actual rendered rows
  of the focused page block, table cell or title to locate caret positions, split selections at
  wraps and changes of direction, and place the insertion point for Scribble. It handles up to
  4,096 UTF-16 units around the selection. It falls back to the active caret during composition,
  while edits are pending, or where a field provides no layout. A refused keyboard focus request
  gets one retry on the next frame. Manual dismissal does not trigger a retry.
  Holding one stationary finger for `0.5s` (within `10pt` movement tolerance) opens
  the native `UIEditMenuInteraction` Cut/Copy/Paste/Select All/Delete menu (with `UIMenuController`
  fallback on iOS 15, [`src/edit_menu.rs`](src/edit_menu.rs)) when text is focused, or the canvas
  context menu elsewhere; Apple Pencil and multi-finger gestures cancel long-press detection.
- **Docked keyboard formatting bar & frame avoidance (`KeyboardObserver`)**:
  [`KeyboardObserver`](src/keyboard.rs) observes `UIKeyboardWillChangeFrameNotification` and
  `UIKeyboardWillHideNotification` to expand egui's bottom `safe_area_insets` above docked software
  keyboards (while ignoring floating mid-screen iPad keyboards for viewport shrinking) and surfaces
  the docked formatting bar (indent, outdent, undo, redo, bold, checkbox) directly above the
  keyboard.
- **`Cmd+V` hardware keyboard paste**: [`src/app.rs`](src/app.rs) captures `Cmd+V` / `Ctrl+V`
  and image paste events in `raw_input_hook` before egui's default text-only clipboard handler and
  routes them through [`IosPasteboard`](src/clipboard.rs) (`UIPasteboard.generalPasteboard`),
  supporting plain text, HTML (`public.html`), and PNG images (`public.png`).

### Physical iPad input checklist

These checks need a device; host tests and simulator smoke tests do not establish their results.
Record the iPad model, iPadOS version, Pencil model, app build, Interface size and outcome.

- Draw with Pencil alone, then with a palm resting before and during the stroke. Check that the
  stroke follows the tip and the page does not pan; lift and retry a normal finger pan.
- Pan and pinch the page, including lifting at the end of movement. Repeat at several Interface
  sizes and page zoom levels, near page edges and floating controls. Check the zoom anchor.
- Try Pencil double-tap and, on supported hardware, squeeze with each system preference, including
  a cancelled squeeze. Check tool and palette actions.
- Type and edit in the page, title, search and a name dialog with the software keyboard. Try
  suggestions, autocorrect, multiple languages, dismissal and tapping to reopen. Check docked,
  floating and split-view keyboard placement.
- With a hardware keyboard and trackpad, move up and down a wrapped paragraph, select text
  across several lines and replace it. Repeat with Hebrew, emoji and combining marks. Check the
  native handles against the selected text and verify arrow movement and copy/paste.
- Dismiss the keyboard and scroll. Check that it stays dismissed until the next tap. Start
  Scribble on a line above the caret and verify where the words land. Try the edit menu, including
  menu placement at a non-default Interface size.
- Rotate and use Split View or Stage Manager, then repeat representative drawing and keyboard
  checks. Drag the folded pen and expanded grip to move the floating pencil case. Tap the grip
  to open **Workspace layout** and verify the saved pencil case position for each layout. Check
  that the map folds in a narrow window and expands when tapped. Check VoiceOver focus, labels
  and switching between VoiceOver and Pencil.

---

## 4. Notebooks and Diagnostics in Files > On My iPad > Nocturne

Nocturne stores its user notebooks in `<HOME>/Documents/Nocturne` and exports diagnostics there as
well. Because `UIFileSharingEnabled` and `LSSupportsOpeningDocumentsInPlace` are enabled in
[`Info.plist.in`](Info.plist.in):

1. Open the built-in **Files** app on your iPad.
2. Go to **Browse > On My iPad > Nocturne > Nocturne** (the outer **Nocturne** is the app's
   `Documents` container, which also holds `Inbox`).
3. Copy, move, or duplicate notebook folders directly between **On My iPad > Nocturne > Nocturne**
   and:
   - **iCloud Drive**, **kDrive**, **Nextcloud**, **OneDrive**, or **Dropbox** (any Files provider)
   - An external **USB-C drive** plugged into the iPad
   - Your Windows PC or Mac via Apple Devices / Finder / iTunes file sharing over USB-C
4. **Diagnostics log (`nocturne-diagnostics.log`)**: Nocturne atomically exports the active log
   tail (up to `512 KiB`, aligned on UTF-8 line boundaries) to
   `<HOME>/Documents/Nocturne/nocturne-diagnostics.log` via [`src/diagnostics.rs`](src/diagnostics.rs).
   In the Files app, open **Files > On My iPad > Nocturne > Nocturne > nocturne-diagnostics.log**
   (inside the app's **Files > On My iPad > Nocturne** container) to inspect or share logs directly
   from the iPad without Xcode.

---

## 5. Importing documents and pictures

To insert a PDF on the current page, choose **Insert printout** and pick the PDF in **Files**.
You can also use **Import > Document** from the library to give the PDF a new page.
Use **Insert picture** or **Import > Picture** for an image in **Files** or **Photos**.

1. Locate a `.pdf`, `.one`, `.onepkg`, `.md`, or `.html` file in **Files**, **Mail**,
   **Safari**, or an **AirDrop** transfer.
2. Tap **Share** (or long-press the file and tap **Share** / **Open In**).
3. Select **Nocturne** from the app row (tap **More** if it is not yet in your favorites row).
4. Nocturne imports PDF, Markdown, and HTML into **Quick Notes / Imported** and OneNote sections
   and packages directly into your notebooks folder. A PDF page opens with the pen selected.
   You can also drop documents into **Files > On My iPad > Nocturne > Inbox**. Unsupported
   or unreadable files go to **Inbox-Failed**.

### Quick Note on the Home Screen

Touch and hold the Home Screen and choose **Edit > Add Widget**. Search for **Nocturne**,
then add **Quick Note**. Every tap creates a separate page in **Quick Notes > Handwritten** and
selects the pen. Apple Pencil can write immediately. Enable **Draw with finger** if you write with
touch.

The widget has its own bundle identifier and provisioning profile. The standard ad-hoc IPA for
SideStore, AltStore, and Sideloadly contains the Nocturne app and its Files and Photos integrations.
To include the widget in a device build, use a signing identity and explicit profiles for
`io.github.antimajorana.nocturne` and `io.github.antimajorana.nocturne.QuickNoteWidget` from the
same Apple Developer team. Use profiles that match your signing certificate and device or
distribution method. The widget opens the app through a URL and needs no App Group entitlement.

```bash
IOS_CODESIGN_IDENTITY="Apple Development: Your Name" \
IOS_PROVISIONING_PROFILE=/path/to/Nocturne.mobileprovision \
IOS_WIDGET_PROVISIONING_PROFILE=/path/to/QuickNote.mobileprovision \
bash ios/build.sh
```

---

## 6. Customizing the app icon with `--icon`

The default icon source is [`assets/brand/nocturne-square.png`](../assets/brand/nocturne-square.png), the icon without rounded corners (iOS rounds them itself).
You can substitute any PNG (square or non-square, RGB or RGBA with transparency):
[`generate_icons.py`](generate_icons.py) centers and composites it onto an opaque `#12164A`
background and emits all six PNG sizes with Lanczos resampling.

- **Via GitHub Actions (from Windows)**:
  Commit your custom PNG in the repository (or on your branch), open **Actions > iOS IPA > Run
  workflow**, and enter the repo-relative path (for example `assets/brand/nocturne-512.png`) in
  the `custom_icon_path` input.
- **Locally on macOS**:
  ```bash
  bash ios/build.sh --icon path/to/custom-icon.png
  ```

---

## 7. Building and verifying locally on macOS (IPA + Simulator E2E)

Prerequisites:

- macOS with Xcode command line tools (`codesign`, `strip`, `plutil`, `zip`, `xcrun simctl`)
- Rust toolchain pinned in [`rust-toolchain.toml`](../rust-toolchain.toml) with
  `rustup target add aarch64-apple-ios` (and `aarch64-apple-ios-sim` for simulator builds)
- Python 3 (with `pillow` for [`generate_icons.py`](generate_icons.py); [`sim_control_check.py`](sim_control_check.py) uses Python 3 stdlib only)

Commands (from repository root):

```bash
# Build and ad-hoc sign dist/ios/nocturne-<version>-ios-arm64.ipa (+ .sha256)
bash ios/build.sh

# Verify checksum, Mach-O arm64 header, Info.plist, opaque RGB icons,
# 13-language WelcomeNotebook, and codesign signature
bash ios/test.sh

# Boot an ephemeral iPadOS Simulator, stage Inbox import, and run full
# loopback control-channel E2E checks (sim_smoke.sh + sim_control_check.py)
bash ios/sim_smoke.sh

# Optional: build for Apple Silicon iPadOS Simulator instead of an .ipa
bash ios/build.sh --simulator

# Optional: repackage without recompiling Rust (reuses target/<triple>/release/nocturne-ios)
bash ios/build.sh --skip-build
```

The Simulator E2E harness runs [`sim_smoke.sh`](sim_smoke.sh) together with
[`sim_control_check.py`](sim_control_check.py) (which speaks the JSON-lines TCP loopback
protocol documented in [`docs/control-protocol.md`](../docs/control-protocol.md)):

1. [`sim_smoke.sh`](sim_smoke.sh) builds the simulator `.app`, boots an ephemeral iPad Air
   simulator, stages `Documents/Inbox/smoke-note.md`, enables the loopback control port
   (`NOCTURNE_IOS_CONTROL_PORT=0`), confirms `"window ready"` and zero panics in `nocturne.log`,
   and checks that `smoke-note.md` was ingested into `Documents/Nocturne/quick-notes/`.
2. [`sim_control_check.py`](sim_control_check.py) polls
   `<data_dir>/Library/Application Support/Nocturne/control-key.local-*` for the port and key,
   connects on `127.0.0.1`, inspects state (`ui.inspect`), opens the imported smoke note
   (`ui.open`), focuses the body block caret (`ui.caret`) and types `" Simulator E2E OK."`
   (`ui.text`), saves and verifies the updated `index.md` on disk, toggles `"dark-default"` and
   `"light-default"` via `ui.theme`, opens and dismisses Matrix, Backups and recovery, and
   Updates without changing the saved note, captures `<dist_dir>/ipad-control-render.png` via
   `ui.screenshot` (checking PNG signature and size > 1000 bytes), and verifies
   `<data_dir>/Documents/Nocturne/nocturne-diagnostics.log` exists and is non-empty.
3. The smoke script checks the embedded widget bundle and uses `simctl openurl` to open the
   Quick Note URL in the running app and after termination. If iPadOS asks to open the link in
   Nocturne, a [standalone UI test](ShortcutTests/QuickNoteTests.swift) taps **Open**. Both phases use the same simulator and
   installed app. The script checks for one handwritten page on disk after the first launch
   and two after the second. The UI test requires an iPadOS 16.4 or newer simulator.
