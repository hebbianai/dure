//! One entry added to a provider's own settings, and nothing else changed.

use std::fs::{File, Permissions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde_json::Value;

use super::{
    FaultInjection, OverlayTransaction, atomic_replace_regular_file, read_settings_file,
    require_owned_real_directory,
};

/// How long a write waits for another's to the same settings.
pub(crate) const LOCK_WAIT: Duration = Duration::from_secs(10);

/// A provider's settings file, and what its refusals call it.
#[derive(Clone, Copy)]
pub(crate) struct TrustFile<'a> {
    pub(crate) path: &'a Path,
    pub(crate) name: &'static str,
    pub(crate) max_bytes: u64,
}

impl TrustFile<'_> {
    /// Whether `edit` could write here now: the user's own readable file, under
    /// one name, in a real folder of theirs.
    pub(crate) fn takes_edits(self) -> bool {
        let own_folder = |folder| require_owned_real_directory(folder, "settings folder").is_ok();
        self.path.parent().is_some_and(own_folder)
            && matches!(read_settings_file(self.path), Ok(Some((source, generation)))
                if source.len() as u64 <= self.max_bytes
                    && generation.link_count == 1
                    && self.is_document(&source))
    }

    /// JSON, but for a provider that keeps TOML.
    fn is_document(self, source: &[u8]) -> bool {
        if self.path.extension().is_some_and(|kind| kind == "toml") {
            std::str::from_utf8(source).is_ok_and(|text| text.parse::<toml::Table>().is_ok())
        } else {
            serde_json::from_slice::<Value>(source).is_ok()
        }
    }

    /// `edit` for settings that aren't JSON: `change` makes the next text of the
    /// one it is given, or none to leave the file as it is.
    pub(crate) fn edit_text(
        self,
        change: impl FnOnce(&str) -> Result<Option<String>, String>,
    ) -> Result<bool, String> {
        if !self.path.try_exists().map_err(|error| error.to_string())? {
            return Ok(false);
        }
        let _lock = self.lock(LOCK_WAIT)?;
        self.replace_locked(
            || {},
            |source| {
                let source = std::str::from_utf8(source).map_err(|error| error.to_string())?;
                Ok(change(source)?.map(String::into_bytes))
            },
        )
    }

    /// Writes what `change` made of the document when it says it changed it,
    /// and says whether it wrote. A missing file stays missing. One that is not
    /// the user's own regular file under one name, or that changes meanwhile,
    /// is left as it is.
    pub(crate) fn edit(
        self,
        change: impl FnOnce(&mut Value) -> Result<bool, String>,
    ) -> Result<bool, String> {
        self.edit_with_hook(LOCK_WAIT, || {}, change)
    }

    pub(crate) fn edit_with_hook(
        self,
        lock_wait: Duration,
        before_publish: impl FnOnce(),
        change: impl FnOnce(&mut Value) -> Result<bool, String>,
    ) -> Result<bool, String> {
        if !self.path.try_exists().map_err(|error| error.to_string())? {
            return Ok(false);
        }
        let _lock = self.lock(lock_wait)?;
        self.edit_locked(before_publish, change)
    }

    /// Keeps other writers out until it is dropped. The lock is on the folder
    /// itself, so it needs no lock file among the provider's.
    pub(crate) fn lock(self, lock_wait: Duration) -> Result<File, String> {
        let name = self.name;
        let folder = self.path.parent().ok_or(format!("{name} have no folder"))?;
        let lock = File::open(require_owned_real_directory(folder, "settings folder")?)
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + lock_wait;
        while let Err(error) = lock.try_lock_exclusive() {
            if error.kind() != std::io::ErrorKind::WouldBlock || Instant::now() >= deadline {
                return Err(format!("{name} are in use: {error}"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(lock)
    }

    /// `edit` for a caller that holds the lock.
    pub(crate) fn edit_locked(
        self,
        before_publish: impl FnOnce(),
        change: impl FnOnce(&mut Value) -> Result<bool, String>,
    ) -> Result<bool, String> {
        self.replace_locked(before_publish, |source| {
            let mut document: Value =
                serde_json::from_slice(source).map_err(|error| error.to_string())?;
            if !change(&mut document)? {
                return Ok(None);
            }
            let mut next =
                serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
            if source.ends_with(b"\n") {
                next.push(b'\n');
            }
            Ok(Some(next))
        })
    }

    fn replace_locked(
        self,
        before_publish: impl FnOnce(),
        change: impl FnOnce(&[u8]) -> Result<Option<Vec<u8>>, String>,
    ) -> Result<bool, String> {
        let Self {
            path,
            name,
            max_bytes,
        } = self;
        let Some(before) = read_settings_file(path)? else {
            return Ok(false);
        };
        let (source, generation) = &before;
        if source.len() as u64 > max_bytes {
            return Err(format!("{name} are not a readable settings file"));
        }
        if generation.link_count != 1 {
            return Err(format!(
                "{name} have another hard link, which a new file would leave behind"
            ));
        }
        let Some(next) = change(source)? else {
            return Ok(false);
        };
        let mut transaction = OverlayTransaction::default();
        atomic_replace_regular_file(
            path,
            &mut transaction,
            &mut FaultInjection::default(),
            |file| {
                file.write_all(&next)
                    .and_then(|()| {
                        file.set_permissions(Permissions::from_mode(generation.mode & 0o7777))
                    })
                    .map_err(|error| error.to_string())
            },
            || {
                before_publish();
                if read_settings_file(path)?.as_ref() == Some(&before) {
                    Ok(())
                } else {
                    Err(format!("{name} changed meanwhile"))
                }
            },
        )?;
        // The file is in place. A backup that can't be removed is a leftover.
        let _ = transaction.commit();
        Ok(true)
    }
}
