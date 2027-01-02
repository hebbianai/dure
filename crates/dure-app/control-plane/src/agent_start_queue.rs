//! Control-plane host adapter for the durable new-agent start queue (#4858).

use std::{collections::BTreeSet, path::Path, sync::Arc, time::Duration};

use dure_app::{
    self as da, HostPlaceError, ObservedLoginRoom, ObservedPlace, QueueFuture, QueuedStartHost,
};
pub(crate) use dure_app::{
    AGENT_START_QUEUE_START_NOW_OPERATION as START_NOW_OPERATION,
    takes_agent_start_queue_operation as takes,
};
use dure_app_sqlite::{NativeTerminalAgentV1, SqliteDomainStore};
use hmux_local_platform::processor_load::{ComputerLoad, MemoryPressure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, broadcast::error::RecvError},
    time::MissedTickBehavior,
};

use crate::{
    BackendDispatchError, BackendRequest, BackendRequestAuthority, ServiceState,
    agent_conversation::AgentConversationNotificationKindV1 as ConvKind,
    agent_conversation_outcome::{ConversationOutcome, read_tail},
    agent_spawn_api,
    agent_spawn_parent_claim::AgentSpawnParentClaimV1,
    agent_spawn_preview::{self, AccountChoice, AutoSettings},
    agent_spawn_worktree::AgentSpawnPreviewWorktree as Worktree,
    agent_start::{
        self,
        place::{self, Place},
    },
    caller_agent_claim::CallerAgentClaimV1,
    host_pass::{HostReader, HostReading},
    now_ms,
};

/// Whether this computer's memory pressure is currently `"critical"`.
/// Load alone never returns true, and an unreadable measure (`"unknown"`)
/// returns false so starts go ahead.
pub(crate) fn memory_is_short(state: &ServiceState) -> bool {
    if let Some(load) = state.start_queue.tracker.load_override() {
        return load.memory_level == "critical";
    }
    MemoryPressure::read().level() == "critical"
}

/// Enqueues an automatic scheduled `RunTemplate` occurrence into
/// `agent_start_queue` while this computer is critically short on memory.
pub(crate) async fn enqueue_scheduled_occurrence(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    occurrence: &da::ScheduleOccurrenceRecordV2,
    template: &da::ScheduleRunTemplateV1,
    preview_body: &Value,
    observed_at_ms: i64,
) -> Result<(), BackendDispatchError> {
    let queue_id = da::queue_id_for_key(&authority.backend_id, &occurrence.idempotency_key)
        .map_err(|_| BackendDispatchError::terminal("agent_spawn_request_invalid"))?;
    let schedule_name = state
        .store
        .schedule(&occurrence.schedule_id)
        .await
        .ok()
        .flatten()
        .map(|s| s.name)
        .filter(|name| !name.trim().is_empty());
    let title = da::agent_preview_title(schedule_name.as_deref(), &template.prompt);
    let project_name = crate::projects_catalog_before_effects(state)
        .await
        .ok()
        .and_then(|catalog| catalog.project(template.project_id.as_str()))
        .map(|project| project.projection().display_name.clone());
    let account_name = match &template.execution_profile {
        da::AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation,
        } => {
            let names = state
                .store
                .provider_account_names(&template.provider_id)
                .await
                .unwrap_or_default();
            Some(
                da::provider_account_label(&names, reference_id, credential_generation.as_deref())
                    .to_owned(),
            )
        }
        da::AgentExecutionProfileV1::ProviderDefault => None,
    };
    let worktree = match &template.worktree {
        da::ScheduleWorkspacePolicyV1::ProjectRoot {} => json!({ "kind": "project_root" }),
        da::ScheduleWorkspacePolicyV1::Dedicated { base_commit_sha } => {
            let mut value = json!({
                "kind": "dedicated",
                "branch": preview_body["worktree"]["branch"],
            });
            if let Some(sha) = base_commit_sha {
                value["base_commit_sha"] = json!(sha);
            }
            value
        }
    };
    let mut start_body = json!({
        "schemaVersion": da::AGENT_SPAWN_SCHEMA_VERSION_V1,
        "idempotencyKey": occurrence.idempotency_key,
        "note": template.prompt,
        "place": { "kind": "project", "projectId": template.project_id },
        "providerId": template.provider_id,
        "executionProfile": template.execution_profile,
        "worktree": worktree,
    });
    if let Some(obj) = start_body.as_object_mut() {
        if let Some(name) = schedule_name.as_deref() {
            obj.insert("name".into(), json!(name));
        }
        if let Some(model) = &template.model {
            obj.insert("model".into(), json!(model));
        }
        if let Some(effort) = &template.effort {
            obj.insert("effort".into(), json!(effort));
        }
        if let Some(pref) = template.interaction_preference {
            obj.insert("interactionPreference".into(), json!(pref));
        }
        if let Some(perm) = &template.permission_mode {
            obj.insert(
                "permissionOverride".into(),
                json!(da::ProviderLaunchPermissionOverrideV1::from_concrete(perm)),
            );
        }
    }
    let request = da::QueuedStartRequestV1 {
        issue: None,
        schema_version: da::AGENT_START_QUEUE_SCHEMA_VERSION_V1,
        start_body,
        permission_inherited: false,
        source: da::QueuedStartSourceV1::DesktopOrCli,
        title,
        project_name,
        account_name,
        notify: None,
        no_recovery: false,
        ephemeral: false,
        memory_only: true,
        hand_off: None,
        schedule: true,
    };
    let host = QueueHost { state, authority };
    let load = state
        .start_queue
        .tracker
        .load_override()
        .unwrap_or_else(|| host.read_computer_load());
    let wait_reason = da::QueuedStartWaitReasonV1::ComputerBusy {
        working_agents: u32::try_from(
            state
                .start_queue
                .tracker
                .working_terminals()
                .len()
                .saturating_add(state.start_queue.tracker.in_flight()),
        )
        .unwrap_or(u32::MAX),
        max_working: da::default_max_working_agents(load.logical_cores, load.physical_memory_bytes),
        load_critical: false,
        memory_critical: load.memory_level == "critical",
    };
    state
        .store
        .enqueue_agent_start(
            &queue_id,
            &occurrence.idempotency_key,
            &request,
            Some(&wait_reason),
            observed_at_ms,
        )
        .await
        .map_err(|err| host.map_error(da::QueueError::from_store(err)))?;
    state.start_queue.tracker.mark_waiting();
    state.start_queue.wake.notify_one();
    Ok(())
}

#[derive(Default)]
pub(crate) struct StartQueue {
    pub(crate) wake: Notify,
    pub(crate) tracker: Arc<da::StartQueueTracker>,
}

impl StartQueue {
    pub(crate) fn reader(self: &Arc<Self>) -> QueueTerminalReader {
        QueueTerminalReader {
            queue: Arc::clone(self),
            seen: BTreeSet::new(),
        }
    }
}

pub(crate) struct QueueTerminalReader {
    queue: Arc<StartQueue>,
    pub(crate) seen: BTreeSet<da::AgentIdV1>,
}

impl HostReader for QueueTerminalReader {
    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        auth: Option<&da::AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        !agent.unfinished_attempt && auth.is_some()
    }

    fn read(&mut self, _: &ServiceState, r: &HostReading) {
        if r.turn_running() {
            self.seen.insert(r.agent_id.clone());
        }
    }

    fn finish(&mut self, complete: bool) {
        let seen = std::mem::take(&mut self.seen);
        if complete && self.queue.tracker.replace_working_terminals(seen) {
            self.queue.wake.notify_one();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extras {
    place: Place,
    #[serde(default)]
    account_choice: Option<AccountChoice>,
    #[serde(default)]
    worktree: Option<Worktree>,
    #[serde(default)]
    parent_claim: Option<AgentSpawnParentClaimV1>,
}

struct QueueHost<'a> {
    state: &'a ServiceState,
    authority: &'a BackendRequestAuthority,
}

fn auto_settings(
    c: &da::QueuedStartCoreV1,
    project_id: Option<da::ProjectIdV1>,
    permission_override: Option<da::ProviderLaunchPermissionOverrideV1>,
) -> AutoSettings {
    AutoSettings {
        schema_version: 1,
        project_id,
        model: c.model.clone(),
        effort: c.effort.clone(),
        interaction_preference: c.interaction_preference,
        send_delivery: c.send_delivery,
        permission_override,
        has_setup_command: c.setup_command.is_some(),
    }
}

async fn resolve_queue_parent(
    state: &ServiceState,
    core: &da::QueuedStartCoreV1,
) -> (
    Option<da::AgentSpawnParentAgentV1>,
    Option<da::AgentSpawnParentV1>,
) {
    if let Some(claim) = &core.parent_claim {
        let claim = AgentSpawnParentClaimV1 {
            agent_id: claim.agent_id.clone(),
            session: claim.session.clone(),
        };
        if let Ok(fields) = crate::agent_spawn_parent_claim::for_preview(state, &claim, None).await
        {
            return (fields.parent_agent, fields.parent);
        }
    }
    (core.effective_parent_agent(), core.effective_parent())
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut iv = tokio::time::interval(Duration::from_secs(15));
    iv.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut ev = state.agent_conversations.state_notifications();
    let (mut open, mut gate) = (true, da::QueueEventWakeGate::new(Duration::from_secs(2)));
    loop {
        let dl = gate.pending_deadline();
        tokio::select! {
            _ = iv.tick() => gate.clear_pending(),
            () = state.start_queue.wake.notified() => gate.clear_pending(),
            () = async { tokio::time::sleep_until(dl.unwrap().into()).await }, if dl.is_some() => gate.complete_pending(),
            msg = ev.recv(), if open && state.start_queue.tracker.has_waiting() => match msg {
                Ok(n) if n.kinds.iter().any(|k| matches!(k, ConvKind::Runtime | ConvKind::PendingRequests | ConvKind::Timeline)) && gate.on_event() => {}
                Err(RecvError::Lagged(_)) if gate.on_event() => {}
                Err(RecvError::Closed) => { open = false; continue; }
                _ => continue,
            }
        }
        if state.is_mutation_authority()
            && let Ok(now) = now_ms()
        {
            let _ = tick(&state, now).await;
        }
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    req: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    invoke_operation(
        state,
        authority,
        &req.operation,
        &req.expected.required_capabilities,
        &req.body,
    )
    .await
}

pub(crate) async fn invoke_operation(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    operation: &str,
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    // The queue normally only takes work on this computer. Resolve a
    // private cloud request before its durable entry is built.
    let mut local;
    let mut notice = None;
    let body = if operation == da::AGENT_START_QUEUE_ENQUEUE_OPERATION
        && body["start"]["worktree"]["kind"] == "cloud"
    {
        local = body.clone();
        notice = keep_private_here(state, &mut local["start"]).await?;
        &local
    } else {
        body
    };
    let mut answer = da::invoke_agent_start_queue(
        &QueueHost { state, authority },
        operation,
        required_capabilities,
        body,
    )
    .await?;
    if let Some(place) = notice {
        answer["placeNotice"] = place;
    }
    Ok(answer)
}

async fn keep_private_here(
    state: &ServiceState,
    body: &mut Value,
) -> Result<Option<Value>, BackendDispatchError> {
    if body["worktree"]["kind"] != "cloud" {
        return Ok(None);
    }
    let invalid = || BackendDispatchError::terminal("agent_spawn_request_invalid");
    let place: Place = serde_json::from_value(body["place"].clone()).map_err(|_| invalid())?;
    let resolved = place::lookup(state, &place).await?;
    let provider = body["providerId"].as_str().ok_or_else(invalid)?;
    let text = body["note"].as_str().ok_or_else(invalid)?;
    agent_start::validate_prompt(text, &[])?;
    let findings = match crate::cloud_task::first_check(
        state,
        resolved.as_ref().map(|p| &p.project),
        provider,
        text,
    )
    .await
    {
        Ok(findings) => findings,
        Err(error) => {
            if body["worktree"].get("environmentId").is_some() || provider == "antigravity" {
                return Err(error);
            }
            body.as_object_mut().ok_or_else(invalid)?.remove("worktree");
            return Ok(Some(json!({"kind":"here","why":{"reason":"unreadable"}})));
        }
    };
    let Some(first) = findings.first() else {
        return Ok(None);
    };
    // A fixed remote environment has no equivalent on this computer.
    if body["worktree"].get("environmentId").is_some() || provider == "antigravity" {
        return Err(crate::cloud_task::refusal(provider, &findings));
    }
    body.as_object_mut().ok_or_else(invalid)?.remove("worktree");
    let mut why = json!(first);
    why["reason"] = json!(crate::cloud_task::CODE);
    Ok(Some(json!({"kind":"here","why":why})))
}

pub(crate) async fn tick(state: &ServiceState, now: i64) -> Result<(), BackendDispatchError> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    da::tick_agent_start_queue(
        &QueueHost {
            state,
            authority: &authority,
        },
        now,
    )
    .await
}

impl QueuedStartHost for QueueHost<'_> {
    type Store = SqliteDomainStore;
    type Error = BackendDispatchError;

    fn store(&self) -> &Self::Store {
        self.state.store.as_ref()
    }
    fn tracker(&self) -> &Arc<da::StartQueueTracker> {
        &self.state.start_queue.tracker
    }
    fn wake(&self) {
        self.state.start_queue.wake.notify_one();
    }
    fn issue_changed(&self) {
        self.state.agent_unfinished.claims_changed(None);
    }
    fn issue_repository(&self, root: std::path::PathBuf) -> QueueFuture<'_, Option<String>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                dure_git_checkout::locate_checkout(&root)
                    .ok()
                    .map(|c| c.git_common_dir)
            })
            .await
            .ok()
            .flatten()
        })
    }
    fn config(&self) -> da::QueueHostStaticConfig<'_> {
        da::QueueHostStaticConfig {
            backend_id: &self.authority.backend_id,
            mutation_authority: self.state.is_mutation_authority(),
            folder_waiting_code: crate::folder_questions::WAITING,
            folder_declined_code: crate::folder_questions::DECLINED,
        }
    }

    fn map_error(&self, error: da::QueueError) -> Self::Error {
        let s = error.wire_spec();
        if s.retry_same {
            return BackendDispatchError::retry_same(s.code, s.message.as_deref().unwrap_or(""));
        }
        let mut e = if s.terminal {
            BackendDispatchError::terminal(s.code)
        } else {
            BackendDispatchError::from(s.code)
        };
        if let Some(m) = s.message {
            e = e.with_message(&m);
        }
        if let Some(d) = s.details {
            e = e.with_details(d);
        }
        e
    }

    fn prompt_matches_receipt(
        &self,
        note: &str,
        attachments: &[String],
        digest: Option<&da::AgentSpawnPromptDigestV1>,
    ) -> bool {
        agent_start::prompt_matches_receipt(note, attachments, digest)
    }

    fn is_login_failure_code(&self, code: &str) -> bool {
        crate::runtime_login_failures::wire_reason_code(code)
    }

    fn read_computer_load(&self) -> da::ObservedComputerLoad {
        let l = ComputerLoad::read();
        da::ObservedComputerLoad {
            logical_cores: l.processor.logical_cores,
            physical_memory_bytes: l.memory.physical_memory_bytes,
            load_level: l.processor.level(),
            memory_level: l.memory.level(),
            is_busy: l.is_busy(),
        }
    }

    fn live_working_chats(&self) -> QueueFuture<'_, Vec<da::AgentIdV1>> {
        Box::pin(async move {
            let rt = &self.state.agent_conversation_runtimes;
            let mut out = Vec::new();
            for b in rt.running_bindings() {
                if let Ok(Some(t)) = read_tail(&self.state.store, &b, 2).await
                    && ConversationOutcome::read(&t, rt).is_working()
                {
                    out.push(b.agent_id);
                }
            }
            out
        })
    }

    fn validate_enqueue(
        &self,
        incoming: &da::QueueEnqueueBodyV1,
        core: &da::QueuedStartCoreV1,
    ) -> Result<(), Self::Error> {
        let bad = |m| self.map_error(da::QueueError::Invalid(m));
        let ex: Extras = serde_json::from_value(incoming.start.clone()).map_err(|_| bad(None))?;
        core.validate_for_enqueue(da::QueuedStartEnqueueFlags {
            source: incoming.source,
            has_cloud_worktree: matches!(ex.worktree, Some(Worktree::Cloud { .. })),
            has_existing_workspace: matches!(ex.worktree, Some(Worktree::ExistingWorkspace { .. })),
            has_account_choice: ex.account_choice.is_some(),
            has_parent_claim: ex.parent_claim.is_some(),
            known_provider: self
                .state
                .agent_providers
                .provider_ids()
                .any(|id| id == &core.provider_id),
        })
        .map_err(|m| bad(m.map(str::to_owned)))?;
        if let Some(batch) = incoming.start.get("notifyBatchMs")
            && (!batch.as_i64().is_some_and(crate::inbox_wake_policy::valid)
                || incoming.start["interactionPreference"] != "native_cli")
        {
            return Err(bad(None));
        }
        agent_start::validate_prompt(&core.note, &core.attachments)?;
        if let Some(c) = &ex.parent_claim {
            c.validate()?;
        }
        Ok(())
    }

    fn lookup_place<'a>(
        &'a self,
        body: &'a Value,
    ) -> QueueFuture<'a, Result<Option<ObservedPlace>, HostPlaceError<Self::Error>>> {
        Box::pin(async move {
            let ex: Extras =
                serde_json::from_value(body.clone()).map_err(|_| HostPlaceError::InvalidBody)?;
            let Some(r) = place::lookup(self.state, &ex.place)
                .await
                .map_err(HostPlaceError::Lookup)?
            else {
                return Ok(None);
            };
            let p = r.project.projection();
            Ok(Some(ObservedPlace {
                project_id: p.id.clone(),
                display_name: p.display_name.clone(),
                root: r.project.root().to_path_buf(),
            }))
        })
    }

    fn check_auto_room<'a>(
        &'a self,
        c: &'a da::QueuedStartCoreV1,
        project_id: Option<&'a da::ProjectIdV1>,
    ) -> QueueFuture<'a, Result<(), (String, Option<Value>)>> {
        Box::pin(async move {
            let s = auto_settings(c, project_id.cloned(), c.permission_override);
            let (parent_agent, parent) = resolve_queue_parent(self.state, c).await;
            agent_spawn_preview::check_auto_provider_room(
                self.state,
                s,
                c.work_level.as_ref(),
                parent_agent.as_ref(),
                parent.as_ref(),
            )
            .await
            .map_err(|e| (e.code, e.details))
        })
    }

    fn plan_supported(
        &self,
        id: &da::ProviderIdV1,
        p: &da::AgentExecutionProfileV1,
        c: &da::QueuedStartCoreV1,
        perm: Option<da::ProviderLaunchPermissionOverrideV1>,
    ) -> Option<bool> {
        (!self.state.credential_profiles.program_missing(id)).then(|| {
            agent_spawn_preview::provider_plan_supported(
                self.state,
                id,
                p,
                auto_settings(c, None, perm),
            )
        })
    }

    fn observe_login_room<'a>(
        &'a self,
        i: &'a da::AgentSpawnPreviewIntentV1,
        m: Option<&'a str>,
        pol: Option<da::ProviderRecoveryPolicyV1>,
        now: i64,
        root: &'a Path,
        switch_probe: Option<da::ProbePolicy>,
    ) -> QueueFuture<'a, Option<ObservedLoginRoom>> {
        Box::pin(async move {
            let cp = &self.state.credential_profiles;
            let l = cp
                .observe_profile_login(&i.provider_id, &i.execution_profile, now)
                .await?;
            if l.signed_in == Some(false) {
                return Some(ObservedLoginRoom::SignedOut);
            }
            let Some(lim) = l.launch_limit(m, now) else {
                return Some(ObservedLoginRoom::Ready);
            };
            let Some(probe) = switch_probe.filter(|_| l.allows_alternative(&i.execution_profile))
            else {
                return Some(ObservedLoginRoom::Limited {
                    resets_at_ms: lim.resets_at_ms,
                    shared_pool: false,
                });
            };
            let key = da::AlternativeRoomKey {
                project_id: i.project_id.clone(),
                parent_agent: i.parent_agent.clone(),
                parent: i.parent.clone(),
                provider_id: i.provider_id.clone(),
                execution_profile: i.execution_profile.clone(),
                model: m.map(str::to_owned),
                interaction_preference: i.interaction_preference,
                root: root.to_path_buf(),
            };
            if matches!(probe, da::ProbePolicy::Cached | da::ProbePolicy::CachedOnly)
                && let Some(cached) = self
                    .state
                    .start_queue
                    .tracker
                    .cached_alternative_room(&key, now)
            {
                return Some(cached);
            }
            if matches!(probe, da::ProbePolicy::CachedOnly) {
                return None;
            }
            let result = if agent_spawn_preview::alternative(self.state, i, m, now, root, true)
                .await
                .is_some()
            {
                ObservedLoginRoom::Ready
            } else {
                let mut earliest = lim.resets_at_ms;
                if let Some(pol) = pol
                    && let Ok(start_set) = crate::project_accounts::effective_set_for_start(
                        self.state,
                        &i.project_id,
                        i.parent_agent.as_ref(),
                        i.parent.as_ref(),
                    )
                    .await
                    && let Ok(effective) = if start_set.set.needs_check() {
                        crate::project_accounts::build_effective_policy(
                            self.state,
                            &start_set.set,
                            &pol,
                            now,
                        )
                        .await
                    } else {
                        Ok(pol)
                    }
                {
                    let term = !agent_spawn_api::starts_as_chat(&self.state.agent_providers, i);
                    if let Ok(pool) = cp
                        .observe_recovery_pool(
                            (&effective, &i.execution_profile),
                            m,
                            None,
                            (&effective, &start_set.set),
                            now,
                            term,
                        )
                        .await
                    {
                        for a in effective.accounts {
                            let p = a.execution_profile();
                            if p == i.execution_profile
                                || pool.own.contains(&a.profile)
                                || pool.set_aside.other_organization.contains(&a.profile)
                            {
                                continue;
                            }
                            if let Some(r) = cp
                                .observe_launch_limit_reset(&i.provider_id, &p, m, now)
                                .await
                            {
                                earliest = earliest.min(r);
                            }
                        }
                    }
                }
                ObservedLoginRoom::Limited {
                    resets_at_ms: earliest,
                    shared_pool: true,
                }
            };
            let expires = match result {
                ObservedLoginRoom::Limited { resets_at_ms, .. } if resets_at_ms > now => {
                    now.saturating_add(da::PROBE_CACHE_TTL_MS).min(resets_at_ms)
                }
                _ => now.saturating_add(da::PROBE_CACHE_TTL_MS),
            };
            self.state
                .start_queue
                .tracker
                .cache_alternative_room(key, result, now, expires);
            Some(result)
        })
    }

    fn start_agent(
        &self,
        src: da::QueuedStartSourceV1,
        mut body: Value,
    ) -> QueueFuture<'_, Result<Value, (String, Option<Value>)>> {
        Box::pin(async move {
            let s = match src {
                da::QueuedStartSourceV1::DesktopOrCli => agent_start::Source::DesktopOrCli,
                da::QueuedStartSourceV1::Phone => agent_start::Source::Phone,
            };
            // A queue written by an older backend hasn't had this check.
            let notice = keep_private_here(self.state, &mut body)
                .await
                .map_err(|e| (e.code, e.details))?;
            let mut answer = agent_start::start(self.state, self.authority, s, &body)
                .await
                .map_err(|e| (e.code, e.details))?;
            if let Some(place) = notice {
                answer["placeNotice"] = place;
            }
            Ok(answer)
        })
    }

    fn resting_direct_reports<'a>(
        &'a self,
        caller: Option<&'a da::QueuedStartParentClaimV1>,
        limit: usize,
    ) -> QueueFuture<'a, Vec<da::RestingDirectReportV1>> {
        Box::pin(async move {
            let Some(caller) = caller else {
                return Vec::new();
            };
            let claim = CallerAgentClaimV1 {
                agent_id: caller.agent_id.clone(),
                session: caller.session.clone(),
            };
            let Some(manager) = claim.agent(self.state).await else {
                return Vec::new();
            };
            crate::agent_runtime_resting::direct_reports(self.state, &manager, limit).await
        })
    }

    fn prepare_queued_hand_off<'a>(
        &'a self,
        caller: Option<&'a da::QueuedStartParentClaimV1>,
        idempotency_key: &'a str,
        brief: &'a str,
        reporters: &'a [da::AgentIdV1],
        workers: &'a [da::AgentIdV1],
    ) -> QueueFuture<'a, Result<Option<da::QueuedHandOffV1>, Self::Error>> {
        Box::pin(async move {
            let Some(caller) = caller else {
                if !reporters.is_empty() || !workers.is_empty() {
                    return Err(self.map_error(da::QueueError::Invalid(None)));
                }
                return Ok(None);
            };
            let claim = CallerAgentClaimV1 {
                agent_id: caller.agent_id.clone(),
                session: caller.session.clone(),
            };
            let agent_id = if workers.is_empty() {
                claim.agent(self.state).await
            } else {
                crate::agent_manager::caller(self.state, Some(&claim)).await?
            };
            let Some(agent_id) = agent_id else {
                if !reporters.is_empty() || !workers.is_empty() {
                    return Err(self.map_error(da::QueueError::Invalid(None)));
                }
                return Ok(None);
            };
            crate::agent_compaction::hand_off::prepare_queued(
                self.state,
                &agent_id,
                idempotency_key,
                brief,
                reporters,
                workers,
            )
            .await
        })
    }

    fn complete_queued_hand_off<'a>(
        &'a self,
        hand_off: &'a da::QueuedHandOffV1,
        idempotency_key: &'a str,
        agent_id: &'a da::AgentIdV1,
        since_launch: Duration,
    ) -> QueueFuture<'a, Result<(), Self::Error>> {
        Box::pin(async move {
            let reporters: BTreeSet<_> = hand_off.reporters.iter().cloned().collect();
            crate::agent_compaction::hand_off::complete_for_recipient(
                self.state,
                &hand_off.caller_agent_id,
                idempotency_key,
                agent_id,
                &hand_off.summary,
                reporters,
                crate::agent_manager::HandOffWorkers::Queued {
                    workers: &hand_off.workers,
                    since_launch,
                },
            )
            .await
            .map(|_| ())
        })
    }

    fn launch_scheduled_occurrence<'a>(
        &'a self,
        idempotency_key: &'a str,
    ) -> QueueFuture<'a, Result<da::QueuedStartOutcome, (String, Option<Value>)>> {
        Box::pin(async move {
            crate::schedule_runtime::launch_queued_occurrence(self.state, idempotency_key).await
        })
    }

    fn cancel_scheduled_occurrence<'a>(
        &'a self,
        idempotency_key: &'a str,
        observed_at_ms: i64,
    ) -> QueueFuture<'a, ()> {
        Box::pin(async move {
            crate::schedule_runtime::cancel_queued_occurrence(
                self.state,
                idempotency_key,
                observed_at_ms,
            )
            .await;
        })
    }
}

#[cfg(test)]
mod tests;
