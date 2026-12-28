//! The repositories whose tasks go to the cloud when it suits them (#4429):
//! turned on in New or where Dure asked, listed and turned off in Settings.
//!
//! Only here is that yes written. The backend reads it and has no command that
//! gives one, and the CLI's control server has no way here.

use std::time::{SystemTime, UNIX_EPOCH};

use dure_provider_profile::CloudUseGrant;

use crate::folder_trust::{in_homes, main_window_only};

/// The person turned it on, told of these clouds.
#[tauri::command]
pub(crate) async fn cloud_use_allow<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    repository: String,
    clouds: Vec<String>,
) -> Result<(), String> {
    main_window_only(&window, "cloud_use_allow")?;
    let grant = answer(repository, clouds);
    in_homes(move |dure_home, _| dure_provider_profile::allow_cloud_use(&dure_home, grant)).await
}

/// The person doesn't want to be asked about these clouds again.
#[tauri::command]
pub(crate) async fn cloud_use_decline<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    repository: String,
    clouds: Vec<String>,
) -> Result<(), String> {
    main_window_only(&window, "cloud_use_decline")?;
    let grant = answer(repository, clouds);
    in_homes(move |dure_home, _| dure_provider_profile::decline_cloud_use(&dure_home, grant)).await
}

fn answer(repository: String, clouds: Vec<String>) -> CloudUseGrant {
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    CloudUseGrant {
        repository,
        clouds,
        at_ms,
    }
}

#[tauri::command]
pub(crate) async fn cloud_use_grants() -> Result<Vec<CloudUseGrant>, String> {
    in_homes(|dure_home, _| dure_provider_profile::cloud_use_grants(&dure_home)).await
}

#[tauri::command]
pub(crate) async fn cloud_use_take_back<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    repository: String,
) -> Result<(), String> {
    main_window_only(&window, "cloud_use_take_back")?;
    in_homes(move |dure_home, _| {
        dure_provider_profile::take_back_cloud_use(&dure_home, &repository)
    })
    .await
}
