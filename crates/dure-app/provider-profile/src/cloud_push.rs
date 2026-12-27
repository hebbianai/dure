//! The repositories whose cloud agents the person lets push without being
//! asked each time (#4429). Only the app's main window writes one here; the
//! backend only reads them, and no command of the CLI gives one.

use std::path::{Path, PathBuf};

use dure_app::AgentCloudRepositoryV1;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::read_settings_file;
use crate::trust_file::{LOCK_WAIT, TrustFile, is_json};

const REPOSITORIES: &str = "repositories";

/// The person's yes for one GitHub repository.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPushGrant {
    /// `owner/name`.
    pub repository: String,
    /// Who could see it, as the person was told.
    pub seen_by: AgentCloudRepositoryV1,
    pub at_ms: u64,
}

fn path(dure_home: &Path) -> PathBuf {
    dure_home.join("cloud-push/allowed.json")
}

fn file(path: &Path) -> TrustFile<'_> {
    TrustFile {
        path,
        name: "the repositories cloud agents may push to",
        max_bytes: 1024 * 1024,
        takes_entries: is_json,
    }
}

fn parse(document: &Value) -> Result<Vec<CloudPushGrant>, String> {
    Vec::deserialize(&document[REPOSITORIES]).map_err(|error| {
        format!("the repositories cloud agents may push to are unreadable: {error}")
    })
}

/// Whether `name` is a GitHub repository's `owner/name`.
fn valid(name: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && !matches!(part, "." | "..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    name.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

fn require_valid(name: &str) -> Result<(), String> {
    valid(name)
        .then_some(())
        .ok_or_else(|| "that is no GitHub repository".into())
}

pub fn cloud_push_grants(dure_home: &Path) -> Result<Vec<CloudPushGrant>, String> {
    let Some((source, _)) = read_settings_file(&path(dure_home))? else {
        return Ok(Vec::new());
    };
    parse(&serde_json::from_slice(&source).map_err(|error| error.to_string())?)
}

/// Whether the person said yes for `repository`, which `seen_by` can see now. A
/// yes for a private one or a company's own says nothing once others may see
/// it. What can't be read is no yes.
#[must_use]
pub fn cloud_push_allowed(
    dure_home: &Path,
    repository: &str,
    seen_by: AgentCloudRepositoryV1,
) -> bool {
    use AgentCloudRepositoryV1::{Internal, Private};
    cloud_push_grants(dure_home).is_ok_and(|grants| {
        // GitHub's names don't tell upper from lower case.
        grants.iter().any(|grant| {
            grant.repository.eq_ignore_ascii_case(repository)
                && (!matches!(grant.seen_by, Private | Internal) || seen_by == grant.seen_by)
        })
    })
}

/// Records the person's yes.
pub fn allow_cloud_push(dure_home: &Path, grant: CloudPushGrant) -> Result<(), String> {
    require_valid(&grant.repository)?;
    let path = path(dure_home);
    let _lock = file(&path).lock_or_make(LOCK_WAIT, b"{\"repositories\": []}\n")?;
    change(&path, |grants| {
        grants.retain(|other| !other.repository.eq_ignore_ascii_case(&grant.repository));
        grants.push(grant);
    })
}

pub fn take_back_cloud_push(dure_home: &Path, repository: &str) -> Result<(), String> {
    require_valid(repository)?;
    let path = path(dure_home);
    if !path.try_exists().map_err(|error| error.to_string())? {
        return Ok(());
    }
    let _lock = file(&path).lock(LOCK_WAIT)?;
    change(&path, |grants| {
        grants.retain(|grant| !grant.repository.eq_ignore_ascii_case(repository));
    })
}

/// For a caller that holds the lock.
fn change(path: &Path, change: impl FnOnce(&mut Vec<CloudPushGrant>)) -> Result<(), String> {
    let written = file(path).edit_locked(
        || {},
        |document| {
            let mut grants = parse(document)?;
            change(&mut grants);
            document[REPOSITORIES] = json!(grants);
            Ok(true)
        },
    )?;
    written
        .then_some(())
        .ok_or_else(|| "the list of repositories is gone".into())
}

#[cfg(test)]
mod tests {
    use AgentCloudRepositoryV1::{Internal, Private, Public, Unknown};

    use super::*;

    #[test]
    fn only_a_repository_the_person_allowed_is_allowed_until_it_is_taken_back() {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap().join(".dure");
        std::fs::create_dir(&home).unwrap();
        let grant = |repository: &str, at_ms| CloudPushGrant {
            repository: repository.into(),
            seen_by: Public,
            at_ms,
        };
        let cloud_push_allowed = |home: &Path, name: &str| cloud_push_allowed(home, name, Public);
        assert!(!cloud_push_allowed(&home, "sample/repo"));
        take_back_cloud_push(&home, "sample/repo").unwrap();
        allow_cloud_push(&home, grant("sample/repo", 1)).unwrap();
        allow_cloud_push(&home, grant("sample/other", 2)).unwrap();
        allow_cloud_push(&home, grant("Sample/Repo", 3)).unwrap();
        assert_eq!(
            cloud_push_grants(&home).unwrap(),
            [grant("sample/other", 2), grant("Sample/Repo", 3)]
        );
        assert!(cloud_push_allowed(&home, "sample/repo"));
        assert!(!cloud_push_allowed(&home, "sample/repository"));
        take_back_cloud_push(&home, "sample/repo").unwrap();
        assert!(!cloud_push_allowed(&home, "sample/repo"));
        assert!(cloud_push_allowed(&home, "sample/other"));

        for name in [
            "",
            "repo",
            "a/b/c",
            "a/..",
            "/b",
            "a b/c",
            "https://github.com/a/b",
        ] {
            assert!(allow_cloud_push(&home, grant(name, 4)).is_err(), "{name}");
        }
        // Damaged is no yes, and is left as it is.
        std::fs::write(path(&home), "{").unwrap();
        assert!(!cloud_push_allowed(&home, "sample/other"));
        assert!(allow_cloud_push(&home, grant("sample/repo", 5)).is_err());
        assert_eq!(std::fs::read(path(&home)).unwrap(), b"{");
    }

    #[test]
    fn a_yes_ends_when_more_people_may_see_the_repository_than_then() {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap().join(".dure");
        std::fs::create_dir(&home).unwrap();
        for (given, now, allowed) in [
            (Private, Public, false),
            (Private, Internal, false),
            (Internal, Internal, true),
            (Internal, Public, false),
            (Internal, Unknown, false),
            (Public, Internal, true),
            (Unknown, Public, true),
        ] {
            let grant = CloudPushGrant {
                repository: "sample/repo".into(),
                seen_by: given,
                at_ms: 1,
            };
            allow_cloud_push(&home, grant).unwrap();
            assert_eq!(
                cloud_push_allowed(&home, "sample/repo", now),
                allowed,
                "{given:?} {now:?}"
            );
        }
    }
}
