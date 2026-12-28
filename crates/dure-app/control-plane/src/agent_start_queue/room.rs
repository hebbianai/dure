//! Typed queued-start body validation and computer/login room checks (#4858).
//!
//! Computer busyness uses Hmux's own critical load level from
//! `hmux_local_platform::processor_load::ProcessorLoad`. Plan support and
//! switching-list eligibility delegate directly to `agent_spawn_preview` and
//! `agent_spawn_api` so there is one owner of every launch rule.

use std::collections::BTreeSet;
use std::path::Path;

use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentProviderConversationPlanV1,
    AgentSpawnEffortSelectionV1, AgentSpawnInteractionPreferenceV1, AgentSpawnModelSelectionV1,
    AgentSpawnParentAgentV1, AgentSpawnParentClientV1, AgentSpawnParentV1,
    AgentSpawnPreviewIntentV1, AgentSpawnSendDeliveryV1, AgentSpawnWorktreePolicyV1,
    AgentTimelineStore, DomainStore, ProjectIdV1, ProviderCredentialProfileStore, ProviderIdV1,
    ProviderLaunchPermissionOverrideV1, ProviderPermissionModeV1, ProviderRecoveryStore,
    QueuedStartRecordV1, QueuedStartSourceV1, QueuedStartWaitReasonV1,
    WorkflowSessionPrelaunchCommandV1, default_max_working_agents,
};
use hmux_local_platform::processor_load::physical_memory_bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_conversation_outcome::{
    ChatRuntime, ConversationAttention, ConversationOutcome, chat_runtime, read_tail,
};
use crate::agent_spawn_parent_claim::AgentSpawnParentClaimV1;
use crate::agent_spawn_preview::{AccountChoice, AutoSettings};
use crate::agent_spawn_worktree::AgentSpawnPreviewWorktree;
use crate::agent_start::place::{self, Place};
use crate::{
    BackendDispatchError, ServiceState, agent_spawn_api, agent_spawn_preview, agent_start,
};

const SNAPSHOT_PAGE: usize = 256;
const MAX_START_BODY_BYTES: usize = 32 * 1024;

/// Typed wire contract for the `start` object stored in `agent_start_queue`.
/// Mirrors `agent_start::Start` + `AgentSpawnPreviewBody` so every field is
/// validated once at `enqueue` rather than coerced piecemeal later.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct QueuedStartBody {
    pub(super) schema_version: u16,
    pub(super) idempotency_key: String,
    pub(super) note: String,
    #[serde(default)]
    pub(super) attachments: Vec<String>,
    pub(super) place: Place,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) prepare_only: Option<bool>,
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) unattended: bool,
    pub(super) provider_id: ProviderIdV1,
    #[serde(default)]
    pub(super) execution_profile: Option<AgentExecutionProfileV1>,
    #[serde(default)]
    pub(super) account_choice: Option<AccountChoice>,
    #[serde(default)]
    pub(super) worktree: Option<AgentSpawnPreviewWorktree>,
    #[serde(default)]
    pub(super) provider_conversation_ref: Option<Value>,
    #[serde(default)]
    pub(super) permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    #[serde(default)]
    pub(super) setup_command: Option<WorkflowSessionPrelaunchCommandV1>,
    #[serde(default)]
    pub(super) model: Option<AgentSpawnModelSelectionV1>,
    #[serde(default)]
    pub(super) effort: Option<AgentSpawnEffortSelectionV1>,
    #[serde(default)]
    pub(super) interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    #[serde(default)]
    pub(super) parent: Option<AgentSpawnParentV1>,
    #[serde(default)]
    pub(super) parent_agent: Option<AgentSpawnParentAgentV1>,
    #[serde(default)]
    pub(super) parent_client: Option<AgentSpawnParentClientV1>,
    #[serde(default)]
    pub(super) parent_claim: Option<AgentSpawnParentClaimV1>,
    #[serde(default)]
    pub(super) send_delivery: Option<AgentSpawnSendDeliveryV1>,
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) include_presentation_project: Option<bool>,
}

impl QueuedStartBody {
    pub(super) fn parse(value: &Value) -> Result<Self, BackendDispatchError> {
        let invalid = || BackendDispatchError::terminal("agent_spawn_request_invalid");
        let encoded = serde_json::to_vec(value).map_err(|_| invalid())?;
        if encoded.len() > MAX_START_BODY_BYTES {
            return Err(invalid());
        }
        serde_json::from_value(value.clone()).map_err(|_| invalid())
    }

    pub(super) fn validate(
        &self,
        state: &ServiceState,
        source: QueuedStartSourceV1,
    ) -> Result<(), BackendDispatchError> {
        let invalid = || BackendDispatchError::terminal("agent_spawn_request_invalid");
        if self.schema_version != AGENT_SPAWN_SCHEMA_VERSION_V1 {
            return Err(invalid());
        }
        if matches!(self.worktree, Some(AgentSpawnPreviewWorktree::Cloud { .. })) {
            return Err(
                invalid().with_message("Cloud starts run remotely and cannot wait in line here.")
            );
        }
        if self
            .provider_conversation_ref
            .as_ref()
            .is_some_and(|v| !v.is_null())
        {
            return Err(invalid().with_message("Queued starts begin a new conversation."));
        }
        agent_start::validate_prompt(&self.note, &self.attachments)?;
        if let Some(words) = &self.name
            && !dure_app::valid_agent_name(words)
            && dure_app::AgentNameInputV1::new(words).is_err()
        {
            return Err(invalid().with_message("Give the agent a name with words."));
        }
        if let Some(claim) = &self.parent_claim {
            if self.parent.is_some() || self.parent_agent.is_some() {
                return Err(invalid());
            }
            claim.validate()?;
        }
        if self.provider_id.as_str() == "auto" {
            if matches!(source, QueuedStartSourceV1::Phone)
                || self.execution_profile.is_some()
                || self.account_choice.is_some()
                || matches!(
                    self.worktree,
                    Some(AgentSpawnPreviewWorktree::ExistingWorkspace { .. })
                )
            {
                return Err(invalid());
            }
        } else if !state
            .agent_providers
            .provider_ids()
            .any(|id| id == &self.provider_id)
        {
            return Err(invalid().with_message("Unknown provider."));
        }
        if self.account_choice.is_some()
            && matches!(
                self.execution_profile,
                Some(AgentExecutionProfileV1::CredentialReference {
                    credential_generation: None,
                    ..
                })
            )
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn auto_settings(&self) -> AutoSettings {
        AutoSettings {
            schema_version: 1,
            model: self.model.clone(),
            effort: self.effort.clone(),
            interaction_preference: self.interaction_preference,
            send_delivery: self.send_delivery,
            permission_override: self.permission_override,
            has_setup_command: self.setup_command.is_some(),
        }
    }

    fn preview_intent(
        &self,
        project_id: ProjectIdV1,
        provider_id: ProviderIdV1,
        execution_profile: AgentExecutionProfileV1,
    ) -> AgentSpawnPreviewIntentV1 {
        AgentSpawnPreviewIntentV1 {
            schema_version: self.schema_version,
            idempotency_key: self.idempotency_key.clone(),
            project_id,
            provider_id,
            execution_profile,
            agent_name: "queued".into(),
            agent_name_supplied: self.name.is_some(),
            worktree: AgentSpawnWorktreePolicyV1::ProjectRoot,
            provider_conversation_ref: AgentProviderConversationPlanV1::default(),
            permission_override: self.permission_override,
            prompt_digest: None,
            setup_command: self.setup_command.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            interaction_preference: self.interaction_preference,
            parent: self.parent.clone(),
            parent_agent: self.parent_agent.clone(),
            parent_client: self.parent_client.clone(),
            send_delivery: self.send_delivery,
        }
    }
}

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

/// Caches Auto room checks within a single `list()` call so multiple Auto items
/// sharing the same settings do not multiply provider check latency.
#[derive(Default)]
pub(super) struct AutoRoomCache {
    entries: Vec<(AutoSettings, Result<(), QueuedStartWaitReasonV1>)>,
}

impl AutoRoomCache {
    async fn check(
        &mut self,
        state: &ServiceState,
        settings: AutoSettings,
    ) -> Result<(), QueuedStartWaitReasonV1> {
        if let Some((_, cached)) = self.entries.iter().find(|(k, _)| *k == settings) {
            return cached.clone();
        }
        let outcome = check_auto_room(state, settings.clone()).await;
        self.entries.push((settings, outcome.clone()));
        outcome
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
            {
                let activity =
                    ConversationOutcome::read(&tail, &state.agent_conversation_runtimes).activity;
                // Parity with HostReading::working(): waiting on a person does
                // not occupy a working concurrency slot.
                if activity.working && activity.attention == ConversationAttention::None {
                    working.insert(binding.agent_id.clone());
                }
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
pub(super) async fn check_item_eligibility(
    state: &ServiceState,
    item: &QueuedStartRecordV1,
    now_ms: i64,
    mut auto_cache: Option<&mut AutoRoomCache>,
) -> Result<(), QueuedStartWaitReasonV1> {
    let body = QueuedStartBody::parse(&item.request.start_body).map_err(|_| {
        QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_request_invalid".into(),
        }
    })?;
    let resolved_place = place::lookup(state, &body.place).await.map_err(|_| {
        QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
        }
    })?;

    if body.provider_id.as_str() == "auto" {
        let settings = body.auto_settings();
        return match auto_cache.as_deref_mut() {
            Some(cache) => cache.check(state, settings).await,
            None => check_auto_room(state, settings).await,
        };
    }

    // If the item inherited bypass_approvals when queued and settings were
    // tightened (or cannot be verified), fail closed instead of loosening.
    if item.request.permission_inherited
        && body.permission_override == Some(ProviderLaunchPermissionOverrideV1::BypassApprovals)
    {
        let still_bypass = state
            .store
            .provider_launch_defaults()
            .await
            .ok()
            .is_some_and(|defaults| {
                defaults.resolve_permission_mode(&body.provider_id, None)
                    == ProviderPermissionModeV1::SkipPermissions
            });
        if !still_bypass {
            return Err(QueuedStartWaitReasonV1::PermissionRemoved {
                provider_id: body.provider_id.as_str().to_owned(),
            });
        }
    }

    if state.credential_profiles.program_missing(&body.provider_id) {
        return Err(QueuedStartWaitReasonV1::StartBlocked {
            code: "not_installed".into(),
        });
    }

    let execution_profile = body
        .execution_profile
        .clone()
        .unwrap_or(AgentExecutionProfileV1::ProviderDefault);
    if !agent_spawn_preview::provider_plan_supported(
        state,
        &body.provider_id,
        &execution_profile,
        body.auto_settings(),
    ) {
        if body.model.is_some() || body.effort.is_some() {
            return Err(QueuedStartWaitReasonV1::ModelUnavailable {
                provider_id: body.provider_id.as_str().to_owned(),
                model: body.model.as_ref().map(|m| m.as_str().to_owned()),
            });
        }
        return Err(QueuedStartWaitReasonV1::PermissionRemoved {
            provider_id: body.provider_id.as_str().to_owned(),
        });
    }

    // `agent_spawn_preview` resolves the source credential profile before
    // `account::choose`, so a removed profile always blocks until updated.
    if let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = &execution_profile
    {
        let registered = state
            .store
            .provider_credential_profile(&body.provider_id, reference_id)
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
                provider_id: body.provider_id.as_str().to_owned(),
                account_name: item
                    .request
                    .account_name
                    .clone()
                    .or_else(|| Some(reference_id.clone())),
            });
        }
    }

    let project_id = resolved_place
        .as_ref()
        .and_then(|r| ProjectIdV1::new(r.project.projection().id.clone()).ok())
        .unwrap_or_else(|| ProjectIdV1::new("no-project").unwrap());
    let root = resolved_place
        .as_ref()
        .map_or_else(|| Path::new("."), |r| r.project.root());
    let intent = body.preview_intent(project_id, body.provider_id.clone(), execution_profile);
    let fixed_account = !matches!(
        body.account_choice,
        Some(AccountChoice::Automatic | AccountChoice::AppSelected)
    );

    check_concrete_login_room(
        state,
        &intent,
        root,
        fixed_account,
        item.request.account_name.clone(),
        now_ms,
    )
    .await
}

/// Computes the displayed/persisted wait reason for one item given live room.
/// Preserves a prior `StartBlocked` failure unless eligibility now reports a
/// more specific reason (e.g. removed account or usage limit).
pub(super) fn combine_wait_reason(
    eligibility: Result<(), QueuedStartWaitReasonV1>,
    current_room: &ComputerRoom,
    existing: Option<&QueuedStartWaitReasonV1>,
) -> Option<QueuedStartWaitReasonV1> {
    match eligibility {
        Err(reason) => Some(reason),
        Ok(()) if matches!(existing, Some(QueuedStartWaitReasonV1::StartBlocked { .. })) => {
            existing.cloned()
        }
        Ok(()) if !current_room.has_room() => Some(current_room.busy_reason()),
        Ok(()) => None,
    }
}

async fn check_auto_room(
    state: &ServiceState,
    settings: AutoSettings,
) -> Result<(), QueuedStartWaitReasonV1> {
    let model = settings.model.as_ref().map(|m| m.as_str().to_owned());
    let Err(error) = agent_spawn_preview::check_auto_provider_room(state, settings).await else {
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

    if model.is_some() && logins.iter().any(|entry| entry["reason"] == "unsupported") {
        return Err(QueuedStartWaitReasonV1::ModelUnavailable {
            provider_id: "auto".into(),
            model,
        });
    }

    Err(QueuedStartWaitReasonV1::StartBlocked { code: error.code })
}

async fn check_concrete_login_room(
    state: &ServiceState,
    intent: &AgentSpawnPreviewIntentV1,
    root: &Path,
    fixed_account: bool,
    account_name: Option<String>,
    now_ms: i64,
) -> Result<(), QueuedStartWaitReasonV1> {
    let provider_id = &intent.provider_id;
    let source = &intent.execution_profile;
    let model = intent.model.as_ref().map(|m| m.as_str());
    let Some(login) = state
        .credential_profiles
        .observe_profile_login(provider_id, source, now_ms)
        .await
    else {
        return Ok(());
    };
    // `agent_spawn_preview` refuses an unusable/signed-out source before
    // `account::choose`, so signed-out logins always wait for sign-in.
    if login.signed_in == Some(false) {
        return Err(QueuedStartWaitReasonV1::SignInRequired {
            provider_id: Some(provider_id.as_str().to_owned()),
            account_name,
        });
    }
    let Some(limit) = login.launch_limit(model, now_ms) else {
        return Ok(());
    };
    if !fixed_account && login.allows_alternative(source) {
        // Delegate alternative-account selection directly to `agent_spawn_preview::alternative`
        // (same groups, org/personal rules, login confirmation and launch links).
        if agent_spawn_preview::alternative(state, intent, model, now_ms, root)
            .await
            .is_some()
        {
            return Ok(());
        }
        let earliest =
            earliest_shared_reset(state, intent, model, now_ms, limit.resets_at_ms).await;
        return Err(QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some(provider_id.as_str().to_owned()),
            account_name: None,
            resets_at_ms: Some(earliest),
        });
    }
    Err(QueuedStartWaitReasonV1::UsageLimit {
        provider_id: Some(provider_id.as_str().to_owned()),
        account_name,
        resets_at_ms: Some(limit.resets_at_ms),
    })
}

async fn earliest_shared_reset(
    state: &ServiceState,
    intent: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now_ms: i64,
    source_reset_ms: i64,
) -> i64 {
    let Ok(Some(policy)) = state
        .store
        .provider_recovery_policy(&intent.provider_id)
        .await
    else {
        return source_reset_ms;
    };
    if !policy.enabled || !policy.shares(&intent.execution_profile) {
        return source_reset_ms;
    }
    let terminal = !agent_spawn_api::starts_as_chat(&state.agent_providers, intent);
    let Ok(pool) = state
        .credential_profiles
        .observe_recovery_pool(
            &intent.execution_profile,
            model,
            None,
            &policy,
            now_ms,
            terminal,
        )
        .await
    else {
        return source_reset_ms;
    };
    let mut earliest = source_reset_ms;
    for account in &policy.accounts {
        let profile = account.execution_profile();
        if profile == intent.execution_profile
            || pool.own.contains(&account.profile)
            || pool.set_aside.other_organization.contains(&account.profile)
        {
            continue;
        }
        if let Some(reset) = state
            .credential_profiles
            .observe_launch_limit_reset(&intent.provider_id, &profile, model, now_ms)
            .await
        {
            earliest = earliest.min(reset);
        }
    }
    earliest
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
