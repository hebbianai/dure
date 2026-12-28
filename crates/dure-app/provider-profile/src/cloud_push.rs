//! The repositories whose cloud agents the person lets push without being
//! asked each time (#4429).

use std::path::Path;

use dure_app::AgentCloudRepositoryV1;
use serde::{Deserialize, Serialize};

use crate::repository_grants::{Grant, Grants, same};

const GRANTS: Grants = Grants {
    path: "cloud-push/allowed.json",
    name: "the repositories cloud agents may push to",
};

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

impl Grant for CloudPushGrant {
    fn repository(&self) -> &str {
        &self.repository
    }
}

pub fn cloud_push_grants(dure_home: &Path) -> Result<Vec<CloudPushGrant>, String> {
    GRANTS.read(dure_home)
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
        grants.iter().any(|grant| {
            same(&grant.repository, repository)
                && (!matches!(grant.seen_by, Private | Internal) || seen_by == grant.seen_by)
        })
    })
}

/// Records the person's yes.
pub fn allow_cloud_push(dure_home: &Path, grant: CloudPushGrant) -> Result<(), String> {
    GRANTS.give(dure_home, grant)
}

pub fn take_back_cloud_push(dure_home: &Path, repository: &str) -> Result<(), String> {
    GRANTS.take_back::<CloudPushGrant>(dure_home, repository)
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
        std::fs::write(GRANTS.path(&home), "{").unwrap();
        assert!(!cloud_push_allowed(&home, "sample/other"));
        assert!(allow_cloud_push(&home, grant("sample/repo", 5)).is_err());
        assert_eq!(std::fs::read(GRANTS.path(&home)).unwrap(), b"{");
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
