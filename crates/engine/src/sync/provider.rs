//! Provider selection is independent of kDrive credentials and preferences.
//! One setting switches the active provider. Disconnecting never enables another.
use super::{DriveDocument, DriveFile, KDRIVE_TOKEN_KEY, SecretStore, SyncConfig, SyncError, SyncHttpClient};
use nocturne_store::Settings;
use std::path::Path;
use std::sync::OnceLock;

const KEY: &str = "sync_provider";
const FILES: &str = "files:";

type OpenDocument = fn(&str) -> Result<Box<dyn DriveDocument>, SyncError>;

struct DocumentAccess {
    open: OpenDocument,
    forget: fn(&str),
}
static DOCUMENTS: OnceLock<DocumentAccess> = OnceLock::new();

pub fn register_drive_opener(open: OpenDocument, forget: fn(&str)) {
    let _ = DOCUMENTS.set(DocumentAccess { open, forget });
}

pub fn forget_drive_grant(document: &str) {
    if let Some(key) = document.strip_prefix(FILES)
        && let Some(access) = DOCUMENTS.get()
    {
        (access.forget)(key);
    }
}

pub fn drive_available() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows")) || DOCUMENTS.get().is_some()
}

pub fn drive_library_key(root: &Path) -> String {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.into());
    super::sha256_bytes(canonical.as_os_str().as_encoded_bytes())
}

pub(crate) fn open_drive_document(document: &str, root: &Path) -> Result<Box<dyn DriveDocument>, SyncError> {
    if let Some(key) = document.strip_prefix(FILES) {
        let access = DOCUMENTS.get().ok_or_else(|| SyncError::Unsupported("Select this document on the current device.".into()))?;
        if key.is_empty() || key.len() > 128 || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(SyncError::NotConfigured("Choose the sync document again in Files.".into()));
        }
        return (access.open)(key);
    }
    if !cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows")) {
        return Err(SyncError::Unsupported("Choose a sync document with the system file picker.".into()));
    }
    let path = Path::new(document);
    if !path.is_absolute() {
        return Err(SyncError::NotConfigured("Choose a Google Drive sync document.".into()));
    }
    Ok(Box::new(DriveFile::open(path, root)?))
}

#[derive(Clone, PartialEq, Eq)]
pub enum SyncProvider {
    KDrive,
    GoogleDrive { document: String, auto_sync: bool, library: String, archive_id: String },
    Off,
}

impl SyncProvider {
    pub fn load(settings: &Settings) -> Self {
        match settings.get(KEY).as_deref() {
            None | Some("kdrive") => Self::KDrive,
            Some("off") => Self::Off,
            Some(encoded) => match serde_json::from_str::<(String, bool, String, String)>(encoded) {
                Ok((document, auto_sync, library, archive_id)) if !document.is_empty() && !library.is_empty() && !archive_id.is_empty() => {
                    Self::GoogleDrive { document, auto_sync, library, archive_id }
                }
                _ => Self::Off,
            },
        }
    }

    pub(crate) fn save(&self, settings: &Settings) -> Result<(), SyncError> {
        let previous = Self::load(settings);
        if &previous == self {
            return Ok(());
        }
        let value = match self {
            Self::KDrive => "kdrive".into(),
            Self::Off => "off".into(),
            Self::GoogleDrive { document, auto_sync, library, archive_id } => {
                serde_json::to_string(&(document, auto_sync, library, archive_id)).map_err(|e| SyncError::Io(e.to_string()))?
            }
        };
        settings.set(KEY, &value).map_err(|e| SyncError::Io(e.to_string()))?;
        if let Self::GoogleDrive { document, .. } = previous
            && !matches!(self, Self::GoogleDrive { document: current, .. } if current == &document)
        {
            forget_drive_grant(&document);
        }
        Ok(())
    }

    pub fn configured(&self, root: &Path, http: &dyn SyncHttpClient, secrets: &dyn SecretStore) -> bool {
        match self {
            Self::Off => false,
            Self::GoogleDrive { library, .. } => drive_available() && *library == drive_library_key(root),
            Self::KDrive => http.is_supported() && secrets.is_supported() && secrets.get_secret(KDRIVE_TOKEN_KEY).ok().flatten().is_some(),
        }
    }

    /// Keep the background scheduler separate from saved kDrive preferences.
    pub fn active_config(settings: &Settings) -> SyncConfig {
        let mut cfg = SyncConfig::load(settings);
        match Self::load(settings) {
            Self::KDrive => (),
            Self::Off => cfg.auto_sync = false,
            Self::GoogleDrive { auto_sync, .. } => {
                cfg.auto_sync = auto_sync;
                cfg.propagate_deletes = false;
            }
        }
        cfg
    }
}
