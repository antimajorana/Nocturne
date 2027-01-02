# Releasing Nocturne

Nocturne follows standard standalone packaging and release conventions across Windows, macOS,
Linux, iOS/iPadOS, and Android, using Nocturne's own names, bundle identifiers, and marks.

## Nightly releases

The `Nightly release` workflow (`.github/workflows/nightly-release.yml`) makes a release every day
at 07:00 UTC, which is midnight Mountain Standard Time. While daylight time is in force it runs at
01:00 Mountain time, because GitHub's schedule has no time zones. No one has to do anything.

One run:

1. Stops, and releases nothing, when no commit reached `main` since the last release.
2. Stops with an error when CI on `main`'s newest commit is not green.
3. Takes the next patch number above every published release (0.0.9 becomes 0.0.10), runs
   `cargo xtask version set`, rebuilds the Welcome notebook for that number, and commits both on
   top of `main`. Only the tag `v<version>` is pushed. `main` is never pushed to, so the version in
   `main`'s `Cargo.toml` stays where it is, and the released numbers live in the tags.
4. Builds and tests the tagged commit on Linux.
5. Runs the Packaging workflow on the tagged commit: Windows x64 (MSI and portable zip), Linux
   x86_64 and aarch64 (tar.gz, AppImage, deb and rpm), macOS Apple Silicon and Intel (DMG and
   command line zip), Android arm64 (APK; see Android signing below) and iPadOS / iOS arm64 (IPA).
6. Publishes GitHub Release `v<version>` as a regular release marked latest, with every file above,
   one `SHA256SUMS.txt` and `altstore-source.json`, the SideStore / AltStore source feed. The notes
   identify 0.x builds as public beta and include GitHub's list of merged pull requests.

No website is deployed: the owner decided on 2026-11-18 that Nocturne has none. The browser build
is still compiled on pull requests (`build-website.yml`) as a check that it builds.

### Run a release by hand

- On GitHub: Actions, Nightly release, Run workflow, branch `main`, Run workflow.
- From a terminal: `gh workflow run nightly-release.yml --repo antimajorana/Nocturne --ref main`.
- To combine approved milestones, pass an explicit higher version, for example
  `-f version=0.1.0`. The workflow checks the number, refuses to overwrite an existing
  milestone tag, requires green CI on main and still changes the version only in the tag.
  Without a version the scheduled patch rule continues from the highest published release.
- Without an explicit version, the run stops if nothing has merged since the last release. Tick **force** (or add
  `-f force=true`) to release anyway, for example after a failed run.
- A failed scheduled patch can leave an unpublished tag. The next scheduled run can replace it. For a manually chosen version, retry the failed jobs on the original run.

### What it needs

- Settings, Actions, General, Workflow permissions must let `GITHUB_TOKEN` write contents. The
  workflow asks only for what each job needs, but an organisation or repository setting of
  "read only" caps it and the tag push fails.
- No tag ruleset may block `github-actions[bot]` from creating `v*` tags.
- The release notes reflect actual package signing. See Signing below for identities and checks.
  The public IPA is for sideloading. Uploads to TestFlight use a separate manual workflow.

## Versions

- One source: `[workspace.package] version` in the root `Cargo.toml`. Every crate inherits it.
- **Nightly releases bump the patch number by themselves, once a day, in the tag only.** The
  maintainers approved that on 2026-11-12. A minor or major number, or any change to `main`'s
  version line, still needs the owner's approval in words, each time. The first release was
  `v0.0.1`. The owner approved 0.0.2 on 2026-10-19 for the title band, 0.0.3 on 2026-10-21, 0.0.6
  on 2026-10-25, 0.0.7 on 2026-10-29, 0.0.8 on 2026-11-02, and 0.0.9 on 2026-11-06.
- A nightly patch number can carry features, not only fixes. The patch rule below is for releases
  made by hand.
- Plain semantic versioning: `MAJOR.MINOR.PATCH`, with an optional `-rc.1` style tag. The Craft
  apps do the same, and they are all in the 0.x range today.
- **Patch** (0.1.0 to 0.1.1): bug fixes only, or a rebuild after a packaging or workflow fix. No new
  features, and never a change to the notebook folder format. The Craft apps' patch tags (WordCraft
  0.6.1, PdfCraft 0.7.1, CADCraft 0.6.2) were rebuilds after a release workflow fix.
- **Minor** (0.1.x to 0.2.0): new features or changed behaviour. In 0.x, anything that might break
  something goes here too. The patch number goes back to 0.
- **Pre-release:** `0.2.0-rc.1`. Source of these rules: the Craft apps' tags and release guides.
  Their central release playbook was not available, so the rules above are the standard meaning of
  semantic versioning plus what the tags show.
- Git tags and release names are `v<version>`, for example `v0.1.0`.
- `cargo xtask version` prints it. `cargo xtask version set 0.1.0` changes it and refreshes
  `Cargo.lock`.
- Both release workflows publish regular GitHub releases marked latest. They do not pause for draft review.
- Release notes and Windows executable descriptions identify 0.x builds as **public beta**;
  1.0 and later use the release name without that label. Keep numeric version tags for the
  updater and installers. Every release requires the full test, packaging and verification
  gates. See [the installation guide](how-to/beta.md).
- An MSI version is numeric, so `0.1.0-rc.1` and `0.1.0-rc.2` both become `0.1.0` there. The
  installer allows same-version upgrades so release candidates replace each other.

## Choosing a release number

For an approved milestone, use **Nightly release** on green `main` with an explicit
`version` such as `0.1.0`. Run it before the next scheduled patch. This keeps the version
change and regenerated Welcome notebook on the tag. Confirm that the proposed number
is newer than every published release and that the tag is free.

**Release** (`.github/workflows/release.yml`) is a separate publishing path.
Every push to `main` checks the workspace version. If that release does not exist,
the workflow builds all five platforms from that commit and publishes automatically.
A manual dispatch uses the workspace version too. Leave `replace_existing` off
unless the owner specifically authorized replacement. Neither path accepts a
Packaging run ID.

For a dry run, manually run **Packaging** on the proposed commit. It uploads
workflow artifacts without publishing. Check the source revision, version and
signing summary, then test packages on clean targets. In particular, check the
Android signing identity and test the APK on an emulator or device. Obtain owner
approval for the exact version before changing the workspace version or publishing.

Each package bundles both generated Welcome formats. Desktop Nocturne runs the first-use wizard
once after installation or a preferences reset and creates the managed Welcome notebook only when
the user chooses Yes. For 0.0.9 the wizard is verified on Windows only. The Android app unpacks
both editions into its own storage and runs the same wizard (android/src/welcome.rs). The generic
engine sample stays separate. Record and verify the source revision and version for every artifact.

### Android signing

Android installs only signed APKs, and an installed app can be updated only by an APK signed with
the same key. The Packaging workflow signs with the release key when these repository secrets
and the pinned certificate fingerprint exist. Without a configured key, each build uses a different signing key.

| Secret | Holds |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | The keystore file (`.jks` or `.p12`), base64-encoded |
| `ANDROID_KEYSTORE_PASSWORD` | Its password |
| `ANDROID_KEY_ALIAS` | Optional: the key's alias, when the keystore holds more than one |
| `ANDROID_KEY_PASSWORD` | Optional: the key's password, when it differs from the keystore's |

Set the repository **variable** `ANDROID_SIGNING_SHA256` to the signing certificate's SHA-256
fingerprint as shown by `keytool -list -v`. The build verifies the finished APK against the pin.
A missing key, missing password or mismatched pin stops a configured release. Never replace
an existing identity. Before first use, run `bash android/release-key.sh /private/path/release.p12`
on the owner's machine and keep a separate encrypted backup. The script prompts locally and
never sends the key anywhere. If you already have an identity use that keystore instead.
For manual setup, the equivalent command is
`keytool -genkeypair -keystore nocturne-release.p12 -storetype PKCS12 -alias nocturne -keyalg RSA -keysize 4096 -validity 10000`,
then `base64 -w0 nocturne-release.p12` for the secret. The nightly release notes say which kind
of key signed that night's APK. Until the secrets exist, each nightly APK has its own key: it
installs, but cannot update another night's APK in place.

### Release notes

- The workflows generate their own release body. To apply reviewed notes after publication,
  use `gh release edit v<version> --notes-file <file>`. Retain installation and signing warnings.
- Release notes are body content below the GitHub release title: do not add a duplicate H1 title
  such as `# Nocturne <version>` to `RELEASE_NOTES.md`.
- Relative images are unreliable on a release page. Use absolute release-asset URLs for the
  artwork and animated GIF, upload both assets, and verify that both the image and GIF render
  before publishing. The release is not complete if either asset is only present in the checkout.
- Where `pwsh` is not installed, run the packaging script with
  `powershell -NoProfile -ExecutionPolicy Bypass -File packaging/windows/package.ps1`.

### Clean-machine check

Before publishing, install the MSI on a machine that has never run Nocturne. Follow the
`packaging/installation artifacts.md` contract for the expected user notebook location. Launch
Nocturne and verify the first-use wizard appears: welcome page with the banner, logging, page format,
create the demo, then thank you. Choose Yes on the demo page and verify it creates
`welcome-to-nocturne` in the chosen format before opening it. Place a sentinel user notebook beside
it and verify it is unchanged. Restart and confirm the wizard does not appear again. Reset the
preferences and confirm it appears again. Confirm an upgrade does not show it.

| File | What it is |
|---|---|
| `nocturne-<version>-windows-x64.msi` | Per-machine installer: Program Files, Start menu shortcut |
| `nocturne-<version>-windows-x64-portable.zip` | App and CLI with the paired-format Welcome source |
| `SHA256SUMS.txt` | SHA-256 of the two files above |

Each file also gets a build provenance attestation. Check a download with
`gh attestation verify <file> --repo antimajorana/Nocturne`.

The manual Packaging workflow builds Windows x64, Linux x64, macOS Apple Silicon/Intel and
Android arm64 and iOS/iPadOS artifacts. Publishing runs rebuild their own packages. A maintainer must complete native Intel and clean-machine testing,
Developer ID signing and notarization before public macOS distribution.

## In-app updates

**Settings > Updates**, **Help & feedback > Updates**, File > About and File > Options
share one review panel. On desktop and iOS, a manual or daily check reads GitHub's
public `releases/latest`. Daily checks and automatic downloads are separate opt-ins.
An offline check retries after an hour. No notebook data is transmitted.

Supported desktop installs can stage one verified package in the user cache.
A background download cannot run the installer. Both install buttons require
approval, save the open page and run the read-only compatibility scan of open
notebooks. A failed scan or pending save blocks installation. The worker rechecks
the approved stable tag, exact platform filename and release URL, then checks
SHA-256 against GitHub's digest or the release's `SHA256SUMS.txt`. Cached bytes
are copied into an isolated folder and hashed there before use. These checks
detect corruption and mismatched releases. They cannot replace publisher signing.

iOS offers the same release notices and a handoff to the SideStore or AltStore
source. iPadOS delegates installation to that app.

| Install | File it downloads | What happens |
|---|---|---|
| Windows, in Program Files | `nocturne-<version>-windows-x64.msi` | Nocturne closes, `msiexec /passive` upgrades it, Nocturne starts again |
| Windows, anywhere else | `nocturne-<version>-windows-x64-portable.zip` | Nocturne closes, the zip is copied over its folder, Nocturne starts again |
| Linux AppImage | `nocturne-<version>-linux-<arch>.AppImage` | Nocturne closes, the new AppImage replaces the old one and starts |
| Linux deb or rpm (`/usr/bin`) | `nocturne-<version>-linux-<arch>.deb` / `.rpm` | handed to the system's software installer |
| macOS app bundle | `Nocturne-<version>-macos-<arch>.dmg` | Nocturne closes, the bundle is replaced and starts; if it cannot be, the disk image opens |
| anything else (web, Android, a build) | none | the releases page is offered |

The updater finds files by these name endings, so **renaming a release file breaks updates
for that platform**. A download that does not match its checksum is deleted and never run.

## Signing

The packaging workflow reads the following repository secrets only in its platform jobs.
Keep private keys in the maintainer's custody. Avoid command lines or logs containing secret values.

- **Windows** uses `WINDOWS_CERTIFICATE` (base64 PFX) and `WINDOWS_CERTIFICATE_PASSWORD`.
  The signing script timestamps and verifies both executables and the MSI. The workflow also
  checks the installer's Authenticode signature. Without a certificate the build is unsigned.
- **macOS** uses `APPLE_CERTIFICATE_BASE64` (base64 Developer ID Application P12),
  `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (full Developer ID Application name),
  `APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD`. Each architecture uses a temporary
  keychain. The DMG must pass notarization, stapling and Gatekeeper checks before upload.
  With no credentials, the build uses an ad-hoc signature. Partial configuration fails closed.
- **iOS** uses the [iOS distribution guide](../ios/README.md). App Store Connect credentials
  and App Store provisioning profiles are distinct from Developer ID credentials.
  The app, widget and sideload feed use `packaging/ios_bundle_version.py` for their build
  numbers. The 0.1.0 beta was build 1000. Version 1.0.0 starts at 1001.0.0 so later
  builds increase within Apple's four, two and two digit limits.
- **Android** uses the stable key and certificate pin described above. A new permanent key
  cannot upgrade a beta signed by an earlier throwaway key. Back up before uninstalling.

## Before the first public release

- Decide on signing (SignPath Foundation is free for open source; check its conditions).
- The MSI `UpgradeCode` in `packaging/windows/nocturne.wxs` is fixed once the first MSI is public.
  Changing it later stops new versions from replacing old ones.
- The exes carry the app icon and version information (build.rs, winresource), and the packaging script checks both.
- Smoke test the artifact: it starts with no console window, asks before refreshing the managed
  Welcome notebook, leaves sibling notebooks unchanged, and reports an invalid notebooks folder.
  Install, upgrade and uninstall must preserve other user notebook data. Use the canonical
  `packaging/installation artifacts.md` contract for the full checks.

## Building locally

```text
cargo xtask version
pwsh packaging/windows/package.ps1 -ZipOnly     # portable zip and checksums, no WiX needed
pwsh packaging/windows/package.ps1              # also the MSI (needs WiX v5, see the script)
```

WiX 5 installs with `dotnet tool install --global wix --version 5.0.2`, which needs .NET SDK 6 or newer. With only SDK 5 on the machine, download the `wix` package from NuGet and run its `wix.dll` with the .NET 8 runtime (`DOTNET_ROLL_FORWARD=Major`) instead.

Output goes to `dist/release`. The script checks that the app is a Windows GUI program and the
command line tool a console one, and that both are x64, before it packs anything.
