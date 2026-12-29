//! Codex deletes a conversation name by renaming a new session index over
//! the old one. Rejoin the two indexes without replacing the shared inode.

use std::collections::HashSet;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dure_private_files::{Entry, open_without_following};

use super::{
    FaultInjection, FileGeneration, OverlayTransaction, PublishedPath, platform,
    regenerated_copy::{self, SetAside},
    require_canonical_entry, sync_parent_directory, trust_file, typed_error,
};

#[cfg(not(test))]
const LOCK_WAIT: Duration = Duration::from_secs(3);
#[cfg(test)]
const LOCK_WAIT: Duration = Duration::from_millis(500);

fn index_io(error: io::Error) -> String {
    typed_error(
        "credential_overlay_io",
        format!("access Codex session index: {error}"),
    )
}

fn changed() -> String {
    typed_error(
        "credential_overlay_wrong_target",
        "Codex session index changed during repair",
    )
}

pub(super) fn check_account(entry: &Metadata, euid: u32) -> Result<(), &'static str> {
    if !entry.is_file() || entry.is_symlink() {
        return Err("credential_overlay_wrong_type");
    }
    if entry.uid() != euid {
        return Err("credential_overlay_wrong_target");
    }
    Ok(())
}

fn open_index(path: &Path, expected: &Metadata, options: &mut OpenOptions) -> Result<File, String> {
    let file = open_without_following(path, options).map_err(index_io)?;
    let entry = Entry::of(&file).map_err(index_io)?;
    if !entry.metadata().is_file()
        || !entry.is_this_accounts()
        || FileGeneration::of(&entry).identity() != FileGeneration::from(expected).identity()
    {
        return Err(changed());
    }
    Ok(file)
}

/// Pin both inodes during inspection. Codex may append while we wait for
/// its locks, so read the actual contents only once we hold both.
pub(super) struct SplitIndex {
    shared: File,
    own: File,
}

impl SplitIndex {
    pub(super) fn inspect(
        source: &Path,
        shared: &Metadata,
        destination: &Path,
        own: &Metadata,
    ) -> Result<Self, String> {
        Ok(Self {
            shared: open_index(source, shared, OpenOptions::new().read(true))?,
            own: open_index(destination, own, OpenOptions::new().read(true))?,
        })
    }

    pub(super) fn repair(
        self,
        source: &Path,
        destination: &Path,
        transaction: &mut OverlayTransaction,
        fault: &mut FaultInjection,
    ) -> Result<(), String> {
        let locks = lock_indexes(source, destination, LOCK_WAIT)?;
        let shared = require_canonical_entry(source, false)?;
        let own = fs::symlink_metadata(destination).map_err(index_io)?;
        check_account(&own, unsafe { libc::geteuid() })
            .map_err(|code| typed_error(code, "untrusted account session index"))?;
        let mut locked = Self::inspect(source, &shared, destination, &own)?;
        let original = PublishedPath::from_metadata(destination.to_path_buf(), &own);
        let canonical = FileGeneration::from(&shared);
        if original.generation.identity() == canonical.identity() {
            return Ok(());
        }
        if original.generation.identity()
            != FileGeneration::from(&self.own.metadata().map_err(index_io)?).identity()
            || canonical.identity()
                != FileGeneration::from(&self.shared.metadata().map_err(index_io)?).identity()
        {
            return Err(changed());
        }

        let missing = locked.missing_lines().map_err(index_io)?;
        if !original.is_current() {
            return Err(changed());
        }
        if !missing.is_empty() {
            let mut file = open_index(source, &shared, OpenOptions::new().append(true))?;
            file.write_all(&missing).map_err(index_io)?;
            file.sync_all().map_err(index_io)?;
            fault.after_mutation()?;
        }

        let kept = keep_copy(destination)?;
        let repair = transaction.session_index.insert(Repair {
            _locks: locks,
            kept: hard_link_path(&kept, original.generation),
            published: hard_link_path(destination, canonical),
            relinked: false,
        });
        if !repair.kept.is_current() {
            return Err(changed());
        }
        sync_parent_directory(destination)?;
        fault.after_mutation()?;

        // A crash can leave this hard link in place. Reuse only the exact
        // shared inode, never unlink or rename an unrelated occupant.
        let stage = destination.with_file_name(".session_index.jsonl.dure-stage");
        let staged = hard_link_path(&stage, canonical);
        let created = match fs::hard_link(source, &stage) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(index_io(error)),
        };
        if !staged.is_current() {
            return Err(changed());
        }
        transaction.created.push(staged);
        if created {
            fault.after_mutation()?;
        }

        // Hard linking changes ctime and link count. The account's data
        // and the file at each name must still be the ones we read.
        if !original.is_current()
            || !repair.kept.is_current()
            || !hard_link_path(&stage, canonical).is_current()
            || !hard_link_path(source, canonical).is_current()
        {
            return Err(changed());
        }
        fs::rename(&stage, destination).map_err(index_io)?;
        repair.relinked = true;
        sync_parent_directory(destination)?;
        fault.after_mutation()?;
        if !repair.published.is_current()
            || FileGeneration::from(&require_canonical_entry(source, false)?).identity()
                != canonical.identity()
        {
            return Err(changed());
        }
        Ok(())
    }

    /// Keep memory proportional to the account's index and one shared line.
    fn missing_lines(&mut self) -> io::Result<Vec<u8>> {
        let mut own = Vec::new();
        self.own.read_to_end(&mut own)?;
        let lines = own
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty());
        let mut missing: HashSet<_> = lines.clone().collect();
        let mut reader = BufReader::new(&self.shared);
        let mut line = Vec::new();
        let mut separator = false;
        while reader.read_until(b'\n', &mut line)? != 0 {
            separator = !line.ends_with(b"\n");
            missing.remove(line.strip_suffix(b"\n").unwrap_or(&line));
            line.clear();
        }
        let mut append = Vec::new();
        for line in lines {
            if missing.remove(line) {
                if separator {
                    append.push(b'\n');
                    separator = false;
                }
                append.extend_from_slice(line);
                append.push(b'\n');
            }
        }
        Ok(append)
    }
}

/// Called only from overlay publication under the profile lock. Codex locks
/// these persistent files with flock, even when it replaces the index itself.
fn lock_indexes(source: &Path, destination: &Path, wait: Duration) -> Result<Vec<File>, String> {
    let mut paths = vec![
        source.with_extension("jsonl.lock"),
        destination.with_extension("jsonl.lock"),
    ];
    paths.sort();
    paths.dedup();
    let deadline = Instant::now() + wait;
    let mut locks = Vec::new();
    let untrusted = || {
        typed_error(
            "credential_overlay_lock_untrusted",
            "Codex index lock must be a regular file owned by the current user",
        )
    };
    let failed = |error| {
        typed_error(
            "credential_overlay_lock_failed",
            format!("lock Codex session index: {error}"),
        )
    };
    let trusted = |entry: &Entry| entry.metadata().is_file() && entry.is_this_accounts();
    for path in &paths {
        if Entry::at(path).is_ok_and(|entry| !trusted(&entry)) {
            return Err(untrusted());
        }
        let file = platform::open_lock(path).map_err(failed)?;
        if !trusted(&Entry::of(&file).map_err(failed)?) {
            return Err(untrusted());
        }
        trust_file::lock_until(&file, deadline).map_err(failed)?;
        locks.push(file);
    }
    // The first lock's name could have changed while we waited for the second.
    for (path, file) in paths.iter().zip(&locks) {
        let current = Entry::at(path).map_err(failed)?;
        if !trusted(&current) || current.id() != Entry::of(file).map_err(failed)?.id() {
            return Err(untrusted());
        }
    }
    Ok(locks)
}

fn keep_copy(destination: &Path) -> Result<PathBuf, String> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for attempt in 0..100 {
        let name = format!("session_index.jsonl.codex-split-{seconds}-{attempt}");
        let kept = destination.with_file_name(name);
        match fs::hard_link(destination, &kept) {
            Ok(()) => return Ok(kept),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(index_io(error)),
        }
    }
    Err(typed_error(
        "credential_overlay_io",
        "no free name for the account session index",
    ))
}

fn hard_link_path(path: &Path, generation: FileGeneration) -> PublishedPath {
    PublishedPath {
        path: path.to_path_buf(),
        generation,
        content_sensitive: false,
    }
}

/// Keep Codex out until the overlay commits or finishes rolling back.
/// Appends to the shared inode survive either outcome.
pub(super) struct Repair {
    _locks: Vec<File>,
    kept: PublishedPath,
    published: PublishedPath,
    relinked: bool,
}

impl Repair {
    pub(super) fn restore(&self) {
        let destination = &self.published.path;
        let restored = self.kept.is_current()
            && if self.relinked {
                self.published.is_current() && fs::rename(&self.kept.path, destination).is_ok()
            } else {
                hard_link_path(destination, self.kept.generation).is_current()
                    && fs::remove_file(&self.kept.path).is_ok()
            };
        if restored {
            let _ = sync_parent_directory(destination);
        } else {
            regenerated_copy::report(SetAside::CodexSessionIndex);
        }
    }
}

#[cfg(test)]
#[path = "codex_session_index_tests.rs"]
mod tests;
