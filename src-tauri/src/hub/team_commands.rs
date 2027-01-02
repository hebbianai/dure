//! The team organizations this computer's backend hosts, as the app's own
//! full windows found, list and delete them (team contract D0, section 6).
//! The hub's `phone_hub.team_*` operations are asked only here, on the
//! app's native side, behind the team space's one `caller()` check.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{json, Value};

use super::backend_hub::{BackendHosting, BackendHub, BackendHubError, PhoneHubRequests};
use super::team_switch::TeamSwitch;
use crate::team::commands::{
    caller, confirm_delete, forget_founded, forget_stranded, forgettable_here, found_here,
    founded_here, hosted_again_here, hosting_failed, may_delete_here, settle_here, sign_unfreeze,
    Forgettable, HubIdentities, TeamError, TeamFounded,
};

/// Founds a team organization this computer's backend hosts, with this
/// device's person as its first owner, sealed at the system's prompt.
#[tauri::command]
pub async fn hub_team_create(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    name: dure_team::host::FoundingName,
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

/// Names of trial workspaces for the first visit to Settings.
#[tauri::command]
pub async fn hub_team_trial_workspaces(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<super::backend_hub::TrialWorkspace>, TeamError> {
    caller(&webview)?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    hub.trial_workspaces()
        .await
        .map_err(|error| hosting_failed(error.wire_code()))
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
    /// The host reserves this workspace for one guest and one private channel.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub agent_questions: bool,
}

/// The team organizations this computer's backend hosts: each sealed one,
/// also one the hub cannot open, so that it can always be deleted. A backend
/// without a hub hosts none; one whose hub does not host yet did not say. A
/// record this device cannot read now only leaves its row's `founded` unsaid.
#[tauri::command]
pub async fn hub_team_list(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<HubHostedWorkspace>, TeamError> {
    caller(&webview)?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    let listed = match hub.team_list().await {
        Ok(listed) => listed,
        Err(BackendHubError::Unsupported) => return Ok(Vec::new()),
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

/// This app is the screen of a hub that just began to host, after its start
/// or the backend's restart: the watches of what it hosts that wait to try
/// their lost connection again try now. Nothing tells the members on other
/// computers; their watches wait as they do (D0 9.6).
pub(super) async fn hosts_again(app: tauri::AppHandle, features: Vec<String>) {
    if let Ok(hub) = BackendHub::local(&app) {
        let hosted = hosted_by(&hub, &features).await;
        hosted_again_here(&app, &hosted);
    }
}

/// The organizations `hub`, which lists `features`, hosts for their members:
/// none where the team link may not start, and then it is not asked.
async fn hosted_by<R: PhoneHubRequests>(hub: &BackendHub<R>, features: &[String]) -> Vec<String> {
    if !TeamSwitch::of(features).on {
        return Vec::new();
    }
    // Not told now, the watches come back by themselves a little later.
    let listed = hub.team_list().await.unwrap_or_default();
    let hosted = hosted_of(&listed, &HashSet::new());
    hosted.into_iter().map(|row| row.organization).collect()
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
                agent_questions: entry.get("agentQuestions").and_then(Value::as_bool) == Some(true),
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

/// The freeze an organization this hub hosts is under, as the hub lists it:
/// none when it is not frozen.
fn freeze_of(listed: &[Value], organization: &dure_team::id::OrgId) -> Option<u64> {
    let entry = listed
        .iter()
        .find(|entry| entry["organizationId"] == organization.as_str())?;
    if entry["state"] != "frozen" {
        return None;
    }
    entry["freeze"].as_u64()
}

/// Freezes a workspace this computer's backend hosts: read-only for
/// everyone in it until an owner who is there opens it again. It only takes
/// away, so it needs no key; the window confirms it in place first.
#[tauri::command]
pub async fn hub_team_freeze(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    organization: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization =
        dure_team::id::OrgId::new(organization).map_err(|_| TeamError::not_allowed())?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    hub.team(
        "phone_hub.team_freeze",
        json!({ "schemaVersion": 1, "organizationId": organization }),
    )
    .await
    .map_err(|error| hosting_failed(error.wire_code()))?;
    Ok(())
}

/// Opens a frozen workspace this computer's backend hosts again, as an owner
/// of it on this device, once the person confirmed it at the system's
/// prompt: the unfreeze answers the newest freeze the hub lists, and the hub
/// refuses one signed for another (freeze_mismatch).
#[tauri::command]
pub async fn hub_team_unfreeze(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    organization: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization =
        dure_team::id::OrgId::new(organization).map_err(|_| TeamError::not_allowed())?;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    let listed = hub
        .team_list()
        .await
        .map_err(|error| hosting_failed(error.wire_code()))?;
    let freeze = freeze_of(&listed, &organization).ok_or_else(TeamError::not_allowed)?;
    let signing = app.clone();
    let asked = organization.clone();
    let signed =
        tauri::async_runtime::spawn_blocking(move || sign_unfreeze(&signing, &asked, freeze))
            .await
            .map_err(|_| TeamError::unreachable())??;
    let answer = hub
        .team(
            "phone_hub.team_unfreeze",
            json!({
                "schemaVersion": 1,
                "organizationId": organization,
                "clientId": signed.client_id,
                "command": signed.command,
                "attestation": signed.attestation,
            }),
        )
        .await
        .map_err(|error| hosting_failed(error.wire_code()))?;
    match answer.get("refused") {
        Some(refusal) => Err(TeamError::refused_by_hub(refusal)),
        None => Ok(()),
    }
}

/// The workspaces this device may forget on its own now, and why: founded
/// at another hub identity, or whose host has not answered for a week.
/// Settings offers "Forget on this computer" for these only, saying why.
#[tauri::command]
pub async fn hub_team_forgettable(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<Forgettable>, TeamError> {
    caller(&webview)?;
    let hub = this_hub(&app).await;
    tauri::async_runtime::spawn_blocking(move || forgettable_here(&app, &hub))
        .await
        .map_err(|_| TeamError::unreachable())?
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
    let hub = this_hub(&app).await;
    tauri::async_runtime::spawn_blocking(move || forget_stranded(&app, &organization, &hub))
        .await
        .map_err(|_| TeamError::unreachable())?
}

/// What this computer's hub says of its identities: nothing when it can't.
async fn this_hub(app: &tauri::AppHandle) -> HubIdentities {
    match BackendHub::local(app) {
        Ok(hub) => hub.identities().await.unwrap_or_default(),
        Err(_) => HubIdentities::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend_hub::script::ScriptedBackend;
    use super::*;

    /// What a hub that hosts again hosts for its members is asked of it only
    /// where its team link may start, and one that does not say hosts none.
    #[test]
    fn what_a_hub_hosts_again_is_asked_only_where_its_team_link_starts() {
        let hosted = |script: &ScriptedBackend, features: &[&str]| {
            let features: Vec<String> = features.iter().map(ToString::to_string).collect();
            let hub = BackendHub::new(script, "stable".into());
            tauri::async_runtime::block_on(hosted_by(&hub, &features))
        };
        let rows = json!({ "schemaVersion": 1, "organizations": [
            { "organizationId": "org-a", "name": "Harbor", "state": "active" },
            { "organizationId": "org-b", "name": "Dock", "state": "frozen", "freeze": 2 },
            { "organizationId": "org-d", "name": "Quay", "state": "unsealed" },
        ]});
        let teams = ["host.v1", "team_link.v1"];
        let script = ScriptedBackend::default().then("phone_hub.team_list", Ok(rows));
        assert_eq!(hosted(&script, &teams), ["org-a", "org-b"]);
        let phones = ScriptedBackend::default();
        assert!(hosted(&phones, &["host.v1"]).is_empty());
        assert!(phones.operations().is_empty(), "not asked");
        let silent =
            ScriptedBackend::default().then("phone_hub.team_list", Err(BackendHubError::NotHosted));
        assert!(hosted(&silent, &teams).is_empty());
    }

    /// Settings lists each sealed organization the hub hosts, also one it
    /// cannot open, with a name the core takes or none.
    #[test]
    fn settings_lists_each_sealed_organization_by_what_this_device_founded() {
        let listed = [
            json!({ "organizationId": "org-a", "name": "Harbor", "state": "active", "agentQuestions": true }),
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
        assert_eq!(json!(&shown[0])["agentQuestions"], true);
        assert!(json!(&shown[1]).get("agentQuestions").is_none());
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

    /// An unfreeze answers the newest freeze the hub lists, and only a frozen
    /// organization has one.
    #[test]
    fn an_unfreeze_answers_the_freeze_the_hub_lists() {
        let harbor = dure_team::id::OrgId::new("org-a").unwrap();
        let listed = [
            json!({ "organizationId": "org-a", "name": "Harbor", "state": "frozen", "freeze": 4 }),
            json!({ "organizationId": "org-b", "name": "Dock", "state": "active" }),
        ];
        assert_eq!(freeze_of(&listed, &harbor), Some(4));
        let dock = dure_team::id::OrgId::new("org-b").unwrap();
        assert_eq!(freeze_of(&listed, &dock), None);
        let gone = dure_team::id::OrgId::new("org-c").unwrap();
        assert_eq!(freeze_of(&listed, &gone), None);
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
