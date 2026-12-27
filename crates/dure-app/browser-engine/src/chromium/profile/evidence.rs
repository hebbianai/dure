//! Private, bounded records accompany the immutable native claim. Publication
//! is atomic and every record is bound to the browser instance in that claim.
use super::*;
use hmux_client::ProcessDescriptor;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::Read;
use std::ops::Deref;

pub(super) const LAUNCH: &str = "native-launch.json";
pub(super) const RESTART: &str = "native-recovery.json";
pub(super) const RECOVERY_BUSY: &str = "browser_profile_recovery_in_progress";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NativeClaim {
    pub schema_version: u32,
    pub profile_id: BrowserProfileIdV1,
    pub instance_id: BrowserInstanceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ProcessDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Launch {
    pub instance_id: BrowserInstanceId,
    pub process: Option<ProcessDescriptor>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Restart {
    pub claim_digest: String,
    pub boot: String,
}

pub(super) fn unconfirmed(reason: impl std::fmt::Debug) -> BrowserEngineError {
    #[cfg(test)]
    eprintln!("PROFILE_EVIDENCE_UNCONFIRMED: {reason:?}");
    let _ = reason;
    BrowserEngineError::before("browser_profile_recovery_unconfirmed")
}

pub(super) fn lock(file: &File, busy: &'static str) -> Result<(), BrowserEngineError> {
    // An OS lock complements the durable name. It fences live owners and
    // concurrent recovery; losing it alone never proves writer retirement.
    fs2::FileExt::try_lock_exclusive(file).map_err(|_| BrowserEngineError::before(busy))
}

/// A file whose exclusive lock ends when this guard drops.
///
/// On Unix the lock belongs to the open file description. A child spawned by
/// any backend thread shares it until exec. Closing this handle alone would leave
/// the lock with that child, and the next caller would see a busy state nobody
/// holds, so dropping the guard releases it explicitly. A backend crash skips
/// this and the kernel still releases the lock when the descriptor closes.
pub(super) struct LockedFile(File);

impl LockedFile {
    pub(super) fn acquire(file: File, busy: &'static str) -> Result<Self, BrowserEngineError> {
        lock(&file, busy)?;
        Ok(Self(file))
    }

    /// Takes over a file that already holds the lock, for a claim that had to
    /// be locked before its name became visible to other callers.
    pub(super) fn held(file: File) -> Self {
        Self(file)
    }
}

impl Deref for LockedFile {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for LockedFile {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Recheck the name without following a replacement link.
pub(super) fn named_file(file: &File, path: &Path) -> std::io::Result<Entry> {
    let owned = Entry::of(file)?;
    let current = Entry::at(path)?;
    if !owned.metadata().is_file()
        || !current.metadata().is_file()
        || current.is_link()
        || owned.id() != current.id()
    {
        return Err(std::io::Error::other("profile claim changed"));
    }
    Ok(owned)
}

pub(super) fn same_file(file: &File, path: &Path) -> Result<(), BrowserEngineError> {
    let owned = named_file(file, path).map_err(unconfirmed)?;
    if !owned.owner_only() || owned.links() != 1 {
        return Err(unconfirmed("claim identity changed"));
    }
    Ok(())
}

pub(super) fn open(path: &Path) -> Result<Option<File>, BrowserEngineError> {
    match open_without_following(path, OpenOptions::new().read(true).write(true)) {
        Ok(file) => {
            same_file(&file, path)?;
            Ok(Some(file))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unconfirmed(error)),
    }
}

pub(super) fn bytes(file: &File) -> Result<Vec<u8>, BrowserEngineError> {
    let mut bytes = Vec::new();
    file.take(16385)
        .read_to_end(&mut bytes)
        .map_err(unconfirmed)?;
    if bytes.len() > 16384 {
        return Err(unconfirmed("record too large"));
    }
    Ok(bytes)
}

pub(super) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, BrowserEngineError> {
    open(path)?
        .map(|file| serde_json::from_slice(&bytes(&file)?).map_err(unconfirmed))
        .transpose()
}

pub(super) fn publish(path: &Path, value: &impl Serialize) -> Result<(), BrowserEngineError> {
    let parent = path.parent().expect("private profile directory");
    let mut staged = stage_file(parent).map_err(unconfirmed)?;
    staged
        .write_all(&serde_json::to_vec(value).map_err(unconfirmed)?)
        .map_err(unconfirmed)?;
    staged.as_file().sync_all().map_err(unconfirmed)?;
    staged.persist(path).map_err(unconfirmed)?;
    sync_directory(parent).map_err(unconfirmed)
}

pub(super) fn clear_records(root: &Path) -> Result<(), BrowserEngineError> {
    for name in [LAUNCH, RESTART] {
        match fs::remove_file(root.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(unconfirmed(error)),
        }
    }
    Ok(())
}

pub(super) fn writers_retired(
    root: &Path,
    instance: &BrowserInstanceId,
) -> Result<bool, BrowserEngineError> {
    let launch: Launch = read(&root.join(LAUNCH))?.ok_or_else(|| unconfirmed("missing launch"))?;
    if launch.instance_id != *instance {
        return Err(unconfirmed("launch changed"));
    }
    let process = launch
        .process
        .ok_or_else(|| unconfirmed("launch publication incomplete"))?;
    session::writers_retired(&process)
}
