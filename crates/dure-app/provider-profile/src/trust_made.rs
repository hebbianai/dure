//! Trust for a folder Dure made for one agent that has no project.
//!
//! The person asked for that agent, and nothing was in its folder yet, so there
//! is nothing to ask them about. The ledger keeps which directory it was made
//! for: the entry goes with the agent or the folder, and never returns.

use crate::platform::ledger_id;
use dure_private_files::Entry;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::trust_grants::{claude_lock, target, write_entry};
use crate::trust_ledger::TrustLedger;
use crate::{
    antigravity_trust, keeps_workspace_trust, prepare_provider_default_profile_state,
    shared_accounts,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MadeFolder {
    agent: String,
    pub(crate) provider: String,
    /// The account's folder name, or none for the person's own login.
    account: Option<String>,
    /// The whole canonical path.
    pub(crate) folder: String,
    device: u64,
    inode: u64,
    /// Its agent was removed: the entry goes as soon as it can be taken out.
    #[serde(default)]
    ended: bool,
    /// What a later version wrote.
    #[serde(flatten)]
    later: serde_json::Map<String, serde_json::Value>,
}

impl MadeFolder {
    /// Whether `account`, a login's folder name, is still to trust the folder.
    pub(crate) fn counts_in(&self, account: &str) -> bool {
        self.account.as_deref() == Some(account) && !self.ended && self.is_there()
    }

    /// Whether the entry still names the directory Dure made. One that can't be
    /// looked at now may.
    fn is_there(&self) -> bool {
        match Entry::at(Path::new(&self.folder)) {
            Ok(folder) => {
                folder.metadata().is_dir()
                    && !folder.is_link()
                    && ledger_id(&folder) == (self.device, self.inode)
            }
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    }
}

/// Records `folder`, which the caller created just now for `agent`, as trusted
/// by that provider in that account, and says whether it wrote. Nothing else is
/// trusted with it, neither what is above it nor another agent's folder.
pub fn trust_made_folder(
    dure_home: &Path,
    platform_home: &Path,
    agent: &str,
    provider: &str,
    account: Option<&str>,
    folder: &Path,
) -> Result<bool, String> {
    if !keeps_workspace_trust(provider) {
        return Ok(false);
    }
    let (record, settings) = target(dure_home, platform_home, provider, account)?;
    let folder = dunce::simplified(folder);
    let entry = folder
        .to_str()
        .ok_or("the folder's path is not valid Unicode")?;
    let made = Entry::at(folder).map_err(|error| error.to_string())?;
    let private = made.metadata().is_dir()
        && !made.is_link()
        && made.owner_only()
        && crate::trust_file::is_canonical(folder);
    // Owner-only also includes 0500. A made folder must have exactly 0700.
    #[cfg(unix)]
    let private = private && std::os::unix::fs::MetadataExt::mode(made.metadata()) & 0o777 == 0o700;
    if !private {
        return Err("the folder is not the private one Dure made".into());
    }
    antigravity_trust::require_only_the_user_can_replace(folder)?;
    let ledger = TrustLedger::open(dure_home)?;
    prepare_provider_default_profile_state(provider, dure_home, platform_home);
    let _claude = claude_lock(dure_home, record)?;
    if provider == "antigravity" {
        antigravity_trust::ensure_settings_for_made_folder(&settings)?;
    }
    if (record.read)(&settings, folder)? {
        return Ok(false);
    }
    let (device, inode) = ledger_id(&made);
    let row = MadeFolder {
        agent: agent.into(),
        provider: provider.into(),
        account: account.map(str::to_string),
        folder: entry.into(),
        device,
        inode,
        ended: false,
        later: serde_json::Map::new(),
    };
    // Recorded first, as an answer is.
    ledger.change_made(|rows| rows.push(row.clone()))?;
    write_entry(record, &settings, entry, || {
        ledger.change_made(|rows| rows.retain(|other| *other != row))
    })
}

/// Marks the trust for the folder made for `agent`, which was removed: the next
/// prune takes it back, and every later one until it could. Says whether there
/// was any. An error has to be tried again, or the entry would stay.
pub fn end_made_trust(dure_home: &Path, agent: &str) -> Result<bool, String> {
    let its = |row: &MadeFolder| row.agent == agent;
    if !TrustLedger::peek_made(dure_home).iter().any(its) {
        return Ok(false);
    }
    TrustLedger::open(dure_home)?.change_made(|rows| {
        for row in rows.iter_mut().filter(|row| its(row)) {
            row.ended = true;
        }
    })?;
    Ok(true)
}

/// Takes back each entry whose agent was removed or whose folder is gone or was
/// replaced. One the person took out is forgotten, so that an entry they make
/// there later is never taken for Dure's.
pub(crate) fn prune_made_trust(dure_home: &Path, platform_home: &Path) -> Result<(), String> {
    settle_those(dure_home, platform_home, |_| true)
}

/// The same for `folder` alone, before a launch there. An error means that the
/// provider may still trust it for a folder that was there before.
pub fn settle_made_trust(
    dure_home: &Path,
    platform_home: &Path,
    folder: &Path,
) -> Result<(), String> {
    // By either name: the folder's own, or one a link took over since.
    let folder = dunce::simplified(folder);
    let canonical = dunce::canonicalize(folder).ok();
    let names = |row: &MadeFolder| {
        let made = dunce::simplified(Path::new(&row.folder));
        folder == made || canonical.as_deref() == Some(made)
    };
    if !TrustLedger::peek_made(dure_home).iter().any(names) {
        return Ok(());
    }
    settle_those(dure_home, platform_home, names)
}

fn settle_those(
    dure_home: &Path,
    platform_home: &Path,
    those: impl Fn(&MadeFolder) -> bool,
) -> Result<(), String> {
    let Some(ledger) = TrustLedger::existing(dure_home)? else {
        return Ok(());
    };
    let refused: Vec<String> = ledger
        .made()?
        .iter()
        .filter(|row| those(row))
        .filter_map(|row| {
            let error = settle(&ledger, dure_home, platform_home, row).err()?;
            Some(format!("{}: {error}", row.folder))
        })
        .collect();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("; "))
    }
}

fn settle(
    ledger: &TrustLedger,
    dure_home: &Path,
    platform_home: &Path,
    row: &MadeFolder,
) -> Result<(), String> {
    let (record, settings) = target(
        dure_home,
        platform_home,
        &row.provider,
        row.account.as_deref(),
    )?;
    let _claude = claude_lock(dure_home, record)?;
    // Claude's accounts share what is trusted in one of them, also once that one
    // was removed. The copies in agy's accounts are claims of their own.
    let files = if record.carry.is_none() {
        record.files(platform_home, &shared_accounts(dure_home)?)
    } else {
        vec![settings]
    };
    let mut refused = None;
    let mut listed = Vec::new();
    for file in &files {
        match (record.lists)(file, &row.folder) {
            Ok(true) => listed.push(file),
            Ok(false) => {}
            Err(error) => refused = Some(error),
        }
    }
    if !row.ended && row.is_there() && (!listed.is_empty() || refused.is_some()) {
        return Ok(());
    }
    for file in listed {
        if let Err(error) = (record.untrust)(file, &row.folder) {
            refused = Some(error);
        }
    }
    refused.map_or(Ok(()), Err)?;
    ledger.change_made(|rows| rows.retain(|other| other != row))
}

#[cfg(test)]
#[path = "trust_made_tests.rs"]
mod tests;
