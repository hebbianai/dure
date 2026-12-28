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

/// Where the person doesn't want to be asked.
const DECLINED: Grants = Grants {
    path: "cloud-use/declined.json",
    name: "the repositories not to ask about for the cloud",
};

/// The person's answer for one GitHub repository.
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

    /// An answer adds its clouds to those the same answer named before.
    fn after(mut self, mut before: Self) -> Self {
        self.clouds.retain(|cloud| !before.clouds.contains(cloud));
        before.clouds.append(&mut self.clouds);
        self.clouds = before.clouds;
        self
    }
}

pub fn cloud_use_grants(dure_home: &Path) -> Result<Vec<CloudUseGrant>, String> {
    GRANTS.read(dure_home)
}

fn clouds_of(grants: Vec<CloudUseGrant>, repository: &str) -> Vec<String> {
    grants
        .into_iter()
        .find(|grant| same(&grant.repository, repository))
        .map(|grant| grant.clouds)
        .unwrap_or_default()
}

/// The clouds the person said yes to for `repository`. What can't be read is
/// no yes.
#[must_use]
pub fn cloud_use_allowed(dure_home: &Path, repository: &str) -> Vec<String> {
    clouds_of(cloud_use_grants(dure_home).unwrap_or_default(), repository)
}

/// The clouds that the person answered about for `repository`: yes, or not to
/// be asked again. An error where either can't be read, so that nobody is asked
/// what they may have answered.
pub fn cloud_use_answers(
    dure_home: &Path,
    repository: &str,
) -> Result<(Vec<String>, Vec<String>), String> {
    Ok((
        clouds_of(cloud_use_grants(dure_home)?, repository),
        clouds_of(DECLINED.read(dure_home)?, repository),
    ))
}

/// Records the person's yes, for these clouds beside those they said yes to
/// before.
pub fn allow_cloud_use(dure_home: &Path, grant: CloudUseGrant) -> Result<(), String> {
    GRANTS.give(dure_home, grant)
}

/// The person doesn't want to be asked about these clouds.
pub fn decline_cloud_use(dure_home: &Path, answer: CloudUseGrant) -> Result<(), String> {
    DECLINED.give(dure_home, answer)
}

/// Turning it off is an answer too, so nothing asks to turn it on again.
pub fn take_back_cloud_use(dure_home: &Path, repository: &str) -> Result<(), String> {
    let given = cloud_use_grants(dure_home)?
        .into_iter()
        .find(|grant| same(&grant.repository, repository));
    GRANTS.take_back::<CloudUseGrant>(dure_home, repository)?;
    // It is off by now. Without this record the person is asked once more.
    if let Some(grant) = given {
        let _ = decline_cloud_use(dure_home, grant);
    }
    Ok(())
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
        let declined = |repository| cloud_use_answers(&home, repository).unwrap().1;
        decline_cloud_use(&home, grant("sample/other", &["claude"])).unwrap();
        decline_cloud_use(&home, grant("sample/other", &["codex"])).unwrap();
        assert_eq!(declined("sample/other"), ["claude", "codex"]);
        assert!(clouds("sample/other").is_empty());
        assert!(declined("sample/repo").is_empty());
        take_back_cloud_use(&home, "sample/repo").unwrap();
        assert!(clouds("sample/repo").is_empty());
        // Nobody asks to turn on again what the person turned off.
        assert_eq!(declined("sample/repo"), ["codex", "claude"]);

        allow_cloud_use(&home, grant("sample/repo", &["codex"])).unwrap();
        std::fs::write(GRANTS.path(&home), "{").unwrap();
        assert!(clouds("sample/repo").is_empty());
        assert!(cloud_use_answers(&home, "sample/repo").is_err());
    }
}
