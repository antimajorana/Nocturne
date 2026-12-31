//! Optional, local-only crash markers. Never serialize a panic payload, location,
//! backtrace, session ID, file name, device ID or clipboard into a report.
use nocturne_store::Settings;
use std::path::PathBuf;

pub(crate) const CONSENT: &str = "keep_crash_marker";

fn marker(settings: &Settings) -> PathBuf {
    settings.path().with_extension("last-panic")
}

fn record(settings: &Settings) {
    if settings.get(CONSENT).as_deref() == Some("true") {
        let _ = std::fs::write(marker(settings), env!("CARGO_PKG_VERSION"));
    }
}

/// Install once in each native host, after its existing local diagnostics hook.
pub fn install(settings: Settings) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record(&settings);
        previous(info);
    }));
}

pub(crate) fn forget(settings: &Settings) -> std::io::Result<()> {
    match std::fs::remove_file(marker(settings)) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(crate) fn last_panic(settings: &Settings) -> Option<String> {
    let path = marker(settings);
    if settings.get(CONSENT).as_deref() != Some("true") || std::fs::metadata(&path).ok()?.len() > 40 {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    // Accept numeric release versions only. A tampered marker cannot inject text.
    let v = semver::Version::parse(&raw).ok()?;
    (v.pre.is_empty() && v.build.is_empty()).then(|| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crash_reports_are_opt_in_and_only_include_a_version() {
        let dir = nocturne_store::testing::TempDir::new("safe-panic-marker");
        let s = Settings::at(dir.path().join("settings.toml"));
        record(&s);
        assert!(!marker(&s).exists());
        s.set(CONSENT, "true").expect("consent");
        record(&s);
        assert_eq!(last_panic(&s).as_deref(), Some(env!("CARGO_PKG_VERSION")));
        for input in ["1.0.0+private", "0.0.28\nsecret document", "private/path"] {
            std::fs::write(marker(&s), input).expect("marker");
            assert!(last_panic(&s).is_none());
        }
        forget(&s).expect("delete");
        assert!(!marker(&s).exists());
    }
}
