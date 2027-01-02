//! What the folder of each start that waits was when the person was asked about
//! it (#3460). A start can wait for hours. The answer that reaches a server has
//! to be about that same folder, still by the rules it was chosen by.

use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use dure_app::OperationIdV1;
use serde::{Deserialize, Serialize};

use crate::owner_write_access::AccountDirectory;
use crate::private_record;
use crate::project_catalog::only_the_user_writes;

/// In the Dure home, by the start: a restart of the backend forgets nothing.
const FILE: &str = "folder-questions-asked.json";
const MAX_BYTES: u64 = 1024 * 1024;

/// One change of the file at a time.
#[derive(Default)]
pub(crate) struct AskedFolders(Mutex<()>);

/// A folder as the person was asked about it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AskedFolder {
    path: PathBuf,
    device: u64,
    inode: u128,
    owner: u32,
    group: u32,
    /// Whether its group and everybody else may write to it, as permission bits.
    writers: u32,
    /// Nobody but the user this backend runs as could write to it.
    only_the_user_writes: bool,
    /// The worktree it is asked about for, where it is that one's repository.
    worktree: Option<MadeWorktree>,
    /// Only the digest the person confirmed for this operation in New.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) confirmed_prompt_digest: Option<dure_app::AgentSpawnPromptDigestV1>,
}

/// A worktree Dure made for a start, in a project.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct MadeWorktree {
    pub(crate) project: PathBuf,
    pub(crate) path: PathBuf,
}

type Kept = BTreeMap<String, AskedFolder>;

/// One that can't be read vouches for nothing: the person is asked again.
fn read(home: &Path) -> Kept {
    let bytes = private_record::read_bounded(&home.join(FILE), MAX_BYTES);
    let bytes = bytes.ok().flatten();
    bytes
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

impl AskedFolders {
    /// Keeps `folder` as what the start waits for. The same path asked about
    /// again stays as it was the first time: only an answer that was refused
    /// for it (`forget`) makes the person see a changed folder anew.
    pub(crate) fn keep(
        &self,
        home: &Path,
        operation_id: &OperationIdV1,
        folder: AskedFolder,
    ) -> Result<(), String> {
        self.change(home, |all| {
            let kept = all.get(operation_id.as_str());
            let new = kept.is_none_or(|kept| kept.path != folder.path);
            if new {
                all.insert(operation_id.as_str().into(), folder);
            }
            new
        })
    }

    pub(crate) fn forget(&self, home: &Path, operation_id: &OperationIdV1) -> Result<(), String> {
        self.change(home, |all| all.remove(operation_id.as_str()).is_some())
    }

    /// `change` says whether there is anything to write.
    fn change(&self, home: &Path, change: impl FnOnce(&mut Kept) -> bool) -> Result<(), String> {
        let _one = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = read(home);
        if !change(&mut all) {
            return Ok(());
        }
        private_record::write(&home.join(FILE), &all).map_err(|error| error.to_string())
    }

    pub(crate) fn of(&self, home: &Path, operation_id: &OperationIdV1) -> Option<AskedFolder> {
        let _one = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        read(home).remove(operation_id.as_str())
    }
}

impl AskedFolder {
    /// None where there is no folder at exactly that path.
    pub(crate) fn read(
        path: &Path,
        worktree: Option<MadeWorktree>,
        accounts: &impl AccountDirectory,
    ) -> Option<Self> {
        let entry = dure_private_files::Entry::at(path).ok()?;
        let folder = entry.metadata();
        if !folder.is_dir() || entry.is_link() || dunce::canonicalize(path).ok()? != path {
            return None;
        }
        #[cfg(unix)]
        let (owner, group, writers) = (folder.uid(), folder.gid(), folder.mode() & 0o022);
        // Windows names nobody by such a number: it is this account's or not,
        // and others may write to it or not.
        #[cfg(windows)]
        let (owner, group, writers) = (
            u32::from(!entry.is_this_accounts()),
            0,
            u32::from(entry.others_may_write()) << 1,
        );
        Some(Self {
            path: path.into(),
            device: entry.id().volume,
            inode: entry.id().file,
            owner,
            group,
            writers,
            only_the_user_writes: only_the_user_writes(path, accounts),
            worktree,
            confirmed_prompt_digest: None,
        })
    }

    /// Whether it is still that folder, no more open to others than it was, and
    /// still the one `provider` is asked about for its worktree.
    pub(crate) fn still_stands(
        &self,
        provider: &str,
        home: &Path,
        accounts: &impl AccountDirectory,
    ) -> bool {
        let Some(now) = Self::read(&self.path, None, accounts) else {
            return false;
        };
        let same = (now.device, now.inode, now.owner) == (self.device, self.inode, self.owner);
        same && self.as_private(&now)
            && self.worktree.as_ref().is_none_or(|worktree| {
                now.only_the_user_writes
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

    fn as_private(&self, now: &Self) -> bool {
        let no_new_writers = now.writers & !self.writers == 0
            && (now.writers & 0o020 == 0 || now.group == self.group);
        now.only_the_user_writes || (!self.only_the_user_writes && no_new_writers)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::owner_write_access::SystemAccounts;
    #[cfg(unix)]
    use crate::owner_write_access::account_fixture::Accounts;

    /// Going on while the start still waits doesn't make another folder at that
    /// path the one the person was asked about; a refused answer does.
    #[test]
    fn a_folder_stays_as_it_was_first_asked_about() {
        let root = tempfile::TempDir::new().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap();
        let path = home.join("folder");
        let read = || AskedFolder::read(&path, None, &SystemAccounts).unwrap();
        let start = OperationIdV1::new("start").unwrap();
        dure_private_files::create_private_directory(&path).unwrap();
        let first = read();
        let keep = |folder: &AskedFolder| {
            // Each time as after a restart of the backend.
            let folders = AskedFolders::default();
            folders.keep(&home, &start, folder.clone()).unwrap();
            folders.of(&home, &start)
        };
        assert_eq!(keep(&first), Some(first.clone()));

        fs::rename(&path, path.with_file_name("moved")).unwrap();
        dure_private_files::create_private_directory(&path).unwrap();
        let second = read();
        assert_eq!(keep(&second), Some(first));
        AskedFolders::default().forget(&home, &start).unwrap();
        assert_eq!(keep(&second), Some(second));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_may_become_more_private_but_no_less() {
        let root = tempfile::TempDir::new().unwrap();
        let path = dunce::canonicalize(root.path()).unwrap().join("folder");
        dure_private_files::create_private_directory(&path).unwrap();
        let made = fs::metadata(&path).unwrap();
        let shared = Accounts::shared_group(made.uid(), made.gid());
        let mode = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        for (asked, answered, stands) in [
            (0o755, 0o755, true),
            (0o755, 0o775, false),
            (0o775, 0o775, true),
            (0o775, 0o777, false),
            (0o775, 0o755, true),
        ] {
            mode(asked);
            let folder = AskedFolder::read(&path, None, &shared).unwrap();
            mode(answered);
            let still = folder.still_stands("claude", Path::new("/"), &shared);
            assert_eq!(still, stands, "{asked:o} to {answered:o}");
        }
    }
}
