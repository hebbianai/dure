//! The team organizations this computer's backend hosts, as the app's own
//! full windows found, list and delete them (team contract D0, section 6).
//! The hub's `phone_hub.team_*` operations are asked only here, on the
//! app's native side, behind the team space's one `caller()` check.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{json, Value};

use super::backend_hub::{BackendHosting, BackendHub, BackendHubError};
use crate::team::commands::{
    caller, confirm_delete, forget_founded, forget_stranded, forgettable_here, found_here,
    founded_here, hosting_failed, may_delete_here, settle_here, TeamError, TeamFounded,
};

/// Founds a team organization this computer's backend hosts, with this
/// device's person as its first owner, sealed at the system's prompt.
#[tauri::command]
pub async fn hub_team_create(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    name: String,
    display_name: String,
) -> Result<TeamFounded, TeamError> {
    caller(&webview)?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    tauri::async_runtime::spawn_blocking(move || {
        found_here(&app, &BackendHosting(hub), &name, &display_name)
    })
    .await
    .map_err(|_| TeamError::unreachable())?
}

/// A team organization this computer's backend hosts, as Settings shows it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubHostedWorkspace {
    pub organization: String,
    /// Its name, when it reads as one the core takes; else empty, and the
    /// window shows its id.
    pub name: String,
    /// `active`, `frozen` or `unavailable`.
    pub state: &'static str,
    /// This device founded it. One it did not may be another program's.
    pub founded: bool,
}

/// The team organizations this computer's backend hosts: each sealed one,
/// also one the hub cannot open, so that it can always be deleted. A hub
/// that is not on hosts none. A record this device cannot read now only
/// leaves its row's `founded` unsaid.
#[tauri::command]
pub async fn hub_team_list(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<HubHostedWorkspace>, TeamError> {
    caller(&webview)?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    let listed = match hub.team_list().await {
        Ok(listed) => listed,
        Err(BackendHubError::NotHosted | BackendHubError::Unsupported) => return Ok(Vec::new()),
        Err(error) => return Err(hosting_failed(error.wire_code())),
    };
    let fingerprint = hub.fingerprint().await.ok().flatten();
    let founded = tauri::async_runtime::spawn_blocking(move || {
        settle(&app);
        founded_here(&app, fingerprint.as_deref())
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();
    Ok(hosted_of(&listed, &founded))
}

/// Finishes or undoes what foundings a stop cut short left, through this
/// computer's hub. Blocks on it: call it off the runtime.
pub(super) fn settle(app: &tauri::AppHandle) {
    if let Ok(hub) = BackendHub::local(app) {
        settle_here(app, &BackendHosting(hub));
    }
}

/// The hub's list as Settings shows it, by what this device founded. One
/// still being founded is not listed.
pub(super) fn hosted_of(listed: &[Value], founded: &HashSet<String>) -> Vec<HubHostedWorkspace> {
    listed
        .iter()
        .filter_map(|entry| {
            let organization = dure_team::id::OrgId::new(entry.get("organizationId")?.as_str()?)
                .ok()?
                .as_str()
                .to_owned();
            let state = match entry.get("state")?.as_str()? {
                "active" => "active",
                "frozen" => "frozen",
                "unavailable" => "unavailable",
                _ => return None,
            };
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| dure_team::conversation::check_called(name).is_ok())
                .unwrap_or_default()
                .to_owned();
            Some(HubHostedWorkspace {
                founded: founded.contains(&organization),
                organization,
                name,
                state,
            })
        })
        .collect()
}

/// Whether the hub's answer to a delete leaves nothing of the organization
/// hosted there. One it hosts no more counts; anything else keeps it.
fn deleted_there(answer: &Result<Value, BackendHubError>) -> bool {
    match answer {
        Ok(_) => true,
        Err(BackendHubError::Failed { code, .. }) => code == "team_organization_unknown",
        Err(_) => false,
    }
}

/// Deletes a team organization this computer's backend hosts, once the
/// person confirmed it at the system's prompt or, where the system can't
/// ask, in a native dialog no page can answer, and then forgets this device's record and keys for
/// it when this device founded it at this hub: also when the hub no longer
/// hosts it, so that record is never stuck. A membership this device joined,
/// or one founded at another hub, is never forgotten this way, and the hub
/// is not asked: the person leaves it, or deletes it there.
#[tauri::command]
pub async fn hub_team_delete(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    organization: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization =
        dure_team::id::OrgId::new(organization).map_err(|_| TeamError::not_allowed())?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    let fingerprint = hub
        .fingerprint()
        .await
        .map_err(|error| hosting_failed(error.wire_code()))?;
    let checking = app.clone();
    let asked = organization.clone();
    let this_hub = fingerprint.clone();
    // Not a membership it joined, nor one founded at another hub, and
    // confirmed where no page can answer.
    tauri::async_runtime::spawn_blocking(move || {
        may_delete_here(&checking, &asked, this_hub.as_deref())?;
        confirm_delete(&checking, &asked)
    })
    .await
    .map_err(|_| TeamError::unreachable())??;
    let deleted = hub
        .team(
            "phone_hub.team_delete",
            json!({ "schemaVersion": 1, "organizationId": organization }),
        )
        .await;
    if !deleted_there(&deleted) {
        return Err(match deleted {
            Err(error) => hosting_failed(error.wire_code()),
            Ok(_) => TeamError::unreachable(),
        });
    }
    tauri::async_runtime::spawn_blocking(move || {
        forget_founded(&app, &organization, fingerprint.as_deref())
    })
    .await
    .map_err(|_| TeamError::unreachable())?
}

/// The workspaces this device may forget on its own now: founded at
/// another hub identity, or whose host has not answered for a week. Settings
/// offers "Forget on this computer" for these only.
#[tauri::command]
pub async fn hub_team_forgettable(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<String>, TeamError> {
    caller(&webview)?;
    let fingerprint = this_hub(&app).await;
    let forgettable = tauri::async_runtime::spawn_blocking(move || {
        forgettable_here(&app, fingerprint.as_deref())
    })
    .await
    .map_err(|_| TeamError::unreachable())??;
    let mut ids: Vec<String> = forgettable.into_iter().collect();
    ids.sort();
    Ok(ids)
}

/// Forgets a workspace this device can't manage any more on this computer
/// only, once the person confirmed it where no page can answer. Nothing is
/// sent anywhere: it may still exist for the others in it.
#[tauri::command]
pub async fn hub_team_forget(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    organization: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization =
        dure_team::id::OrgId::new(organization).map_err(|_| TeamError::not_allowed())?;
    let fingerprint = this_hub(&app).await;
    tauri::async_runtime::spawn_blocking(move || {
        forget_stranded(&app, &organization, fingerprint.as_deref())
    })
    .await
    .map_err(|_| TeamError::unreachable())?
}

/// This computer's hub's fingerprint, when it has one and answers.
async fn this_hub(app: &tauri::AppHandle) -> Option<String> {
    let hub = BackendHub::local(app).ok()?;
    hub.fingerprint().await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings lists each sealed organization the hub hosts, also one it
    /// cannot open, with a name the core takes or none.
    #[test]
    fn settings_lists_each_sealed_organization_by_what_this_device_founded() {
        let listed = [
            json!({ "organizationId": "org-a", "name": "Harbor", "state": "active" }),
            json!({ "organizationId": "org-b", "name": "Dock", "state": "frozen", "freeze": 2 }),
            json!({ "organizationId": "org-c", "name": "Pier", "state": "unavailable", "detail": "store" }),
            // Still being founded: not listed.
            json!({ "organizationId": "org-d", "name": "Quay", "state": "unsealed" }),
            // A name the core would not take shows as the id.
            json!({ "organizationId": "org-e", "name": "a\u{202e}b", "state": "active" }),
            json!({ "organizationId": "not an id!", "name": "Bad", "state": "active" }),
            json!({ "name": "No id", "state": "active" }),
        ];
        let founded = ["org-a".to_owned()].into_iter().collect();
        let shown = hosted_of(&listed, &founded);
        let rows: Vec<_> = shown
            .iter()
            .map(|row| {
                (
                    row.organization.as_str(),
                    row.name.as_str(),
                    row.state,
                    row.founded,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("org-a", "Harbor", "active", true),
                ("org-b", "Dock", "frozen", false),
                ("org-c", "Pier", "unavailable", false),
                ("org-e", "", "active", false),
            ]
        );
    }

    #[test]
    fn a_delete_counts_as_done_only_once_nothing_is_hosted() {
        let failed = |code: &str| {
            Err(BackendHubError::Failed {
                code: code.into(),
                message: String::new(),
            })
        };
        assert!(deleted_there(&Ok(json!({ "schemaVersion": 1 }))));
        assert!(deleted_there(&failed("team_organization_unknown")));
        assert!(!deleted_there(&failed("team_organization_unavailable")));
        assert!(!deleted_there(&failed("phone_hub_failed")));
        assert!(!deleted_there(&Err(BackendHubError::NotHosted)));
        assert!(!deleted_there(&Err(BackendHubError::Unsupported)));
    }
}
