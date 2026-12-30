//! Per-project allowed account sets (#4643, #3734): local main-window writes,
//! signed remote server writes, and main-window manual-move permits/signatures.
//!
//! On this computer only the app's main window writes `<dure_home>/project-accounts`
//! and one-time manual-move permits; the local backend only reads them, and the
//! CLI's control server has no path here. On a remote server the main window
//! signs each write or manual move with this app's key (`hub::phone_answers`),
//! which the server verifies against `hub-answers-key.json`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::{
    AgentIdV1, ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1, ProjectIdV1,
    MAX_PROJECT_ALLOWED_ACCOUNTS_V1, PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
};
use dure_phone_hub::signed_answers::{
    project_accounts_clear_bytes, project_accounts_manual_move_bytes, project_accounts_set_bytes,
    SignedManualMoveTarget, SignedProjectAccount,
};
use dure_provider_profile::{
    ManualMovePermitTargetV1, ProjectAccountsManualMovePermitV1, MANUAL_MOVE_PERMIT_TTL_MS,
};
use serde_json::{json, Value};
use tauri::Manager as _;

use crate::folder_trust::{in_homes, main_window_only};
use crate::hub::phone_answers::{answer_server, machine, sign_server_bytes, SignedAnswer};
use crate::hub::{ask, HostHubFailure};

/// What a remote server refuses with while no app's key is installed there.
const NO_KEY: &str = "project_accounts_no_key";

/// Serialize signed requests per remote server profile so monotonic timestamps
/// never arrive out of order.
static ONE_AT_A_TIME: Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>> =
    Mutex::new(BTreeMap::new());

fn answers_to(profile_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut servers = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(servers.entry(profile_id.to_owned()).or_default())
}

fn elsewhere(why: String) -> HostHubFailure {
    HostHubFailure::new("full_window_required", why)
}

fn invalid_request(why: impl std::fmt::Display) -> HostHubFailure {
    // Not a refusal: project_accounts_request_invalid
    HostHubFailure::new("project_accounts_request_invalid", why.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0))
}

fn validate_accounts(accounts: &[ProjectAllowedAccountV1]) -> Result<(), String> {
    if accounts.len() > MAX_PROJECT_ALLOWED_ACCOUNTS_V1 {
        return Err("project_accounts_request_invalid: too many accounts".into());
    }
    for account in accounts {
        account
            .validate()
            .map_err(|code| format!("project_accounts_request_invalid: {code}"))?;
    }
    Ok(())
}

/// Writes a project's allowed account set on this computer. Only the main
/// window may write or widen it; an empty list allows zero accounts.
#[tauri::command]
pub(crate) async fn project_accounts_set<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    project_id: String,
    accounts: Vec<ProjectAllowedAccountV1>,
) -> Result<(), String> {
    main_window_only(&window, "project_accounts_set")?;
    let project_id = ProjectIdV1::new(project_id)
        .map_err(|error| format!("project_accounts_request_invalid: {error}"))?;
    validate_accounts(&accounts)?;
    let record = ProjectAllowedAccountsRecordV1 {
        schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        project_id,
        accounts,
        updated_at_ms: now_ms(),
    };
    in_homes(move |dure_home, _| {
        dure_provider_profile::write_project_accounts(&dure_home, &record)
            .map_err(|error| format!("project_accounts_not_written: {error}"))
    })
    .await
}

/// Removes a project's allowed account set on this computer, returning it to
/// unrestricted ("Any account").
#[tauri::command]
pub(crate) async fn project_accounts_clear<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    project_id: String,
) -> Result<bool, String> {
    main_window_only(&window, "project_accounts_clear")?;
    let project_id = ProjectIdV1::new(project_id)
        .map_err(|error| format!("project_accounts_request_invalid: {error}"))?;
    in_homes(move |dure_home, _| {
        dure_provider_profile::clear_project_accounts(&dure_home, &project_id)
            .map_err(|error| format!("project_accounts_not_written: {error}"))
    })
    .await
}

/// Mints a short-lived, single-use local permit after the person confirms a
/// manual move outside a project's account set in the main window.
#[tauri::command]
pub(crate) async fn project_accounts_allow_manual_move<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    agent_id: String,
    target: ManualMovePermitTargetV1,
) -> Result<String, String> {
    main_window_only(&window, "project_accounts_allow_manual_move")?;
    let agent_id = AgentIdV1::new(agent_id)
        .map_err(|error| format!("project_accounts_request_invalid: {error}"))?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)
        .map_err(|error| format!("project_accounts_not_written: {error}"))?;
    let token = format!("{:032x}", u128::from_le_bytes(random));
    let issued_at_ms = now_ms();
    let permit = ProjectAccountsManualMovePermitV1 {
        schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        agent_id,
        target,
        issued_at_ms,
        expires_at_ms: issued_at_ms.saturating_add(MANUAL_MOVE_PERMIT_TTL_MS),
    };
    let written_token = token.clone();
    in_homes(move |dure_home, _| {
        dure_provider_profile::write_manual_move_permit(&dure_home, &written_token, &permit)
            .map_err(|error| format!("project_accounts_not_written: {error}"))
    })
    .await?;
    Ok(token)
}

/// Sets a project's allowed account set on a remote server, signed by this
/// app's key from the main window.
#[tauri::command]
pub(crate) async fn server_project_accounts_set<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    project_id: String,
    accounts: Vec<ProjectAllowedAccountV1>,
    replace: bool,
) -> Result<Value, HostHubFailure> {
    main_window_only(&window, "server_project_accounts_set").map_err(elsewhere)?;
    let project_id = ProjectIdV1::new(project_id).map_err(invalid_request)?;
    validate_accounts(&accounts).map_err(invalid_request)?;
    let answers = answers_to(&profile_id);
    let _one = answers.lock().await;
    let app = window.app_handle();
    let machine = machine(app, &profile_id).await?;
    let response = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&response);
    let sign_project = project_id.clone();
    let sign_accounts = accounts.clone();
    let bytes = move |server: &str, at_ms: u64| {
        let entries: Vec<SignedProjectAccount<'_>> = sign_accounts
            .iter()
            .map(|a| SignedProjectAccount {
                provider_id: a.provider_id.as_str(),
                account_id: a.account_id.as_str(),
                provider_identity: a.provider_identity.as_deref(),
            })
            .collect();
        project_accounts_set_bytes(server, sign_project.as_str(), &entries, at_ms)
    };
    let send = |signed: SignedAnswer| {
        let machine = &machine;
        let captured = Arc::clone(&captured);
        let body = json!({
            "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            "projectId": project_id,
            "accounts": accounts,
            "signed": signed,
        });
        async move {
            let answer: Value = ask(&machine, "project_accounts.set", body).await?;
            *captured.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
            Ok(())
        }
    };
    answer_server(
        app,
        (&profile_id, &machine),
        (replace, NO_KEY),
        || Ok(()),
        bytes,
        send,
    )
    .await?;
    let value = response
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_else(|| json!({ "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1 }));
    Ok(value)
}

/// Clears a project's allowed account set on a remote server, signed by this
/// app's key from the main window.
#[tauri::command]
pub(crate) async fn server_project_accounts_clear<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    project_id: String,
    replace: bool,
) -> Result<Value, HostHubFailure> {
    main_window_only(&window, "server_project_accounts_clear").map_err(elsewhere)?;
    let project_id = ProjectIdV1::new(project_id).map_err(invalid_request)?;
    let answers = answers_to(&profile_id);
    let _one = answers.lock().await;
    let app = window.app_handle();
    let machine = machine(app, &profile_id).await?;
    let response = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&response);
    let sign_project = project_id.clone();
    let bytes = move |server: &str, at_ms: u64| {
        project_accounts_clear_bytes(server, sign_project.as_str(), at_ms)
    };
    let send = |signed: SignedAnswer| {
        let machine = &machine;
        let captured = Arc::clone(&captured);
        let body = json!({
            "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            "projectId": project_id,
            "signed": signed,
        });
        async move {
            let answer: Value = ask(&machine, "project_accounts.clear", body).await?;
            *captured.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
            Ok(())
        }
    };
    answer_server(
        app,
        (&profile_id, &machine),
        (replace, NO_KEY),
        || Ok(()),
        bytes,
        send,
    )
    .await?;
    let value = response
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_else(|| json!({ "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1 }));
    Ok(value)
}

/// Signs a one-time manual move outside a project's account set for a remote
/// server, from the main window only.
#[tauri::command]
pub(crate) async fn server_project_accounts_sign_move<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    agent_id: String,
    target: ManualMovePermitTargetV1,
    install_key: bool,
    replace: bool,
) -> Result<SignedAnswer, HostHubFailure> {
    main_window_only(&window, "server_project_accounts_sign_move").map_err(elsewhere)?;
    let agent_id = AgentIdV1::new(agent_id).map_err(invalid_request)?;
    let answers = answers_to(&profile_id);
    let _one = answers.lock().await;
    let app = window.app_handle();
    let machine = machine(app, &profile_id).await?;
    let bytes = move |server: &str, at_ms: u64| {
        let signed_target = match &target {
            ManualMovePermitTargetV1::Account {
                provider_id,
                account_id,
            } => SignedManualMoveTarget::Account {
                provider_id: provider_id.as_str(),
                account_id: account_id.as_str(),
            },
            ManualMovePermitTargetV1::Project { project_id } => SignedManualMoveTarget::Project {
                project_id: project_id.as_str(),
            },
        };
        project_accounts_manual_move_bytes(server, agent_id.as_str(), signed_target, at_ms)
    };
    sign_server_bytes(app, (&profile_id, &machine), install_key, replace, bytes).await
}

/// Both edits and removals are limited to the full window. This path never
/// sends a request to a backend to change a local keep.
#[tauri::command]
pub(crate) async fn account_keep_set<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    account: ProjectAllowedAccountV1,
    project_ids: Vec<ProjectIdV1>,
) -> Result<(), String> {
    main_window_only(&window, "account_keep_set")?;
    let record = dure_app::AccountKeepRecordV1 {
        schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        account,
        project_ids,
        updated_at_ms: now_ms(),
    };
    in_homes(move |home, _| {
        dure_provider_profile::project_accounts::write_account_keep(&home, &record)
            .map_err(|error| format!("project_accounts_not_written: {error}"))
    })
    .await
}

#[tauri::command]
pub(crate) async fn server_account_keep_set<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    account: ProjectAllowedAccountV1,
    project_ids: Vec<ProjectIdV1>,
    replace: bool,
) -> Result<(), HostHubFailure> {
    main_window_only(&window, "server_account_keep_set").map_err(elsewhere)?;
    account.validate().map_err(invalid_request)?;
    let answers = answers_to(&profile_id);
    let _one = answers.lock().await;
    let app = window.app_handle();
    let machine = machine(app, &profile_id).await?;
    let slot = account.clone();
    let projects = project_ids.clone();
    let bytes = move |server: &str, at_ms: u64| {
        let account = SignedProjectAccount {
            provider_id: slot.provider_id.as_str(),
            account_id: &slot.account_id,
            provider_identity: slot.provider_identity.as_deref(),
        };
        let names: Vec<_> = projects.iter().map(ProjectIdV1::as_str).collect();
        dure_phone_hub::signed_answers::account_keep_bytes(server, account, &names, at_ms)
    };
    let send = |signed: SignedAnswer| {
        let machine = &machine;
        let body = json!({"schemaVersion":PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,"account":account,"projectIds":project_ids,"signed":signed});
        async move {
            let _: Value = ask(&machine, "account_keeps.set", body).await?;
            Ok(())
        }
    };
    answer_server(
        app,
        (&profile_id, &machine),
        (replace, NO_KEY),
        || Ok(()),
        bytes,
        send,
    )
    .await
}
