//! Computer and login room checks for queued new-agent starts (#4858).
//!
//! Computer busyness uses Hmux's own critical load level from
//! `hmux_local_platform::processor_load::ProcessorLoad`. Login room reuses
//! `agent_spawn_preview` and `ProviderCredentialProfileRegistry` directly.

use std::collections::BTreeSet;

use dure_app::{
    AgentExecutionProfileV1, AgentProviderStructuredSessionRequestV1, AgentSpawnEffortSelectionV1,
    AgentSpawnInteractionPreferenceV1, AgentSpawnModelSelectionV1, AgentTimelineStore, DomainStore,
    ProviderCredentialProfileStore, ProviderIdV1, ProviderLaunchPermissionOverrideV1,
    ProviderPermissionModeV1, ProviderRecoveryStore, QueuedStartRecordV1, QueuedStartWaitReasonV1,
    default_max_working_agents,
};
use hmux_local_platform::processor_load::physical_memory_bytes;
use serde::Serialize;
use serde_json::Value;

use crate::agent_conversation_outcome::{
    ChatRuntime, ConversationOutcome, chat_runtime, read_tail,
};
use crate::agent_start::place::{self, Place};
use crate::{ServiceState, agent_spawn_api, agent_spawn_preview};

const SNAPSHOT_PAGE: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComputerRoom {
    pub(crate) working_agents: u32,
    pub(crate) max_working: u32,
    pub(crate) configured_max_working: Option<u32>,
    pub(crate) auto_max_working: u32,
    pub(crate) load_level: &'static str,
}

impl ComputerRoom {
    pub(crate) fn load_critical(&self) -> bool {
        self.load_level == "critical"
    }

    pub(crate) fn has_room(&self) -> bool {
        !self.load_critical() && self.working_agents < self.max_working
    }

    pub(crate) fn busy_reason(&self) -> QueuedStartWaitReasonV1 {
        QueuedStartWaitReasonV1::ComputerBusy {
            working_agents: self.working_agents,
            max_working: self.max_working,
            load_critical: self.load_critical(),
        }
    }
}

pub(crate) async fn computer_room(state: &ServiceState) -> ComputerRoom {
    let load = state.start_queue.read_processor_load();
    let auto_max = default_max_working_agents(load.logical_cores, physical_memory_bytes());
    let configured = state
        .store
        .agent_start_queue_limit()
        .await
        .ok()
        .flatten()
        .and_then(|setting| setting.max_working);
    let max_working = configured.unwrap_or(auto_max);
    let working_agents = count_working_agents(state).await;
    ComputerRoom {
        working_agents,
        max_working,
        configured_max_working: configured,
        auto_max_working: auto_max,
        load_level: load.level(),
    }
}

async fn count_working_agents(state: &ServiceState) -> u32 {
    let mut working = state.start_queue.working_terminals();
    let mut after = None;
    loop {
        let Ok(page) = state
            .store
            .agent_interactions(after.as_ref(), SNAPSHOT_PAGE)
            .await
        else {
            break;
        };
        for binding in &page {
            if working.contains(&binding.agent_id) {
                continue;
            }
            if state
                .store
                .agent_runs_in_cloud(&binding.agent_id)
                .await
                .unwrap_or(false)
            {
                continue;
            }
            if let Ok(Some(ChatRuntime::Running(live))) =
                chat_runtime(&state.store, &binding.agent_id).await
                && let Ok(Some(tail)) = read_tail(&state.store, &live, 2).await
                && ConversationOutcome::read(&tail, &state.agent_conversation_runtimes)
                    .activity
                    .working
            {
                working.insert(binding.agent_id.clone());
            }
        }
        if page.len() < SNAPSHOT_PAGE {
            break;
        }
        after = page.last().map(|b| b.interaction_session_id.clone());
    }
    let total = working.len().saturating_add(state.start_queue.in_flight());
    u32::try_from(total).unwrap_or(u32::MAX)
}

/// Re-checks place, permissions, provider/account, model and login usage room
/// for one queued start without loosening any choice made when it entered line.
pub(crate) async fn check_item_eligibility(
    state: &ServiceState,
    item: &QueuedStartRecordV1,
    now_ms: i64,
) -> Result<(), QueuedStartWaitReasonV1> {
    let body = &item.request.start_body;
    let place: Place = serde_json::from_value(body["place"].clone()).map_err(|_| {
        QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
        }
    })?;
    let resolved_place = place::lookup(state, &place).await.map_err(|_| {
        QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
        }
    })?;

    let provider_raw =
        body["providerId"]
            .as_str()
            .ok_or_else(|| QueuedStartWaitReasonV1::StartBlocked {
                code: "agent_spawn_request_invalid".into(),
            })?;
    if provider_raw == "auto" {
        return check_auto_room(state, body).await;
    }
    let provider_id =
        ProviderIdV1::new(provider_raw).map_err(|_| QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_request_invalid".into(),
        })?;

    let permission_override: Option<ProviderLaunchPermissionOverrideV1> = body
        .get("permissionOverride")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let permission_mode = permission_override
        .map(ProviderLaunchPermissionOverrideV1::concrete)
        .unwrap_or(ProviderPermissionModeV1::Default);

    // If the item inherited bypass_approvals when queued and settings were
    // tightened meanwhile, keep it in line rather than silently changing it.
    if item.request.permission_inherited
        && permission_override == Some(ProviderLaunchPermissionOverrideV1::BypassApprovals)
        && let Ok(defaults) = state.store.provider_launch_defaults().await
        && defaults.resolve_permission_mode(&provider_id, None)
            != ProviderPermissionModeV1::SkipPermissions
    {
        return Err(QueuedStartWaitReasonV1::PermissionRemoved {
            provider_id: provider_id.as_str().to_owned(),
        });
    }

    if state.credential_profiles.program_missing(&provider_id) {
        return Err(QueuedStartWaitReasonV1::StartBlocked {
            code: "not_installed".into(),
        });
    }

    let model: Option<AgentSpawnModelSelectionV1> = body
        .get("model")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let effort: Option<AgentSpawnEffortSelectionV1> = body
        .get("effort")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let interaction_preference: Option<AgentSpawnInteractionPreferenceV1> = body
        .get("interactionPreference")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let execution_profile: AgentExecutionProfileV1 = body
        .get("executionProfile")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(AgentExecutionProfileV1::ProviderDefault);
    let account_choice = body.get("accountChoice").and_then(Value::as_str);
    let fixed_account = matches!(
        execution_profile,
        AgentExecutionProfileV1::CredentialReference { .. }
    ) && !matches!(account_choice, Some("automatic" | "app_selected"));
    let account_name = item.request.account_name.clone();

    if !plan_supported(
        state,
        &provider_id,
        &execution_profile,
        &permission_mode,
        model.as_ref(),
        effort.as_ref(),
        interaction_preference,
        body.get("setupCommand").is_some_and(|v| !v.is_null()),
    ) {
        if model.is_some() || effort.is_some() {
            return Err(QueuedStartWaitReasonV1::ModelUnavailable {
                provider_id: provider_id.as_str().to_owned(),
                model: model.map(|m| m.as_str().to_owned()),
            });
        }
        return Err(QueuedStartWaitReasonV1::PermissionRemoved {
            provider_id: provider_id.as_str().to_owned(),
        });
    }

    if let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = &execution_profile
    {
        let registered = state
            .store
            .provider_credential_profile(&provider_id, reference_id)
            .await
            .ok()
            .flatten();
        let intact = registered.as_ref().is_some_and(|reg| {
            credential_generation
                .as_deref()
                .is_none_or(|expected_gen| reg.profile.credential_generation == expected_gen)
        });
        if !intact {
            return Err(QueuedStartWaitReasonV1::AccountRemoved {
                provider_id: provider_id.as_str().to_owned(),
                account_name: account_name.or_else(|| Some(reference_id.clone())),
            });
        }
    }

    let terminal = matches!(
        interaction_preference,
        Some(AgentSpawnInteractionPreferenceV1::NativeCli)
    ) || (interaction_preference.is_none()
        && state
            .structured_runtimes
            .new_session_availability(&provider_id)
            .is_err());

    check_concrete_login_room(
        state,
        &provider_id,
        &execution_profile,
        fixed_account,
        terminal,
        account_name,
        model.as_ref().map(AgentSpawnModelSelectionV1::as_str),
        now_ms,
    )
    .await?;

    let unattended = body
        .get("unattended")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if unattended
        && provider_id.as_str() == "claude"
        && let Some(resolved) = &resolved_place
        && state
            .credential_profiles
            .check_unattended_claude_workspace(&execution_profile, resolved.project.root())
            .await
            .is_err()
    {
        return Err(QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: true,
        });
    }

    Ok(())
}

async fn check_auto_room(
    state: &ServiceState,
    body: &Value,
) -> Result<(), QueuedStartWaitReasonV1> {
    let Err(error) = agent_spawn_preview::check_auto_provider_room(state, body).await else {
        return Ok(());
    };
    let details = error.details.as_ref();
    let next_room_at_ms = details.and_then(|d| d["nextRoomAtMs"].as_i64());
    let logins = details
        .and_then(|d| d["logins"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let limited_providers: BTreeSet<&str> = logins
        .iter()
        .filter(|entry| entry["reason"] == "limit")
        .filter_map(|entry| entry["providerId"].as_str())
        .collect();
    if !limited_providers.is_empty() || next_room_at_ms.is_some() {
        let provider_id = (limited_providers.len() == 1)
            .then(|| (*limited_providers.iter().next().unwrap()).to_owned());
        return Err(QueuedStartWaitReasonV1::UsageLimit {
            provider_id,
            account_name: None,
            resets_at_ms: next_room_at_ms,
        });
    }

    let signed_out: BTreeSet<&str> = logins
        .iter()
        .filter(|entry| entry["reason"] == "signed_out")
        .filter_map(|entry| entry["providerId"].as_str())
        .collect();
    if !signed_out.is_empty() {
        let provider_id =
            (signed_out.len() == 1).then(|| (*signed_out.iter().next().unwrap()).to_owned());
        return Err(QueuedStartWaitReasonV1::SignInRequired {
            provider_id,
            account_name: None,
        });
    }

    if body.get("model").and_then(Value::as_str).is_some()
        && logins.iter().any(|entry| entry["reason"] == "unsupported")
    {
        return Err(QueuedStartWaitReasonV1::ModelUnavailable {
            provider_id: "auto".into(),
            model: body.get("model").and_then(Value::as_str).map(str::to_owned),
        });
    }

    Err(QueuedStartWaitReasonV1::StartBlocked { code: error.code })
}

#[allow(clippy::too_many_arguments)]
async fn check_concrete_login_room(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    execution_profile: &AgentExecutionProfileV1,
    fixed_account: bool,
    terminal: bool,
    account_name: Option<String>,
    model: Option<&str>,
    now_ms: i64,
) -> Result<(), QueuedStartWaitReasonV1> {
    let Some(login) = state
        .credential_profiles
        .observe_profile_login(provider_id, execution_profile, now_ms)
        .await
    else {
        return Ok(());
    };
    let signed_out = login.signed_in == Some(false);
    let limit = login.launch_limit(model, now_ms);
    if !signed_out && limit.is_none() {
        return Ok(());
    }
    if !fixed_account
        && login.allows_alternative(execution_profile)
        && let Some(outcome) = switching_list_status(
            state,
            provider_id,
            execution_profile,
            model,
            now_ms,
            terminal,
            limit.as_ref().map(|l| l.resets_at_ms),
        )
        .await
    {
        return match outcome {
            SwitchingOutcome::HasRoom => Ok(()),
            SwitchingOutcome::AllLimited(resets_at_ms) => {
                Err(QueuedStartWaitReasonV1::UsageLimit {
                    provider_id: Some(provider_id.as_str().to_owned()),
                    account_name: None,
                    resets_at_ms,
                })
            }
        };
    }
    if let Some(limit) = limit {
        return Err(QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some(provider_id.as_str().to_owned()),
            account_name,
            resets_at_ms: Some(limit.resets_at_ms),
        });
    }
    Err(QueuedStartWaitReasonV1::SignInRequired {
        provider_id: Some(provider_id.as_str().to_owned()),
        account_name,
    })
}

enum SwitchingOutcome {
    HasRoom,
    AllLimited(Option<i64>),
}

async fn switching_list_status(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    source: &AgentExecutionProfileV1,
    model: Option<&str>,
    now_ms: i64,
    terminal: bool,
    initial_reset: Option<i64>,
) -> Option<SwitchingOutcome> {
    let policy = state
        .store
        .provider_recovery_policy(provider_id)
        .await
        .ok()??;
    if !policy.enabled || policy.accounts.is_empty() || !policy.shares(source) {
        return None;
    }
    let pool = state
        .credential_profiles
        .observe_recovery_pool(source, model, None, &policy, now_ms, terminal)
        .await
        .ok()?;
    let mut earliest_reset = initial_reset;
    let mut saw_limit = initial_reset.is_some();
    for account in &policy.accounts {
        let profile = account.execution_profile();
        if profile == *source
            || pool.own.contains(&account.profile)
            || pool.set_aside.other_organization.contains(&account.profile)
        {
            continue;
        }
        let login = state
            .credential_profiles
            .observe_profile_login(provider_id, &profile, now_ms)
            .await;
        if let Some(limit) = login.as_ref().and_then(|l| l.launch_limit(model, now_ms)) {
            saw_limit = true;
            earliest_reset = Some(
                earliest_reset.map_or(limit.resets_at_ms, |prev| prev.min(limit.resets_at_ms)),
            );
            continue;
        }
        if !pool.set_aside.unusable.contains(&account.profile) {
            return Some(SwitchingOutcome::HasRoom);
        }
    }
    saw_limit.then_some(SwitchingOutcome::AllLimited(earliest_reset))
}

#[allow(clippy::too_many_arguments)]
fn plan_supported(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    execution_profile: &AgentExecutionProfileV1,
    permission_mode: &ProviderPermissionModeV1,
    model: Option<&AgentSpawnModelSelectionV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
    interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    has_setup_command: bool,
) -> bool {
    if interaction_preference.is_some() {
        return matches!(
            state
                .agent_providers
                .launch_plan(provider_id, permission_mode, model, effort, None),
            Ok(Some(_))
        );
    }
    if state
        .structured_runtimes
        .new_session_availability(provider_id)
        .is_ok()
        && matches!(
            agent_spawn_api::structured_plan(
                &state.agent_providers,
                interaction_preference,
                AgentProviderStructuredSessionRequestV1 {
                    provider_id,
                    execution_profile,
                    permission_mode,
                    model,
                    effort,
                    has_setup_command,
                    provider_conversation_ref: &Default::default(),
                },
            ),
            Ok(Some(_))
        )
    {
        return true;
    }
    // Providers without a chat runtime fall back to a terminal session when
    // interactionPreference is omitted.
    matches!(
        state
            .agent_providers
            .launch_plan(provider_id, permission_mode, model, effort, None),
        Ok(Some(_))
    )
}

/// Maps a runtime/start refusal into a queue wait reason so an item that fails
/// to start stays in line and says why instead of disappearing.
pub(crate) fn classify_start_error(
    provider_id: &str,
    account_name: Option<String>,
    model: Option<String>,
    code: &str,
    details: Option<&Value>,
) -> QueuedStartWaitReasonV1 {
    if code == "agent_spawn_no_provider_room" {
        let resets_at_ms = details.and_then(|d| d["nextRoomAtMs"].as_i64());
        if resets_at_ms.is_some() {
            return QueuedStartWaitReasonV1::UsageLimit {
                provider_id: (provider_id != "auto").then(|| provider_id.to_owned()),
                account_name: None,
                resets_at_ms,
            };
        }
    }
    if crate::runtime_login_failures::wire_reason_code(code)
        || matches!(
            code,
            "codex_app_server_credential_unavailable" | "codex_app_server_credential_stale"
        )
    {
        return QueuedStartWaitReasonV1::SignInRequired {
            provider_id: (provider_id != "auto").then(|| provider_id.to_owned()),
            account_name,
        };
    }
    if code.starts_with("provider_credential_profile_") || code.starts_with("credential_overlay_") {
        return QueuedStartWaitReasonV1::AccountRemoved {
            provider_id: provider_id.to_owned(),
            account_name,
        };
    }
    if matches!(
        code,
        "agent_spawn_project_not_found" | "backend_project_root_unavailable"
    ) {
        return QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
        };
    }
    if code == "schedule_claude_project_trust_required" || code == crate::folder_questions::DECLINED
    {
        return QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: true,
        };
    }
    if code.contains("model") || code.contains("effort") {
        return QueuedStartWaitReasonV1::ModelUnavailable {
            provider_id: provider_id.to_owned(),
            model,
        };
    }
    QueuedStartWaitReasonV1::StartBlocked {
        code: code.to_owned(),
    }
}
