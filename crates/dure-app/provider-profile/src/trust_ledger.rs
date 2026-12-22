//! The entries Dure itself added to a provider's trusted folders, so that it
//! can take back those and never one the person made.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::read_settings_file;
use crate::trust_file::{LOCK_WAIT, TrustFile};

const MAX_LEDGER_BYTES: u64 = 4 * 1024 * 1024;
const CLAIMS: &str = "entries";

/// Longer than for settings: whoever holds the ledger may itself be waiting for
/// those.
const LEDGER_WAIT: Duration = LOCK_WAIT.saturating_mul(3);

/// One entry Dure added for a worktree, and the folder it was added for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Claim {
    pub(crate) settings: PathBuf,
    /// The entry's text, the worktree's canonical path.
    pub(crate) entry: String,
    /// The main folder of the repository whose trust it took on.
    repository: PathBuf,
    device: u64,
    inode: u64,
}

impl Claim {
    pub(crate) fn new(settings: &Path, entry: &str, repository: &Path) -> Result<Self, String> {
        let folder = std::fs::symlink_metadata(entry).map_err(|error| error.to_string())?;
        Ok(Self {
            settings: settings.into(),
            entry: entry.into(),
            repository: repository.into(),
            device: folder.dev(),
            inode: folder.ino(),
        })
    }

    /// Whether the entry still names the folder it was added for: the same
    /// directory, which the recorded repository still names as its worktree.
    pub(crate) fn holds(&self) -> bool {
        std::fs::symlink_metadata(&self.entry).is_ok_and(|folder| {
            folder.is_dir() && (folder.dev(), folder.ino()) == (self.device, self.inode)
        }) && dure_git_checkout::linked_worktree_repository(Path::new(&self.entry)).as_ref()
            == Some(&self.repository)
    }
}

/// The ledger in Dure's home, locked for as long as this lives. Whoever also
/// writes the provider's settings takes this lock first.
pub(crate) struct TrustLedger {
    path: PathBuf,
    _lock: File,
}

impl TrustLedger {
    /// None when Dure never added an entry.
    pub(crate) fn existing(dure_home: &Path) -> Result<Option<Self>, String> {
        let path = path(dure_home);
        if !path.try_exists().map_err(|error| error.to_string())? {
            return Ok(None);
        }
        let _lock = file(&path).lock(LEDGER_WAIT)?;
        Ok(Some(Self { path, _lock }))
    }

    pub(crate) fn open(dure_home: &Path) -> Result<Self, String> {
        let path = path(dure_home);
        let failed = |error: std::io::Error| format!("the trust ledger can't be made: {error}");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().ok_or("the trust ledger has no folder")?)
            .map_err(failed)?;
        let _lock = file(&path).lock(LEDGER_WAIT)?;
        if !path.try_exists().map_err(failed)? {
            // Under the lock, so a leftover is from a write that was cut off.
            let new = path.with_extension("new");
            let mut empty = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&new)
                .map_err(failed)?;
            empty.write_all(b"{\"entries\": []}\n").map_err(failed)?;
            empty.sync_all().map_err(failed)?;
            std::fs::rename(&new, &path).map_err(failed)?;
        }
        Ok(Self { path, _lock })
    }

    pub(crate) fn claims(&self) -> Result<Vec<Claim>, String> {
        let Some((source, _)) = read_settings_file(&self.path)? else {
            return Ok(Vec::new());
        };
        let document: Value = serde_json::from_slice(&source).map_err(|error| error.to_string())?;
        parse(&document)
    }

    pub(crate) fn add(&self, claim: &Claim) -> Result<(), String> {
        self.change(|claims| claims.push(claim.clone()))
    }

    pub(crate) fn remove(&self, claim: &Claim) -> Result<(), String> {
        self.change(|claims| claims.retain(|other| other != claim))
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Claim>)) -> Result<(), String> {
        let written = file(&self.path).edit_locked(
            || {},
            |document| {
                let mut claims = parse(document)?;
                change(&mut claims);
                document[CLAIMS] =
                    serde_json::to_value(claims).map_err(|error| error.to_string())?;
                Ok(true)
            },
        )?;
        written
            .then_some(())
            .ok_or_else(|| "the trust ledger is gone".into())
    }
}

fn path(dure_home: &Path) -> PathBuf {
    dure_home.join("worktree-trust/antigravity.json")
}

fn file(path: &Path) -> TrustFile<'_> {
    TrustFile {
        path,
        name: "Dure's trust ledger entries",
        max_bytes: MAX_LEDGER_BYTES,
    }
}

fn parse(document: &Value) -> Result<Vec<Claim>, String> {
    let claims = document
        .get(CLAIMS)
        .ok_or("the trust ledger has no entries list")?;
    Vec::deserialize(claims).map_err(|error| format!("the trust ledger is unreadable: {error}"))
}
