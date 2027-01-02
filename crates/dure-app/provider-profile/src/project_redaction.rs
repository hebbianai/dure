//! Private owner-only per-project redaction profile storage (#5696).
//!
//! Stored in the backend's Dure home at
//! `<dure_home>/project-redaction/<sha256_hex(project_id)>.json`, reusing the
//! same owner-only private record primitives as `project_accounts`.
//!
//! Fail-closed invariant:
//! - Absent directory or absent file -> `Ok(None)` (built-in redaction only).
//! - Present file that is corrupt, oversized, a symlink, open to other
//!   accounts, invalid, or names another `project_id` -> `Err(Unreadable(_))`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use dure_app::{ProjectIdV1, ProjectRedactionProfileV1};
use dure_private_files::{assert_owner_directory, ensure_owner_subdirectory};
use sha2::{Digest as _, Sha256};

use crate::project_accounts::{
    ProjectAccountsStorageErrorV1, clear_record, read_private_record, write_private_atomic,
};

const DIRECTORY_NAME: &str = "project-redaction";
/// Upper bound for a single project's redaction profile file (matches
/// `project_accounts`).
const MAX_RECORD_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectRedactionStorageErrorV1 {
    /// An existing profile file (or its directory) could not be read or failed
    /// ownership/permission/schema validation. Callers must fail closed.
    Unreadable(String),
    /// The profile supplied for writing is invalid.
    Invalid(String),
    /// Writing or clearing the private file failed.
    WriteFailed(String),
}

impl std::fmt::Display for ProjectRedactionStorageErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(reason) => {
                write!(f, "project redaction profile is unreadable: {reason}")
            }
            Self::Invalid(reason) => write!(f, "project redaction profile is invalid: {reason}"),
            Self::WriteFailed(reason) => {
                write!(f, "could not write project redaction profile: {reason}")
            }
        }
    }
}

impl std::error::Error for ProjectRedactionStorageErrorV1 {}

impl From<ProjectAccountsStorageErrorV1> for ProjectRedactionStorageErrorV1 {
    fn from(error: ProjectAccountsStorageErrorV1) -> Self {
        match error {
            ProjectAccountsStorageErrorV1::Unreadable(reason) => Self::Unreadable(reason),
            ProjectAccountsStorageErrorV1::Invalid(reason) => Self::Invalid(reason),
            ProjectAccountsStorageErrorV1::WriteFailed(reason) => Self::WriteFailed(reason),
        }
    }
}

/// Directory storing private per-project redaction profiles inside `dure_home`.
#[must_use]
pub fn project_redaction_dir(dure_home: &Path) -> PathBuf {
    dure_home.join(DIRECTORY_NAME)
}

/// Canonical filename `<sha256_hex(project_id)>.json` for `project_id`.
#[must_use]
pub fn project_redaction_path(dure_home: &Path, project_id: &ProjectIdV1) -> PathBuf {
    let digest = Sha256::digest(project_id.as_str().as_bytes());
    project_redaction_dir(dure_home).join(format!("{digest:x}.json"))
}

/// Reads the private redaction profile for `project_id`.
pub fn read_project_redaction(
    dure_home: &Path,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectRedactionProfileV1>, ProjectRedactionStorageErrorV1> {
    let dir = project_redaction_dir(dure_home);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ProjectRedactionStorageErrorV1::Unreadable(
                    "project-redaction path is not a private directory".into(),
                ));
            }
            assert_owner_directory(&dir)
                .map_err(|error| ProjectRedactionStorageErrorV1::Unreadable(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(ProjectRedactionStorageErrorV1::Unreadable(
                error.to_string(),
            ));
        }
    }
    let path = project_redaction_path(dure_home, project_id);
    let Some(bytes) = read_private_record(&path)? else {
        return Ok(None);
    };
    let record: ProjectRedactionProfileV1 = serde_json::from_slice(&bytes).map_err(|_| {
        // Never include raw serde_json error text: it can quote secret values
        // from a malformed private profile file.
        ProjectRedactionStorageErrorV1::Unreadable(
            "profile file contains invalid JSON or schema".into(),
        )
    })?;
    record
        .validate()
        .map_err(|code| ProjectRedactionStorageErrorV1::Unreadable(code.to_owned()))?;
    if record.project_id != *project_id {
        return Err(ProjectRedactionStorageErrorV1::Unreadable(
            "record projectId does not match requested project".into(),
        ));
    }
    Ok(Some(record))
}

/// Atomically writes `record` as an owner-only private file under `dure_home`.
pub fn write_project_redaction(
    dure_home: &Path,
    record: &ProjectRedactionProfileV1,
) -> Result<(), ProjectRedactionStorageErrorV1> {
    let mut record = record.clone();
    record
        .validate()
        .map_err(|code| ProjectRedactionStorageErrorV1::Invalid(code.to_owned()))?;
    record.normalize();

    let dir = ensure_owner_subdirectory(dure_home, DIRECTORY_NAME)
        .map_err(|error| ProjectRedactionStorageErrorV1::WriteFailed(error.to_string()))?;
    let path = project_redaction_path(dure_home, &record.project_id);
    let mut bytes = serde_json::to_vec_pretty(&record)
        .map_err(|error| ProjectRedactionStorageErrorV1::WriteFailed(error.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(ProjectRedactionStorageErrorV1::Invalid(
            "project redaction profile exceeds size limit".into(),
        ));
    }
    write_private_atomic(&dir, &path, &bytes, DIRECTORY_NAME).map_err(Into::into)
}

/// Removes the private redaction profile for `project_id`. Returns `Ok(true)`
/// if a profile existed and was removed, `Ok(false)` if none existed.
pub fn clear_project_redaction(
    dure_home: &Path,
    project_id: &ProjectIdV1,
) -> Result<bool, ProjectRedactionStorageErrorV1> {
    clear_record(
        project_redaction_dir(dure_home),
        project_redaction_path(dure_home, project_id),
        DIRECTORY_NAME,
        "project redaction profile",
    )
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        ProjectRedactionPatternKindV1, ProjectRedactionPatternV1, ProjectRedactionSecretV1,
    };

    fn project(id: &str) -> ProjectIdV1 {
        ProjectIdV1::new(id).unwrap()
    }

    #[test]
    fn round_trip_and_clear_private_profile() {
        let dir = crate::TrustRoot::new().unwrap();
        let home = dir.path();
        let pid = project("proj-alpha");

        assert_eq!(read_project_redaction(home, &pid).unwrap(), None);

        let mut profile = ProjectRedactionProfileV1::empty(pid.clone(), 1000);
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "corp-host".into(),
                    kind: ProjectRedactionPatternKindV1::Wildcard,
                    pattern: "*.corp.internal".into(),
                    case_sensitive: false,
                    replacement: None,
                },
                1000,
            )
            .unwrap();
        profile
            .upsert_secret(
                ProjectRedactionSecretV1 {
                    name: "deploy-token".into(),
                    value: "secret-value-12345".into(),
                    replacement: None,
                    updated_at_ms: 1000,
                },
                1000,
            )
            .unwrap();
        write_project_redaction(home, &profile).unwrap();

        let loaded = read_project_redaction(home, &pid).unwrap().unwrap();
        assert_eq!(loaded, profile);

        assert!(clear_project_redaction(home, &pid).unwrap());
        assert!(!clear_project_redaction(home, &pid).unwrap());
        assert_eq!(read_project_redaction(home, &pid).unwrap(), None);
    }

    #[test]
    fn corrupt_or_mismatched_project_id_fails_closed() {
        let dir = crate::TrustRoot::new().unwrap();
        let home = dir.path();
        let pid_a = project("proj-a");
        let pid_b = project("proj-b");

        let profile_a = ProjectRedactionProfileV1::empty(pid_a.clone(), 1000);
        write_project_redaction(home, &profile_a).unwrap();

        let path_a = project_redaction_path(home, &pid_a);
        let path_b = project_redaction_path(home, &pid_b);
        fs::copy(&path_a, &path_b).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path_b, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(matches!(
            read_project_redaction(home, &pid_b),
            Err(ProjectRedactionStorageErrorV1::Unreadable(_))
        ));

        fs::write(
            &path_a,
            b"{\"secrets\":[{\"value\":\"do-not-leak-secret-123\"}]}",
        )
        .unwrap();
        let err = read_project_redaction(home, &pid_a).unwrap_err();
        assert!(matches!(err, ProjectRedactionStorageErrorV1::Unreadable(_)));
        assert!(!err.to_string().contains("do-not-leak-secret-123"), "{err}");

        // Oversized (> 64 KiB) file fails closed on read.
        fs::write(&path_a, vec![b' '; (MAX_RECORD_BYTES as usize) + 1]).unwrap();
        assert!(matches!(
            read_project_redaction(home, &pid_a),
            Err(ProjectRedactionStorageErrorV1::Unreadable(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_group_readable_profile_file_and_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = crate::TrustRoot::new().unwrap();
        let home = dir.path();
        let pid = project("proj-perms");
        let profile = ProjectRedactionProfileV1::empty(pid.clone(), 1000);
        write_project_redaction(home, &profile).unwrap();

        let path = project_redaction_path(home, &pid);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            read_project_redaction(home, &pid),
            Err(ProjectRedactionStorageErrorV1::Unreadable(_))
        ));

        // Symlink at profile file is refused on read, write, and clear.
        fs::remove_file(&path).unwrap();
        let decoy = home.join("decoy.json");
        fs::write(&decoy, b"{}").unwrap();
        symlink(&decoy, &path).unwrap();
        assert!(matches!(
            read_project_redaction(home, &pid),
            Err(ProjectRedactionStorageErrorV1::Unreadable(_))
        ));
        assert!(matches!(
            write_project_redaction(home, &profile),
            Err(ProjectRedactionStorageErrorV1::WriteFailed(_))
        ));
        assert!(matches!(
            clear_project_redaction(home, &pid),
            Err(ProjectRedactionStorageErrorV1::WriteFailed(_))
        ));
        fs::remove_file(&path).unwrap();

        // Group-readable directory fails closed.
        let redaction_dir = project_redaction_dir(home);
        fs::set_permissions(&redaction_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            read_project_redaction(home, &pid),
            Err(ProjectRedactionStorageErrorV1::Unreadable(_))
        ));
        fs::set_permissions(&redaction_dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&redaction_dir).unwrap();

        // Symlinked directory fails closed.
        let other_dir = home.join("other-dir");
        fs::create_dir(&other_dir).unwrap();
        symlink(&other_dir, &redaction_dir).unwrap();
        assert!(matches!(
            read_project_redaction(home, &pid),
            Err(ProjectRedactionStorageErrorV1::Unreadable(_))
        ));
    }
}
