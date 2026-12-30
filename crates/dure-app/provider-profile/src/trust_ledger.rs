//! The entries Dure itself added to a provider's trusted folders, so that it
//! can take back those and never one the person made.

use crate::platform::ledger_id;
use dure_private_files::Entry;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::read_settings_file;
use crate::trust_file::{LOCK_WAIT, TrustFile};
use crate::trust_grants::FolderTrustGrant;
use crate::trust_made::MadeFolder;

const MAX_LEDGER_BYTES: u64 = 4 * 1024 * 1024;
const CLAIMS: &str = "entries";
/// The person's answers in Dure. Missing until the first one.
const GRANTS: &str = "grants";
/// The folders Dure made for agents without a project. Missing until the first.
const MADE: &str = "made";

/// Longer than for settings: whoever holds the ledger may itself be waiting for
/// those.
const LEDGER_WAIT: Duration = LOCK_WAIT.saturating_mul(3);

/// One entry Dure added: a worktree's, on its repository's trust, or else a copy
/// of an entry the person made in another of their homes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Claim {
    pub(crate) settings: PathBuf,
    /// The entry's text, the folder's canonical path.
    pub(crate) entry: String,
    #[serde(default)]
    pub(crate) state: ClaimState,
    #[serde(flatten)]
    worktree: Option<Worktree>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClaimState {
    /// Dure is adding the entry or taking it out, or ended while it did.
    Changing,
    /// Dure added it.
    #[default]
    Added,
    /// The person took it out. Dure never adds it there again.
    TakenBack,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Worktree {
    /// The main folder of the repository whose trust it took on.
    repository: PathBuf,
    device: u64,
    inode: u64,
}

impl Claim {
    pub(crate) fn copy(settings: &Path, entry: &str) -> Self {
        Self {
            settings: dunce::simplified(settings).into(),
            entry: entry.into(),
            state: ClaimState::Changing,
            worktree: None,
        }
    }

    pub(crate) fn worktree(
        settings: &Path,
        entry: &str,
        repository: &Path,
    ) -> Result<Self, String> {
        let folder = Entry::at(Path::new(entry)).map_err(|error| error.to_string())?;
        let (device, inode) = ledger_id(&folder);
        Ok(Self {
            worktree: Some(Worktree {
                repository: dunce::simplified(repository).into(),
                device,
                inode,
            }),
            ..Self::copy(settings, entry)
        })
    }

    /// The folder the person must have trusted for this entry to stay.
    pub(crate) fn source(&self) -> &Path {
        self.worktree
            .as_ref()
            .map_or(Path::new(&self.entry), |worktree| &worktree.repository)
    }

    /// Whether a worktree's entry still names the folder it was added for: the
    /// same directory, which the recorded repository still names as its
    /// worktree. A copy is about the text alone, as the person's entry is.
    pub(crate) fn names_its_folder(&self) -> bool {
        self.worktree.as_ref().is_none_or(|worktree| {
            Entry::at(Path::new(&self.entry)).is_ok_and(|folder| {
                folder.metadata().is_dir()
                    && !folder.is_link()
                    && ledger_id(&folder) == (worktree.device, worktree.inode)
            }) && dure_git_checkout::linked_worktree_repository(Path::new(&self.entry)).as_ref()
                == Some(&worktree.repository)
        })
    }
}

/// The ledger in Dure's home, locked for as long as this lives. Whoever also
/// writes the provider's settings takes this lock first.
pub(crate) struct TrustLedger {
    path: PathBuf,
    _lock: File,
}

impl TrustLedger {
    /// None when Dure never added an entry.
    pub(crate) fn existing(dure_home: &Path) -> Result<Option<Self>, String> {
        let path = path(dure_home);
        if !path.try_exists().map_err(|error| error.to_string())? {
            return Ok(None);
        }
        let _lock = file(&path).lock(LEDGER_WAIT)?;
        Ok(Some(Self { path, _lock }))
    }

    pub(crate) fn open(dure_home: &Path) -> Result<Self, String> {
        let path = path(dure_home);
        let _lock = file(&path).lock_or_make(LEDGER_WAIT, b"{\"entries\": []}\n")?;
        Ok(Self { path, _lock })
    }

    fn read<T>(&self, list: fn(&Value) -> Result<Vec<T>, String>) -> Result<Vec<T>, String> {
        read(&self.path, list)
    }

    /// The made folders as last written, without the lock: enough to see that a
    /// folder or an agent has none, or can't be looked up.
    pub(crate) fn peek_made(dure_home: &Path) -> Vec<MadeFolder> {
        read(&path(dure_home), parse_made).unwrap_or_default()
    }

    /// The folders trusted for the account in `directory` alone, by the person's
    /// answer or because Dure made them, as last written and without the lock. An
    /// entry is recorded before it is written, so read this after the settings.
    pub(crate) fn peek_answered(directory: &Path) -> Vec<String> {
        let name = directory.file_name().and_then(|name| name.to_str());
        let Some(dure_home) = directory.parent().and_then(Path::parent) else {
            return Vec::new();
        };
        let grants = read(&path(dure_home), parse_grants).unwrap_or_default();
        let own = grants.into_iter().filter(|grant| {
            name.is_some_and(|name| {
                grant.account.as_deref() == Some(name)
                    && name.starts_with(&format!("{}-", grant.provider))
            })
        });
        let made = Self::peek_made(dure_home).into_iter();
        let made = made.filter(|made| name.is_some_and(|name| made.counts_in(name)));
        own.map(|grant| grant.folder)
            .chain(made.map(|made| made.folder))
            .collect()
    }

    pub(crate) fn claims(&self) -> Result<Vec<Claim>, String> {
        self.read(parse)
    }

    pub(crate) fn add(&self, claim: &Claim) -> Result<(), String> {
        self.change(|claims| claims.push(claim.clone()))
    }

    pub(crate) fn remove(&self, claim: &Claim) -> Result<(), String> {
        self.change(|claims| claims.retain(|other| other != claim))
    }

    /// The claim as it is recorded now.
    pub(crate) fn mark(&self, claim: &Claim, state: ClaimState) -> Result<Claim, String> {
        let marked = Claim {
            state,
            ..claim.clone()
        };
        self.change(|claims| {
            for other in claims.iter_mut().filter(|other| *other == claim) {
                *other = marked.clone();
            }
        })?;
        Ok(marked)
    }

    pub(crate) fn grants(&self) -> Result<Vec<FolderTrustGrant>, String> {
        self.read(parse_grants)
    }

    pub(crate) fn add_grant(&self, grant: &FolderTrustGrant) -> Result<(), String> {
        let others = |other: &FolderTrustGrant| {
            (&other.provider, &other.account, &other.folder)
                != (&grant.provider, &grant.account, &grant.folder)
        };
        self.change_grants(others, Some(grant))
    }

    pub(crate) fn remove_grant(&self, grant: &FolderTrustGrant) -> Result<(), String> {
        self.change_grants(|other| other != grant, None)
    }

    pub(crate) fn made(&self) -> Result<Vec<MadeFolder>, String> {
        self.read(parse_made)
    }

    pub(crate) fn change_made(
        &self,
        change: impl FnOnce(&mut Vec<MadeFolder>),
    ) -> Result<(), String> {
        self.write(|document| {
            let mut made = parse_made(document)?;
            change(&mut made);
            document[MADE] = serde_json::to_value(made).map_err(|error| error.to_string())?;
            Ok(())
        })
    }

    /// Those that stay keep what a later version wrote in them.
    fn change_grants(
        &self,
        stays: impl Fn(&FolderTrustGrant) -> bool,
        added: Option<&FolderTrustGrant>,
    ) -> Result<(), String> {
        self.write(|document| {
            let read = parse_grants(document)?;
            let written = document.get(GRANTS).and_then(Value::as_array).cloned();
            let mut grants: Vec<Value> = written
                .unwrap_or_default()
                .into_iter()
                .zip(read)
                .filter(|(_, grant)| stays(grant))
                .map(|(written, _)| written)
                .collect();
            if let Some(grant) = added {
                grants.push(serde_json::to_value(grant).map_err(|error| error.to_string())?);
            }
            document[GRANTS] = grants.into();
            Ok(())
        })
    }

    /// Forgets that Dure wrote this entry, for whatever reason: the person made
    /// it theirs everywhere.
    pub(crate) fn release(&self, entry: &str) -> Result<(), String> {
        if self.claims()?.iter().any(|claim| claim.entry == entry) {
            self.change(|claims| claims.retain(|claim| claim.entry != entry))?;
        }
        if self.grants()?.iter().any(|grant| grant.folder == entry) {
            self.change_grants(|grant| grant.folder != entry, None)?;
        }
        if self.made()?.iter().any(|made| made.folder == entry) {
            self.change_made(|made| made.retain(|made| made.folder != entry))?;
        }
        Ok(())
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Claim>)) -> Result<(), String> {
        self.write(|document| {
            let mut claims = parse(document)?;
            change(&mut claims);
            document[CLAIMS] = serde_json::to_value(claims).map_err(|error| error.to_string())?;
            Ok(())
        })
    }

    fn write(&self, change: impl FnOnce(&mut Value) -> Result<(), String>) -> Result<(), String> {
        let written =
            file(&self.path).edit_locked(|| {}, |document| change(document).map(|()| true))?;
        written
            .then_some(())
            .ok_or_else(|| "the trust ledger is gone".into())
    }
}

fn read<T>(path: &Path, list: fn(&Value) -> Result<Vec<T>, String>) -> Result<Vec<T>, String> {
    let Some((source, _)) = read_settings_file(path)? else {
        return Ok(Vec::new());
    };
    list(&serde_json::from_slice(&source).map_err(|error| error.to_string())?)
}

fn path(dure_home: &Path) -> PathBuf {
    dunce::simplified(dure_home).join("worktree-trust/antigravity.json")
}

fn file(path: &Path) -> TrustFile<'_> {
    TrustFile {
        path,
        name: "Dure's trust ledger entries",
        max_bytes: MAX_LEDGER_BYTES,
        takes_entries: crate::trust_file::is_json,
    }
}

fn parse_grants(document: &Value) -> Result<Vec<FolderTrustGrant>, String> {
    document.get(GRANTS).map_or(Ok(Vec::new()), |grants| {
        Vec::deserialize(grants)
            .map_err(|error| format!("the trust ledger's answers are unreadable: {error}"))
    })
}

fn parse_made(document: &Value) -> Result<Vec<MadeFolder>, String> {
    document.get(MADE).map_or(Ok(Vec::new()), |made| {
        Vec::deserialize(made).map_err(|error| {
            format!("the trust ledger's list of made folders is unreadable: {error}")
        })
    })
}

fn parse(document: &Value) -> Result<Vec<Claim>, String> {
    let claims = document
        .get(CLAIMS)
        .ok_or("the trust ledger has no entries list")?;
    Vec::deserialize(claims).map_err(|error| format!("the trust ledger is unreadable: {error}"))
}
