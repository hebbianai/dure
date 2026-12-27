//! The repositories whose cloud agents may push without the person being asked
//! each time (#4429): said yes to on the main window's question, listed and
//! taken back in Settings.
//!
//! Only here is that yes written. The backend reads it and has no command that
//! gives one, and the CLI's control server has no way here.

use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::AgentCloudRepositoryV1;
use dure_provider_profile::CloudPushGrant;

use crate::folder_trust::{in_homes, main_window_only};

/// The person pressed Always for this repository.
#[tauri::command]
pub(crate) async fn cloud_push_allow<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    repository: String,
    seen_by: AgentCloudRepositoryV1,
) -> Result<(), String> {
    main_window_only(&window, "cloud_push_allow")?;
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    in_homes(move |dure_home, _| {
        dure_provider_profile::allow_cloud_push(
            &dure_home,
            CloudPushGrant {
                repository,
                seen_by,
                at_ms,
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn cloud_push_grants() -> Result<Vec<CloudPushGrant>, String> {
    in_homes(|dure_home, _| dure_provider_profile::cloud_push_grants(&dure_home)).await
}

#[tauri::command]
pub(crate) async fn cloud_push_take_back<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    repository: String,
) -> Result<(), String> {
    main_window_only(&window, "cloud_push_take_back")?;
    in_homes(move |dure_home, _| {
        dure_provider_profile::take_back_cloud_push(&dure_home, &repository)
    })
    .await
}
