//! The person's answers to whether an agent's provider may trust a folder
//! (#3460): given on the main window's card or on their own
//! paired phone ([`phone`]), listed and taken back in Settings.
//!
//! Only here does Dure trust a folder on the person's word. A server's backend
//! goes by this app's signature on it instead ([`server`]). The backend that
//! holds the start back can't, and the CLI's control server has no way here,
//! so no agent answers for the person. The answer is one entry in the
//! provider's own record, for that account alone, and is kept so that the
//! person can take it back (`dure_provider_profile::FolderTrustGrant`).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_provider_profile::{AnsweredPhone, FolderTrustGrant, TrustAnsweredOn};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Manager as _;

use crate::dure_backend_transport::DureBackendTransportState;

pub(crate) mod phone;
pub(crate) mod server;

/// The backend profile of this computer's own.
const HERE: &str = "local";

/// What the card names: whom the folder would be trusted for.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FolderQuestion {
    folder: String,
    provider: String,
    /// The account's folder in the Dure home; none is the person's own login.
    account: Option<String>,
}

pub(crate) fn main_window_only<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    command: &str,
) -> Result<(), String> {
    if window.label() == crate::full_window::MAIN_WINDOW_LABEL {
        return Ok(());
    }
    Err(refused(
        command,
        "only the main window answers for the person",
    ))
}

fn refused(command: &str, why: &str) -> String {
    format!("{command}_refused: {why}")
}

/// The starts that the backend `profile_id` reaches holds for the person's
/// answer.
async fn held_questions<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    profile_id: &str,
) -> Result<Value, String> {
    let backend = app
        .try_state::<DureBackendTransportState>()
        .ok_or("this app has no backend")?;
    backend
        .request_result(
            profile_id,
            "agent_spawn.folder_questions",
            json!({ "schemaVersion": 1 }),
            None,
        )
        .await
        .map_err(|error| error.code().to_owned())
}

/// Whether `held` has a start that waits for exactly this answer. One whose
/// account is gone names none, which is not the person's own login.
fn is_held(held: &Value, question: &FolderQuestion) -> bool {
    held["questions"].as_array().is_some_and(|questions| {
        questions.iter().any(|asked| {
            asked["folder"] == json!(question.folder)
                && asked["providerId"] == json!(question.provider)
                && asked.get("account") == Some(&json!(question.account))
                && asked["accountGone"] == json!(false)
        })
    })
}

/// Writes the answer to a question that is held, and no other.
fn give(
    dure_home: &Path,
    home: &Path,
    held: &Value,
    question: FolderQuestion,
    phone: Option<AnsweredPhone>,
    may_answer: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if !is_held(held, &question) {
        return Err(refused(
            "folder_trust_give",
            "no agent waits for this folder, provider and account",
        ));
    }
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    let grant = FolderTrustGrant {
        provider: question.provider,
        account: question.account,
        folder: question.folder,
        answered_on: TrustAnsweredOn::Window,
        phone,
        at_ms,
    };
    dure_provider_profile::grant_folder_trust(dure_home, home, &grant, may_answer).map(|_| ())
}

pub(crate) async fn in_homes<T: Send + 'static>(
    work: impl FnOnce(PathBuf, PathBuf) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let home = dirs::home_dir().ok_or("home directory is unavailable")?;
        let (dure_home, _) = crate::app_home::app_root_resolution()?;
        work(dure_home, home)
    })
    .await
    .map_err(|error| format!("folder_trust_task_failed: {error}"))?
}

/// The person pressed Trust on the main window's card. The page says which
/// question that was; only one that the backend holds now can be answered.
#[tauri::command]
pub(crate) async fn folder_trust_give<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    question: FolderQuestion,
) -> Result<(), String> {
    main_window_only(&window, "folder_trust_give")?;
    let held = held_questions(window.app_handle(), HERE)
        .await
        .map_err(|error| refused("folder_trust_give", &error))?;
    in_homes(move |dure_home, home| give(&dure_home, &home, &held, question, None, || Ok(()))).await
}

/// The answers whose trust still stands, oldest first.
#[tauri::command]
pub(crate) async fn folder_trust_given() -> Result<Vec<FolderTrustGrant>, String> {
    in_homes(|dure_home, home| dure_provider_profile::folder_trust_grants(&dure_home, &home)).await
}

/// Takes one of them back, with nothing the person trusted elsewhere.
#[tauri::command]
pub(crate) async fn folder_trust_take_back<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    grant: FolderTrustGrant,
) -> Result<(), String> {
    main_window_only(&window, "folder_trust_take_back")?;
    in_homes(move |dure_home, home| {
        dure_provider_profile::take_back_folder_trust(&dure_home, &home, &grant)
    })
    .await
}

#[cfg(test)]
#[path = "folder_trust_tests.rs"]
mod tests;
