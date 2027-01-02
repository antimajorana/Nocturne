//! File > About and File > Options: "Check for updates" (issue #253).
//!
//! Opt-in background downloads stop at a verified, non-executable cache entry.
//! Installation requires explicit approval and a clean notebook scan. It fetches fresh
//! release metadata, checks the version and hashes the actual file again before use.
//!
//! - Windows, installed: the MSI runs with a progress bar only, then Nocturne starts again.
//! - Windows, portable: the zip is unpacked and copied over this folder, then Nocturne starts
//!   again.
//! - Linux, AppImage: the new AppImage replaces this one, then it starts.
//! - Linux, deb or rpm: the package is handed to the system's software installer.
//! - macOS: the app bundle is replaced from the disk image, then it starts. If that is not
//!   allowed, the disk image is opened instead.
//!
//! The steps that replace files run in a small script that waits for this window to close
//! first, so nothing is overwritten while it is in use. A file that does not match its
//! published checksum is never run.

use std::path::{Path, PathBuf};

#[cfg(any(test, target_os = "ios"))]
#[path = "update.ios.rs"]
pub mod ios;

/// The newest published release, as GitHub's API describes it.
pub const RELEASES_API: &str = "https://api.github.com/repos/antimajorana/Nocturne/releases/latest";
/// Every file Nocturne downloads comes from under here: Nocturne's own releases on GitHub.
pub const DOWNLOADS: &str = "https://github.com/antimajorana/Nocturne/releases/download/";

/// Whether a file's address is one of Nocturne's own release downloads. Anything else in the
/// release answer is never fetched.
pub fn is_release_download(url: &str) -> bool {
    url.strip_prefix(DOWNLOADS).is_some_and(|rest| !rest.is_empty() && !rest.contains("..") && !rest.contains(['?', '#', '\\']))
}

/// What the updater is doing, for the File screen to show.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Status {
    /// The button has not been pressed.
    #[default]
    Idle,
    Checking,
    /// This copy is the newest release (or newer).
    UpToDate {
        latest: String,
    },
    Downloading {
        version: String,
        done: u64,
        total: Option<u64>,
    },
    Verifying {
        version: String,
    },
    /// Downloaded in the background. No installation has been authorized.
    Ready {
        version: String,
    },
    /// The installer is waiting, but the window could not safely close.
    Deferred {
        version: String,
    },
    /// The new version is ready; the window closes so it can be put in place.
    Restart {
        version: String,
    },
    /// The file was handed to the system (a package installer, a disk image); nothing more to do here.
    Handed {
        version: String,
        file: PathBuf,
    },
    /// A newer release exists but has no file for this computer, or this build cannot install one.
    Manual {
        version: String,
    },
    Failed(String),
}

impl Status {
    /// True while a check or download is running, so the button is not pressed twice.
    pub fn busy(&self) -> bool {
        matches!(self, Status::Checking | Status::Downloading { .. } | Status::Verifying { .. } | Status::Restart { .. } | Status::Deferred { .. })
    }
}

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    /// Lower-case hex, when GitHub gives it with the file.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: semver::Version,
    /// The release's page, for when it has to be installed by hand.
    pub page: String,
    pub assets: Vec<Asset>,
}

/// Where the newest release is read from. GitHub today; the shared `craft-update` crate can take
/// its place later without the File screen changing (ADR 0002).
pub trait ReleaseSource {
    fn latest(&self) -> Result<Release, String>;
}

/// A release tag as a version: `v0.0.12` and `0.0.12` are both 0.0.12.
pub fn parse_version(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(tag.trim().trim_start_matches('v')).ok()
}

/// Whether `latest` is newer than the running version. A running version that does not parse
/// is treated as older, so the user is not left on it.
pub fn is_newer(latest: &semver::Version, running: &str) -> bool {
    parse_version(running).is_none_or(|r| *latest > r)
}

/// Accept only the stable, canonical release tags produced by our release job.
pub fn stable_version(json: &serde_json::Value) -> Option<semver::Version> {
    for key in ["draft", "prerelease"] {
        if json.get(key).is_some_and(|flag| flag.as_bool() != Some(false)) {
            return None;
        }
    }
    let tag = json.get("tag_name")?.as_str()?;
    let version = parse_version(tag)?;
    (version.pre.is_empty() && version.build.is_empty() && tag == format!("v{version}")).then_some(version)
}

/// The release in GitHub's `releases/latest` answer.
pub fn parse_release(json: &serde_json::Value) -> Option<Release> {
    let version = stable_version(json)?;
    let page = json.get("html_url").and_then(|u| u.as_str()).unwrap_or(crate::backstage::LATEST_RELEASE).to_owned();
    let assets = json
        .get("assets")
        .and_then(|a| a.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let name = a.get("name")?.as_str()?.to_owned();
                    let url = a.get("browser_download_url")?.as_str().filter(|u| is_release_download(u))?.to_owned();
                    if !name.bytes().all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c)) || url != format!("{DOWNLOADS}v{version}/{name}") {
                        return None;
                    }
                    let size = a.get("size").and_then(|s| s.as_u64());
                    let sha256 = a
                        .get("digest")
                        .and_then(|d| d.as_str())
                        .and_then(|d| d.strip_prefix("sha256:"))
                        .filter(|h| is_hex_digest(h))
                        .map(str::to_ascii_lowercase);
                    Some(Asset { name, url, size, sha256 })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Release { version, page, assets })
}

fn is_hex_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// How this copy of Nocturne was installed, which decides the file to download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    WindowsMsi,
    WindowsPortable,
    LinuxAppImage,
    LinuxDeb,
    LinuxRpm,
    MacApp,
    /// Built from source, a tarball, the web or Android: the releases page is the way.
    Other,
}

/// Facts about the computer that decide [`Install`], gathered by [`Install::detect`].
#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub os: &'static str,
    pub exe: PathBuf,
    /// `$APPIMAGE`, set by the AppImage runtime to the AppImage file itself.
    pub appimage: Option<PathBuf>,
    /// Windows' Program Files folders.
    pub program_files: Vec<PathBuf>,
    pub debian: bool,
    pub redhat: bool,
}

impl Install {
    pub fn detect() -> Install {
        let program_files = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
        let exe = std::env::current_exe().unwrap_or_default();
        let machine = Machine {
            os: std::env::consts::OS,
            appimage: running_appimage(&exe),
            exe,
            program_files,
            debian: Path::new("/etc/debian_version").exists(),
            redhat: Path::new("/etc/redhat-release").exists() || Path::new("/etc/fedora-release").exists() || Path::new("/etc/SuSE-release").exists(),
        };
        Install::of(&machine)
    }

    /// The install kind for the given facts.
    pub fn of(m: &Machine) -> Install {
        match m.os {
            "windows" => {
                if m.program_files.iter().any(|p| !p.as_os_str().is_empty() && starts_with_ignore_case(&m.exe, p)) {
                    Install::WindowsMsi
                } else {
                    Install::WindowsPortable
                }
            }
            "linux" if m.appimage.is_some() => Install::LinuxAppImage,
            // The deb and the rpm put the program in /usr/bin; a tarball or a build is elsewhere.
            "linux" if m.exe.starts_with("/usr/bin") && m.debian => Install::LinuxDeb,
            "linux" if m.exe.starts_with("/usr/bin") && m.redhat => Install::LinuxRpm,
            "macos" if bundle_of(&m.exe).is_some() => Install::MacApp,
            _ => Install::Other,
        }
    }

    pub fn supports_download(self) -> bool {
        self.suffix(std::env::consts::ARCH).is_some()
    }

    /// The end of the release file's name for this install, after `<version>-`.
    fn suffix(self, arch: &str) -> Option<String> {
        let linux_arch = match arch {
            "x86_64" => "x86_64",
            "aarch64" => "aarch64",
            _ => return None,
        };
        Some(match self {
            Install::WindowsMsi if arch == "x86_64" => "windows-x64.msi".into(),
            Install::WindowsPortable if arch == "x86_64" => "windows-x64-portable.zip".into(),
            Install::LinuxAppImage => format!("linux-{linux_arch}.AppImage"),
            Install::LinuxDeb => format!("linux-{linux_arch}.deb"),
            Install::LinuxRpm => format!("linux-{linux_arch}.rpm"),
            Install::MacApp => format!("macos-{linux_arch}.dmg"),
            _ => return None,
        })
    }
}

/// AppImage environment variables are inherited by child processes. A
/// separately installed Nocturne must never overwrite the launching app.
fn running_appimage(exe: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mount = PathBuf::from(std::env::var_os("APPDIR")?);
    let image = PathBuf::from(std::env::var_os("APPIMAGE")?);
    appimage_for(exe, &mount, &image)
}

fn appimage_for(exe: &Path, mount: &Path, image: &Path) -> Option<PathBuf> {
    let packaged = mount.join("usr/bin/nocturne").canonicalize().ok()?;
    (image.is_absolute() && image.is_file() && packaged == exe).then(|| image.to_path_buf())
}

fn starts_with_ignore_case(path: &Path, prefix: &Path) -> bool {
    let path = path.to_string_lossy().to_lowercase().replace('/', "\\");
    let prefix = prefix.to_string_lossy().to_lowercase().replace('/', "\\");
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let prefix = prefix.strip_prefix(r"\\?\").unwrap_or(&prefix).trim_end_matches('\\');
    path.starts_with(&format!("{prefix}\\"))
}

/// The `.app` folder an executable sits in: `/Applications/Nocturne.app/Contents/MacOS/nocturne`
/// gives `/Applications/Nocturne.app`.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension().is_some_and(|e| e == "app") && exe == bundle.join("Contents/MacOS/nocturne")).then(|| bundle.to_path_buf())
}

/// The release file for this install and processor, if the release has one.
pub fn asset_for<'a>(install: Install, arch: &str, release: &'a Release) -> Option<&'a Asset> {
    let product = if install == Install::MacApp { "Nocturne" } else { "nocturne" };
    let name = format!("{product}-{}-{}", release.version, install.suffix(arch)?);
    let mut files = release.assets.iter().filter(|a| a.name == name);
    let file = files.next()?;
    files.next().is_none().then_some(file)
}

/// The SHA-256 a `SHA256SUMS.txt` gives for `name` (the `sha256sum` format: digest, two
/// spaces or a space and a star, then the file name).
pub fn sha256_from_sums(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (digest, rest) = line.trim().split_once(char::is_whitespace)?;
        let file = rest.trim_start().trim_start_matches('*');
        (file == name && is_hex_digest(digest)).then(|| digest.to_ascii_lowercase())
    })
}

/// The SHA-256 of a file, in lower-case hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether a file's SHA-256 is `expected` (lower-case hex).
pub fn matches_digest(path: &Path, expected: &str) -> bool {
    sha256_file(path).is_ok_and(|actual| actual == expected)
}

/// Unpacks a zip into `dest`, skipping any entry whose name would land outside it.
pub fn unzip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else { continue };
        let out = dest.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut target = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The folder a portable zip unpacked into: its single top-level folder, or `dest` itself.
pub fn unpacked_root(dest: &Path) -> PathBuf {
    let entries: Vec<PathBuf> = std::fs::read_dir(dest).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    match entries.as_slice() {
        [only] if only.is_dir() => only.clone(),
        _ => dest.to_path_buf(),
    }
}

/// Where downloads go: a folder only this user can write to. Windows and macOS give each user
/// a temporary folder of their own; Linux's `/tmp` is shared, so the user's cache is used there.
pub fn download_root(os: &str, temp: &Path, xdg_cache: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    let base = match os {
        "linux" => xdg_cache
            .filter(|p| p.is_absolute())
            .or_else(|| home.filter(|p| p.is_absolute()).map(|h| h.join(".cache")))
            .unwrap_or_else(|| temp.to_path_buf()),
        _ => temp.to_path_buf(),
    };
    base.join("nocturne-update")
}

/// A path written into a POSIX shell script, quoted so spaces and quotes stay part of it.
pub fn sh_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

/// A path written into a Windows batch file: in double quotes, with `%` doubled so it is not
/// read as a variable. Windows paths cannot contain `"`.
pub fn cmd_quote(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('%', "%%"))
}

/// The lines that wait until process `pid` (this window) has gone.
fn sh_wait(pid: u32) -> String {
    format!("while kill -0 {pid} 2>/dev/null; do sleep 0.5; done\n")
}

fn cmd_wait(pid: u32) -> String {
    format!(
        ":wait\r\ntasklist /FI \"PID eq {pid}\" 2>nul | find \"{pid}\" >nul\r\nif not errorlevel 1 (\r\n  timeout /t 1 /nobreak >nul\r\n  goto wait\r\n)\r\n"
    )
}

/// The script that puts a new AppImage in place of the running one and starts it.
pub fn appimage_script(pid: u32, new: &Path, target: &Path, expected: &str) -> String {
    let (new, target, digest) = (sh_quote(new), sh_quote(target), sh_quote(Path::new(expected)));
    // A user can defer restart for hours. Verify the sibling again immediately
    // before renaming it. Hold the old image through the initial launch.
    format!(
        r#"#!/bin/sh
{wait}new={new}
target={target}
hash() {{
  if command -v sha256sum >/dev/null; then sha256sum < "$1"; else shasum -a 256 < "$1"; fi | cut -d ' ' -f 1
}}
if [ -L "$new" ] || [ ! -f "$new" ] || [ "$(hash "$new")" != {digest} ]; then
  exit 1
fi
stage="$(mktemp -d "$new.XXXXXXXX")" || exit 1
old="$stage/previous"
if ! chmod 755 "$new" || ! cp -p "$target" "$old" || ! mv -f "$new" "$target"; then
  rm -f "$old"
  rmdir "$stage"
  exit 1
fi
"$target" &
child=$!
sleep 1
if ! kill -0 "$child" 2>/dev/null && ! wait "$child"; then
  if [ "$(hash "$target")" = {digest} ] && mv -f "$old" "$target"; then
    rmdir "$stage"
    exec "$target"
  fi
  exit 1
fi
rm -f "$old"
rmdir "$stage"
"#,
        wait = sh_wait(pid)
    )
}

/// The script that replaces a macOS app bundle from a disk image and starts it, or opens the
/// disk image when the bundle cannot be replaced (for example without the rights to).
pub fn mac_script(pid: u32, dmg: &Path, bundle: &Path, expected: &str) -> String {
    let (dmg, app) = (sh_quote(dmg), sh_quote(bundle));
    // A private sibling on the same volume permits a rollback without
    // touching an existing .app.old or .app.new created by the owner.
    let parent = bundle.parent().unwrap_or_else(|| Path::new("."));
    let template = sh_quote(&parent.join(".nocturne-update.XXXXXXXX"));
    format!(
        r#"#!/bin/sh
{wait}if [ -L {dmg} ] || [ ! -f {dmg} ] || [ "$(shasum -a 256 < {dmg} | cut -d ' ' -f 1)" != {digest} ]; then
  open {app}
  exit 1
fi
mnt="$(mktemp -d)" || {{ open {dmg}; exit 0; }}
if ! hdiutil attach -nobrowse -readonly -mountpoint "$mnt" {dmg} >/dev/null; then
  rmdir "$mnt"
  open {dmg}
  exit 0
fi
src="$mnt/Nocturne.app"
stage="$(mktemp -d {template})"
cleanup() {{
  if [ -n "$stage" ]; then
    if [ -d "$stage/old.app" ] && [ ! -e {app} ]; then
      mv "$stage/old.app" {app}
    fi
    rm -rf "$stage/new.app"
    rmdir "$stage"
  fi
  hdiutil detach "$mnt" -quiet
  rmdir "$mnt"
}}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
if [ -n "$stage" ] && [ -x "$src/Contents/MacOS/nocturne" ] && ditto "$src" "$stage/new.app" && mv {app} "$stage/old.app" && mv "$stage/new.app" {app}; then
  if open {app}; then
    rm -rf "$stage/old.app"
    exit 0
  fi
  mv {app} "$stage/new.app"
fi
trap - EXIT
cleanup
open {dmg}
exit 1
"#,
        wait = sh_wait(pid),
        digest = sh_quote(Path::new(expected))
    )
}

/// Check again after the application has closed, since a deferred update
/// can remain on disk for some time. A failed MSI must not trigger a restart.
pub fn msi_script(pid: u32, msi: &Path, exe: &Path, expected: &str) -> String {
    let digest = if is_hex_digest(expected) { expected } else { return "exit /b 1\r\n".into() };
    let (msi, exe) = (cmd_quote(msi), cmd_quote(exe));
    format!(
        "@echo off\r\nsetlocal DisableDelayedExpansion\r\n{wait}\
         set PACKAGE={msi}\r\n\
         powershell.exe -NoProfile -NonInteractive -Command \"$ErrorActionPreference='Stop'; if ((Get-FileHash -LiteralPath ($env:PACKAGE.Trim([char]34)) -Algorithm SHA256).Hash -ne '{digest}') {{ exit 1 }}\"\r\n\
         if errorlevel 1 exit /b 1\r\n\
         msiexec /i {msi} /passive /norestart\r\n\
         if not \"%errorlevel%\"==\"0\" if not \"%errorlevel%\"==\"3010\" exit /b 1\r\n\
         start \"\" {exe}\r\n",
        wait = cmd_wait(pid)
    )
}

/// Portable installs may share a folder with notebooks. Preserve just the
/// files replaced by the package, and undo those writes on a copy failure.
pub fn portable_script(pid: u32, unpacked: &Path, folder: &Path, exe: &Path, expected_exe: &str, expected_cli: &str) -> String {
    if !is_hex_digest(expected_exe) || !is_hex_digest(expected_cli) {
        return "exit /b 1\r\n".into();
    }
    let script = format!(
        r#"$ErrorActionPreference='Stop';
        $src=$env:PACKAGE.Trim([char]34);
        $dst=$env:TARGET.Trim([char]34);
        $old=Join-Path $env:ROLLBACK 'previous';
        if ((Get-FileHash -LiteralPath (Join-Path $src 'nocturne.exe') -Algorithm SHA256).Hash -ne '{expected_exe}') {{exit 1}};
        if ((Get-FileHash -LiteralPath (Join-Path $src 'nocturne-cli.exe') -Algorithm SHA256).Hash -ne '{expected_cli}') {{exit 1}};
        $undo=@{{}};
        try {{
          foreach ($file in (Get-ChildItem -LiteralPath $src -File -Recurse -Force)) {{
            $rel=$file.FullName.Substring($src.Length + 1);
            $dest=Join-Path $dst $rel;
            $backup=Join-Path $old $rel;
            if ([IO.File]::Exists($dest)) {{
              [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($backup));
              [IO.File]::Copy($dest,$backup);
              $undo[$dest]=$backup;
            }} else {{
              [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest));
              $undo[$dest]=$null;
            }};
            [IO.File]::Copy($file.FullName,$dest,$true);
          }}
        }} catch {{
          foreach ($entry in $undo.GetEnumerator()) {{
            try {{
              if ($entry.Value) {{[IO.File]::Copy($entry.Value,$entry.Key,$true)}} else {{[IO.File]::Delete($entry.Key)}}
            }} catch {{Write-Warning $_}}
          }};
          exit 1
        }}"#
    )
    .replace('\n', " ");
    format!(
        "@echo off\r\nsetlocal DisableDelayedExpansion\r\n{wait}\
         set PACKAGE={src}\r\nset TARGET={dst}\r\nset \"ROLLBACK=%~dp0\"\r\n\
         powershell.exe -NoProfile -NonInteractive -Command \"{script}\"\r\n\
         if errorlevel 1 exit /b 1\r\nstart \"\" {exe}\r\n",
        wait = cmd_wait(pid),
        src = cmd_quote(unpacked),
        dst = cmd_quote(folder),
        exe = cmd_quote(exe)
    )
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod net {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn set(status: &Arc<Mutex<Status>>, ctx: &egui::Context, value: Status) {
        if let Ok(mut s) = status.lock() {
            *s = value;
        }
        ctx.request_repaint();
    }

    fn agent() -> ureq::Agent {
        let config = ureq::Agent::config_builder()
            .user_agent(format!("Nocturne/{}", crate::backstage::VERSION))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(900)))
            // The system's own certificates, so a network behind a company proxy that the
            // computer trusts works too.
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build();
        ureq::Agent::new_with_config(config)
    }

    /// Background downloads and explicitly approved installs share the verification path.
    pub fn start(ctx: egui::Context, status: Arc<Mutex<Status>>, approved: semver::Version, action: Action) {
        {
            let Ok(mut current) = status.lock() else { return };
            if current.busy() {
                return;
            }
            *current = Status::Checking;
        }
        ctx.request_repaint();
        let spawned = std::thread::Builder::new().name("nocturne-update".into()).spawn({
            let (ctx, status) = (ctx.clone(), status.clone());
            move || {
                let end = run(&ctx, &status, &approved, action).unwrap_or_else(|e| {
                    log::warn!("update: {e}");
                    Status::Failed(e)
                });
                set(&status, &ctx, end);
            }
        });
        if let Err(e) = spawned {
            set(&status, &ctx, Status::Failed(e.to_string()));
        }
    }

    /// The newest non-draft, non-prerelease release on GitHub.
    pub struct GitHub(pub ureq::Agent);

    impl ReleaseSource for GitHub {
        fn latest(&self) -> Result<Release, String> {
            let json: serde_json::Value = self
                .0
                .get(RELEASES_API)
                .header("Accept", "application/vnd.github+json")
                .call()
                .map_err(|e| e.to_string())?
                .body_mut()
                .read_json()
                .map_err(|e| e.to_string())?;
            parse_release(&json).ok_or_else(|| "the release information could not be read".to_owned())
        }
    }

    fn run(ctx: &egui::Context, status: &Arc<Mutex<Status>>, approved: &semver::Version, action: Action) -> Result<Status, String> {
        let agent = agent();
        let release = GitHub(agent.clone()).latest()?;
        if &release.version != approved {
            return Err(crate::tl_id!("ui.beta.changed").to_owned());
        }
        let version = release.version.to_string();
        log::info!("update: newest release {version}, running {}", crate::backstage::VERSION);
        if !is_newer(&release.version, crate::backstage::VERSION) {
            return Ok(Status::UpToDate { latest: version });
        }
        let install = Install::detect();
        let Some(asset) = asset_for(install, std::env::consts::ARCH, &release) else {
            return Ok(Status::Manual { version });
        };
        let expected = match &asset.sha256 {
            Some(h) => h.clone(),
            None => {
                let sums = release.assets.iter().find(|a| a.name == "SHA256SUMS.txt").ok_or("the release has no checksums")?;
                // `parse_release` keeps only Nocturne's own downloads; checked again before fetching.
                if !is_release_download(&sums.url) {
                    return Err("the checksum list is not one of Nocturne's release files".into());
                }
                let text = agent
                    .get(&sums.url)
                    .call()
                    .map_err(|e| e.to_string())?
                    .body_mut()
                    .with_config()
                    .limit(1 << 20)
                    .read_to_string()
                    .map_err(|e| e.to_string())?;
                sha256_from_sums(&text, &asset.name).ok_or("the release has no checksum for this file")?
            }
        };
        let root = download_root(
            std::env::consts::OS,
            &std::env::temp_dir(),
            std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
            std::env::var_os("HOME").map(PathBuf::from),
        );
        if cfg!(target_os = "linux") && root.parent() == Some(std::env::temp_dir().as_path()) {
            return Err("a private update cache is unavailable".into());
        }
        let (dir, lease) = staging_folder(&root, &version).map_err(|e| e.to_string())?;
        if let Some(running) = parse_version(crate::backstage::VERSION) {
            remove_installed_stages(&root, &running);
        }
        // Never install directly out of the cache. Use a fresh private directory
        // per attempt, including when another copy is updating concurrently.
        let cache = root.join("download.bin");
        let file = dir.join(&asset.name);
        let result = (|| {
            if !verified_copy(&cache, &file, &expected) {
                download(&agent, asset, &file, ctx, status, &version)?;
                set(status, ctx, Status::Verifying { version: version.clone() });
                if !matches_digest(&file, &expected) {
                    return Err(format!("the download of {} does not match its published checksum", asset.name));
                }
            }
            match action {
                Action::Download => {
                    std::fs::rename(&file, &cache).map_err(|e| e.to_string())?;
                    Ok(Status::Ready { version })
                }
                Action::Install => {
                    // Once the installer may hold the package, a crash must not
                    // let a retry discard its files as a partial download.
                    mark_handoff(&dir, &version).map_err(|e| e.to_string())?;
                    prepare(install, &file, &dir, &version, &expected)
                }
            }
        })();
        drop(lease);
        if !matches!(result, Ok(Status::Restart { .. } | Status::Handed { .. })) {
            let _ = std::fs::remove_dir_all(&dir);
        }
        result
    }

    const LEASE: &str = ".nocturne-transfer";
    const HANDOFF: &str = ".nocturne-stage";

    pub(super) fn staging_folder(root: &Path, version: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
        use std::fs::DirBuilder;
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = root.join(format!("{version}-{}-{stamp}", std::process::id()));
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(root)?;
        if !root.symlink_metadata()?.is_dir() {
            return Err(std::io::Error::other("invalid update folder"));
        }
        builder.recursive(false).create(&dir)?;
        let opened: std::io::Result<_> = (|| {
            let mut lease = std::fs::File::create_new(dir.join(LEASE))?;
            lease.try_lock().map_err(std::io::Error::other)?;
            lease.write_all(version.as_bytes())?;
            lease.sync_all()?;
            Ok(lease)
        })();
        if opened.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        opened.map(|lease| (dir, lease))
    }

    pub(super) fn mark_handoff(dir: &Path, version: &str) -> std::io::Result<()> {
        let mut marker = std::fs::File::create_new(dir.join(HANDOFF))?;
        marker.write_all(version.as_bytes())?;
        marker.sync_all()
    }

    /// An abandoned transfer is reclaimable on retry, even for the same
    /// version. Keep handed-off packages until their version is running.
    /// Older releases left only a handoff marker.
    pub(super) fn remove_installed_stages(root: &Path, running: &semver::Version) {
        let Ok(entries) = std::fs::read_dir(root) else { return };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let mut fields = name.split('-');
            let (Some(tag), Some(pid), Some(stamp), None) = (fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
            let Ok(version) = semver::Version::parse(tag) else { continue };
            if pid.parse::<u32>().is_err() || stamp.parse::<u128>().is_err() {
                continue;
            }
            let dir = entry.path();
            let lease_path = dir.join(LEASE);
            let lease = match lease_path.symlink_metadata() {
                Ok(meta) if meta.is_file() && meta.len() == tag.len() as u64 => {
                    let Ok(mut lease) = std::fs::OpenOptions::new().read(true).write(true).open(lease_path) else { continue };
                    let mut saved = String::new();
                    if lease.try_lock().is_err() || lease.read_to_string(&mut saved).is_err() || saved != tag {
                        continue;
                    }
                    Some(lease)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                _ => continue,
            };
            let marker = dir.join(HANDOFF);
            let reclaim = match marker.symlink_metadata() {
                Ok(meta) => {
                    version <= *running
                        && meta.is_file()
                        && meta.len() == tag.len() as u64
                        && std::fs::read_to_string(marker).is_ok_and(|text| text == tag)
                }
                Err(error) => error.kind() == std::io::ErrorKind::NotFound && lease.is_some(),
            };
            if reclaim {
                drop(lease);
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    const MAX_BYTES: u64 = 512 * 1024 * 1024;

    pub(super) fn verified_copy(cache: &Path, dest: &Path, digest: &str) -> bool {
        let Ok(meta) = cache.symlink_metadata() else { return false };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BYTES {
            return false;
        }
        let Ok(source) = std::fs::File::open(cache) else { return false };
        // Never follow a pre-existing destination link or truncate a file
        // another attempt owns. Do not copy executable bits from a cache.
        let Ok(mut out) = std::fs::File::create_new(dest) else { return false };
        let copied = std::io::copy(&mut source.take(meta.len() + 1), &mut out).is_ok_and(|n| n == meta.len()) && out.sync_all().is_ok();
        drop(out);
        if copied && matches_digest(dest, digest) {
            return true;
        }
        let _ = std::fs::remove_file(dest);
        false
    }

    fn download(
        agent: &ureq::Agent,
        asset: &Asset,
        file: &Path,
        ctx: &egui::Context,
        status: &Arc<Mutex<Status>>,
        version: &str,
    ) -> Result<(), String> {
        if !is_release_download(&asset.url) {
            return Err(format!("{} is not one of Nocturne's release files", asset.url));
        }
        let mut response = agent.get(&asset.url).call().map_err(|e| e.to_string())?;
        let total = asset.size.or_else(|| response.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()));
        let mut shown = 0u64;
        set(status, ctx, Status::Downloading { version: version.into(), done: 0, total });
        receive(&mut response.body_mut().as_reader(), file, total, |done| {
            if done - shown >= 1 << 20 {
                shown = done;
                set(status, ctx, Status::Downloading { version: version.into(), done, total });
            }
        })
    }

    pub(super) fn receive(reader: &mut impl Read, file: &Path, total: Option<u64>, mut progress: impl FnMut(u64)) -> Result<(), String> {
        let limit = total.unwrap_or(MAX_BYTES);
        if limit == 0 || limit > MAX_BYTES {
            return Err("unexpected release file size".into());
        }
        // Only a fully received, synced and verified file can be promoted to
        // download.bin by run(). Keep an earlier verified cache intact on EOF.
        let mut out = std::fs::File::create_new(file).map_err(|e| e.to_string())?;
        let received = (|| {
            let mut buf = vec![0u8; 256 * 1024];
            let mut done = 0u64;
            loop {
                let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                done += n as u64;
                if done > limit {
                    return Err("release file exceeds the download limit".into());
                }
                out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                progress(done);
            }
            if done == 0 || total.is_some_and(|n| n != done) {
                return Err("the download stopped before the package was complete".into());
            }
            out.sync_all().map_err(|e| e.to_string())
        })();
        drop(out);
        if received.is_err() {
            let _ = std::fs::remove_file(file);
        }
        received
    }

    /// Puts the verified file where it goes, or starts the script that will once the window
    /// has closed.
    fn prepare(install: Install, file: &Path, dir: &Path, version: &str, expected: &str) -> Result<Status, String> {
        let pid = std::process::id();
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let version = version.to_owned();
        match install {
            Install::WindowsMsi => {
                let script = dir.join("install.cmd");
                std::fs::write(&script, msi_script(pid, file, &exe, expected)).map_err(|e| e.to_string())?;
                run_cmd(&script)?;
                Ok(Status::Restart { version })
            }
            Install::WindowsPortable => {
                let unpacked = dir.join("unpacked");
                std::fs::create_dir(&unpacked).map_err(|e| e.to_string())?;
                unzip(file, &unpacked)?;
                let root = unpacked_root(&unpacked);
                let app_hash = sha256_file(&root.join("nocturne.exe")).map_err(|e| e.to_string())?;
                let cli_hash = sha256_file(&root.join("nocturne-cli.exe")).map_err(|e| e.to_string())?;
                let folder = exe.parent().ok_or("Nocturne's folder is unknown")?;
                let script = dir.join("install.cmd");
                std::fs::write(&script, portable_script(pid, &root, folder, &exe, &app_hash, &cli_hash)).map_err(|e| e.to_string())?;
                run_cmd(&script)?;
                Ok(Status::Restart { version })
            }
            Install::LinuxAppImage => {
                let target = running_appimage(&exe).ok_or("this AppImage's path is unknown")?;
                // Next to the old one, so putting it in place is a rename on the same disk.
                let stamp = dir.file_name().and_then(|n| n.to_str()).ok_or("missing staging folder name")?;
                let new = target.with_file_name(format!(".nocturne-{stamp}.AppImage.new"));
                if !verified_copy(file, &new, expected) {
                    return Err(format!("cannot stage a verified AppImage next to {}", target.display()));
                }
                let staged = (|| {
                    let script = dir.join("install.sh");
                    std::fs::write(&script, appimage_script(pid, &new, &target, expected)).map_err(|e| e.to_string())?;
                    run_sh(&script)
                })();
                if let Err(error) = staged {
                    let _ = std::fs::remove_file(&new);
                    return Err(error);
                }
                Ok(Status::Restart { version })
            }
            Install::MacApp => {
                let bundle = bundle_of(&exe).ok_or("Nocturne's app bundle is unknown")?;
                let script = dir.join("install.sh");
                std::fs::write(&script, mac_script(pid, file, &bundle, expected)).map_err(|e| e.to_string())?;
                run_sh(&script)?;
                Ok(Status::Restart { version })
            }
            Install::LinuxDeb | Install::LinuxRpm => {
                std::process::Command::new("xdg-open").arg(file).spawn().map_err(|e| e.to_string())?;
                Ok(Status::Handed { version, file: file.to_path_buf() })
            }
            Install::Other => Ok(Status::Manual { version }),
        }
    }

    fn run_sh(script: &Path) -> Result<(), String> {
        std::process::Command::new("/bin/sh")
            .arg(script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn run_cmd(script: &Path) -> Result<(), String> {
        let mut command = std::process::Command::new("cmd");
        command.args(["/D", "/V:OFF", "/C"]).arg(script);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: the batch file waits in the background, not in a console window.
            command.creation_flags(0x0800_0000);
        }
        command.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub use net::start;

/// Automatic checks may only request Download. Install is requested by the
/// Updates panel after an explicit user action and a clean preflight.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Download,
    Install,
}

/// Builds without a downloader (the web, Android) cannot install an update themselves.
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub fn start(ctx: egui::Context, status: std::sync::Arc<std::sync::Mutex<Status>>, _approved: semver::Version, _action: Action) {
    if let Ok(mut s) = status.lock() {
        *s = Status::Manual { version: String::new() };
    }
    ctx.open_url(egui::OpenUrl::new_tab(crate::backstage::LATEST_RELEASE));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub's answer for v0.0.8, cut down to the fields used. Real data, not made up.
    const RELEASE: &str = include_str!("../tests/fixtures/release-latest.json");
    const SUMS: &str = "3db9d6248d84d08a57e76052944215c1c01c66a1bc47f4b5ec327ddbb8c6b825  nocturne-0.0.8-windows-x64.msi\n\
                        a2c7d71e9b452c172ca6db899368118619bfead70f95b502dccc7785272f9a2c  nocturne-0.0.8-windows-x64-portable.zip\n";

    fn release() -> Release {
        parse_release(&serde_json::from_str(RELEASE).expect("fixture parses")).expect("a release")
    }

    #[test]
    fn a_release_answer_gives_its_version_and_files() {
        let r = release();
        assert_eq!(r.version, semver::Version::new(0, 0, 8));
        assert_eq!(r.page, "https://github.com/antimajorana/Nocturne/releases/tag/v0.0.8");
        assert!(r.assets.iter().any(|a| a.name == "SHA256SUMS.txt"));
        let msi = r.assets.iter().find(|a| a.name.ends_with(".msi")).expect("msi");
        assert!(msi.url.starts_with("https://github.com/antimajorana/Nocturne/releases/download/v0.0.8/"));
        assert_eq!(msi.size, Some(71_909_664));
        assert_eq!(
            msi.sha256.as_deref(),
            Some("3db9d6248d84d08a57e76052944215c1c01c66a1bc47f4b5ec327ddbb8c6b825"),
            "the digest GitHub gives with the file"
        );
    }

    #[test]
    fn only_nocturne_release_files_are_downloaded() {
        assert!(is_release_download("https://github.com/antimajorana/Nocturne/releases/download/v0.0.8/SHA256SUMS.txt"));
        assert!(!is_release_download("https://github.com/someone-else/nocturne/releases/download/v0.0.8/x.msi"));
        assert!(!is_release_download("https://example.com/antimajorana/Nocturne/releases/download/v1/x.msi"));
        assert!(!is_release_download("http://github.com/antimajorana/Nocturne/releases/download/v1/x.msi"));
        assert!(!is_release_download("https://github.com/antimajorana/Nocturne/releases/download/../../x"));
        assert!(!is_release_download("https://github.com/antimajorana/Nocturne/releases/download/"));
        // A file in the answer that is not one of Nocturne's downloads is left out of the release.
        let mut json: serde_json::Value = serde_json::from_str(RELEASE).expect("fixture parses");
        json["assets"][0]["browser_download_url"] = "https://example.com/evil.AppImage".into();
        let r = parse_release(&json).expect("a release");
        assert_eq!(r.assets.len(), release().assets.len() - 1);
        assert!(r.assets.iter().all(|a| is_release_download(&a.url)));
    }

    #[test]
    fn background_updates_only_consider_stable_exact_release_assets() {
        let mut json: serde_json::Value = serde_json::from_str(RELEASE).expect("fixture");
        for (key, value) in
            [("prerelease", serde_json::json!(true)), ("draft", serde_json::json!(true)), ("tag_name", serde_json::json!("v2.0.0-rc.1"))]
        {
            let mut invalid = json.clone();
            invalid[key] = value;
            assert!(parse_release(&invalid).is_none());
        }
        let has_image = |json: &serde_json::Value| asset_for(Install::LinuxAppImage, "x86_64", &parse_release(json).expect("metadata")).is_some();
        assert!(has_image(&json));
        json["assets"][0]["name"] = "../nocturne-0.0.8-linux-x86_64.AppImage".into();
        assert!(!has_image(&json));
        json["assets"][0]["name"] = "nocturne-0.0.8-linux-x86_64.AppImage".into();
        json["assets"][0]["browser_download_url"] = format!("{DOWNLOADS}v0.0.9/nocturne-0.0.8-linux-x86_64.AppImage").into();
        assert!(!has_image(&json));
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn staged_downloads_are_isolated_and_reverified_before_installation() {
        let temp = nocturne_store::testing::TempDir::new("download-test");
        let (dir, first_lease) = net::staging_folder(temp.path(), "0.0.8").expect("private staging folder");
        let cache = temp.path().join("download.bin");
        let dest = dir.join("package");
        std::fs::write(&cache, RELEASE).expect("write fixture");
        let expected = sha256_file(&cache).expect("checksum");
        assert!(net::verified_copy(&cache, &dest, &expected));
        let (next, second_lease) = net::staging_folder(temp.path(), "0.0.8").expect("second staging folder");
        std::fs::write(&cache, "changed after download").expect("damage cache");
        assert!(!net::verified_copy(&cache, &next.join("package"), &expected));
        assert!(!next.join("package").exists());
        assert!(matches_digest(&dest, &expected));
        let (future, third_lease) = net::staging_folder(temp.path(), "0.0.9").expect("later package");
        net::mark_handoff(&future, "0.0.9").expect("handed off");
        net::mark_handoff(&dir, "0.0.8").expect("installed");
        drop((first_lease, second_lease, third_lease));
        let unmanaged = temp.path().join("0.0.7-42-55");
        std::fs::create_dir(&unmanaged).expect("unmanaged folder");
        net::remove_installed_stages(temp.path(), &semver::Version::new(0, 0, 8));
        assert!(!dir.exists() && !next.exists());
        assert!(future.is_dir() && unmanaged.is_dir() && cache.is_file());
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn retry_reclaims_interrupted_transfers_without_disturbing_an_active_download() {
        let temp = nocturne_store::testing::TempDir::new("update-retry");
        let (dir, lease) = net::staging_folder(temp.path(), "4.0.0").expect("stage");
        let package = dir.join("nocturne-4.0.0-linux-x86_64.AppImage");
        std::fs::write(&package, RELEASE).expect("interrupted transfer");
        let running = semver::Version::new(1, 0, 0);
        net::remove_installed_stages(temp.path(), &running);
        assert!(package.is_file(), "active download must stay intact");
        drop(lease);
        net::remove_installed_stages(temp.path(), &running);
        assert!(!dir.exists(), "an interrupted download is reclaimed before retry");
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn truncated_or_excess_downloads_never_replace_an_existing_package() {
        let temp = nocturne_store::testing::TempDir::new("update-length");
        let cache = temp.path().join("download.bin");
        std::fs::write(&cache, RELEASE).expect("cached file");
        let digest = sha256_file(&cache).expect("checksum");
        let package = temp.path().join("package");
        let bytes = RELEASE.as_bytes();
        let size = bytes.len() as u64;
        for total in [0, size - 1, size + 1, u64::MAX] {
            let mut input = std::fs::File::open(&cache).expect("source");
            assert!(net::receive(&mut input, &package, Some(total), |_| {}).is_err());
            assert!(!package.exists());
            assert!(matches_digest(&cache, &digest));
        }
        let mut done = 0;
        net::receive(&mut std::fs::File::open(&cache).expect("source"), &package, Some(size), |n| done = n).expect("download");
        assert_eq!(done, size);
        assert!(matches_digest(&package, &digest));
        std::fs::write(&cache, "changed").expect("tamper");
        assert!(!net::verified_copy(&cache, &package, &digest), "never overwrite an existing destination");
        assert!(matches_digest(&package, &digest));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn linked_update_cache_and_destination_are_never_used() {
        let temp = nocturne_store::testing::TempDir::new("update-link");
        let file = temp.path().join("personal");
        std::fs::write(&file, RELEASE).expect("file");
        let digest = sha256_file(&file).expect("checksum");
        let link = temp.path().join("download.bin");
        std::os::unix::fs::symlink(&file, &link).expect("link");
        assert!(!net::verified_copy(&link, &temp.path().join("stage"), &digest));
        assert!(!net::verified_copy(&file, &link, &digest));
        assert!(matches_digest(&file, &digest));
    }

    #[test]
    fn downloads_go_to_a_folder_of_this_users_own() {
        let dir = nocturne_store::testing::TempDir::new("update-download-root");
        // Path::is_absolute uses the host's rules, even when testing the Linux policy.
        let root = dir.path().canonicalize().expect("absolute test folder");
        let temp = root.join("temp");
        let home = root.join("home");
        let cache = home.join(".c");
        assert_eq!(download_root("linux", &temp, Some(cache.clone()), Some(home.clone())), cache.join("nocturne-update"));
        assert_eq!(download_root("linux", &temp, None, Some(home.clone())), home.join(".cache").join("nocturne-update"));
        assert_eq!(download_root("linux", &temp, Some("relative".into()), Some(home.clone())), home.join(".cache").join("nocturne-update"));
        assert_eq!(download_root("linux", &temp, Some("relative".into()), None), temp.join("nocturne-update"));
        assert_eq!(download_root("linux", &temp, None, Some("relative".into())), temp.join("nocturne-update"));
        assert_eq!(download_root("linux", &temp, None, None), temp.join("nocturne-update"));
        for os in ["windows", "macos"] {
            assert_eq!(download_root(os, &temp, Some(cache.clone()), Some(home.clone())), temp.join("nocturne-update"));
        }
    }

    #[test]
    fn only_a_higher_version_is_newer() {
        let v = semver::Version::new(0, 0, 12);
        assert!(is_newer(&v, "0.0.11"));
        assert!(!is_newer(&v, "0.0.12"));
        assert!(!is_newer(&v, "0.0.13"));
        assert!(is_newer(&v, "not a version"));
        assert_eq!(parse_version("v1.2.3"), Some(semver::Version::new(1, 2, 3)));
    }

    #[test]
    fn each_install_gets_its_own_file() {
        let r = release();
        let name = |i: Install, arch: &str| asset_for(i, arch, &r).map(|a| a.name.clone());
        assert_eq!(name(Install::WindowsMsi, "x86_64").as_deref(), Some("nocturne-0.0.8-windows-x64.msi"));
        assert_eq!(name(Install::WindowsPortable, "x86_64").as_deref(), Some("nocturne-0.0.8-windows-x64-portable.zip"));
        assert_eq!(name(Install::LinuxAppImage, "x86_64").as_deref(), Some("nocturne-0.0.8-linux-x86_64.AppImage"));
        assert_eq!(name(Install::LinuxDeb, "x86_64").as_deref(), Some("nocturne-0.0.8-linux-x86_64.deb"));
        assert_eq!(name(Install::LinuxRpm, "x86_64").as_deref(), Some("nocturne-0.0.8-linux-x86_64.rpm"));
        // v0.0.8 had no ARM Linux or macOS files: those installs are sent to the releases page.
        assert_eq!(name(Install::LinuxAppImage, "aarch64"), None);
        assert_eq!(name(Install::MacApp, "aarch64"), None);
        assert_eq!(name(Install::WindowsMsi, "aarch64"), None);
        assert_eq!(name(Install::Other, "x86_64"), None);
    }

    #[test]
    fn inherited_appimage_environment_cannot_redirect_a_separate_install() {
        let temp = nocturne_store::testing::TempDir::new("appimage-source");
        let root = temp.path().canonicalize().expect("folder");
        let mount = root.join("mount");
        let packaged = mount.join("usr/bin/nocturne");
        let image = root.join("Nocturne.AppImage");
        std::fs::create_dir_all(mount.join("usr/bin")).expect("mount");
        std::fs::write(&image, RELEASE).expect("image");
        std::fs::write(&packaged, RELEASE).expect("executable");
        assert_eq!(appimage_for(&packaged, &mount, &image).as_deref(), Some(image.as_path()));
        assert!(appimage_for(Path::new("/usr/bin/nocturne"), &mount, &image).is_none());
    }

    #[test]
    fn the_install_kind_follows_where_nocturne_runs_from() {
        let windows = |exe: &str| Machine { os: "windows", exe: exe.into(), program_files: vec![r"C:\Program Files".into()], ..Machine::default() };
        assert_eq!(Install::of(&windows(r"C:\Program Files\Nocturne\nocturne.exe")), Install::WindowsMsi);
        assert_eq!(Install::of(&windows(r"c:\program files\Nocturne\nocturne.exe")), Install::WindowsMsi);
        assert_eq!(Install::of(&windows(r"\\?\C:\Program Files\Nocturne\nocturne.exe")), Install::WindowsMsi);
        assert_eq!(Install::of(&windows(r"C:\Program Files Extra\nocturne.exe")), Install::WindowsPortable);
        assert_eq!(Install::of(&windows(r"D:\Tools\nocturne\nocturne.exe")), Install::WindowsPortable);
        let linux = |exe: &str, appimage: Option<&str>, debian: bool, redhat: bool| Machine {
            os: "linux",
            exe: exe.into(),
            appimage: appimage.map(PathBuf::from),
            debian,
            redhat,
            ..Machine::default()
        };
        assert_eq!(Install::of(&linux("/tmp/.mount_x/usr/bin/nocturne", Some("/home/a/Nocturne.AppImage"), true, false)), Install::LinuxAppImage);
        assert_eq!(Install::of(&linux("/usr/bin/nocturne", None, true, false)), Install::LinuxDeb);
        assert_eq!(Install::of(&linux("/usr/bin/nocturne", None, false, true)), Install::LinuxRpm);
        assert_eq!(Install::of(&linux("/home/a/nocturne/nocturne", None, true, false)), Install::Other);
        let mac = Machine { os: "macos", exe: "/Applications/Nocturne.app/Contents/MacOS/nocturne".into(), ..Machine::default() };
        assert_eq!(Install::of(&mac), Install::MacApp);
        assert_eq!(bundle_of(&mac.exe), Some(PathBuf::from("/Applications/Nocturne.app")));
        assert_eq!(bundle_of(Path::new("/Applications/Other.app/Contents/Resources/bin/nocturne")), None);
        assert_eq!(Install::of(&Machine { os: "macos", exe: "/Users/a/target/release/nocturne".into(), ..Machine::default() }), Install::Other);
    }

    #[test]
    fn the_checksum_list_gives_each_files_digest() {
        assert_eq!(
            sha256_from_sums(SUMS, "nocturne-0.0.8-windows-x64.msi").as_deref(),
            Some("3db9d6248d84d08a57e76052944215c1c01c66a1bc47f4b5ec327ddbb8c6b825")
        );
        assert_eq!(sha256_from_sums(SUMS, "nocturne-0.0.8-windows-x64"), None);
        assert_eq!(sha256_from_sums("abc *f.zip\n", "f.zip"), None, "not a digest");
        let starred = "A2C7D71E9B452C172CA6DB899368118619BFEAD70F95B502DCCC7785272F9A2C *f.zip";
        assert_eq!(sha256_from_sums(starred, "f.zip").as_deref(), Some("a2c7d71e9b452c172ca6db899368118619bfead70f95b502dccc7785272f9a2c"));
    }

    #[test]
    fn a_files_digest_is_its_sha256() {
        let dir = nocturne_store::testing::TempDir::new("update-sha256");
        let file = dir.path().join("abc.txt");
        std::fs::write(&file, b"abc").expect("write");
        assert_eq!(sha256_file(&file).expect("hash"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn a_zip_unpacks_inside_its_folder_only() {
        use std::io::Write;
        let dir = nocturne_store::testing::TempDir::new("update-unzip");
        let zip_path = dir.path().join("portable.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zip_path).expect("zip"));
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("nocturne-1.0.0-windows-x64-portable/nocturne.exe", opts).expect("entry");
            w.write_all(b"new exe").expect("write");
            w.start_file("nocturne-1.0.0-windows-x64-portable/demo/a.txt", opts).expect("entry");
            w.write_all(b"a").expect("write");
            w.start_file("../escaped.txt", opts).expect("entry");
            w.write_all(b"no").expect("write");
            w.finish().expect("finish");
        }
        let out = dir.path().join("out");
        unzip(&zip_path, &out).expect("unzip");
        let root = unpacked_root(&out);
        assert_eq!(root, out.join("nocturne-1.0.0-windows-x64-portable"));
        assert_eq!(std::fs::read(root.join("nocturne.exe")).expect("exe"), b"new exe");
        assert!(root.join("demo/a.txt").is_file());
        assert!(!dir.path().join("escaped.txt").exists(), "an entry naming a parent folder is skipped");
    }

    #[test]
    fn paths_in_scripts_keep_spaces_quotes_and_percent_signs() {
        assert_eq!(sh_quote(Path::new("/home/a b/it's.AppImage")), r"'/home/a b/it'\''s.AppImage'");
        assert_eq!(cmd_quote(Path::new(r"C:\Users\100% me\x.msi")), r#""C:\Users\100%% me\x.msi""#);
        let hash = "a".repeat(64);
        let msi = msi_script(42, Path::new(r"C:\T\n.msi"), Path::new(r"C:\Program Files\Nocturne\nocturne.exe"), &hash);
        assert!(msi.contains("PID eq 42"), "{msi}");
        assert!(msi.contains(r#"msiexec /i "C:\T\n.msi" /passive /norestart"#), "{msi}");
        assert!(msi.ends_with("start \"\" \"C:\\Program Files\\Nocturne\\nocturne.exe\"\r\n"), "{msi}");
        let portable = portable_script(7, Path::new(r"C:\T\u\p"), Path::new(r"D:\nc"), Path::new(r"D:\nc\nocturne.exe"), &hash, &hash);
        assert!(msi.contains("Get-FileHash") && msi.contains("3010") && msi.contains("if errorlevel 1 exit /b 1"));
        assert!(portable.contains("Get-FileHash") && portable.contains("$undo.GetEnumerator()"));
        assert!(portable.contains("if errorlevel 1 exit /b 1"));
        let mac = mac_script(9, Path::new("/tmp/N.dmg"), Path::new("/Applications/Nocturne.app"), "0");
        assert!(mac.contains("kill -0 9"), "{mac}");
        assert!(mac.contains(r#"ditto "$src" "$stage/new.app""#), "{mac}");
        assert!(mac.contains("mktemp -d ") && mac.contains(".nocturne-update.XXXXXXXX"));
        assert!(!mac.contains("Nocturne.app.old") && !mac.contains("Nocturne.app.new"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn deferred_appimage_swap_rejects_changed_bytes_and_restores_an_immediate_launch_failure() {
        use std::os::unix::fs::PermissionsExt;
        let temp = nocturne_store::testing::TempDir::new("update-appimage-retry");
        let target = temp.path().join("old image");
        let new = temp.path().join("new image");
        let old = "#!/bin/sh\nexit 0\n";
        std::fs::write(&target, old).expect("previous");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("permissions");
        std::fs::write(&new, RELEASE).expect("staged file");
        let digest = sha256_file(&new).expect("checksum");
        std::fs::write(&new, "#!/bin/sh\nexit 1\n").expect("changed");
        // Use the PID of a process that has already exited.
        let mut ended = std::process::Command::new("/bin/sh").arg("-c").arg("exit 0").spawn().expect("shell");
        let pid = ended.id();
        ended.wait().expect("wait");
        let run = |hash: &str| std::process::Command::new("/bin/sh").arg("-c").arg(appimage_script(pid, &new, &target, hash)).status().expect("run");
        assert!(!run(&digest).success());
        assert_eq!(std::fs::read_to_string(&target).expect("previous"), old);
        let digest = sha256_file(&new).expect("checksum");
        assert!(run(&digest).success());
        assert_eq!(std::fs::read_to_string(&target).expect("restored"), old);
    }

    /// The AppImage script really waits for the old process, swaps the file and starts the new
    /// one: run with real files and a real shell.
    #[cfg(unix)]
    #[test]
    fn the_appimage_script_waits_then_swaps_and_starts_the_new_file() {
        let dir = nocturne_store::testing::TempDir::new("update-appimage");
        let target = dir.path().join("Nocturne one.AppImage");
        let marker = dir.path().join("started");
        std::fs::write(&target, "old").expect("old");
        let new = dir.path().join("Nocturne one.AppImage.new");
        std::fs::write(&new, format!("#!/bin/sh\necho new > {}\n", sh_quote(&marker))).expect("new");
        // A process that is still running for a moment stands for the window being closed.
        // It is reaped on a thread of its own, or it would linger as a zombie that `kill -0`
        // still finds.
        let mut waiting = std::process::Command::new("sleep").arg("1").spawn().expect("sleep");
        let pid = waiting.id();
        let reaper = std::thread::spawn(move || waiting.wait());
        let script = dir.path().join("install.sh");
        let hash = sha256_file(&new).expect("checksum");
        std::fs::write(&script, appimage_script(pid, &new, &target, &hash)).expect("script");
        let started = std::time::Instant::now();
        let status = std::process::Command::new("/bin/sh").arg(&script).status().expect("run");
        let _ = reaper.join();
        assert!(status.success());
        assert!(started.elapsed() >= std::time::Duration::from_millis(500), "it waited for the old process");
        assert!(!new.exists(), "the new file was moved into place");
        assert_eq!(std::fs::read_to_string(&marker).expect("the new AppImage ran").trim(), "new");
    }
}
