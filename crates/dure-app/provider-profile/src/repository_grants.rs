//! What the person allowed for a GitHub repository once and for all, one file
//! per kind (#4429). Only the app's main window writes one; the backend only
//! reads them, and no command of the CLI gives one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::read_settings_file;
use crate::trust_file::{LOCK_WAIT, TrustFile, is_json};

const REPOSITORIES: &str = "repositories";

pub(crate) trait Grant: Serialize + DeserializeOwned {
    /// `owner/name`.
    fn repository(&self) -> &str;

    /// This answer where `before` was the last one for the repository.
    #[must_use]
    fn after(self, _before: Self) -> Self {
        self
    }
}

pub(crate) struct Grants {
    /// Below Dure's home.
    pub(crate) path: &'static str,
    /// What the file lists, for a message.
    pub(crate) name: &'static str,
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

/// GitHub's names don't tell upper from lower case.
pub(crate) fn same(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

impl Grants {
    pub(crate) fn path(&self, dure_home: &Path) -> PathBuf {
        dure_home.join(self.path)
    }

    fn file<'a>(&self, path: &'a Path) -> TrustFile<'a> {
        TrustFile {
            path,
            name: self.name,
            max_bytes: 1024 * 1024,
            takes_entries: is_json,
        }
    }

    fn parse<G: Grant>(&self, document: &Value) -> Result<Vec<G>, String> {
        Vec::deserialize(&document[REPOSITORIES])
            .map_err(|error| format!("{} are unreadable: {error}", self.name))
    }

    pub(crate) fn read<G: Grant>(&self, dure_home: &Path) -> Result<Vec<G>, String> {
        let Some((source, _)) = read_settings_file(&self.path(dure_home))? else {
            return Ok(Vec::new());
        };
        self.parse(&serde_json::from_slice(&source).map_err(|error| error.to_string())?)
    }

    /// Records the person's yes.
    pub(crate) fn give<G: Grant>(&self, dure_home: &Path, grant: G) -> Result<(), String> {
        require_valid(grant.repository())?;
        let path = self.path(dure_home);
        let _lock = self
            .file(&path)
            .lock_or_make(LOCK_WAIT, b"{\"repositories\": []}\n")?;
        self.change(&path, |grants: &mut Vec<G>| {
            let last = grants
                .iter()
                .position(|other| same(other.repository(), grant.repository()));
            let grant = match last {
                Some(at) => grant.after(grants.remove(at)),
                None => grant,
            };
            grants.push(grant);
        })
    }

    pub(crate) fn take_back<G: Grant>(
        &self,
        dure_home: &Path,
        repository: &str,
    ) -> Result<(), String> {
        require_valid(repository)?;
        let path = self.path(dure_home);
        if !path.try_exists().map_err(|error| error.to_string())? {
            return Ok(());
        }
        let _lock = self.file(&path).lock(LOCK_WAIT)?;
        self.change(&path, |grants: &mut Vec<G>| {
            grants.retain(|grant| !same(grant.repository(), repository));
        })
    }

    /// For a caller that holds the lock.
    fn change<G: Grant>(
        &self,
        path: &Path,
        change: impl FnOnce(&mut Vec<G>),
    ) -> Result<(), String> {
        let written = self.file(path).edit_locked(
            || {},
            |document| {
                let mut grants = self.parse(document)?;
                change(&mut grants);
                document[REPOSITORIES] = json!(grants);
                Ok(true)
            },
        )?;
        written
            .then_some(())
            .ok_or_else(|| "the list of repositories is gone".into())
    }
}
