use std::collections::BTreeSet;
use std::sync::Arc;

use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentInteractionProfileV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStateV1, AgentSpawnJournalStore, AgentSpawnPromptDigestV1, AgentSpawnStageV1,
    AgentStartCauseV1, OperationIdV1, ProviderLaunchPermissionOverrideV1, QueuedStartOutcome,
    SCHEDULE_SCHEMA_VERSION_V1, ScheduleDeleteRequestV1, ScheduleIdV1, ScheduleLaunchStateV1,
    ScheduleOccurrenceRecordV2, SchedulePutRequestV1, ScheduleRecordV1, ScheduleRunTemplateV1,
    ScheduleTargetV1, ScheduleTriggerV1, ScheduleWorkspacePolicyV1,
};
use dure_provider_adapter::{MODEL_SELECTION_UNSUPPORTED, native_provider_accepts_model};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::{Duration, MissedTickBehavior};

use crate::folder_questions::{self, FolderHold, Standing, UntrustedFolder};
use crate::{
    BackendDispatchError, BackendRequestAuthority, ServiceState, agent_spawn_apply,
    apply_agent_spawn_in, now_ms, preview_agent_spawn, projects_catalog,
};

const MAX_SCHEDULE_ITEMS: usize = 128;
const MAX_OCCURRENCE_ITEMS: usize = 256;
const SCHEDULE_TICK_INTERVAL: Duration = Duration::from_secs(30);
mod agent_prompt;
pub(crate) mod cleanup;
pub(crate) mod conversation;
mod expression;
pub(crate) mod lifecycle;
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod model_tests;
pub(crate) mod observation;
mod progress;
mod target;
pub(crate) use expression::{expression_is_due, validate_expression};
pub(crate) use progress::Review;
pub(crate) use target::ScheduleForm;
use target::readable;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SchedulePutBody {
    schema_version: u16,
    schedule_id: ScheduleIdV1,
    expected_revision: u64,
    idempotency_key: String,
    name: String,
    enabled: bool,
    #[serde(default)]
    paused_by_removal: bool,
    expression: String,
    timezone: String,
    #[serde(flatten)]
    target: target::IncomingTarget,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScheduleListBody {
    schema_version: u16,
    max_items: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScheduleShowBody {
    schema_version: u16,
    schedule_id: ScheduleIdV1,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScheduleDeleteBody {
    schema_version: u16,
    schedule_id: ScheduleIdV1,
    expected_revision: u64,
    idempotency_key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScheduleOccurrencesBody {
    schema_version: u16,
    #[serde(default)]
    schedule_id: Option<ScheduleIdV1>,
    max_items: usize,
    #[serde(default)]
    include_runtime: bool,
}

pub(crate) async fn invoke(
    state: &ServiceState,
    form: ScheduleForm,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    fn parse<T: serde::de::DeserializeOwned>(body: &Value) -> Result<T, BackendDispatchError> {
        serde_json::from_value(body.clone()).map_err(|_| "schedule_request_invalid".into())
    }
    match operation {
        "schedule.put" => put(state, form, parse(body)?).await,
        "schedule.list" => list(state, form, parse(body)?).await,
        "schedule.show" => show(state, form, parse(body)?).await,
        "schedule.delete" => delete(state, form, parse(body)?).await,
        "schedule.occurrences" => occurrences(state, form, parse(body)?).await,
        "schedule.run_once" => run_once(state, form, parse(body)?).await,
        "schedule.inspect" => inspect(state, form, parse(body)?).await,
        _ => Err("schedule_request_invalid".into()),
    }
}

pub(crate) async fn put(
    state: &ServiceState,
    form: ScheduleForm,
    body: SchedulePutBody,
) -> Result<Value, BackendDispatchError> {
    validate_expression(&body.expression, &body.timezone)?;
    if body.schema_version != SCHEDULE_SCHEMA_VERSION_V1 {
        return Err("schedule_request_invalid".into());
    }
    let target = body.target.resolve(state, form, body.enabled).await?;
    if body.expected_revision == 0
        && let ScheduleTargetV1::RunTemplate(template) = &target
    {
        crate::agent_spawn_preview::require_active_provider(template.provider_id.as_str())?;
    }
    if let Some(template) = target.run_template()
        && template.model.is_some()
        && !native_provider_accepts_model(&template.provider_id)
    {
        // Clients echo the saved model on edits. Keep it unless the edit turns the schedule on.
        let saved = state
            .store
            .schedule(&body.schedule_id)
            .await
            .map_err(schedule_store_error)?;
        if !saved.is_some_and(|schedule| {
            (!body.enabled || schedule.enabled)
                && schedule.target.run_template().is_some_and(|old| {
                    old.provider_id == template.provider_id && old.model == template.model
                })
        }) {
            return Err(BackendDispatchError::terminal(MODEL_SELECTION_UNSUPPORTED));
        }
    }
    let request = SchedulePutRequestV1 {
        schema_version: body.schema_version,
        schedule_id: body.schedule_id,
        expected_revision: body.expected_revision,
        idempotency_key: body.idempotency_key,
        name: body.name,
        enabled: body.enabled,
        paused_by_removal: body.paused_by_removal,
        expression: body.expression,
        timezone: body.timezone,
        target,
    };
    let observed_at_ms =
        now_ms().map_err(|_| BackendDispatchError::from("schedule_clock_unavailable"))?;
    let schedule = state
        .store
        .put_schedule(&request, observed_at_ms)
        .await
        .map_err(schedule_store_error)?;
    Ok(json!({ "schemaVersion": 1, "schedule": form.schedule(schedule) }))
}

pub(crate) async fn list(
    state: &ServiceState,
    form: ScheduleForm,
    body: ScheduleListBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != SCHEDULE_SCHEMA_VERSION_V1
        || !(1..=MAX_SCHEDULE_ITEMS).contains(&body.max_items)
    {
        return Err("schedule_request_invalid".into());
    }
    let (schedules, complete) = state
        .store
        .schedules(body.max_items)
        .await
        .map_err(schedule_store_error)?;
    let schedules: Vec<_> = schedules
        .into_iter()
        .filter(|s| form.reads(&s.target))
        .map(|s| form.schedule(s))
        .collect();
    Ok(json!({
        "schemaVersion": 1,
        "complete": complete,
        "schedules": schedules,
    }))
}

pub(crate) async fn show(
    state: &ServiceState,
    form: ScheduleForm,
    body: ScheduleShowBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != SCHEDULE_SCHEMA_VERSION_V1 {
        return Err("schedule_request_invalid".into());
    }
    let schedule = state
        .store
        .schedule(&body.schedule_id)
        .await
        .map_err(schedule_store_error)?
        .ok_or_else(|| BackendDispatchError::from("schedule_not_found"))?;
    Ok(json!({ "schemaVersion": 1, "schedule": form.read(schedule)? }))
}

pub(crate) async fn delete(
    state: &ServiceState,
    form: ScheduleForm,
    body: ScheduleDeleteBody,
) -> Result<Value, BackendDispatchError> {
    readable(state, form, &body.schedule_id).await?;
    let observed_at_ms =
        now_ms().map_err(|_| BackendDispatchError::from("schedule_clock_unavailable"))?;
    let schedule = state
        .store
        .delete_schedule(
            &ScheduleDeleteRequestV1 {
                schema_version: body.schema_version,
                schedule_id: body.schedule_id,
                expected_revision: body.expected_revision,
                idempotency_key: body.idempotency_key,
            },
            observed_at_ms,
        )
        .await
        .map_err(schedule_store_error)?;
    Ok(json!({ "schemaVersion": 1, "schedule": form.schedule(schedule) }))
}

pub(crate) async fn occurrences(
    state: &ServiceState,
    form: ScheduleForm,
    body: ScheduleOccurrencesBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != SCHEDULE_SCHEMA_VERSION_V1
        || !(1..=MAX_OCCURRENCE_ITEMS).contains(&body.max_items)
    {
        return Err("schedule_request_invalid".into());
    }
    let mut occurrences = state
        .store
        .schedule_occurrences(body.schedule_id.as_ref(), body.max_items)
        .await
        .map_err(schedule_store_error)?;
    occurrences.retain(|occurrence| form.reads_occurrence(occurrence));
    let values = form
        .occurrences(state, &occurrences, body.include_runtime)
        .await;
    Ok(json!({ "schemaVersion": 1, "occurrences": values }))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScheduleRunOnceBody {
    schema_version: u16,
    schedule_id: ScheduleIdV1,
    expected_revision: u64,
    idempotency_key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScheduleInspectBody {
    schema_version: u16,
    idempotency_key: String,
    #[serde(default)]
    include_runtime: bool,
}

pub(crate) async fn run_once(
    state: &ServiceState,
    form: ScheduleForm,
    body: ScheduleRunOnceBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != 1 {
        return Err("schedule_request_invalid".into());
    }
    readable(state, form, &body.schedule_id).await?;
    let observed_at_ms =
        now_ms().map_err(|_| BackendDispatchError::from("schedule_clock_unavailable"))?;
    let occurrence = state
        .store
        .run_schedule_once(
            &body.schedule_id,
            body.expected_revision,
            &body.idempotency_key,
            observed_at_ms,
        )
        .await
        .map_err(schedule_store_error)?;
    let occurrence = skip_if_asked(state, occurrence, observed_at_ms).await?;
    Ok(json!({ "schemaVersion": 1, "occurrence": occurrence }))
}

pub(crate) async fn inspect(
    state: &ServiceState,
    form: ScheduleForm,
    body: ScheduleInspectBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != 1
        || body.idempotency_key.is_empty()
        || body.idempotency_key.len() > 160
    {
        return Err("schedule_request_invalid".into());
    }
    let (occurrence, result_markdown) = state
        .store
        .schedule_occurrence(&body.idempotency_key)
        .await
        .map_err(schedule_store_error)?
        .ok_or_else(|| BackendDispatchError::from("schedule_occurrence_not_found"))?;
    form.occurrence(&occurrence)?;
    let values = form
        .occurrences(state, &[occurrence], body.include_runtime)
        .await;
    Ok(json!({ "schemaVersion": 1, "occurrence": values[0], "resultMarkdown": result_markdown }))
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(SCHEDULE_TICK_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        let observed_at_ms = match now_ms() {
            Ok(value) => value,
            Err(_) => continue,
        };
        let _ = tick(&state, observed_at_ms).await;
    }
}

pub(crate) async fn tick(
    state: &ServiceState,
    observed_at_ms: i64,
) -> Result<(), BackendDispatchError> {
    let pending = state
        .store
        .pending_schedule_occurrences(MAX_OCCURRENCE_ITEMS)
        .await
        .map_err(schedule_store_error)?;
    let mut waiting = Vec::new();
    let mut seen_keys = BTreeSet::new();
    for (occurrence, target) in pending {
        if occurrence.operation_id.is_none() && asked_already(&waiting, &occurrence, &target) {
            let _ = skip(state, &occurrence, &target, observed_at_ms).await;
            continue;
        }
        let run = Waiting {
            key: occurrence.idempotency_key.clone(),
            schedule: occurrence.schedule_id.clone(),
            target: target.clone(),
        };
        match execute_occurrence(state, occurrence, target, observed_at_ms).await {
            Execution::Waits => {
                seen_keys.insert(run.key.clone());
                waiting.push(run);
            }
            Execution::QueuedForMemory => {
                seen_keys.insert(run.key);
            }
            Execution::Finished => {}
        }
    }

    // Keep the minute that fired this tick, even across the shared review deadline.
    let minute_ms = observed_at_ms - observed_at_ms.rem_euclid(60_000);
    let schedules = state
        .store
        .enabled_schedules()
        .await
        .map_err(schedule_store_error)?;
    let pauses = progress::review(state, &schedules, observed_at_ms).await;
    for schedule in schedules {
        if let Some(&reason) = pauses.get(&schedule.schedule_id) {
            let why = format!(
                "schedule-blocked:{:x}",
                Sha256::digest(schedule.schedule_id.as_str())
            );
            let pause = dure_app::ScheduleAutoPauseV1 {
                reason,
                at_ms: observed_at_ms,
            };
            if let Err(code) = turn_off(state, schedule, &why, Some(pause)).await {
                tracing::warn!(%code, "Could not pause a schedule");
            }
            continue;
        }
        if !is_due(&schedule, minute_ms).unwrap_or_else(|e| {
            tracing::warn!(code = %e.code, "Skipping an invalid schedule");
            false
        }) {
            continue;
        }
        let idempotency_key = occurrence_idempotency_key(&schedule.schedule_id, minute_ms);
        let Some((occurrence, target)) = state
            .store
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                schedule.revision,
                minute_ms,
                &idempotency_key,
                observed_at_ms,
            )
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "Skipping a schedule whose occurrence could not be claimed");
                None
            })
        else {
            continue;
        };
        // This minute's own occurrence is claimed again while it is pending:
        // one that waits was asked for above, and is not merged into itself.
        if seen_keys.contains(&occurrence.idempotency_key) {
            continue;
        }
        if asked_already(&waiting, &occurrence, &target) {
            let _ = skip(state, &occurrence, &target, observed_at_ms).await;
        } else {
            execute_occurrence(state, occurrence, target, observed_at_ms).await;
        }
    }
    Ok(())
}

/// Why a run never started: an earlier one of its schedule waited for the
/// person's answer about its folder, and this one would only ask the same.
pub(crate) const SKIPPED: &str = "schedule_skipped_folder_question";
/// A scheduled occurrence waited in `agent_start_queue` for free memory and
/// was taken out of line by a person before starting.
pub(crate) const REMOVED_FROM_QUEUE: &str = "schedule_removed_from_queue";

/// Whether two occurrences wait for the same thing: the person's answer
/// about one folder, or one agent's turn. A schedule edited meanwhile may
/// start or send elsewhere.
fn asks_the_same(one: &ScheduleTargetV1, other: &ScheduleTargetV1) -> bool {
    match (one, other) {
        (ScheduleTargetV1::RunTemplate(one), ScheduleTargetV1::RunTemplate(other)) => {
            one.project_id == other.project_id
                && one.provider_id == other.provider_id
                && one.execution_profile == other.execution_profile
                && one.worktree == other.worktree
        }
        (ScheduleTargetV1::AgentPrompt(one), ScheduleTargetV1::AgentPrompt(other)) => {
            one.agent_id == other.agent_id
        }
        _ => false,
    }
}

/// An occurrence this tick left pending, and what it waits for.
struct Waiting {
    key: String,
    schedule: ScheduleIdV1,
    target: ScheduleTargetV1,
}

fn asked_already(
    waiting: &[Waiting],
    run: &ScheduleOccurrenceRecordV2,
    target: &ScheduleTargetV1,
) -> bool {
    waiting.iter().any(|earlier| {
        earlier.schedule == run.schedule_id && asks_the_same(&earlier.target, target)
    })
}

/// Records an occurrence as skipped, so that none is left for later: a start
/// that would only ask the same ([`SKIPPED`]), or a prompt an earlier one
/// stands for ([`agent_prompt::MERGED`]). One that can't be recorded now is
/// skipped by the next tick.
async fn skip(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
    target: &ScheduleTargetV1,
    observed_at_ms: i64,
) -> Result<ScheduleOccurrenceRecordV2, dure_app::DomainStoreErrorV1> {
    let why = match target {
        ScheduleTargetV1::RunTemplate(_) => SKIPPED,
        ScheduleTargetV1::AgentPrompt(_) => agent_prompt::MERGED,
    };
    let key = &occurrence.idempotency_key;
    let at_ms = now_ms().unwrap_or(observed_at_ms);
    let store = &state.store;
    let skipped = store.finish_schedule_launch(key, None, Some(why), at_ms);
    skipped.await
}

/// A run asked for by hand, skipped at once where an earlier one waits: the
/// answer may come before the next tick.
async fn skip_if_asked(
    state: &ServiceState,
    asked_for: ScheduleOccurrenceRecordV2,
    observed_at_ms: i64,
) -> Result<ScheduleOccurrenceRecordV2, BackendDispatchError> {
    let pending = state
        .store
        .pending_schedule_occurrences(MAX_OCCURRENCE_ITEMS)
        .await
        .map_err(schedule_store_error)?;
    let key = &asked_for.idempotency_key;
    let unbound = pending
        .iter()
        .find(|(run, _)| run.idempotency_key == *key && run.operation_id.is_none());
    let Some((_, target)) = unbound else {
        return Ok(asked_for);
    };
    for (run, asked) in &pending {
        let operation = run.operation_id.clone().map(OperationIdV1::new);
        let Some(Ok(operation)) = operation else {
            continue;
        };
        if run.schedule_id == asked_for.schedule_id
            && asks_the_same(asked, target)
            && folder_questions::standing(state, &operation)
                .await
                .is_ok_and(|(standing, _)| standing != Standing::Settled)
        {
            let skipped = skip(state, &asked_for, target, observed_at_ms).await;
            return skipped.map_err(schedule_store_error);
        }
    }
    Ok(asked_for)
}

/// The run that made this start, while it isn't recorded as started or ended.
async fn pending_run(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<(ScheduleOccurrenceRecordV2, ScheduleTargetV1)>, String> {
    let pending = state
        .store
        .pending_schedule_occurrences(MAX_OCCURRENCE_ITEMS)
        .await
        .map_err(|_| "schedule_store_unavailable".to_string())?;
    Ok(pending
        .into_iter()
        .find(|(run, _)| run.operation_id.as_deref() == Some(operation_id.as_str())))
}

/// The schedule this start's question would come from again, which Don't trust
/// therefore pauses.
pub(crate) async fn asking_schedule(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<ScheduleRecordV1>, String> {
    let Some((run, target)) = pending_run(state, operation_id).await? else {
        return Ok(None);
    };
    let schedule = state.store.schedule(&run.schedule_id).await;
    let schedule = schedule.map_err(|_| "schedule_store_unavailable".to_string())?;
    Ok(schedule.filter(|schedule| asks_the_same(&schedule.target, &target)))
}

/// Records the end of a run at once whose start the person ended. The next tick
/// does where this can't.
pub(crate) async fn record_ended(state: &ServiceState, operation_id: &OperationIdV1) {
    if let (Ok(Some((run, target))), Ok(at_ms)) = (pending_run(state, operation_id).await, now_ms())
    {
        execute_occurrence(state, run, target, at_ms).await;
    }
}

/// Pauses the schedule of a start that ended as the person didn't trust its
/// folder, as they can themselves: it would ask the same each time it is due.
async fn pause(state: &ServiceState, operation_id: &OperationIdV1) -> Result<(), String> {
    let why = format!("folder-not-trusted:{}", operation_id.as_str());
    match asking_schedule(state, operation_id).await? {
        Some(schedule) => turn_off(state, schedule, &why, None).await,
        None => Ok(()),
    }
}

/// Turns a schedule off, as the person can themselves, where each of its
/// occurrences would end the same way. `why` names the request, so one made
/// again changes nothing.
async fn turn_off(
    state: &ServiceState,
    schedule: ScheduleRecordV1,
    why: &str,
    pause: Option<dure_app::ScheduleAutoPauseV1>,
) -> Result<(), String> {
    if !schedule.enabled {
        return Ok(());
    }
    let request = SchedulePutRequestV1 {
        schema_version: SCHEDULE_SCHEMA_VERSION_V1,
        schedule_id: schedule.schedule_id,
        expected_revision: schedule.revision,
        idempotency_key: format!("{why}:{}", schedule.revision),
        name: schedule.name,
        enabled: false,
        paused_by_removal: false,
        expression: schedule.expression,
        timezone: schedule.timezone,
        target: schedule.target,
    };
    let paused = if let Some(pause) = pause {
        state.store.pause_schedule(&request, pause).await
    } else {
        let at_ms = now_ms().map_err(|_| "schedule_clock_unavailable".to_string())?;
        state.store.put_schedule(&request, at_ms).await
    };
    paused
        .map(drop)
        .map_err(|_| "schedule_store_unavailable".to_string())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Execution {
    Finished,
    /// It stays pending, and a later tick finishes it: the person has yet to
    /// answer whether to trust its folder, or its agent can't take the
    /// prompt yet.
    Waits,
    /// It waits in `agent_start_queue` while this computer is short on memory.
    QueuedForMemory,
}

/// What one occurrence does: it starts its agent, or sends its prompt to the
/// agent that exists.
pub(super) async fn execute_occurrence(
    state: &ServiceState,
    occurrence: ScheduleOccurrenceRecordV2,
    target: ScheduleTargetV1,
    observed_at_ms: i64,
) -> Execution {
    match target {
        ScheduleTargetV1::RunTemplate(template) => {
            start_agent(state, occurrence, template, observed_at_ms).await
        }
        ScheduleTargetV1::AgentPrompt(prompt) => {
            agent_prompt::send(state, occurrence, prompt, observed_at_ms).await
        }
    }
}

fn build_schedule_preview_body(
    occurrence: &ScheduleOccurrenceRecordV2,
    template: &ScheduleRunTemplateV1,
) -> Value {
    let agent_name = crate::agent_spawn_api::agent_name::made_up_agent_name(
        "scheduled",
        &occurrence.idempotency_key,
    );
    let permission_override = template
        .permission_mode
        .as_ref()
        .map(ProviderLaunchPermissionOverrideV1::from_concrete);
    let worktree = match &template.worktree {
        ScheduleWorkspacePolicyV1::ProjectRoot {} => json!({ "kind": "project_root" }),
        ScheduleWorkspacePolicyV1::Dedicated { base_commit_sha } => {
            let mut worktree = json!({ "kind": "dedicated", "branch": lifecycle::automation_branch(&occurrence.idempotency_key) });
            if let Some(sha) = base_commit_sha {
                worktree["baseCommitSha"] = json!(sha);
            }
            worktree
        }
    };
    json!({
        "schemaVersion": AGENT_SPAWN_SCHEMA_VERSION_V1,
        "idempotencyKey": occurrence.idempotency_key,
        "projectId": template.project_id,
        "providerId": template.provider_id,
        "model": template.model,
        "effort": template.effort,
        "agentName": agent_name,
        "worktree": worktree,
        "executionProfile": template.execution_profile,
        // A schedule created under the app's Terminal pane setting records
        // `native_cli` (#566). Without one, like a new agent under the app's
        // Chat default (#552), the occurrence starts on the provider's chat
        // runtime where this host has one and is planned as a terminal session
        // otherwise. A provider with neither is refused as before.
        "interactionPreference": template.interaction_preference,
        "permissionOverride": permission_override,
        "promptDigest": AgentSpawnPromptDigestV1::sha256(&template.prompt),
    })
}

async fn start_agent(
    state: &ServiceState,
    occurrence: ScheduleOccurrenceRecordV2,
    template: ScheduleRunTemplateV1,
    observed_at_ms: i64,
) -> Execution {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview_body = build_schedule_preview_body(&occurrence, &template);
    let cause = match occurrence.trigger {
        ScheduleTriggerV1::Scheduled { .. } => AgentStartCauseV1::Schedule,
        ScheduleTriggerV1::Manual => AgentStartCauseV1::Request,
    };
    // Once bound, its start's own record says where it stands, also after its
    // account or project is gone.
    let bound = occurrence.operation_id.clone().map(OperationIdV1::new);
    if bound.is_none() && cause == AgentStartCauseV1::Schedule {
        if let Ok(Some(receipt)) = state
            .store
            .agent_spawn_receipt_by_idempotency_key(&occurrence.idempotency_key)
            .await
        {
            let _ = state
                .store
                .bind_schedule_spawn(&occurrence.idempotency_key, receipt.operation_id.as_str())
                .await;
            let outcome = go_on_with_occurrence(
                state,
                authority,
                receipt.operation_id,
                template.prompt,
                cause,
            )
            .await;
            return settle_schedule_outcome(
                state,
                &occurrence.idempotency_key,
                outcome,
                observed_at_ms,
            )
            .await;
        }
        if let Ok(queue_id) =
            dure_app::queue_id_for_key(&authority.backend_id, &occurrence.idempotency_key)
            && state
                .store
                .queued_agent_start(&queue_id)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            return Execution::QueuedForMemory;
        }
        if crate::agent_start_queue::memory_is_short(state) {
            if let Err(err) = crate::agent_start_queue::enqueue_scheduled_occurrence(
                state,
                &authority,
                &occurrence,
                &template,
                &preview_body,
                observed_at_ms,
            )
            .await
            {
                tracing::warn!(code = %err.code, "Could not queue scheduled occurrence while memory is short");
            }
            return Execution::QueuedForMemory;
        }
    }
    let outcome = match bound {
        Some(Ok(operation_id)) => {
            go_on_with_occurrence(state, authority, operation_id, template.prompt, cause).await
        }
        _ => spawn_occurrence(state, authority, preview_body, template.prompt, cause).await,
    };
    settle_schedule_outcome(state, &occurrence.idempotency_key, outcome, observed_at_ms).await
}

async fn settle_schedule_outcome(
    state: &ServiceState,
    idempotency_key: &str,
    outcome: Result<Option<OperationIdV1>, (Option<OperationIdV1>, String)>,
    observed_at_ms: i64,
) -> Execution {
    let completed_at_ms = || now_ms().unwrap_or(observed_at_ms);
    let completion = match outcome {
        Ok(None) => return Execution::Waits,
        Ok(Some(operation_id)) => {
            state
                .store
                .finish_schedule_launch(
                    idempotency_key,
                    Some(operation_id.as_str()),
                    None,
                    completed_at_ms(),
                )
                .await
        }
        Err((operation_id, code)) => {
            let code = bounded_error_code(&code);
            // Before the run is over, so that it stays pending where the
            // schedule can't be paused now, and none starts in between. The
            // run's later time is how the apps tell why it is paused.
            if let Some(operation_id) = operation_id
                .as_ref()
                .filter(|_| code == folder_questions::DECLINED)
                && pause(state, operation_id).await.is_err()
            {
                return Execution::Waits;
            }
            state
                .store
                .finish_schedule_launch(
                    idempotency_key,
                    operation_id.as_ref().map(OperationIdV1::as_str),
                    Some(&code),
                    completed_at_ms(),
                )
                .await
        }
    };
    let _ = completion;
    Execution::Finished
}

/// Launches a scheduled `RunTemplate` occurrence that waited in
/// `agent_start_queue` once memory clears or a person selects Start now.
pub(crate) async fn launch_queued_occurrence(
    state: &ServiceState,
    idempotency_key: &str,
) -> Result<QueuedStartOutcome, (String, Option<Value>)> {
    let observed_at_ms = now_ms().unwrap_or(0);
    let pending = state
        .store
        .pending_schedule_occurrences(MAX_OCCURRENCE_ITEMS)
        .await
        .map_err(|_| ("schedule_store_unavailable".to_string(), None))?;
    if let Some((occurrence, ScheduleTargetV1::RunTemplate(template))) = pending
        .into_iter()
        .find(|(occ, _)| occ.idempotency_key == idempotency_key)
    {
        let authority = BackendRequestAuthority {
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
        };
        let preview_body = build_schedule_preview_body(&occurrence, &template);
        let cause = match occurrence.trigger {
            ScheduleTriggerV1::Scheduled { .. } => AgentStartCauseV1::Schedule,
            ScheduleTriggerV1::Manual => AgentStartCauseV1::Request,
        };
        let bound = occurrence.operation_id.clone().map(OperationIdV1::new);
        let outcome = match bound {
            Some(Ok(operation_id)) => {
                go_on_with_occurrence(state, authority, operation_id, template.prompt, cause).await
            }
            _ => spawn_occurrence(state, authority, preview_body, template.prompt, cause).await,
        };
        match outcome {
            Ok(Some(operation_id)) => {
                let _ = settle_schedule_outcome(
                    state,
                    idempotency_key,
                    Ok(Some(operation_id.clone())),
                    observed_at_ms,
                )
                .await;
                let receipt = state
                    .store
                    .agent_spawn_receipt(&operation_id)
                    .await
                    .ok()
                    .flatten()
                    .ok_or_else(|| ("schedule_run_receipt_invalid".to_string(), None))?;
                let is_terminal = receipt.plan.launch.interaction_profile()
                    == AgentInteractionProfileV1::NativeCli;
                return Ok(QueuedStartOutcome::Launched {
                    payload: json!({ "schemaVersion": 1, "receipt": receipt }),
                    agent_id: receipt.plan.agent_id,
                    is_terminal,
                });
            }
            Ok(None) => {
                let receipt = state
                    .store
                    .agent_spawn_receipt_by_idempotency_key(idempotency_key)
                    .await
                    .ok()
                    .flatten();
                let payload = match receipt {
                    Some(receipt) => json!({ "schemaVersion": 1, "receipt": receipt }),
                    None => json!({ "schemaVersion": 1 }),
                };
                return Ok(QueuedStartOutcome::ParkedFolderTrust { payload });
            }
            Err((operation_id, code)) => {
                let _ = settle_schedule_outcome(
                    state,
                    idempotency_key,
                    Err((operation_id, code.clone())),
                    observed_at_ms,
                )
                .await;
                return Ok(QueuedStartOutcome::StageFailed { code });
            }
        }
    }
    if let Ok(Some((occurrence, _))) = state.store.schedule_occurrence(idempotency_key).await
        && occurrence.launch_state == ScheduleLaunchStateV1::Started
        && let Some(op_id) = occurrence
            .operation_id
            .as_deref()
            .and_then(|id| OperationIdV1::new(id).ok())
        && let Ok(Some(receipt)) = state.store.agent_spawn_receipt(&op_id).await
    {
        return Ok(QueuedStartOutcome::AlreadyLaunched {
            agent_id: receipt.plan.agent_id,
            operation_id: receipt.operation_id,
        });
    }
    Err(("schedule_occurrence_not_found".to_string(), None))
}

/// Marks a pending scheduled occurrence as removed from the start queue so the
/// next schedule tick does not re-enqueue it.
pub(crate) async fn cancel_queued_occurrence(
    state: &ServiceState,
    idempotency_key: &str,
    observed_at_ms: i64,
) {
    let _ = state
        .store
        .finish_schedule_launch(
            idempotency_key,
            None,
            Some(REMOVED_FROM_QUEUE),
            observed_at_ms,
        )
        .await;
}

// Occurrences retain a bounded code only. Keep the provider that actually
// failed even if the schedule is later edited to use another one.
fn schedule_refusal(error: &BackendDispatchError) -> Option<String> {
    if !crate::agent_spawn_preview::service_ended(error) {
        return None;
    }
    Some(format!(
        "provider_service_ended.{}",
        error.details.as_ref()?["providerId"].as_str()?
    ))
}

/// The start of one occurrence. None while it waits for the person's answer
/// about its folder.
async fn spawn_occurrence(
    state: &ServiceState,
    authority: BackendRequestAuthority,
    preview_body: Value,
    prompt: String,
    cause: AgentStartCauseV1,
) -> Result<Option<OperationIdV1>, (Option<OperationIdV1>, String)> {
    let preview = preview_agent_spawn(state, &authority, &preview_body)
        .await
        .map_err(|error| {
            let reason = schedule_refusal(&error).unwrap_or_else(|| error.into_coded());
            (None, reason)
        })?;
    let receipt: AgentSpawnJournalReceiptV1 = serde_json::from_value(
        preview
            .get("receipt")
            .cloned()
            .ok_or_else(|| (None, "schedule_run_receipt_invalid".to_string()))?,
    )
    .map_err(|_| (None, "schedule_run_receipt_invalid".to_string()))?;
    let operation_id = receipt.operation_id.clone();
    state
        .store
        .bind_schedule_spawn(&receipt.plan.request.idempotency_key, operation_id.as_str())
        .await
        .map_err(|_| {
            (
                Some(operation_id.clone()),
                "schedule_spawn_binding_failed".into(),
            )
        })?;
    go_on_with_occurrence(state, authority, operation_id, prompt, cause).await
}

/// The same for one whose start is recorded.
async fn go_on_with_occurrence(
    state: &ServiceState,
    authority: BackendRequestAuthority,
    operation_id: OperationIdV1,
    prompt: String,
    cause: AgentStartCauseV1,
) -> Result<Option<OperationIdV1>, (Option<OperationIdV1>, String)> {
    let failed = |code: String| (Some(operation_id.clone()), code);
    let (question, receipt) = folder_questions::standing(state, &operation_id)
        .await
        .map_err(failed)?;
    if question == Standing::Undecided {
        return Ok(None);
    }
    let hold = state
        .folder_questions
        .hold(state, &receipt)
        .await
        .map_err(failed)?;
    // Its account is gone, or can't take an answer any more: the person ends it.
    if hold == FolderHold::Nowhere && question == Standing::BrokeOff {
        return Ok(None);
    }
    // An unattended launch must not sit at an unseen folder-trust dialog. Where
    // no app can ask the person, reuse the selected profile's existing
    // decisions; never write an approval.
    // A replay of an already launched occurrence retains its original evidence.
    if hold == FolderHold::Nowhere
        && receipt.plan.request.provider_id.as_str() == "claude"
        && receipt.terminal_code.is_none()
        && !receipt.completed.iter().any(|stage| {
            matches!(
                stage.evidence.stage(),
                AgentSpawnStageV1::RuntimeLaunch | AgentSpawnStageV1::StructuredLaunch
            )
        })
    {
        let catalog = projects_catalog(state).await.map_err(failed)?;
        let project = catalog
            .project(receipt.plan.request.project_id.as_str())
            .ok_or_else(|| failed("schedule_project_not_found".into()))?;
        state
            .credential_profiles
            .check_unattended_claude_workspace(
                &receipt.plan.request.execution_profile,
                project.root(),
            )
            .await
            .map_err(failed)?;
    }
    let applied = apply_agent_spawn_in(
        state,
        &authority,
        agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            operation_id: operation_id.clone(),
            plan_token: receipt.plan.plan_token,
            expected_last_sequence: receipt.last_sequence,
            prompt: Some(prompt),
        },
        UntrustedFolder::Decided(hold),
        cause,
        crate::start_attendance::Attendance::Recorded,
    )
    .await;
    let applied = match applied {
        Ok(applied) => applied,
        // The person's answer may have moved the start on meanwhile, and its
        // question stands until the start is over: the next tick reads it.
        Err(_) if question == Standing::BrokeOff => return Ok(None),
        Err(error) => return Err(failed(schedule_refusal(&error).unwrap_or(error.code))),
    };
    let receipt: AgentSpawnJournalReceiptV1 =
        serde_json::from_value(applied.get("receipt").cloned().ok_or_else(|| {
            (
                Some(operation_id.clone()),
                "schedule_run_receipt_invalid".to_string(),
            )
        })?)
        .map_err(|_| {
            (
                Some(operation_id.clone()),
                "schedule_run_receipt_invalid".to_string(),
            )
        })?;
    if folder_questions::waits(&receipt) {
        return Ok(None);
    }
    if receipt.state != AgentSpawnJournalStateV1::Succeeded {
        // A failed stage awaiting retry carries its own code, such as a
        // provider with no login on this host; that is what the user fixes.
        let code = receipt
            .failure_code()
            .unwrap_or("schedule_run_incomplete")
            .to_owned();
        return Err((Some(operation_id), code));
    }
    Ok(Some(operation_id))
}

fn bounded_error_code(value: &str) -> String {
    // Keep the reason a stored model failed in the occurrence's single error-code field.
    if crate::agent_spawn_api::provider_preflight_reason(value) == Some(MODEL_SELECTION_UNSUPPORTED)
    {
        return MODEL_SELECTION_UNSUPPORTED.into();
    }
    let candidate = value.split(':').next().unwrap_or_default();
    if !candidate.is_empty()
        && candidate.len() <= 160
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        candidate.into()
    } else {
        "schedule_run_failed".into()
    }
}

fn occurrence_idempotency_key(schedule_id: &ScheduleIdV1, scheduled_for_ms: i64) -> String {
    let digest = Sha256::digest(format!("{schedule_id}:{scheduled_for_ms}").as_bytes());
    format!("schedule-run-{digest:x}")
}

fn is_due(schedule: &ScheduleRecordV1, minute_ms: i64) -> Result<bool, BackendDispatchError> {
    expression_is_due(&schedule.expression, &schedule.timezone, minute_ms)
}

fn schedule_store_error(error: dure_app::DomainStoreErrorV1) -> BackendDispatchError {
    let code = match error {
        dure_app::DomainStoreErrorV1::InvalidRecord { .. } => "schedule_request_invalid",
        dure_app::DomainStoreErrorV1::NotFound { .. } => "schedule_not_found",
        dure_app::DomainStoreErrorV1::IdempotencyConflict { .. } => "schedule_idempotency_conflict",
        dure_app::DomainStoreErrorV1::IdentityConflict { reason, .. }
            if reason.starts_with("schedule_revision_conflict") =>
        {
            "schedule_revision_conflict"
        }
        dure_app::DomainStoreErrorV1::IdentityConflict { .. } => "schedule_identity_conflict",
        _ => "schedule_store_unavailable",
    };
    BackendDispatchError::from(code)
}
