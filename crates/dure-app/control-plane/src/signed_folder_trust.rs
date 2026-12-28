//! The person's answers about folders on a server, signed by the app on their
//! own computer (#3460).
//!
//! No app runs on a server to write a provider's record there. The person
//! answers on the card in their main window; the app signs that with its key and
//! sends it over SSH. This backend goes by the one key that app put on the server
//! (`phone_hub::signed_answers`), so nobody's word trusts a folder here, only
//! that signature. Without a key nothing counts.
//!
//! An answer counts once, soon after it was signed, and only for the question
//! this backend itself asks: the folder, the provider and the account come from
//! the start that waits. Going on is `folder_questions::SETTLE`, as for an
//! answer on this computer.
//!
//! Adding a project in the app is the person's answer about its folder too
//! (#4448), and so is their list of projects they added before. That signature
//! names the projects; which folder each means is judged here.

use std::path::{Path, PathBuf};

use dure_app::{AgentSpawnJournalStore, OperationIdV1};
use dure_phone_hub::signed_answers::{
    TrustedFolder, folder_take_back_bytes, folder_trust_bytes, project_trust_bytes,
};
use dure_provider_profile::{FolderTrustGrant, ProjectTrust, TrustAnsweredOn};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::agent_spawn_support::store_error;
use crate::folder_questions::{Asked, asked};
use crate::owner_write_access::{AccountDirectory, SystemAccounts};
use crate::phone_hub::signed_answers::{
    FreshSignedApp as Fresh, SignedAppCodes, SignedAppProof as Signed, verify_signed_app,
};
use crate::project_catalog::{only_the_user_writes, valid_project_path};
use crate::{BackendDispatchError, ServiceState};

/// Trusts the folder a start waits for.
pub(crate) const GIVE: &str = "folder_trust.give";
/// Trusts the projects the person added.
pub(crate) const GIVE_PROJECTS: &str = "folder_trust.give_projects";
/// Which of some projects a provider here would still ask about, and which each
/// trusts.
pub(crate) const UNTRUSTED_PROJECTS: &str = "folder_trust.untrusted_projects";
/// The answers whose trust still stands, for the person's Settings.
pub(crate) const GIVEN: &str = "folder_trust.given";
/// Takes one of them back.
pub(crate) const TAKE_BACK: &str = "folder_trust.take_back";

/// When each app this server went by last signed an answer it took, by its key.
const LAST_FILE: &str = "folder-answers-last.json";
/// As many projects as the catalog holds.
const MAX_PROJECTS: usize = 128;
const SIGNED_CODES: SignedAppCodes = SignedAppCodes {
    last_file: LAST_FILE,
    no_key: NO_KEY,
    other_app: OTHER_APP,
    not_signed: NOT_SIGNED,
    expired: EXPIRED,
    used: USED,
    terminal: false,
};

const INVALID: &str = "folder_trust_request_invalid";
/// Refused: no app put its key here.
const NO_KEY: &str = "folder_trust_no_key";
/// Refused: this server goes by another app.
const OTHER_APP: &str = "folder_trust_other_app";
/// Refused: the key it names didn't sign it.
const NOT_SIGNED: &str = "folder_trust_not_signed";
/// Refused: it was signed too long ago, or one of the clocks is wrong.
const EXPIRED: &str = "folder_trust_answer_expired";
/// Refused: this answer, or a later one, counted already.
const USED: &str = "folder_trust_answer_used";
/// Refused: no start waits for exactly this.
const NOT_ASKED: &str = "folder_trust_not_asked";
/// Refused: Dure has no such answer to take back.
const NOT_GIVEN: &str = "folder_trust_not_given";
/// Refused: the folder isn't as it was when the person was asked. Going on
/// (`folder_questions::SETTLE`) asks again, about the folder as it is now.
const CHANGED: &str = "folder_trust_folder_changed";
/// The provider's record couldn't be changed; the message says why.
const NOT_WRITTEN: &str = "folder_trust_not_written";
/// Why a project's folder is never trusted, and the code where that is all that
/// kept the projects from it.
const OTHERS_WRITE: &str = "others can write to the folder";
const HOME_OR_ABOVE: &str = "the home folder and those above it are not trusted";
const NEVER_TRUSTED: [(&str, &str); 2] = [
    (OTHERS_WRITE, "folder_trust_folder_shared"),
    (HOME_OR_ABOVE, "folder_trust_home_folder"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GiveBody {
    schema_version: u16,
    operation_id: OperationIdV1,
    folder: String,
    provider_id: String,
    account: Option<String>,
    signed: Signed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GiveProjectsBody {
    schema_version: u16,
    folders: Vec<String>,
    signed: Signed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UntrustedProjectsBody {
    schema_version: u16,
    folders: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TakeBackBody {
    schema_version: u16,
    folder: String,
    provider_id: String,
    account: Option<String>,
    given_at_ms: u64,
    signed: Signed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GivenBody {
    schema_version: u16,
}

fn parse<T: DeserializeOwned>(
    body: &Value,
    version: impl FnOnce(&T) -> u16,
) -> Result<T, BackendDispatchError> {
    let body = serde_json::from_value(body.clone()).map_err(|_| INVALID.to_string())?;
    if version(&body) != 1 {
        return Err(INVALID.into());
    }
    Ok(body)
}

fn refused(code: &str, why: &str) -> BackendDispatchError {
    BackendDispatchError::from(code).with_message(why)
}

fn fresh(
    state: &ServiceState,
    signed: &Signed,
    bytes: &[u8],
) -> Result<Fresh, BackendDispatchError> {
    verify_signed_app(
        &state.home,
        signed,
        bytes,
        &SIGNED_CODES,
        storage_failure_msg,
    )
}

fn storage_failure(error: impl std::fmt::Display) -> BackendDispatchError {
    storage_failure_msg(error.to_string())
}

fn storage_failure_msg(error: String) -> BackendDispatchError {
    BackendDispatchError::from(format!("folder_trust_storage_failed: {error}"))
}

fn not_written(why: String) -> BackendDispatchError {
    BackendDispatchError::from(NOT_WRITTEN).with_message(&why)
}

pub(crate) async fn give(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    give_by(state, body, SystemAccounts).await
}

/// `give`, where `accounts` says who else may write to a folder.
pub(crate) async fn give_by(
    state: &ServiceState,
    body: &Value,
    accounts: impl AccountDirectory + Send + 'static,
) -> Result<Value, BackendDispatchError> {
    let GiveBody {
        operation_id,
        folder,
        provider_id: provider,
        account,
        signed,
        ..
    } = parse(body, |body: &GiveBody| body.schema_version)?;
    let named = TrustedFolder {
        folder: &folder,
        provider: &provider,
        account: account.as_deref(),
    };
    let bytes = folder_trust_bytes(&state.scope_id, operation_id.as_str(), &named, signed.at_ms);
    let _one = state.folder_questions.signed.lock().await;
    let answer = fresh(state, &signed, &bytes)?;

    let not_asked = || {
        refused(
            NOT_ASKED,
            "No agent waits there for this folder, provider and account.",
        )
    };
    let agent = async || {
        let receipt = state.store.agent_spawn_receipt(&operation_id).await;
        receipt.map_err(store_error)?.ok_or_else(not_asked)
    };
    let agent_id = agent().await?.plan.agent_id;
    // Taken while the start goes on or ends: then its question is no more.
    let lock = state.agent_operations.try_acquire(&agent_id);
    let lock = lock.ok_or_else(not_asked)?;
    let question = Asked {
        folder,
        provider,
        account,
    };
    if asked(state, &agent().await?).await?.as_ref() != Some(&question) {
        return Err(not_asked());
    }
    answer.count(&signed, storage_failure_msg)?;
    let folder = state
        .folder_questions
        .folders
        .of(&state.home, &operation_id);
    let grant = FolderTrustGrant {
        provider: question.provider,
        account: question.account,
        folder: question.folder,
        answered_on: TrustAnsweredOn::Window,
        phone: None,
        at_ms: signed.at_ms,
    };
    let written = state
        .credential_profiles
        .in_trust_homes(move |dure_home, home| {
            let unchanged = || {
                folder
                    .as_ref()
                    .is_some_and(|folder| folder.still_stands(&grant.provider, home, &accounts))
                    .then_some(())
                    .ok_or_else(|| CHANGED.to_string())
            };
            unchanged()?;
            // And once more under the locks of the record, right before the write.
            dure_provider_profile::grant_folder_trust(dure_home, home, &grant, unchanged)
        })
        .await;
    let changed = written.as_ref().is_err_and(|why| why == CHANGED);
    let forgotten = if changed {
        let folders = &state.folder_questions.folders;
        folders.forget(&state.home, &operation_id)
    } else {
        Ok(())
    };
    // An app that read the questions meanwhile may have taken this one for
    // going on.
    drop(lock);
    state.folder_questions.changes().announce(&agent_id);
    forgotten.map_err(storage_failure)?;
    if changed {
        return Err(refused(
            CHANGED,
            "The folder changed since you were asked about it.",
        ));
    }
    written.map_err(not_written)?;
    Ok(json!({ "schemaVersion": 1 }))
}

/// The folders that trusting the project at `chosen` means, by their canonical
/// paths: the main one first and, where the person chose a worktree of it, that
/// one, for a provider that asks in each. Only the user this backend runs as can
/// write to either. The home folder and those above it are no project's.
fn project_folders(
    home: &Path,
    chosen: &str,
    accounts: &impl AccountDirectory,
) -> Result<Vec<String>, String> {
    if !valid_project_path(chosen) {
        return Err("this is no project's folder".into());
    }
    let chosen = Path::new(chosen);
    let main = dure_git_checkout::project_folder_to_trust(home, chosen)?.ok_or(HOME_OR_ABOVE)?;
    let own = dunce::canonicalize(chosen).map_err(|error| error.to_string())?;
    let mut folders = vec![main];
    if own != folders[0] {
        folders.push(own);
    }
    let named = folders.into_iter().map(|folder| {
        if !only_the_user_writes(&folder, accounts) {
            return Err(OTHERS_WRITE.to_string());
        }
        let path = folder.into_os_string().into_string();
        path.map_err(|_| "the folder's path is not valid Unicode".to_string())
    });
    named.collect()
}

fn some_projects(folders: &[String]) -> Result<(), BackendDispatchError> {
    if (1..=MAX_PROJECTS).contains(&folders.len()) {
        return Ok(());
    }
    Err(INVALID.into())
}

pub(crate) async fn give_projects(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let GiveProjectsBody {
        folders, signed, ..
    } = parse(body, |body: &GiveProjectsBody| body.schema_version)?;
    some_projects(&folders)?;
    let bytes = project_trust_bytes(&state.scope_id, &folders, signed.at_ms);
    let _one = state.folder_questions.signed.lock().await;
    fresh(state, &signed, &bytes)?.count(&signed, storage_failure_msg)?;
    let refused = state
        .credential_profiles
        .in_trust_homes(move |dure_home, home| {
            let trust = |chosen: &String| {
                let judged = || project_folders(home, chosen, &SystemAccounts);
                let folders = judged()?;
                // And once more under the locks of each record, right before the write.
                let unchanged = || {
                    (judged().as_ref() == Ok(&folders))
                        .then_some(())
                        .ok_or_else(|| "the folder changed meanwhile".to_string())
                };
                let trust = |folder: &String| {
                    let at_ms = signed.at_ms;
                    dure_provider_profile::grant_project_trust(
                        dure_home, home, folder, at_ms, unchanged,
                    )
                };
                // Once the main folder is trusted, only a provider that asks in
                // each worktree gets an answer for the other.
                folders.iter().try_for_each(trust)
            };
            let refused = folders.iter().filter_map(|chosen| {
                let why = trust(chosen).err()?;
                Some((chosen.clone(), why))
            });
            Ok(refused.collect::<Vec<_>>())
        })
        .await
        .map_err(not_written)?;
    if refused.is_empty() {
        return Ok(json!({ "schemaVersion": 1 }));
    }
    let never = NEVER_TRUSTED
        .iter()
        .find(|(never, _)| refused.iter().all(|(_, why)| why == never));
    let named = refused
        .iter()
        .map(|(folder, why)| format!("{folder}: {why}"));
    let named = named.collect::<Vec<_>>().join("; ");
    Err(match never {
        Some((_, code)) => self::refused(code, &named),
        None => not_written(named),
    })
}

/// Of the projects it is asked about, those a provider here would still ask
/// about and the person may trust, each with the folder that means, and those
/// every provider here trusts already. The others are in neither.
pub(crate) async fn untrusted_projects(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let UntrustedProjectsBody { folders, .. } =
        parse(body, |body: &UntrustedProjectsBody| body.schema_version)?;
    some_projects(&folders)?;
    let (projects, trusted) = state
        .credential_profiles
        .in_trust_homes(move |dure_home, home| {
            let (mut asked, mut trusted) = (Vec::new(), Vec::new());
            for chosen in folders {
                let Ok(folders) = project_folders(home, &chosen, &SystemAccounts) else {
                    continue;
                };
                let on_record = folders.iter().map(|folder| {
                    dure_provider_profile::project_trust(dure_home, home, Path::new(folder))
                        .unwrap_or(ProjectTrust::Unknown)
                });
                let on_record: Vec<_> = on_record.collect();
                if on_record.contains(&ProjectTrust::Asked) {
                    asked.push(json!({ "project": chosen, "folder": folders[0] }));
                } else if on_record.iter().all(|it| *it == ProjectTrust::Trusted) {
                    trusted.push(chosen);
                }
            }
            Ok((asked, trusted))
        })
        .await
        .map_err(storage_failure)?;
    Ok(json!({ "schemaVersion": 1, "projects": projects, "trusted": trusted }))
}

pub(crate) async fn given(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    parse(body, |body: &GivenBody| body.schema_version)?;
    let grants = grants(state).await?;
    Ok(json!({ "schemaVersion": 1, "grants": grants }))
}

async fn grants(state: &ServiceState) -> Result<Vec<FolderTrustGrant>, BackendDispatchError> {
    state
        .credential_profiles
        .in_trust_homes(dure_provider_profile::folder_trust_grants)
        .await
        .map_err(storage_failure)
}

pub(crate) async fn take_back(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let TakeBackBody {
        folder,
        provider_id: provider,
        account,
        given_at_ms,
        signed,
        ..
    } = parse(body, |body: &TakeBackBody| body.schema_version)?;
    let named = TrustedFolder {
        folder: &folder,
        provider: &provider,
        account: account.as_deref(),
    };
    let bytes = folder_take_back_bytes(&state.scope_id, &named, given_at_ms, signed.at_ms);
    let _one = state.folder_questions.signed.lock().await;
    let answer = fresh(state, &signed, &bytes)?;
    let grant = grants(state)
        .await?
        .into_iter()
        .find(|grant| {
            grant.folder == folder
                && grant.provider == provider
                && grant.account == account
                && grant.at_ms == given_at_ms
        })
        .ok_or_else(|| refused(NOT_GIVEN, "Dure no longer has this answer there."))?;
    answer.count(&signed, storage_failure_msg)?;
    state
        .credential_profiles
        .in_trust_homes(move |dure_home, home| {
            dure_provider_profile::take_back_folder_trust(dure_home, home, &grant)
        })
        .await
        .map_err(not_written)?;
    Ok(json!({ "schemaVersion": 1 }))
}
