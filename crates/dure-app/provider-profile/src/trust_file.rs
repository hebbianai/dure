//! One entry added to a provider's own settings, and nothing else changed.

use std::fs::File;
#[cfg(unix)]
use std::fs::Permissions;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde_json::Value;

use crate::platform::{new_private_file, private_folders};

use super::{
    FaultInjection, OverlayTransaction, atomic_replace_regular_file, changeable_by_others,
    name_in_folder, read_settings_file, require_owned_real_directory,
};

/// Use the same spelling as the provider and Git, including when the
/// caller supplied the verbatim drive path returned by Rust on Windows.
pub(crate) fn folder_key(folder: &str) -> &str {
    dunce::simplified(Path::new(folder))
        .to_str()
        .unwrap_or(folder)
}

/// Whether `folder` is spelled as it really is. Windows compares paths without
/// regard to the drive's case or the kind of slash, and the providers don't.
pub(crate) fn is_canonical(folder: &Path) -> bool {
    let folder = dunce::simplified(folder);
    dunce::canonicalize(folder)
        .is_ok_and(|real| real == folder && (cfg!(unix) || real.as_os_str() == folder.as_os_str()))
}

/// How long a write waits for another's to the same settings.
pub(crate) const LOCK_WAIT: Duration = Duration::from_secs(10);

/// A provider's settings file, and what its refusals call it.
#[derive(Clone, Copy)]
pub(crate) struct TrustFile<'a> {
    pub(crate) path: &'a Path,
    pub(crate) name: &'static str,
    pub(crate) max_bytes: u64,
    /// Whether an entry can be added to these contents.
    pub(crate) takes_entries: fn(&[u8]) -> bool,
}

pub(crate) fn is_json(source: &[u8]) -> bool {
    serde_json::from_slice::<Value>(source).is_ok()
}

/// Takes the lock on `file`, at the latest at `deadline`.
pub(crate) fn lock_until(file: &File, deadline: Instant) -> std::io::Result<()> {
    while let Err(error) = file.try_lock_exclusive() {
        if (error.kind() != std::io::ErrorKind::WouldBlock
            && error.raw_os_error() != fs2::lock_contended_error().raw_os_error())
            || Instant::now() >= deadline
        {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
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
                    && (self.takes_entries)(&source))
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
    /// the user's own regular file under one name, that other accounts of the
    /// computer may change, or that changes meanwhile, is left as it is.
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

    pub(crate) fn owned_folder(self) -> Result<std::path::PathBuf, String> {
        let folder = self
            .path
            .parent()
            .ok_or_else(|| format!("{} have no folder", self.name))?;
        require_owned_real_directory(folder, "settings folder")
    }

    /// Keeps other writers out until it is dropped. All settings in one folder
    /// share a lock across file replacements.
    pub(crate) fn lock(self, lock_wait: Duration) -> Result<File, String> {
        let name = self.name;
        let lock = crate::platform::trust_lock(&self.owned_folder()?)
            .map_err(|error| error.to_string())?;
        lock_until(&lock, Instant::now() + lock_wait)
            .map_err(|error| format!("{name} are in use: {error}"))?;
        Ok(lock)
    }

    /// `lock` for a file of Dure's own, which is made with `empty` in it where
    /// there is none.
    pub(crate) fn lock_or_make(self, lock_wait: Duration, empty: &[u8]) -> Result<File, String> {
        let Self { path, name, .. } = self;
        let failed = |error: std::io::Error| format!("{name} can't be made: {error}");
        private_folders(path.parent().ok_or(format!("{name} have no folder"))?).map_err(failed)?;
        let lock = self.lock(lock_wait)?;
        if !path.try_exists().map_err(failed)? {
            // Under the lock, so a leftover is from a write that was cut off.
            let new = path.with_extension("new");
            let mut file = new_private_file(&new).map_err(failed)?;
            file.write_all(empty).map_err(failed)?;
            file.sync_all().map_err(failed)?;
            std::fs::rename(&new, path).map_err(failed)?;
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
            takes_entries: _,
        } = self;
        let Some(before) = read_settings_file(path)? else {
            return Ok(false);
        };
        let (source, generation) = &before;
        // The new file is private on Windows. What somebody else may have
        // written would pass for the person's own from then on.
        if generation.others_may_change() {
            return Err(changeable_by_others(&name_in_folder(path)));
        }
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
            super::Old::GoesOn,
            &mut transaction,
            &mut FaultInjection::default(),
            |file| {
                file.write_all(&next).map_err(|error| error.to_string())?;
                // Unix keeps the person's exact mode. Windows publishes the
                // staged file with its private access list.
                #[cfg(unix)]
                file.set_permissions(Permissions::from_mode(generation.mode & 0o7777))
                    .map_err(|error| error.to_string())?;
                Ok(())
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
