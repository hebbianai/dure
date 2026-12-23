//! What the folder of each start that waits was when the person was asked about
//! it (#3460). A start can wait for hours. The answer that reaches a server has
//! to be about that same folder, still by the rules it was chosen by.
//!
//! Kept while this backend runs. After a new start of it nothing vouches for the
//! folder, so the person is asked again.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dure_app::OperationIdV1;

use crate::owner_write_access::AccountDirectory;
use crate::project_catalog::only_the_user_writes;

#[derive(Default)]
pub(crate) struct AskedFolders(Mutex<BTreeMap<OperationIdV1, AskedFolder>>);

/// A folder as the person was asked about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AskedFolder {
    path: PathBuf,
    device: u64,
    inode: u64,
    owner: u32,
    /// Nobody but the user this backend runs as could write to it.
    only_the_user_writes: bool,
    /// The worktree it is asked about for, where it is that one's repository.
    worktree: Option<MadeWorktree>,
}

/// A worktree Dure made for a start, in a project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MadeWorktree {
    pub(crate) project: PathBuf,
    pub(crate) path: PathBuf,
}

impl AskedFolders {
    fn all(&self) -> MutexGuard<'_, BTreeMap<OperationIdV1, AskedFolder>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `folder` as what the start waits for. The same path asked about
    /// again stays as it was the first time: only an answer that was refused
    /// for it (`forget`) makes the person see a changed folder anew.
    pub(crate) fn keep(&self, operation_id: &OperationIdV1, folder: AskedFolder) {
        let mut all = self.all();
        if all
            .get(operation_id)
            .is_none_or(|kept| kept.path != folder.path)
        {
            all.insert(operation_id.clone(), folder);
        }
    }

    pub(crate) fn forget(&self, operation_id: &OperationIdV1) {
        self.all().remove(operation_id);
    }

    pub(crate) fn of(&self, operation_id: &OperationIdV1) -> Option<AskedFolder> {
        self.all().get(operation_id).cloned()
    }
}

impl AskedFolder {
    pub(crate) fn read(
        path: &Path,
        worktree: Option<MadeWorktree>,
        accounts: &impl AccountDirectory,
    ) -> Option<Self> {
        let folder = fs::symlink_metadata(path).ok()?;
        (folder.is_dir() && path.canonicalize().ok()? == path).then(|| Self {
            path: path.into(),
            device: folder.dev(),
            inode: folder.ino(),
            owner: folder.uid(),
            only_the_user_writes: only_the_user_writes(path, accounts),
            worktree,
        })
    }

    /// Whether it is still that folder, as private as it was, and still the one
    /// `provider` is asked about for its worktree.
    pub(crate) fn still_stands(
        &self,
        provider: &str,
        home: &Path,
        accounts: &impl AccountDirectory,
    ) -> bool {
        let same = Self::read(&self.path, self.worktree.clone(), accounts).as_ref() == Some(self);
        same && self.worktree.as_ref().is_none_or(|worktree| {
            self.only_the_user_writes
                && dure_provider_profile::repository_to_trust(
                    provider,
                    home,
                    &worktree.project,
                    &worktree.path,
                )
                .as_ref()
                    == Some(&self.path)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner_write_access::SystemAccounts;

    /// Going on while the start still waits doesn't make another folder at that
    /// path the one the person was asked about; a refused answer does.
    #[test]
    fn a_folder_stays_as_it_was_first_asked_about() {
        let root = tempfile::TempDir::new().unwrap();
        let path = root.path().canonicalize().unwrap().join("folder");
        let read = || AskedFolder::read(&path, None, &SystemAccounts).unwrap();
        let start = OperationIdV1::new("start").unwrap();
        let folders = AskedFolders::default();
        fs::create_dir(&path).unwrap();
        let first = read();
        folders.keep(&start, first.clone());

        fs::rename(&path, path.with_file_name("moved")).unwrap();
        fs::create_dir(&path).unwrap();
        let second = read();
        assert_ne!(first, second);
        folders.keep(&start, second.clone());
        assert_eq!(folders.of(&start), Some(first));
        folders.forget(&start);
        folders.keep(&start, second.clone());
        assert_eq!(folders.of(&start), Some(second));
    }
}
