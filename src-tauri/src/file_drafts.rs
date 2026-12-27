//! Unsaved edits of the files open in Dure, kept until the person saves or
//! discards them, so a restart, a crash or the computer going down doesn't
//! lose them (#4123).
//!
//! One file per edited document, in a folder only this account can read: an
//! edit may hold a password. The window's document model decides when a copy
//! is written and when it goes (`src/lib/files/fileDocument.ts`). A copy is
//! never logged and never sent anywhere.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

const FOLDER: &str = "unsaved-edits";

/// One turn at a time: a window never reads or removes a half-made change.
static TURN: Mutex<()> = Mutex::new(());

/// What the window's `FileDraft` is (`src/lib/ipc/fileDrafts.ts`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileDraft {
    content: String,
    /// SHA-256 of the file the edit was started from.
    base: String,
    /// Names this write, so a window removes only the copy it knows.
    token: String,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    key: String,
    #[serde(flatten)]
    draft: FileDraft,
}

struct FileDrafts(PathBuf);

impl FileDrafts {
    fn path(&self, key: &str) -> PathBuf {
        self.0
            .join(format!("{:x}.json", Sha256::digest(key.as_bytes())))
    }

    fn kept(path: &Path) -> std::io::Result<Option<Kept>> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn read(&self, key: &str) -> std::io::Result<Option<FileDraft>> {
        Ok(Self::kept(&self.path(key))?.map(|kept| kept.draft))
    }

    fn write(&self, key: String, draft: FileDraft) -> std::io::Result<()> {
        if draft.content.len() as u64 > crate::files::MAX_FILE_BYTES {
            return Err(std::io::Error::other("file_draft_too_large"));
        }
        private_folder(&self.0)?;
        let path = self.path(&key);
        // Named for its document, so one a stopped app left is replaced here.
        let partial = path.with_extension("partial");
        remove(&partial)?;
        let written = (|| {
            let mut file = dure_private_files::create_private_file(&partial)?;
            file.write_all(&serde_json::to_vec(&Kept { key, draft })?)?;
            file.sync_all()?;
            std::fs::rename(&partial, &path)?;
            // The new name is on the disk too when the computer goes down.
            #[cfg(unix)]
            std::fs::File::open(&self.0)?.sync_all()?;
            Ok(())
        })();
        if written.is_err() {
            let _ = remove(&partial);
        }
        written
    }

    /// Removes the copy unless another window has written it since.
    fn remove(&self, key: &str, token: &str) -> std::io::Result<()> {
        let path = self.path(key);
        remove(&path.with_extension("partial"))?;
        match Self::kept(&path)? {
            Some(kept) if kept.draft.token == token => remove(&path),
            _ => Ok(()),
        }
    }

    /// Removes every copy of a file at or under `scope`, except those at or
    /// under one of `except` inside it, such as a project in a project.
    fn remove_under(&self, scope: &str, except: &[String]) -> std::io::Result<()> {
        let entries = match std::fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let path = entry?.path();
            // What a crash left of a write: it can't say whose words it holds.
            if path
                .extension()
                .is_some_and(|extension| extension == "partial")
            {
                remove(&path)?;
                continue;
            }
            // A copy that can't be read is not known to be in the scope.
            let Ok(Some(kept)) = Self::kept(&path) else {
                continue;
            };
            if is_under(&kept.key, scope)
                && !except
                    .iter()
                    .any(|inner| is_under(inner, scope) && is_under(&kept.key, inner))
            {
                remove(&path)?;
            }
        }
        Ok(())
    }
}

/// `key` names the file or folder `scope` names, or something inside it. A
/// scope that ends with `:` is a whole computer.
fn is_under(key: &str, scope: &str) -> bool {
    key.strip_prefix(scope).is_some_and(|rest| {
        rest.is_empty() || scope.ends_with([':', '/', '\\']) || rest.starts_with(['/', '\\'])
    })
}

fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn private_folder(folder: &Path) -> std::io::Result<()> {
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match dure_private_files::create_private_directory(folder) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Off the main thread: a copy can be as large as the largest file the editor
/// opens, and is on the disk before the window goes on.
async fn turn<T: Send + 'static>(
    app: AppHandle,
    act: impl FnOnce(FileDrafts) -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    let folder = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join(FOLDER);
    tauri::async_runtime::spawn_blocking(move || {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        act(FileDrafts(folder))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn file_draft_read(
    app: AppHandle,
    key: String,
) -> Result<Option<FileDraft>, String> {
    turn(app, move |drafts| drafts.read(&key)).await
}

#[tauri::command]
pub(crate) async fn file_draft_write(
    app: AppHandle,
    key: String,
    draft: FileDraft,
) -> Result<(), String> {
    turn(app, move |drafts| drafts.write(key, draft)).await
}

#[tauri::command]
pub(crate) async fn file_draft_remove(
    app: AppHandle,
    key: String,
    token: String,
) -> Result<(), String> {
    turn(app, move |drafts| drafts.remove(&key, &token)).await
}

#[tauri::command]
pub(crate) async fn file_drafts_remove_under(
    app: AppHandle,
    scope: String,
    except: Vec<String>,
) -> Result<(), String> {
    turn(app, move |drafts| drafts.remove_under(&scope, &except)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(content: &str, token: &str) -> FileDraft {
        FileDraft {
            content: content.into(),
            base: "base".into(),
            token: token.into(),
        }
    }

    fn drafts() -> (tempfile::TempDir, FileDrafts) {
        let root = tempfile::tempdir().unwrap();
        let drafts = FileDrafts(root.path().join("data").join(FOLDER));
        (root, drafts)
    }

    #[test]
    fn a_copy_is_there_for_the_next_start_until_the_window_that_knows_it_removes_it() {
        let (_root, drafts) = drafts();
        assert_eq!(drafts.read("local::/repo/a").unwrap(), None);
        drafts
            .write("local::/repo/a".into(), draft("one", "1"))
            .unwrap();
        drafts
            .write("local::/repo/a".into(), draft("two", "2"))
            .unwrap();
        let next_start = FileDrafts(drafts.0.clone());
        assert_eq!(
            next_start.read("local::/repo/a").unwrap(),
            Some(draft("two", "2"))
        );
        next_start.remove("local::/repo/a", "1").unwrap();
        assert_eq!(
            next_start.read("local::/repo/a").unwrap(),
            Some(draft("two", "2"))
        );
        next_start.remove("local::/repo/a", "2").unwrap();
        assert_eq!(next_start.read("local::/repo/a").unwrap(), None);
    }

    #[test]
    fn a_copy_over_the_editor_limit_is_refused_and_the_last_one_stays() {
        let (_root, drafts) = drafts();
        drafts
            .write("local::/a".into(), draft("kept", "1"))
            .unwrap();
        let large = "x".repeat(crate::files::MAX_FILE_BYTES as usize + 1);
        let error = drafts
            .write("local::/a".into(), draft(&large, "2"))
            .unwrap_err();
        assert_eq!(error.to_string(), "file_draft_too_large");
        assert_eq!(drafts.read("local::/a").unwrap(), Some(draft("kept", "1")));
    }

    #[test]
    fn a_partial_copy_a_stopped_app_left_is_replaced() {
        let (_root, drafts) = drafts();
        private_folder(&drafts.0).unwrap();
        std::fs::write(drafts.path("local::/a").with_extension("partial"), "half").unwrap();
        drafts
            .write("local::/a".into(), draft("whole", "1"))
            .unwrap();
        assert_eq!(std::fs::read_dir(&drafts.0).unwrap().count(), 1);
    }

    #[test]
    fn removing_a_project_takes_its_copies_and_leaves_its_neighbours() {
        let (_root, drafts) = drafts();
        let keys = [
            "local::/repo/a",
            "local::/repo/nested/b",
            "local::/repo-two/c",
            "ssh:box:/repo/a",
        ];
        for key in keys {
            drafts.write(key.into(), draft(key, "1")).unwrap();
        }
        let left = |drafts: &FileDrafts| -> Vec<&str> {
            keys.into_iter()
                .filter(|key| drafts.read(key).unwrap().is_some())
                .collect()
        };
        drafts
            .remove_under(
                "local::/repo",
                &["local::/repo/nested".into(), "local::/".into()],
            )
            .unwrap();
        assert_eq!(left(&drafts), &keys[1..]);
        // What a crash left of a write goes too: it may hold a removed secret.
        let partial = drafts.path(keys[1]).with_extension("partial");
        std::fs::write(&partial, "half").unwrap();
        drafts.remove_under("ssh:box:", &[]).unwrap();
        assert_eq!(left(&drafts), &keys[1..3]);
        assert!(!partial.exists());
    }

    #[test]
    fn a_windows_folder_holds_what_is_inside_it() {
        assert!(is_under(r"local::C:\repo\a.ts", r"local::C:\repo"));
        assert!(!is_under(r"local::C:\repo2\a.ts", r"local::C:\repo"));
        assert!(is_under("local::/a", "local::/"));
    }

    #[cfg(unix)]
    #[test]
    fn only_this_account_can_read_a_copy_even_in_a_folder_that_was_open() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let (_root, drafts) = drafts();
        std::fs::create_dir_all(&drafts.0).unwrap();
        std::fs::set_permissions(&drafts.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        drafts
            .write("local::/repo/.env".into(), draft("SECRET=1", "1"))
            .unwrap();
        assert_eq!(mode(&drafts.0), 0o700);
        assert_eq!(mode(&drafts.path("local::/repo/.env")), 0o600);
    }
}
