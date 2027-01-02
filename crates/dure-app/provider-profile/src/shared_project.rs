//! Permission to run a project in a shared Windows folder. This grants no
//! provider trust. One private file per path lets removal forget even a
//! vanished project, independently of the other answers.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_private_files::{Entry, FileId, assert_only_owner_writes, read_owned_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const SHARED_ROOT: &str = "backend_project_root_writable_by_others";
const UNSAFE: &str = "backend_project_root_unsafe";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedProject {
    folder: PathBuf,
    volume: u64,
    file: u128,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    project: SharedProject,
    at_ms: u64,
}

fn record(home: &Path, folder: &Path) -> PathBuf {
    // Git and the picker may use different separators. Normalize those
    // without resolving the path: it can be gone by the time we forget it.
    let folder: PathBuf = dunce::simplified(folder).components().collect();
    let key = if cfg!(windows) {
        // Nor does Windows tell D:\App from d:\app. The identity in the file
        // keeps the answer to its own folder.
        Sha256::digest(folder.to_string_lossy().to_lowercase())
    } else {
        Sha256::digest(folder.as_os_str().as_encoded_bytes())
    };
    home.join(format!("shared-project-{key:x}.json"))
}

fn matches_record(project: &SharedProject, bytes: &[u8], private: bool) -> bool {
    private
        && serde_json::from_slice::<Answer>(bytes)
            .is_ok_and(|answer| answer.at_ms > 0 && answer.project == *project)
}

impl SharedProject {
    /// Capture the object being asked about, without accepting a link or an
    /// alias. The page never supplies the identity to save.
    pub fn observe(home: &Path, folder: &Path) -> Result<Self, &'static str> {
        let folder = dunce::simplified(folder);
        let home = dunce::canonicalize(home).map_err(|_| UNSAFE)?;
        let canonical = dunce::canonicalize(folder).map_err(|_| UNSAFE)?;
        let entry = Entry::at(folder).map_err(|_| UNSAFE)?;
        if !entry.metadata().is_dir()
            || entry.is_link()
            || !entry.is_this_accounts()
            || canonical != folder
            || folder.starts_with(&home)
            || home.starts_with(folder)
            || folder.ancestors().any(|path| {
                path.file_name().is_some_and(|name| {
                    [".dure", ".codex", ".claude", ".gemini"]
                        .iter()
                        .any(|protected| name.eq_ignore_ascii_case(std::ffi::OsStr::new(protected)))
                })
            })
        {
            return Err(UNSAFE);
        }
        let FileId { volume, file } = entry.id();
        Ok(Self {
            folder: canonical,
            volume,
            file,
        })
    }

    #[must_use]
    pub fn id(&self) -> FileId {
        FileId {
            volume: self.volume,
            file: self.file,
        }
    }

    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Read at every decision, including after the project has been loaded.
    #[must_use]
    pub fn allowed(&self, home: &Path) -> bool {
        let path = record(home, &self.folder);
        if assert_only_owner_writes(home).is_err()
            || !Self::observe(home, &self.folder).is_ok_and(|now| now == *self)
        {
            return false;
        }
        let Ok(entry) = Entry::at(&path) else {
            return false;
        };
        let private = entry.owner_only() && entry.links() == 1 && !entry.is_link();
        read_owned_file(&path, 32 * 1024).is_ok_and(|bytes| matches_record(self, &bytes, private))
    }

    /// Only the main window writes, after the backend repeated the refusal.
    pub fn allow(&self, home: &Path) -> Result<(), String> {
        assert_only_owner_writes(home).map_err(|error| error.to_string())?;
        let path = record(home, &self.folder);
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_millis() as u64;
        let mut transaction = crate::OverlayTransaction::default();
        crate::atomic_replace_regular_file(
            &path,
            crate::Old::IsDropped,
            &mut transaction,
            &mut crate::FaultInjection::default(),
            |file| {
                serde_json::to_writer(
                    &mut *file,
                    &Answer {
                        project: self.clone(),
                        at_ms,
                    },
                )
                .map_err(|error| error.to_string())?;
                file.write_all(b"\n").map_err(|error| error.to_string())
            },
            || {
                if Self::observe(home, &self.folder)? != *self {
                    return Err("backend_project_root_changed".into());
                }
                Ok(())
            },
        )?;
        transaction.commit()
    }
}

pub fn forget(home: &Path, folder: &Path) -> Result<(), String> {
    assert_only_owner_writes(home).map_err(|error| error.to_string())?;
    match fs::remove_file(record(home, folder)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_private_files::create_private_directory;

    #[test]
    fn only_the_same_owned_real_directory_can_use_the_answer() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = dunce::canonicalize(fixture.path()).unwrap();
        let home = parent.join("dure");
        let root = parent.join("app");
        create_private_directory(&home).unwrap();
        create_private_directory(&root).unwrap();
        let asked = SharedProject::observe(&home, &root).unwrap();
        assert!(!asked.allowed(&home));
        asked.allow(&home).unwrap();
        assert!(asked.allowed(&home));
        fs::write(root.join("changed"), b"ok").unwrap();
        assert!(SharedProject::observe(&home, &root).unwrap().allowed(&home));
        assert!(SharedProject::observe(&home, &home).is_err());
        let login = parent.join(".codex");
        create_private_directory(&login).unwrap();
        assert!(SharedProject::observe(&home, &login).is_err());
        let accounts = home.join("accounts");
        create_private_directory(&accounts).unwrap();
        assert!(SharedProject::observe(&home, &accounts).is_err());

        fs::rename(&root, parent.join("moved")).unwrap();
        create_private_directory(&root).unwrap();
        assert!(asked.allow(&home).is_err());
        assert!(!asked.allowed(&home));
        let replacement = SharedProject::observe(&home, &root).unwrap();
        assert!(!replacement.allowed(&home));
        assert!(
            !SharedProject::observe(&home, &parent.join("moved"))
                .unwrap()
                .allowed(&home)
        );
        replacement.allow(&home).unwrap();
        assert!(replacement.allowed(&home));
        forget(&home, &root.join("")).unwrap();
        assert!(!replacement.allowed(&home));
        replacement.allow(&home).unwrap();
        forget(&home, &root).unwrap();
        assert!(!replacement.allowed(&home));
        forget(&home, &root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn an_answer_is_forgotten_however_the_path_is_spelled() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = dunce::canonicalize(fixture.path()).unwrap();
        let home = parent.join("dure");
        let root = parent.join("App");
        create_private_directory(&home).unwrap();
        create_private_directory(&root).unwrap();
        let asked = SharedProject::observe(&home, &root).unwrap();
        let canonical = root.to_str().unwrap();
        let (drive, rest) = canonical.split_at(1);
        for spelled in [
            format!("{}{}", drive.to_lowercase(), rest.replace('\\', "/")),
            canonical.to_lowercase(),
            format!(r"\\?\{canonical}"),
        ] {
            asked.allow(&home).unwrap();
            assert!(asked.allowed(&home));
            forget(&home, Path::new(&spelled)).unwrap();
            assert!(!asked.allowed(&home), "{spelled}");
        }
    }

    #[test]
    fn unreadable_or_shared_answers_allow_nothing() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = dunce::canonicalize(fixture.path()).unwrap();
        let home = parent.join("dure");
        let root = parent.join("app");
        create_private_directory(&home).unwrap();
        create_private_directory(&root).unwrap();
        let asked = SharedProject::observe(&home, &root).unwrap();
        asked.allow(&home).unwrap();
        let path = record(&home, &root);
        let bytes = fs::read(&path).unwrap();
        assert!(!matches_record(&asked, &bytes, false));
        assert!(matches_record(&asked, &bytes, true));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
            assert!(!asked.allowed(&home));
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fs::write(&path, b"{").unwrap();
        assert!(!asked.allowed(&home));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, parent.join("alias")).unwrap();
            assert!(SharedProject::observe(&home, &parent.join("alias")).is_err());
        }
    }
}
