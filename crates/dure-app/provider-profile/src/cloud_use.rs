//! The repositories whose tasks go to the cloud when it suits them, without
//! the start naming a place (#4429). Off until the person turns it on, because
//! the code goes to the service that runs the task.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::repository_grants::{Grant, Grants, same};

const GRANTS: Grants = Grants {
    path: "cloud-use/allowed.json",
    name: "the repositories that use the cloud when possible",
};

/// The person's yes for one GitHub repository.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudUseGrant {
    /// `owner/name`.
    pub repository: String,
    /// The providers whose clouds the person was told of. Another one that
    /// Dure learns later isn't covered.
    pub clouds: Vec<String>,
    pub at_ms: u64,
}

impl Grant for CloudUseGrant {
    fn repository(&self) -> &str {
        &self.repository
    }
}

pub fn cloud_use_grants(dure_home: &Path) -> Result<Vec<CloudUseGrant>, String> {
    GRANTS.read(dure_home)
}

/// The clouds the person said yes to for `repository`. What can't be read is
/// no yes.
#[must_use]
pub fn cloud_use_allowed(dure_home: &Path, repository: &str) -> Vec<String> {
    cloud_use_grants(dure_home)
        .unwrap_or_default()
        .into_iter()
        .find(|grant| same(&grant.repository, repository))
        .map(|grant| grant.clouds)
        .unwrap_or_default()
}

/// Records the person's yes, for these clouds and no other.
pub fn allow_cloud_use(dure_home: &Path, grant: CloudUseGrant) -> Result<(), String> {
    GRANTS.give(dure_home, grant)
}

pub fn take_back_cloud_use(dure_home: &Path, repository: &str) -> Result<(), String> {
    GRANTS.take_back::<CloudUseGrant>(dure_home, repository)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_uses_the_cloud_only_while_the_person_wants_it() {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap().join(".dure");
        std::fs::create_dir(&home).unwrap();
        let grant = |repository: &str, clouds: &[&str]| CloudUseGrant {
            repository: repository.into(),
            clouds: clouds.iter().map(ToString::to_string).collect(),
            at_ms: 1,
        };
        let clouds = |repository| cloud_use_allowed(&home, repository);
        assert!(clouds("sample/repo").is_empty());
        allow_cloud_use(&home, grant("Sample/Repo", &["codex"])).unwrap();
        // A cloud that wasn't named then isn't covered.
        assert_eq!(clouds("sample/repo"), ["codex"]);
        assert!(clouds("sample/other").is_empty());
        allow_cloud_use(&home, grant("sample/repo", &["codex", "claude"])).unwrap();
        assert_eq!(clouds("sample/repo"), ["codex", "claude"]);
        // It says nothing about pushes, and a yes to pushes nothing about it.
        assert!(crate::cloud_push_grants(&home).unwrap().is_empty());
        take_back_cloud_use(&home, "sample/repo").unwrap();
        assert!(clouds("sample/repo").is_empty());

        allow_cloud_use(&home, grant("sample/repo", &["codex"])).unwrap();
        std::fs::write(GRANTS.path(&home), "{").unwrap();
        assert!(clouds("sample/repo").is_empty());
    }
}
