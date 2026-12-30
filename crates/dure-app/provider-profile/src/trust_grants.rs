//! The person's own answers to Dure's question whether to trust a folder.
//!
//! An answer is one entry in the record of one provider in one of the person's
//! homes, where that provider would have written it. The ledger keeps where the
//! answer came from, so that Dure can show it and take back that entry, and
//! never one the person made elsewhere.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::claude_shared_state::TRUST_WAIT;
use crate::trust_ledger::TrustLedger;
use crate::trust_made::MadeFolder;
use crate::{
    WORKSPACE_TRUST_RECORDS, WorkspaceTrustRecord, account_folders, claude_shared_state,
    kept_settings, lock_profile_until, prepare_provider_default_profile_state,
    prune_worktree_trust, shared_accounts, takes_folder_trust,
};

/// Where the person answered. Versions up to 0.3.31 read nothing but `window`
/// here, and none of the answers where one says something else. While they are
/// supported, an answer from a phone keeps it, and names the phone in
/// [`FolderTrustGrant::phone`], which they skip.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustAnsweredOn {
    /// The app's main window.
    Window,
    /// Somewhere a later version knows.
    #[serde(other)]
    Unknown,
}

/// The person's own paired phone, by the name and ID it has in Dure.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnsweredPhone {
    pub name: String,
    pub device_id: String,
}

/// One answer that trusted a folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderTrustGrant {
    pub provider: String,
    /// The account's folder name, or none for the person's own login.
    pub account: Option<String>,
    /// The whole canonical path.
    pub folder: String,
    pub answered_on: TrustAnsweredOn,
    /// The phone it was answered on instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<AnsweredPhone>,
    pub at_ms: u64,
}

/// Whether the person's own login trusts `folder`, where an answer there reaches
/// every account: Codex's take their trust from it at each launch. None where an
/// answer is for one account, or where their own settings can't take it.
pub fn shared_trust(platform_home: &Path, provider: &str, folder: &Path) -> Option<bool> {
    if provider != "codex" || !takes_folder_trust(provider, platform_home) {
        return None;
    }
    crate::workspace_trusted(provider, platform_home, folder)?.ok()
}

/// Records the person's answer: `grant.folder` is trusted by that provider in
/// that account and nowhere else, and says whether it wrote. An answer that
/// names a Codex account stays there: an older backend's card promised no more.
/// Nothing is written or recorded where the provider wouldn't have asked.
/// `may_answer` is asked last, under the locks, also where nothing is left to
/// write: a phone may have been removed while this waited.
pub fn grant_folder_trust(
    dure_home: &Path,
    platform_home: &Path,
    grant: &FolderTrustGrant,
    may_answer: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let grant = grant.normalized();
    let grant = grant.as_ref();
    let (record, settings) = grant.target(dure_home, platform_home)?;
    let folder = Path::new(&grant.folder);
    if !crate::trust_file::is_canonical(folder) {
        return Err("the folder is gone or is a link now".into());
    }
    let ledger = TrustLedger::open(dure_home)?;
    // What the person answered meanwhile in another Claude account counts in
    // this one, and stays theirs.
    prepare_provider_default_profile_state(record.provider, dure_home, platform_home);
    let _claude = claude_lock(dure_home, record)?;
    let trusted = (record.read)(&settings, folder)?;
    may_answer()?;
    // Theirs from here on, whatever became of the folder Dure once made there.
    let made = |row: &MadeFolder| row.provider == grant.provider && row.folder == grant.folder;
    if ledger.made()?.iter().any(made) {
        ledger.change_made(|rows| rows.retain(|row| !made(row)))?;
    }
    if trusted {
        return Ok(false);
    }
    // Recorded first: trust nobody can take back would be worse than a record
    // of trust that isn't there, which `folder_trust_grants` leaves out.
    ledger.add_grant(grant)?;
    write_entry(record, &settings, &grant.folder, || {
        ledger.remove_grant(grant)
    })
}

/// The homes that hold a provider's answer about a project: the person's own
/// login, from which their accounts take theirs, or each account where that
/// login has no record.
fn project_homes(
    dure_home: &Path,
    platform_home: &Path,
    record: &WorkspaceTrustRecord,
) -> Result<Vec<Option<String>>, String> {
    if takes_folder_trust(record.provider, platform_home) {
        return Ok(vec![None]);
    }
    let prefix = format!("{}-", record.provider);
    let accounts = account_folders(&dure_home.join("accounts"))?;
    Ok(accounts
        .iter()
        .filter(|account| takes_folder_trust(record.provider, account))
        .filter_map(|account| account.file_name()?.to_str())
        .filter(|name| name.starts_with(&prefix))
        .map(|name| Some(name.to_string()))
        .collect())
}

/// What the providers here have on record about a project's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectTrust {
    /// One would still ask about it.
    Asked,
    /// Each that has a record trusts it.
    Trusted,
    /// None would ask, and one the person refused or that can't be read is no
    /// trust. Nor is it where no provider has a record.
    Unknown,
}

/// The [`ProjectTrust`] of `folder`, a canonical path the person may trust as a
/// project.
pub fn project_trust(
    dure_home: &Path,
    platform_home: &Path,
    folder: &Path,
) -> Result<ProjectTrust, String> {
    let mut answers = Vec::new();
    for record in WORKSPACE_TRUST_RECORDS {
        for account in project_homes(dure_home, platform_home, record)? {
            let (record, settings) = target(
                dure_home,
                platform_home,
                record.provider,
                account.as_deref(),
            )?;
            answers.push((record.read)(&settings, folder));
        }
    }
    Ok(if answers.contains(&Ok(false)) {
        ProjectTrust::Asked
    } else if !answers.is_empty() && answers.iter().all(|answer| *answer == Ok(true)) {
        ProjectTrust::Trusted
    } else {
        ProjectTrust::Unknown
    })
}

/// Records that the person trusts `folder`, a canonical path, as a project:
/// with every provider that has a record here ([`project_homes`]), each as an
/// answer of its own that can be taken back. One that can't be written is named
/// in the error; the others are still written. `may_answer` is asked for each,
/// as [`grant_folder_trust`] does.
pub fn grant_project_trust(
    dure_home: &Path,
    platform_home: &Path,
    folder: &str,
    at_ms: u64,
    may_answer: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let mut refused = Vec::new();
    for record in WORKSPACE_TRUST_RECORDS {
        let homes = project_homes(dure_home, platform_home, record).unwrap_or_else(|why| {
            refused.push(format!("{}: {why}", record.provider));
            Vec::new()
        });
        for account in homes {
            let grant = FolderTrustGrant {
                provider: record.provider.into(),
                account,
                folder: folder.into(),
                answered_on: TrustAnsweredOn::Window,
                phone: None,
                at_ms,
            };
            if let Err(why) = grant_folder_trust(dure_home, platform_home, &grant, &may_answer) {
                refused.push(format!("{}: {why}", record.provider));
            }
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("; "))
    }
}

/// Writes one entry the ledger just recorded; `forget` drops that record again
/// where nothing was written.
pub(crate) fn write_entry(
    record: &WorkspaceTrustRecord,
    settings: &Path,
    folder: &str,
    forget: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let written = (record.trust)(settings, folder);
    if written != Ok(true) {
        forget()?;
    }
    match written {
        Ok(false) => Err("the provider keeps no settings in this account yet".into()),
        written => written,
    }
}

/// The answers whose trust is still there, oldest first. One whose entry the
/// person took out is forgotten, so that an entry they make there later is
/// never taken for Dure's.
pub fn folder_trust_grants(
    dure_home: &Path,
    platform_home: &Path,
) -> Result<Vec<FolderTrustGrant>, String> {
    let Some(ledger) = TrustLedger::existing(dure_home)? else {
        return Ok(Vec::new());
    };
    // One that can't be read now is kept: it may still be trusted.
    let (kept, gone): (Vec<_>, Vec<_>) = ledger.grants()?.into_iter().partition(|grant| {
        grant
            .target(dure_home, platform_home)
            .map_or(true, |(record, settings)| {
                (record.lists)(&settings, &grant.folder).unwrap_or(true)
            })
    });
    for grant in &gone {
        ledger.remove_grant(grant)?;
    }
    Ok(kept)
}

/// Takes one answer back: its entry, and the copies Dure made of it. An entry
/// the person took out since stays out, and only the record goes.
pub fn take_back_folder_trust(
    dure_home: &Path,
    platform_home: &Path,
    grant: &FolderTrustGrant,
) -> Result<(), String> {
    let grant = grant.normalized();
    let grant = grant.as_ref();
    let (record, settings) = grant.target(dure_home, platform_home)?;
    let answered = {
        let Some(ledger) = TrustLedger::existing(dure_home)? else {
            return Err("this answer is not recorded".into());
        };
        if !ledger.grants()?.contains(grant) {
            return Err("this answer is not recorded".into());
        }
        let _claude = claude_lock(dure_home, record)?;
        if (record.lists)(&settings, &grant.folder)? {
            (record.untrust)(&settings, &grant.folder)?;
        }
        ledger.remove_grant(grant)?;
        ledger.grants()?
    };
    let unknown = if record.provider == "codex" && grant.account.is_none() {
        take_back_unknown_copies(dure_home, record, &grant.folder, &answered)
    } else {
        Ok(())
    };
    // What can't be taken back now is tried again at every later prune.
    let _ = prune_worktree_trust(dure_home, platform_home);
    unknown
}

/// A Codex account's next launch drops what it took from the person's own
/// settings, by its record of the last one. Without that record nobody knows
/// whose its trust is, so it goes now: at worst Dure asks once more. The
/// account's lock has a launch that read those settings earlier end first. One
/// of the `answered` accounts has an answer of its own, which stays.
fn take_back_unknown_copies(
    dure_home: &Path,
    record: &WorkspaceTrustRecord,
    folder: &str,
    answered: &[FolderTrustGrant],
) -> Result<(), String> {
    let accounts = dure_home.join("accounts");
    let deadline = Instant::now() + TRUST_WAIT;
    let mut refused = Vec::new();
    for directory in account_folders(&accounts)? {
        let Some(name) = directory.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let settings = record.at(&directory);
        if !name.starts_with("codex-")
            || !settings.exists()
            || answered.iter().any(|other| {
                other.provider == record.provider
                    && other.account.as_deref() == Some(name)
                    && other.folder == folder
            })
        {
            continue;
        }
        let taken = lock_profile_until(&accounts, name, deadline).and_then(|_launch| {
            if !kept_settings::knows_the_homes(&directory, record.account_path)
                && (record.lists)(&settings, folder)?
            {
                (record.untrust)(&settings, folder)?;
            }
            Ok(())
        });
        if let Err(error) = taken {
            refused.push(format!("{name}: {error}"));
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("; "))
    }
}

impl FolderTrustGrant {
    fn normalized(&self) -> std::borrow::Cow<'_, Self> {
        let folder = crate::trust_file::folder_key(&self.folder);
        if folder == self.folder {
            return std::borrow::Cow::Borrowed(self);
        }
        std::borrow::Cow::Owned(Self {
            folder: folder.into(),
            ..self.clone()
        })
    }

    fn target(
        &self,
        dure_home: &Path,
        platform_home: &Path,
    ) -> Result<(&'static WorkspaceTrustRecord, PathBuf), String> {
        target(
            dure_home,
            platform_home,
            &self.provider,
            self.account.as_deref(),
        )
    }
}

/// This provider's record, and its file in this account.
pub(crate) fn target(
    dure_home: &Path,
    platform_home: &Path,
    provider: &str,
    account: Option<&str>,
) -> Result<(&'static WorkspaceTrustRecord, PathBuf), String> {
    let record = WORKSPACE_TRUST_RECORDS
        .iter()
        .find(|record| record.provider == provider)
        .ok_or("this provider keeps no folder trust Dure can write")?;
    let home = match account {
        None => platform_home.to_path_buf(),
        Some(account) => {
            let named = Path::new(account)
                .file_name()
                .and_then(|name| name.to_str())
                == Some(account)
                && account.starts_with(&format!("{}-", record.provider));
            if !named {
                return Err("this is not an account of the provider".into());
            }
            crate::require_multiple_accounts()?;
            dure_home.join("accounts").join(account)
        }
    };
    Ok((record, record.at(&home)))
}

/// Everyone who writes Claude's records takes this lock.
pub(crate) fn claude_lock(
    dure_home: &Path,
    record: &WorkspaceTrustRecord,
) -> Result<Option<crate::ProfileLock>, String> {
    let account_root = dure_home.join("accounts");
    if record.provider != "claude" || shared_accounts(dure_home)?.is_empty() {
        return Ok(None);
    }
    claude_shared_state::lock(&account_root).map(Some)
}

#[cfg(test)]
#[path = "trust_grants_tests.rs"]
pub(crate) mod tests;
