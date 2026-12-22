//! The person's answers to whether an agent's provider may trust a folder
//! (#3460): given on the main window's card, listed and taken back in Settings.
//!
//! Only here does Dure trust a folder on the person's word. The backend that
//! holds the start back can't, and the CLI's control server has no way here,
//! so no agent answers for the person. The answer is one entry in the
//! provider's own record, for that account alone, and is kept so that the
//! person can take it back (`dure_provider_profile::FolderTrustGrant`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use dure_provider_profile::{FolderTrustGrant, TrustAnsweredOn};
use serde::Deserialize;

/// What the card names: whom the folder would be trusted for.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FolderQuestion {
    folder: String,
    provider: String,
    /// The account's folder in the Dure home; none is the person's own login.
    account: Option<String>,
}

fn main_window_only<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    command: &str,
) -> Result<(), String> {
    if window.label() == crate::full_window::MAIN_WINDOW_LABEL {
        return Ok(());
    }
    Err(format!(
        "{command}_refused: only the main window answers for the person"
    ))
}

async fn in_homes<T: Send + 'static>(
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

/// The person pressed Trust on the main window's card.
#[tauri::command]
pub(crate) async fn folder_trust_give<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    question: FolderQuestion,
) -> Result<(), String> {
    main_window_only(&window, "folder_trust_give")?;
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .ok_or("folder_trust_clock_unavailable")?;
    let grant = FolderTrustGrant {
        provider: question.provider,
        account: question.account,
        folder: question.folder,
        answered_on: TrustAnsweredOn::Window,
        at_ms,
    };
    in_homes(move |dure_home, home| {
        dure_provider_profile::grant_folder_trust(&dure_home, &home, &grant).map(|_| ())
    })
    .await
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
