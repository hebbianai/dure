use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use dure_app::{
    AccountRecoveryCauseV1, AgentClientMessageIdV1, AgentContinueTurnRequestV1,
    AgentExecutionProfileV1, AgentFailureObservationV1, AgentIdV1, AgentInteractionProfileV1,
    AgentNativeFailureObservationV1, AgentNativeRecoveryContinuationV1,
    AgentNativeRecoveryRecordV1, AgentNativeTurnFailureV1, AgentPassingFaultCauseV1,
    AgentRecoveryAttemptV1, AgentRecoveryHeldWaitV1, AgentRecoveryHoldV1, AgentRecoveryPinV1,
    AgentRecoveryRecordV1, AgentRecoverySetAsideV1, AgentRecoveryStopV1, AgentRecoveryStore,
    AgentRuntimeSelectionV1, AgentSignedOutSwitchV1, AgentStartTurnIntentV1,
    AgentTurnEffectReceiptV1, AgentTurnFailureCauseV1, AgentTurnFailureReasonV1, AgentTurnIdV1,
    DomainStoreErrorV1, DomainStoreFuture, ProviderAccountNameV1, ProviderAccountRoomV1,
    ProviderIdV1, ProviderRecoveryAccountIdentitiesV1, ProviderRecoveryAccountV1,
    ProviderRecoveryPolicyV1, WorkflowPromptDeliveryEvidenceV1,
};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::agent_runtime_transition::{ACTIVE_TRANSITION, SELECTION_COLUMNS, selection_from_row};
use crate::agent_timeline::{
    active_turn_for_session, binding_for_agent_on, latest_failure_on, pending_for_runtime,
    prepare_continuation_on, prepare_continuation_with_body_on, timeline_cursor_on,
};
use crate::checkpoint_bindings::{AUTHORITY_COLUMNS, AUTHORITY_TABLES, authority_from_row};
use crate::error::{corrupt_identifier, map_sqlx, serialization};
use crate::provider_credential_profiles::{RegisteredAccounts, RegisteredLogin};
use crate::provider_recovery_usage::{OpenAccounts, Run, UsableAccounts};

pub(crate) const CREATE_RECOVERIES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_recoveries (
    attempt_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    record_json TEXT NOT NULL
)
"#;
pub(crate) const RECOVERY_BY_AGENT: &str =
    "CREATE INDEX IF NOT EXISTS agent_recoveries_agent ON agent_recoveries(agent_id)";
/// A reported reset further out than the longest provider window is not one.
const MAX_RESET_AHEAD_MS: i64 = 8 * 24 * 60 * 60 * 1000;
/// Continuations of agents limited on one account spread out after the reset
/// instead of all landing on its first second.
const RESET_JITTER_MIN_MS: i64 = 60 * 1000;
const RESET_JITTER_SPAN_MS: i64 = 2 * 60 * 1000;
/// How long after a passing fault each try in a row goes on, before its
/// jitter: the fault after the last one is left to a person.
const FAULT_WAITS_MS: [i64; 5] = [15_000, 60_000, 5 * 60_000, 15 * 60_000, 30 * 60_000];
/// Agents that one fault stopped together spread out over some seconds.
const FAULT_JITTER_SPAN_MS: i64 = 10_000;
/// A turn that ran this long after a try was no failed try. Longer than
/// Claude Code itself waits for an answer before it gives up (14 minutes).
const FAULT_RUN_GAP_MS: i64 = 30 * 60_000;
/// Recovery turns are followed back this far to find an earlier wait.
const MAX_RECOVERY_CHAIN: usize = 16;

fn encode<T: serde::Serialize>(value: &T) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(value).map_err(|error| serialization("agent recovery", error))
}

fn decode(source: &str) -> Result<AgentRecoveryAttemptV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("agent recovery", error))
}

/// An attempt that still owns work: unstopped, and a conversation attempt
/// before its turn is admitted or a native attempt before its prompt is
/// delivered. Native rows always carry a continuation, so the conversation
/// half is exactly the predicate older backends use and never selects them.
pub(crate) const UNFINISHED: &str = "json_extract(record_json, '$.stopped') IS NULL \
    AND (json_extract(record_json, '$.continuation') IS NULL \
    OR (json_extract(record_json, '$.nativeFailure') IS NOT NULL \
    AND json_extract(record_json, '$.continuation.state') != 'delivered'))";

async fn read_on(
    connection: &mut SqliteConnection,
    attempt_id: &str,
) -> Result<Option<AgentRecoveryAttemptV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_recoveries WHERE attempt_id = ?1",
    )
    .bind(attempt_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_recovery", error))?
    .map(|source| decode(&source))
    .transpose()
}

async fn save_on(
    connection: &mut SqliteConnection,
    record: &AgentRecoveryAttemptV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "INSERT INTO agent_recoveries (attempt_id, agent_id, record_json) VALUES (?1, ?2, ?3) \
        ON CONFLICT(attempt_id) DO UPDATE SET record_json = excluded.record_json",
    )
    .bind(record.attempt_id())
    .bind(record.agent_id().as_str())
    .bind(encode(record)?)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("save_agent_recovery", error))?;
    Ok(())
}

/// The newest evidence of `kind` that its runtime recorded before the failure,
/// in the same turn.
async fn failure_evidence_on(
    connection: &mut SqliteConnection,
    source: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
    kind: &str,
) -> Result<Option<serde_json::Value>, DomainStoreErrorV1> {
    let value = sqlx::query_scalar::<_, Option<String>>(
        "SELECT json_extract(evidence.body_json, '$.value') FROM agent_timeline_rows AS failed \
        JOIN agent_timeline_rows AS evidence ON evidence.interaction_session_id = failed.interaction_session_id \
        AND evidence.timeline_epoch = failed.timeline_epoch AND evidence.sequence < failed.sequence \
        AND evidence.client_message_id = failed.client_message_id \
        WHERE failed.interaction_session_id = ?1 AND failed.item_id = ?2 \
        AND json_extract(evidence.body_json, '$.type') = 'provider_evidence' \
        AND json_extract(evidence.body_json, '$.kind') = ?3 \
        AND json_type(evidence.body_json, '$.value') = 'object' \
        ORDER BY evidence.sequence DESC LIMIT 1",
    )
    .bind(source.interaction_session_id.as_str())
    .bind(failure.item_id.as_str())
    .bind(kind)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_recovery_failure_evidence", error))?;
    value
        .flatten()
        .map(|value| serde_json::from_str(&value))
        .transpose()
        .map_err(|error| serialization("recovery failure evidence", error))
}

/// The reset the provider reported for the failed turn.
async fn reported_reset_on(
    connection: &mut SqliteConnection,
    source: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let kind = dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1;
    Ok(failure_evidence_on(connection, source, failure, kind)
        .await?
        .and_then(|value| value["resetsAtMs"].as_i64()))
}

/// Why the fault that ended the turn passes by itself, when it does (#4529).
async fn passing_cause_on(
    connection: &mut SqliteConnection,
    source: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
) -> Result<Option<AgentPassingFaultCauseV1>, DomainStoreErrorV1> {
    if failure.reason != AgentTurnFailureReasonV1::ProviderError {
        return Ok(None);
    }
    let kind = dure_app::AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1;
    Ok(failure_evidence_on(connection, source, failure, kind)
        .await?
        .and_then(|value| serde_json::from_value::<AgentTurnFailureCauseV1>(value).ok())
        .and_then(|cause| cause.passing()))
}

/// Until when the latest `failure` is no news: while recovery gets to take a
/// passing fault up, and then while its attempt, `recovery`, repairs it.
pub(crate) async fn held_until_on(
    connection: &mut SqliteConnection,
    source: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
    recovery: Option<&dure_app::AgentRecoveryObservationV1>,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    if failure.reason != AgentTurnFailureReasonV1::ProviderError {
        return Ok(None);
    }
    let Some(recovery) = recovery else {
        return Ok(passing_cause_on(connection, source, failure)
            .await?
            .map(|_| failure.created_at_ms + dure_app::PASSING_FAULT_DECIDED_WITHIN_MS));
    };
    let repairs = recovery.stopped.is_none()
        && !matches!(
            recovery.turn_state,
            Some(
                dure_app::AgentTurnEffectStateV1::Failed
                    | dure_app::AgentTurnEffectStateV1::Uncertain
            )
        );
    let due_ms = recovery.resume_at_ms.unwrap_or(recovery.created_at_ms);
    Ok(repairs.then_some(due_ms + dure_app::PASSING_FAULT_REPAIRED_WITHIN_MS))
}

/// How many tries in a row went on after a passing fault and were cut off
/// again, the last one by `failure`: each try is the turn that failed next.
async fn conversation_fault_tries_on(
    connection: &mut SqliteConnection,
    source: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
) -> Result<usize, DomainStoreErrorV1> {
    let mut tries = 0;
    let mut cut = failure.clone();
    while tries < FAULT_WAITS_MS.len() {
        let began_by = sqlx::query_scalar::<_, Option<String>>(
            "SELECT client_message_id FROM agent_timeline_rows \
            WHERE interaction_session_id = ?1 AND item_id = ?2",
        )
        .bind(source.interaction_session_id.as_str())
        .bind(cut.item_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_passing_fault_turn", error))?
        .flatten();
        let Some(attempt_id) = began_by else { break };
        let Some(attempt) = read_on(connection, &attempt_id).await? else {
            break;
        };
        if !attempt.repairs_passing_fault() {
            break;
        }
        let Some(record) = attempt.into_conversation() else {
            break;
        };
        // From when it was sent: a try can wait long for the provider.
        let ran_long = record.continuation.as_ref().is_none_or(|request| {
            cut.created_at_ms - request.intent.requested_at_ms > FAULT_RUN_GAP_MS
        });
        if ran_long {
            break;
        }
        tries += 1;
        cut = record.failure;
    }
    Ok(tries)
}

/// Whether a reported reset can be one: after the failure, within the
/// longest provider window.
fn credible_reset(reset_ms: i64, failed_at_ms: i64) -> bool {
    reset_ms > failed_at_ms && reset_ms - failed_at_ms <= MAX_RESET_AHEAD_MS
}

/// When a same-account continuation is due: a credible reset, plus a jitter
/// that the attempt's identity keeps stable. A reset already behind a late
/// backend is due at once.
fn resume_after(reset_ms: i64, failed_at_ms: i64, digest: &[u8]) -> Option<i64> {
    if !credible_reset(reset_ms, failed_at_ms) {
        return None;
    }
    Some(reset_ms + RESET_JITTER_MIN_MS + jitter(digest, RESET_JITTER_SPAN_MS))
}

/// When an Agent whose attempt failed at `failed_at_ms` goes on after
/// `reset_ms`, spread out as its wait for its own reset is.
#[must_use]
pub fn resume_after_reset(attempt_id: &str, reset_ms: i64, failed_at_ms: i64) -> Option<i64> {
    resume_after(
        reset_ms,
        failed_at_ms,
        &Sha256::digest(attempt_id.as_bytes()),
    )
}

fn jitter(digest: &[u8], span_ms: i64) -> i64 {
    i64::from(u16::from_be_bytes([digest[0], digest[1]])) * span_ms / i64::from(u16::MAX)
}

/// When the agent goes on after the fault at `cut_at_ms`, which cut off the
/// last of `tries` in a row. None after the last one.
fn next_try_at(tries: usize, cut_at_ms: i64, digest: &[u8]) -> Option<i64> {
    let wait_ms = FAULT_WAITS_MS.get(tries)?;
    Some(cut_at_ms + wait_ms + jitter(digest, FAULT_JITTER_SPAN_MS))
}

/// How many tries in a row went on in this terminal after a passing fault
/// and were cut off again, the last one by `failure`. A turn that completed,
/// by the Host's count or the conversation's records, or a try that ran for
/// long, ends the row.
async fn fault_tries_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    failure: &AgentNativeTurnFailureV1,
    last_turn_finished_at_ms: Option<i64>,
) -> Result<usize, DomainStoreErrorV1> {
    let newest_first = sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_recoveries WHERE agent_id = ?1 \
        AND json_extract(record_json, '$.nativeFailure.terminalEpoch') = ?2 \
        ORDER BY json_extract(record_json, '$.createdAtMs') DESC, rowid DESC LIMIT ?3",
    )
    .bind(agent_id.as_str())
    .bind(&failure.terminal_epoch)
    .bind(FAULT_WAITS_MS.len() as i64)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_passing_fault_tries", error))?;
    let mut tries = 0;
    let mut cut_at_ms = failure.observed_at_ms;
    for source in &newest_first {
        let attempt = decode(source)?;
        let repairs = attempt.repairs_passing_fault();
        let AgentRecoveryAttemptV1::Native(record) = attempt else {
            break;
        };
        let went_on = matches!(
            record.continuation,
            AgentNativeRecoveryContinuationV1::Delivered { .. }
        );
        if !repairs
            || !went_on
            || record.native_failure.turn_completed_count != failure.turn_completed_count
            || record.resume_at_ms.is_none_or(|at| {
                cut_at_ms - at > FAULT_RUN_GAP_MS
                    || last_turn_finished_at_ms.is_some_and(|finished| finished > at)
            })
        {
            break;
        }
        tries += 1;
        cut_at_ms = record.native_failure.observed_at_ms;
    }
    Ok(tries)
}

/// Whether a recovery already waited for a reset in this terminal and no
/// turn completed since: the continued turn, or one sent after it, failed
/// again. The Host's count or the conversation's records can say that one
/// did. An unknown count on either side counts as no turn completed. A wait
/// after a passing fault was for no reset.
async fn native_waited_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    native: &AgentNativeTurnFailureV1,
    last_turn_finished_at_ms: Option<i64>,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM agent_recoveries WHERE agent_id = ?1 \
        AND json_extract(record_json, '$.nativeFailure.terminalEpoch') = ?2 \
        AND json_type(record_json, '$.resumeAtMs') = 'integer' \
        AND json_extract(record_json, '$.nativeFailure.reason') != 'provider_error' \
        AND json_extract(record_json, '$.continuation.state') != 'not_started' \
        AND json_type(record_json, '$.target') IS NOT 'object' \
        AND (?3 IS NULL OR json_type(record_json, '$.nativeFailure.turnCompletedCount') IS NOT 'integer' \
        OR json_extract(record_json, '$.nativeFailure.turnCompletedCount') = ?3) \
        AND (?4 IS NULL OR json_extract(record_json, '$.resumeAtMs') >= ?4))",
    )
    .bind(agent_id.as_str())
    .bind(&native.terminal_epoch)
    .bind(
        native
            .turn_completed_count
            .and_then(|count| i64::try_from(count).ok()),
    )
    .bind(last_turn_finished_at_ms)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_native_recovery_wait", error))
}

/// Whether the failed turn was sent by a chain of recovery turns that
/// already waited for a reset. Each recovery turn is sent under its attempt id.
/// A wait after a passing fault was for no reset.
async fn chain_waited_on(
    connection: &mut SqliteConnection,
    source: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
) -> Result<bool, DomainStoreErrorV1> {
    let mut item_id = failure.item_id.clone();
    for _ in 0..MAX_RECOVERY_CHAIN {
        let Some(parent) = sqlx::query_scalar::<_, String>(
            "SELECT recoveries.record_json FROM agent_timeline_rows AS failed \
            JOIN agent_recoveries AS recoveries \
            ON recoveries.attempt_id IN (failed.turn_id, failed.client_message_id) \
            WHERE failed.interaction_session_id = ?1 AND failed.item_id = ?2 LIMIT 1",
        )
        .bind(source.interaction_session_id.as_str())
        .bind(item_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_recovery_chain", error))?
        else {
            return Ok(false);
        };
        // Only a conversation attempt sends a timeline turn.
        let Some(parent) = decode(&parent)?.into_conversation() else {
            return Ok(false);
        };
        if parent.resume_at_ms.is_some()
            && parent.target.is_none()
            && parent.failure.reason != AgentTurnFailureReasonV1::ProviderError
        {
            return Ok(true);
        }
        item_id = parent.failure.item_id;
    }
    Ok(true)
}

/// Whether a runtime transition journal exists for any target of this
/// attempt. From then on its source runtime may have stopped, so the same
/// account can no longer continue on it.
async fn applied_on(
    connection: &mut SqliteConnection,
    attempt: &AgentRecoveryAttemptV1,
) -> Result<bool, DomainStoreErrorV1> {
    for operation_id in attempt.runtime_operation_ids() {
        let operation_id = operation_id
            .map_err(|error| corrupt_identifier("recovery operation identity", error))?;
        // A move to another provider that kept its source stopped nothing.
        if crate::agent_runtime_transition::transition_on(connection, &operation_id)
            .await?
            .is_some_and(|transition| {
                !transition.intent.moves_provider()
                    || transition.state != dure_app::AgentRuntimeTransitionStateV1::SourceRetained
            })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The reset the failed turn's provider reported, or else `quota_reset`, the
/// one a usage reading gave a Chat's turn, unless an earlier wait in
/// the same terminal, or in the chain of recovery turns that sent it, already
/// ended in another limit. Only a limit resets: a signed-out login stays
/// signed out until a person signs it in.
async fn unwaited_reset_on(
    connection: &mut SqliteConnection,
    attempt: &AgentRecoveryAttemptV1,
    last_turn_finished_at_ms: Option<i64>,
    quota_reset: Option<i64>,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    if attempt.cause() != Some(dure_app::AccountRecoveryCauseV1::Limit) {
        return Ok(None);
    }
    match attempt {
        AgentRecoveryAttemptV1::Conversation(record) => {
            let reported = reported_reset_on(connection, &record.source, &record.failure).await?;
            match reported.or(quota_reset) {
                Some(reset)
                    if !chain_waited_on(connection, &record.source, &record.failure).await? =>
                {
                    Ok(Some(reset))
                }
                _ => Ok(None),
            }
        }
        AgentRecoveryAttemptV1::Native(record) => match record.native_failure.limit_resets_at_ms {
            Some(reset)
                if !native_waited_on(
                    connection,
                    &record.agent_id,
                    &record.native_failure,
                    last_turn_finished_at_ms,
                )
                .await? =>
            {
                Ok(Some(reset))
            }
            _ => Ok(None),
        },
    }
}

/// Settles an attempt left with no account to switch to, at its first
/// selection or once every target is set aside. While none of its targets
/// reached the runtime journal, the same account continues once after the
/// reset its provider reported, when the policy continues after a reset.
/// Otherwise the attempt stops: `Failed` with `failure_code` when a target
/// failed, else `Exhausted`.
async fn settle_without_target_on(
    connection: &mut SqliteConnection,
    attempt: &mut AgentRecoveryAttemptV1,
    policy: Option<&ProviderRecoveryPolicyV1>,
    failure_code: Option<&str>,
    last_turn_finished_at_ms: Option<i64>,
    quota_reset: Option<i64>,
) -> Result<(), DomainStoreErrorV1> {
    let waits = policy.is_some_and(|policy| {
        policy.permits(
            attempt.source_interaction_profile(),
            attempt.failure_created_at_ms(),
            None,
            true,
        )
    }) && !applied_on(connection, attempt).await?;
    let resume = if waits {
        let digest = Sha256::digest(attempt.attempt_id().as_bytes());
        unwaited_reset_on(connection, attempt, last_turn_finished_at_ms, quota_reset)
            .await?
            .and_then(|reset| resume_after(reset, attempt.failure_created_at_ms(), &digest))
            // A reset that a usage reading gave is in the attempt alone.
            .or(match attempt {
                AgentRecoveryAttemptV1::Conversation(record) => record.resume_at_ms,
                AgentRecoveryAttemptV1::Native(_) => None,
            })
    } else {
        None
    };
    let stop = resume.is_none().then(|| match failure_code {
        Some(code) => AgentRecoveryStopV1::Failed { code: code.into() },
        None => AgentRecoveryStopV1::Exhausted,
    });
    let (resume_at_ms, stopped) = match attempt {
        AgentRecoveryAttemptV1::Conversation(record) => {
            (&mut record.resume_at_ms, &mut record.stopped)
        }
        AgentRecoveryAttemptV1::Native(record) => (&mut record.resume_at_ms, &mut record.stopped),
    };
    *resume_at_ms = resume;
    *stopped = stop;
    Ok(())
}

/// The continuation loop must keep recovery ahead of goals for the whole
/// pass, even when verification finishes just after this decision.
pub enum RecoveryPreparation {
    CheckingHistory,
    Ready(Option<AgentRecoveryAttemptV1>),
}

async fn prepare_on(
    checks: &crate::agent_history_index::Checks,
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
    observed: Option<AgentFailureObservationV1<'_>>,
    policy_override: Option<(&ProviderRecoveryPolicyV1, &dure_app::EffectiveAccountSetV1)>,
) -> Result<RecoveryPreparation, DomainStoreErrorV1> {
    // Resume the saved intent even if runtime replacement is incomplete. The
    // runtime journal, rather than a new failure observation, owns that effect.
    if let Some(source) = sqlx::query_scalar::<_, String>(AssertSqlSafe(format!(
        "SELECT record_json FROM agent_recoveries WHERE agent_id = ?1 AND {UNFINISHED} LIMIT 1"
    )))
    .bind(agent_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_pending_agent_recovery", error))?
    {
        return Ok(RecoveryPreparation::Ready(Some(decode(&source)?)));
    }
    // A native terminal's failure is the Host's, not a timeline row: any
    // conversation attempt the Agent kept from an earlier Chat is history.
    let quota_reset = match observed {
        Some(AgentFailureObservationV1::Native(native)) => {
            return prepare_native_on(
                connection,
                agent_id,
                observed_at_ms,
                native,
                policy_override,
            )
            .await
            .map(RecoveryPreparation::Ready);
        }
        Some(AgentFailureObservationV1::QuotaReset(resets_at_ms)) => Some(resets_at_ms),
        None => None,
    };
    let Some(source) = binding_for_agent_on(connection, agent_id).await? else {
        return Ok(RecoveryPreparation::Ready(None));
    };
    if checks.contains(&source) {
        return Ok(RecoveryPreparation::CheckingHistory);
    }
    let attempt = prepare_conversation_on(
        connection,
        agent_id,
        source,
        observed_at_ms,
        quota_reset,
        policy_override,
    )
    .await?
    .map(|record| AgentRecoveryAttemptV1::Conversation(Box::new(record)));
    Ok(RecoveryPreparation::Ready(attempt))
}

/// Each provider's active policy, its registered accounts and those its pool
/// has open, read once for every Agent asked about. It speaks for the moment
/// and the transaction it was first read in: a caller that changes what it
/// says, such as by reporting a login's limit, starts another.
struct RecoveryPools {
    at_ms: i64,
    policies: HashMap<ProviderIdV1, Option<Arc<ProviderRecoveryPolicyV1>>>,
    registered: HashMap<ProviderIdV1, RegisteredAccounts>,
    open: HashMap<ProviderIdV1, OpenAccounts>,
}

impl RecoveryPools {
    fn at(at_ms: i64) -> Self {
        Self {
            at_ms,
            policies: HashMap::new(),
            registered: HashMap::new(),
            open: HashMap::new(),
        }
    }

    async fn policy_on(
        &mut self,
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
    ) -> Result<Option<Arc<ProviderRecoveryPolicyV1>>, DomainStoreErrorV1> {
        if let Some(policy) = self.policies.get(provider_id) {
            return Ok(policy.clone());
        }
        let policy = crate::provider_recovery::read_on(connection, provider_id)
            .await?
            .filter(|policy| {
                policy.active_at(self.at_ms)
                    || policy.goes_on_at(AgentInteractionProfileV1::NativeCli, self.at_ms)
            })
            .map(Arc::new);
        self.policies.insert(provider_id.clone(), policy.clone());
        Ok(policy)
    }

    async fn login_on(
        &mut self,
        connection: &mut SqliteConnection,
        selection: &AgentRuntimeSelectionV1,
    ) -> Result<RegisteredLogin, DomainStoreErrorV1> {
        Ok(self
            .registered_on(connection, &selection.provider_id)
            .await?
            .login(&selection.execution_profile))
    }

    async fn registered_on(
        &mut self,
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
    ) -> Result<&RegisteredAccounts, DomainStoreErrorV1> {
        Ok(match self.registered.entry(provider_id.clone()) {
            Entry::Occupied(read) => read.into_mut(),
            Entry::Vacant(unread) => {
                unread.insert(RegisteredAccounts::read_on(connection, provider_id).await?)
            }
        })
    }

    async fn open_accounts_on(
        &mut self,
        connection: &mut SqliteConnection,
        policy: &ProviderRecoveryPolicyV1,
    ) -> Result<&OpenAccounts, DomainStoreErrorV1> {
        Ok(match self.open.entry(policy.provider_id.clone()) {
            Entry::Occupied(read) => read.into_mut(),
            Entry::Vacant(unread) => unread.insert(
                crate::provider_recovery_usage::open_accounts_on(
                    connection,
                    &policy.accounts,
                    self.at_ms,
                )
                .await?,
            ),
        })
    }
}

/// Why recovery keeps the Agent, whose stored execution profile is `stored`,
/// on its account now, whatever accounts are free; see
/// `AgentRecoveryHoldV1::kept`. When `policy_override` is present (for a
/// project with a restricted account set), only a person's pin holds the
/// Agent as kept; the project set replaces the global recovery list.
async fn kept_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    stored: &dure_app::AgentExecutionProfileV1,
    policy_override: Option<&ProviderRecoveryPolicyV1>,
) -> Result<Option<AgentRecoveryHoldV1>, DomainStoreErrorV1> {
    let pin = crate::agent_recovery_pin::read_on(connection, agent_id).await?;
    if policy_override.is_some() {
        return Ok(pin
            .filter(|pin| pin.pinned)
            .map(|_| AgentRecoveryHoldV1::Pinned));
    }
    let policy = crate::provider_recovery::read_on(connection, provider_id).await?;
    let login = RegisteredLogin::read_on(connection, provider_id, stored).await?;
    Ok(AgentRecoveryHoldV1::kept(
        pin.as_ref(),
        policy.as_ref(),
        login.profile(),
    ))
}

/// The accounts an attempt may first move an Agent on `source` to, by usage
/// alone, and why the Agent stays on its account whatever is free, when it
/// does. A kept Agent, a policy that does not switch accounts, or a provider
/// recovery has no account pool for gets none.
async fn first_targets_on<'a>(
    connection: &mut SqliteConnection,
    pools: &'a mut RecoveryPools,
    policy: &ProviderRecoveryPolicyV1,
    source: &RegisteredLogin,
    pin: Option<&AgentRecoveryPinV1>,
    source_list: Option<&ProviderRecoveryPolicyV1>,
) -> Result<(UsableAccounts<'a>, Option<AgentRecoveryHoldV1>), DomainStoreErrorV1> {
    let kept = if source_list.is_none() {
        pin.filter(|pin| pin.pinned)
            .map(|_| AgentRecoveryHoldV1::Pinned)
    } else {
        AgentRecoveryHoldV1::kept(pin, source_list, source.profile())
    };
    let targets = if policy.enabled && kept.is_none() && pools_accounts(&policy.provider_id) {
        pools
            .open_accounts_on(connection, policy)
            .await?
            .usable_from(source, &[])
    } else {
        UsableAccounts::default()
    };
    Ok((targets, kept))
}

/// The account of another provider an Agent goes on with, once it stopped
/// at a limit and no account of its own provider is open (#2857): the best of
/// the first provider with one open. `None` where its person allowed none for
/// the view it has.
async fn go_on_target_on(
    connection: &mut SqliteConnection,
    policy: &ProviderRecoveryPolicyV1,
    attempt: &AgentRecoveryAttemptV1,
    source: &RegisteredLogin,
    (used_up, rooms): (
        &[dure_app::ProviderCredentialProfileV1],
        &[ProviderAccountRoomV1],
    ),
    observed_at_ms: i64,
    project_restricted: bool,
) -> Result<Option<ProviderRecoveryAccountV1>, DomainStoreErrorV1> {
    if !attempt.goes_on_elsewhere(policy, observed_at_ms) {
        return Ok(None);
    }
    let view = attempt.source_interaction_profile();
    let skipped = [attempt.unusable_targets(), used_up].concat();
    let groups: Vec<Vec<ProviderRecoveryAccountV1>> = if project_restricted {
        let mut by_provider: Vec<(ProviderIdV1, Vec<ProviderRecoveryAccountV1>)> = Vec::new();
        for account in policy.goes_on_with(view) {
            if let Some((_, list)) = by_provider
                .iter_mut()
                .find(|(provider, _)| *provider == account.profile.provider_id)
            {
                list.push(account.clone());
            } else {
                by_provider.push((account.profile.provider_id.clone(), vec![account.clone()]));
            }
        }
        by_provider.into_iter().map(|(_, list)| list).collect()
    } else {
        crate::provider_recovery::go_on_accounts_on(connection, policy, view).await?
    };
    for accounts in groups {
        let target =
            crate::provider_recovery_usage::open_accounts_on(connection, &accounts, observed_at_ms)
                .await?
                .usable_from(source, &skipped)
                .with_rooms(rooms)
                .best_on(
                    connection,
                    Some(Run::Agent(attempt.agent_id())),
                    observed_at_ms,
                )
                .await?;
        if target.is_some() {
            return Ok(target);
        }
    }
    Ok(None)
}

/// Whether recovery may pick another account of `provider_id` by itself. The
/// pool ranks accounts by one usage reading over the whole login, which a
/// provider that limits each group of its models (agy, #1925) doesn't have,
/// so it is never given a target: its recovery waits for the reset on the
/// same account, or stops. A person still switches its account.
fn pools_accounts(provider_id: &ProviderIdV1) -> bool {
    !dure_app::quota_group_providers_v1().any(|provider| provider == provider_id.as_str())
}

impl SqliteDomainStore {
    /// Whether a move would have a target after the host has observed the
    /// pool, without starting a recovery attempt. Ranking cannot change
    /// whether the set of targets is empty.
    pub async fn recovery_has_target(
        &self,
        policy: &ProviderRecoveryPolicyV1,
        source: &AgentExecutionProfileV1,
        mut excluded: AgentRecoverySetAsideV1,
        now: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        if !policy.enabled || !policy.active_at(now) || !pools_accounts(&policy.provider_id) {
            return Ok(false);
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("recovery_has_target", error))?;
        let login = RegisteredLogin::read_on(&mut connection, &policy.provider_id, source).await?;
        excluded.unusable.extend(excluded.other_organization);
        Ok(!crate::provider_recovery_usage::open_accounts_on(
            &mut connection,
            &policy.accounts,
            now,
        )
        .await?
        .usable_from(&login, &excluded.unusable)
        .is_empty())
    }
}

/// The provider's policy `policies` switches accounts, continues after a
/// reset or lets terminal Agents go on with another provider. Recovery reads
/// no Agent of any other provider.
const RECOVERS: &str = "(json_extract(policies.record_json, '$.enabled') = 1 \
    OR json_extract(policies.record_json, '$.continueAfterReset') = 1 \
    OR COALESCE(json_array_length(policies.record_json, '$.terminalsGoOnWith'), 0) > 0)";

/// What native recovery acts on for an Agent at `at_ms`: its native terminal
/// selection, its provider's active policy and the Host generation its
/// checkpoint names, while it is open and no runtime change owns it. The owner
/// prepares an attempt only within it, and the sign-out list promises a move
/// only within it.
struct NativeRecoveryScope {
    selection: AgentRuntimeSelectionV1,
    /// The login the selection names.
    login: RegisteredLogin,
    policy: Arc<ProviderRecoveryPolicyV1>,
    /// The person's choice for the Agent.
    pin: Option<AgentRecoveryPinV1>,
    terminal_epoch: String,
    /// Its checkpoint names a conversation, so there is something to move.
    has_conversation: bool,
}

/// The scope of `agent_id`, or of every Agent that has one, in one statement:
/// the sign-out list asks for hundreds at once.
async fn native_scopes_on(
    connection: &mut SqliteConnection,
    pools: &mut RecoveryPools,
    agent_id: Option<&AgentIdV1>,
) -> Result<Vec<NativeRecoveryScope>, DomainStoreErrorV1> {
    let one = agent_id.map_or("", |_| "AND selections.agent_id = ?1");
    let statement = AssertSqlSafe(format!(
        "SELECT {SELECTION_COLUMNS}, {AUTHORITY_COLUMNS}, pins.pinned, pins.pinned_at_ms \
         FROM {AUTHORITY_TABLES} \
         JOIN agent_runtime_selections AS selections ON selections.agent_id = sb.agent_id \
         LEFT JOIN agent_recovery_pins AS pins ON pins.agent_id = sb.agent_id \
         WHERE selections.interaction_profile = 'native_cli' {one} \
         AND selections.provider_id IN (SELECT policies.provider_id \
         FROM provider_recovery_policies AS policies WHERE {RECOVERS}) \
         AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}) \
         AND NOT EXISTS (SELECT 1 FROM agent_runtime_transitions AS transitions \
         WHERE transitions.agent_id = sb.agent_id AND transitions.{ACTIVE_TRANSITION})"
    ));
    let mut query = sqlx::query(statement);
    if let Some(agent_id) = agent_id {
        query = query.bind(agent_id.as_str());
    }
    let rows = query
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_native_recovery_scopes", error))?;
    let mut scopes = Vec::with_capacity(rows.len());
    for row in rows {
        let pin = row
            .get::<Option<bool>, _>("pinned")
            .map(|_| crate::agent_recovery_pin::choice(&row));
        let authority = authority_from_row(&row)?;
        let selection = selection_from_row(row)?;
        if let Some(policy) = pools.policy_on(connection, &selection.provider_id).await? {
            scopes.push(NativeRecoveryScope {
                login: pools.login_on(connection, &selection).await?,
                selection,
                policy,
                pin,
                terminal_epoch: authority.terminal_epoch,
                has_conversation: authority.binding.provider_conversation_id.is_some(),
            });
        }
    }
    Ok(scopes)
}

async fn prepare_native_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
    AgentNativeFailureObservationV1 {
        failure: native,
        last_turn_finished_at_ms,
        passes,
    }: AgentNativeFailureObservationV1<'_>,
    policy_override: Option<(&ProviderRecoveryPolicyV1, &dure_app::EffectiveAccountSetV1)>,
) -> Result<Option<AgentRecoveryAttemptV1>, DomainStoreErrorV1> {
    // The Host's failure episode survives account replacement and restarts,
    // so a repeated observation cannot create a second attempt.
    let identity = encode(&(
        "native",
        agent_id.as_str(),
        &native.terminal_epoch,
        &native.attention_id,
    ))?;
    let digest = Sha256::digest(identity.as_bytes());
    let attempt_id = format!("recovery-{digest:x}");
    if let Some(record) = read_on(connection, &attempt_id).await? {
        return Ok(Some(record));
    }
    let Some(cause) = native.reason.account_recovery_cause() else {
        if !passes {
            return Ok(None);
        }
        return prepare_passing_fault_on(
            connection,
            agent_id,
            observed_at_ms,
            native,
            last_turn_finished_at_ms,
            attempt_id,
            &digest,
        )
        .await;
    };
    let mut scope_pools = RecoveryPools::at(native.observed_at_ms);
    let Some(NativeRecoveryScope {
        selection,
        login,
        policy,
        pin,
        terminal_epoch,
        ..
    }) = native_scopes_on(connection, &mut scope_pools, Some(agent_id))
        .await?
        .pop()
    else {
        return Ok(None);
    };
    let replaces_list = policy_override.is_some_and(|(_, set)| set.is_restricted());
    let policy_override = policy_override.map(|(policy, _)| policy);
    let effective_policy = policy_override.unwrap_or(&policy);
    // With both switches off only a limit may move the Agent, to another
    // provider, and only one it stopped at since that was allowed.
    let goes_on = cause == AccountRecoveryCauseV1::Limit
        && native.go_on_window.is_some_and(|window| {
            observed_at_ms < window.limit_ends_at_ms
                && effective_policy
                    .goes_on_at(AgentInteractionProfileV1::NativeCli, window.stopped_at_ms)
        });
    if terminal_epoch != native.terminal_epoch
        || !(goes_on || effective_policy.active_at(native.observed_at_ms))
    {
        return Ok(None);
    }
    crate::provider_recovery_usage::report_on(
        connection,
        &selection.provider_id,
        &login,
        cause,
        native.observed_at_ms,
    )
    .await?;
    let mut pools = RecoveryPools::at(observed_at_ms);
    let (targets, kept) = first_targets_on(
        connection,
        &mut pools,
        effective_policy,
        &login,
        pin.as_ref(),
        (!replaces_list).then_some(&policy),
    )
    .await?;
    let target = targets
        .best_on(connection, Some(Run::Agent(agent_id)), observed_at_ms)
        .await?;
    let mut record = AgentRecoveryAttemptV1::Native(Box::new(AgentNativeRecoveryRecordV1 {
        schema_version: 1,
        attempt_id,
        agent_id: agent_id.clone(),
        provider_id: selection.provider_id,
        source_execution_profile: selection.execution_profile,
        source_selection_revision: selection.revision,
        native_failure: native.clone(),
        policy_revision: policy.revision,
        stopped: None,
        target,
        unusable_targets: Vec::new(),
        other_organization_targets: Vec::new(),
        pinned: kept == Some(AgentRecoveryHoldV1::Pinned),
        unlisted: kept == Some(AgentRecoveryHoldV1::Unlisted),
        resume_at_ms: None,
        kept_for_text: 0,
        continuation: AgentNativeRecoveryContinuationV1::NotStarted,
        created_at_ms: observed_at_ms,
    }));
    if record.target().is_none() && kept.is_none() {
        let target = go_on_target_on(
            connection,
            effective_policy,
            &record,
            &login,
            (&[], &[]),
            observed_at_ms,
            policy_override.is_some(),
        )
        .await?;
        *record.target_mut() = target;
    }
    if record.target().is_none() {
        settle_without_target_on(
            connection,
            &mut record,
            Some(effective_policy),
            None,
            last_turn_finished_at_ms,
            None,
        )
        .await?;
    }
    save_on(connection, &record).await?;
    Ok(Some(record))
}

/// The attempt that goes on in the same terminal after a passing fault, or,
/// after as many tries in a row as there are waits, one that has stopped, so
/// the episode is a person's.
async fn prepare_passing_fault_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
    native: &AgentNativeTurnFailureV1,
    last_turn_finished_at_ms: Option<i64>,
    attempt_id: String,
    digest: &[u8],
) -> Result<Option<AgentRecoveryAttemptV1>, DomainStoreErrorV1> {
    let Some(selection) =
        crate::agent_runtime_transition::selection_on(connection, agent_id).await?
    else {
        return Ok(None);
    };
    let runs_there = crate::checkpoint_bindings::authority_on(connection, agent_id)
        .await?
        .is_some_and(|authority| authority.terminal_epoch == native.terminal_epoch);
    if selection.interaction_profile != AgentInteractionProfileV1::NativeCli
        || !runs_there
        || !crate::agent_runtime_close::is_open_on(connection, agent_id).await?
        || crate::agent_runtime_transition::active_transition_on(connection, agent_id)
            .await?
            .is_some()
    {
        return Ok(None);
    }
    let tries = fault_tries_on(connection, agent_id, native, last_turn_finished_at_ms).await?;
    let resume_at_ms = next_try_at(tries, native.observed_at_ms, digest);
    let record = AgentRecoveryAttemptV1::Native(Box::new(AgentNativeRecoveryRecordV1 {
        schema_version: 1,
        attempt_id,
        agent_id: agent_id.clone(),
        provider_id: selection.provider_id,
        source_execution_profile: selection.execution_profile,
        source_selection_revision: selection.revision,
        native_failure: native.clone(),
        policy_revision: 0,
        target: None,
        unusable_targets: Vec::new(),
        other_organization_targets: Vec::new(),
        pinned: false,
        unlisted: false,
        stopped: resume_at_ms
            .is_none()
            .then_some(AgentRecoveryStopV1::Exhausted),
        resume_at_ms,
        kept_for_text: 0,
        continuation: AgentNativeRecoveryContinuationV1::NotStarted,
        created_at_ms: observed_at_ms,
    }));
    save_on(connection, &record).await?;
    Ok(Some(record))
}

/// What a recovery gives the agent again for `failure`, and whether that
/// continues a goal. Read when the attempt is prepared and again when its
/// turn is: the failure can name another message by then, or none
/// (`AgentTimelineFailureV1::is_still`).
async fn input_on(
    connection: &mut SqliteConnection,
    binding: &dure_app::AgentInteractionBindingV1,
    failure: &dure_app::AgentTimelineFailureV1,
    cause: Option<AccountRecoveryCauseV1>,
) -> Result<(String, bool), DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    let input = match (cause, &failure.user_input) {
        // No account and no reset repairs it: a fault that passes.
        (None, _) => dure_app::CONTINUE_AFTER_FAULT_V1.to_owned(),
        (Some(_), Some(input)) => input.clone(),
        // Goal continuations deliberately have no human-message row. Retain
        // their original admitted input from the same turn-effect journal.
        // An input the turn's provider refused is not it, as
        // `FAILED_INPUT_SQL` reads the failure's message, and neither is a
        // message its sender deleted since, which that read left out
        // (#5119): the newest admitted input that stands is.
        // A turn with no input of its own, such as one Claude ran on its own
        // to read what its background work returned, is told to continue
        // (#2790), and so is one whose every message was deleted.
        (Some(cause), None) => {
            let admitted = sqlx::query_as::<_, (String, String)>("SELECT json_extract(effects.intent_json, '$.input'), effects.client_message_id FROM agent_timeline_rows AS failed \
                JOIN agent_turn_effects AS effects ON effects.interaction_session_id = failed.interaction_session_id \
                AND (effects.client_message_id = failed.client_message_id OR effects.turn_id = failed.turn_id) \
                WHERE failed.interaction_session_id = ?1 AND failed.item_id = ?2 \
                AND (effects.client_message_id IS failed.client_message_id OR effects.state <> 'failed' \
                    OR json_extract(effects.provider_receipt_json, '$.errorCode') IS ?3) \
                ORDER BY effects.timeline_sequence DESC")
                .bind(session.as_str()).bind(failure.item_id.as_str())
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .fetch_all(&mut *connection).await.map_err(|error| map_sqlx("read_recovery_input", error))?;
            let mut stands = None;
            for (input, id) in admitted {
                let gone = crate::agent_deleted_messages::holds_deleted_on(
                    connection,
                    binding,
                    Some(&id),
                    &input,
                );
                if !gone.await? {
                    stands = Some(input);
                    break;
                }
            }
            stands.unwrap_or_else(|| dure_app::continue_stopped_turn(cause))
        }
    };
    let is_goal_continuation = failure.user_input.is_none() && sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM agent_timeline_rows AS failed \
        JOIN agent_timeline_rows AS original ON original.interaction_session_id = failed.interaction_session_id \
        AND (original.client_message_id = failed.client_message_id OR original.turn_id = failed.turn_id) \
        WHERE failed.interaction_session_id = ?1 AND failed.item_id = ?2 \
        AND json_extract(original.body_json, '$.type') = 'goal_continuation')")
        .bind(session.as_str()).bind(failure.item_id.as_str())
        .fetch_one(&mut *connection).await.map_err(|error| map_sqlx("read_recovery_input_origin", error))?;
    Ok((input, is_goal_continuation))
}

async fn prepare_conversation_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    source: dure_app::AgentInteractionBindingV1,
    observed_at_ms: i64,
    quota_reset: Option<i64>,
    policy_override: Option<(&ProviderRecoveryPolicyV1, &dure_app::EffectiveAccountSetV1)>,
) -> Result<Option<AgentRecoveryRecordV1>, DomainStoreErrorV1> {
    let Some(failure) = latest_failure_on(connection, &source).await? else {
        return Ok(None);
    };
    let cause = failure.reason.account_recovery_cause();
    if cause.is_none() && failure.reason != AgentTurnFailureReasonV1::ProviderError {
        return Ok(None);
    }
    // Canonical timeline identity survives account replacement. A repeated
    // notification or backend restart cannot create a second attempt.
    let identity = encode(&(
        &source.interaction_session_id,
        &source.timeline_epoch,
        &failure.item_id,
    ))?;
    let digest = Sha256::digest(identity.as_bytes());
    let attempt_id = format!("recovery-{digest:x}");
    if let Some(record) = read_on(connection, &attempt_id).await? {
        return Ok(record.into_conversation());
    }
    let replaces_list = policy_override.is_some_and(|(_, set)| set.is_restricted());
    let policy_override = policy_override.map(|(policy, _)| policy);
    // A fault that passes needs no account, so no policy decides on it.
    let policy = match cause {
        Some(_) => match policy_override {
            Some(override_policy)
                if override_policy.active_at(failure.created_at_ms)
                    || override_policy.goes_on_at(
                        AgentInteractionProfileV1::StructuredProtocol,
                        failure.created_at_ms,
                    ) =>
            {
                Some(override_policy.clone())
            }
            Some(_) => None,
            None => crate::provider_recovery::read_on(connection, &source.provider_id)
                .await?
                .filter(|policy| {
                    policy.active_at(failure.created_at_ms)
                        || policy.goes_on_at(
                            AgentInteractionProfileV1::StructuredProtocol,
                            failure.created_at_ms,
                        )
                }),
        },
        None => None,
    };
    let repairable = match cause {
        Some(_) => policy.is_some(),
        None => {
            observed_at_ms - failure.created_at_ms <= dure_app::PASSING_FAULT_TAKEN_WITHIN_MS
                && passing_cause_on(connection, &source, &failure)
                    .await?
                    .is_some()
        }
    };
    if !repairable
        || !source.history_complete
        || active_turn_for_session(connection, &source)
            .await?
            .is_some()
        || !pending_for_runtime(connection, &source.interaction_session_id, &source.runtime)
            .await?
            .is_empty()
        || !crate::agent_runtime_close::is_open_on(connection, agent_id).await?
        || crate::agent_runtime_transition::active_transition_on(connection, agent_id)
            .await?
            .is_some()
    {
        return Ok(None);
    }
    let Some(selection) =
        crate::agent_runtime_transition::selection_on(connection, agent_id).await?
    else {
        return Ok(None);
    };
    // A failure recorded before a change last selected the Agent's runtime
    // belongs to the runtime that change replaced. The change says itself
    // whether its target continues the turn (#2790); recovery would move or
    // resend it a second time, and count it against the new account.
    if selection.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
        || selection.provider_id != source.provider_id
        || selection.execution_profile != source.execution_profile
        || (selection.selected_by_operation_id.is_some()
            && failure.created_at_ms < selection.updated_at_ms)
    {
        return Ok(None);
    }
    let (input, is_goal_continuation) = input_on(connection, &source, &failure, cause).await?;
    let goal = crate::agent_goals::read_on(connection, agent_id).await?;
    if is_goal_continuation
        && goal
            .as_ref()
            .is_none_or(|goal| goal.status != dure_app::AgentGoalStatusV1::Active)
    {
        return Ok(None);
    }
    let mut record = AgentRecoveryRecordV1 {
        schema_version: 1,
        attempt_id,
        source,
        source_selection_revision: selection.revision,
        failure,
        input,
        is_goal_continuation,
        goal_revision: goal.map(|goal| goal.revision),
        policy_revision: policy.as_ref().map_or(0, |policy| policy.revision),
        stopped: None,
        target: None,
        unusable_targets: Vec::new(),
        other_organization_targets: Vec::new(),
        pinned: false,
        unlisted: false,
        resume_at_ms: None,
        continuation: None,
        created_at_ms: observed_at_ms,
    };
    let (Some(cause), Some(policy)) = (cause, policy) else {
        let tries =
            conversation_fault_tries_on(connection, &record.source, &record.failure).await?;
        record.resume_at_ms = next_try_at(tries, record.failure.created_at_ms, &digest);
        record.stopped = record
            .resume_at_ms
            .is_none()
            .then_some(AgentRecoveryStopV1::Exhausted);
        let record = AgentRecoveryAttemptV1::Conversation(Box::new(record));
        save_on(connection, &record).await?;
        return Ok(record.into_conversation());
    };
    let source = &record.source;
    let login =
        RegisteredLogin::read_on(connection, &source.provider_id, &source.execution_profile)
            .await?;
    crate::provider_recovery_usage::report_on(
        connection,
        &source.provider_id,
        &login,
        cause,
        record.failure.created_at_ms,
    )
    .await?;
    let pin = crate::agent_recovery_pin::read_on(connection, agent_id).await?;
    let mut pools = RecoveryPools::at(observed_at_ms);
    // A keep can exclude the current account as a destination. Whether
    // recovery may leave it still depends on the original recovery list.
    let original = if policy_override.is_some() && !replaces_list {
        crate::provider_recovery::read_on(connection, &policy.provider_id).await?
    } else {
        None
    };
    let (targets, kept) = first_targets_on(
        connection,
        &mut pools,
        &policy,
        &login,
        pin.as_ref(),
        (!replaces_list).then_some(original.as_ref().unwrap_or(&policy)),
    )
    .await?;
    record.target = targets
        .best_on(connection, Some(Run::Agent(agent_id)), observed_at_ms)
        .await?;
    record.pinned = kept == Some(AgentRecoveryHoldV1::Pinned);
    record.unlisted = kept == Some(AgentRecoveryHoldV1::Unlisted);
    let mut record = AgentRecoveryAttemptV1::Conversation(Box::new(record));
    if record.target().is_none() && kept.is_none() {
        let target = go_on_target_on(
            connection,
            &policy,
            &record,
            &login,
            (&[], &[]),
            observed_at_ms,
            policy_override.is_some(),
        )
        .await?;
        *record.target_mut() = target;
    }
    if record.target().is_none() {
        settle_without_target_on(
            connection,
            &mut record,
            Some(&policy),
            None,
            None,
            quota_reset,
        )
        .await?;
    }
    save_on(connection, &record).await?;
    Ok(record.into_conversation())
}

/// See `AgentRecoveryStore::agent_recovery_wait_unwritten`.
async fn wait_unwritten_on(
    connection: &mut SqliteConnection,
    record: &AgentRecoveryRecordV1,
) -> Result<bool, DomainStoreErrorV1> {
    if record.stopped.is_some()
        || record.continuation.is_some()
        || record.target.is_some()
        || record.resume_at_ms.is_none()
    {
        return Ok(false);
    }
    crate::agent_timeline::only_unwritten_turns_after_on(
        connection,
        &record.source,
        &record.failure.item_id,
    )
    .await
}

async fn prepare_turn_on(
    checks: &crate::agent_history_index::Checks,
    connection: &mut SqliteConnection,
    attempt_id: &str,
    observed_at_ms: i64,
    policy_override: Option<&ProviderRecoveryPolicyV1>,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    let Some(attempt) = read_on(connection, attempt_id).await? else {
        return Ok(None);
    };
    let operation_id = attempt.runtime_operation_id();
    let repairs_fault = attempt.repairs_passing_fault();
    let Some(mut record) = attempt.into_conversation() else {
        return Ok(None);
    };
    if let Some(request) = &record.continuation {
        return prepare_continuation_on(checks, connection, request).await;
    }
    // Not due yet is not superseded: the wait keeps its intent.
    if record.stopped.is_some()
        || (record.target.is_none() && record.resume_at_ms.is_some_and(|at| observed_at_ms < at))
    {
        return Ok(None);
    }
    let binding = binding_for_agent_on(connection, &record.source.agent_id).await?;
    // Keep the attempt pending until the timeline notification. Waiting here
    // would hold the provider admission lock ahead of a person's queued input.
    if binding
        .as_ref()
        .is_some_and(|current| checks.contains(current))
    {
        return Ok(None);
    }
    let mut selection =
        crate::agent_runtime_transition::selection_on(connection, &record.source.agent_id).await?;
    // A pick the Chat took from its next turn kept the runtime the wait holds
    // (#2718): a continuation after the reset goes on with it.
    if record.target.is_none()
        && let Some(current) = selection.take()
    {
        selection = Some(
            crate::agent_runtime_transition::selection_before_in_place_on(
                connection,
                current,
                record.source_selection_revision,
            )
            .await?,
        );
    }
    let policy = match policy_override {
        Some(override_policy) => Some(override_policy.clone()),
        None => crate::provider_recovery::read_on(connection, &record.source.provider_id).await?,
    };
    let goal = crate::agent_goals::read_on(connection, &record.source.agent_id).await?;
    let goal_revision = goal.as_ref().map(|goal| goal.revision);
    let operation_id =
        operation_id.map_err(|error| corrupt_identifier("recovery operation identity", error))?;
    // A switch sends on the runtime its own transition selected; a
    // continuation after a reset sends, once due, on the unchanged source.
    let runtime_ready = match (&record.target, record.resume_at_ms) {
        (Some(target), _) => {
            selection.as_ref().is_some_and(|selection| {
                selection.selected_by_operation_id.as_ref() == Some(&operation_id)
                    && Some(selection.revision) == record.source_selection_revision.checked_add(1)
                    && selection.execution_profile == target.execution_profile()
            }) && binding
                .as_ref()
                .is_some_and(|binding| binding.execution_profile == target.execution_profile())
        }
        (None, Some(_)) => {
            selection.as_ref().is_some_and(|selection| {
                selection.revision == record.source_selection_revision
                    && selection.execution_profile == record.source.execution_profile
            }) && binding
                .as_ref()
                .is_some_and(|binding| binding.execution_profile == record.source.execution_profile)
        }
        (None, None) => false,
    };
    let still_authorized = runtime_ready
        && (repairs_fault
            || policy.as_ref().is_some_and(|policy| {
                policy.permits(
                    AgentInteractionProfileV1::StructuredProtocol,
                    record.failure.created_at_ms,
                    record.target.as_ref(),
                    record.resume_at_ms.is_some(),
                )
            }))
        && binding.as_ref().is_some_and(|binding| {
            binding.interaction_session_id == record.source.interaction_session_id
                && binding.timeline_epoch == record.source.timeline_epoch
        })
        && goal_revision == record.goal_revision;
    let stands = match &binding {
        Some(binding) if still_authorized => {
            latest_failure_on(connection, binding)
                .await?
                .is_some_and(|failure| failure.is_still(&record.failure))
                || wait_unwritten_on(connection, &record).await?
        }
        _ => false,
    };
    // What the attempt gives again is read now, as its preparation read it:
    // a follow-up still on its way to the provider then is not the failed
    // turn's message once that provider refused it (#4399).
    let mut original_id = None;
    if stands && let Some(binding) = &binding {
        let cause = record.failure.reason.account_recovery_cause();
        (record.failure.user_input, original_id) =
            crate::agent_timeline::failed_input_of_on(connection, binding, &record.failure.item_id)
                .await?
                .map_or((None, None), |(text, id)| (Some(text), id));
        (record.input, record.is_goal_continuation) =
            input_on(connection, binding, &record.failure, cause).await?;
    }
    // A goal's turn goes on only while its goal does.
    let stands = stands
        && (!record.is_goal_continuation
            || goal
                .as_ref()
                .is_some_and(|goal| goal.status == dure_app::AgentGoalStatusV1::Active));
    if stands && let Some(binding) = binding {
        // A Chat retries the exact input. Keep Dure's explanation separate
        // in the same transaction, before the continuation takes its cursor.
        if let Some(target) = &record.target
            && Run::Agent(&binding.agent_id)
                .shares_on(connection, &target.profile)
                .await
        {
            let message = SqliteDomainStore::PARENT_ACCOUNT_NOTICE;
            let mut notice = dure_app::AgentNoticeV1::account_move(record.failure.reason);
            notice.summary = Some(message.into());
            crate::agent_timeline::append_item_on(
                connection,
                &binding,
                &dure_app::AgentTimelineItemDraftV1 {
                    item_id: crate::agent_timeline::stable_item_id("parent-account", &attempt_id)?,
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Notice {
                        notice,
                        markdown: message.into(),
                    },
                    created_at_ms: observed_at_ms,
                },
            )
            .await?;
        }
        let request = AgentContinueTurnRequestV1 {
            expected_cursor: timeline_cursor_on(connection, &binding).await?,
            intent: AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id,
                runtime: binding.runtime,
                turn_id: AgentTurnIdV1::new(attempt_id)
                    .map_err(|error| corrupt_identifier("recovery turn", error))?,
                client_message_id: AgentClientMessageIdV1::new(attempt_id)
                    .map_err(|error| corrupt_identifier("recovery input", error))?,
                input: record.input.clone(),
                requested_at_ms: observed_at_ms,
            },
        };
        let body = match &goal {
            Some(goal) if record.is_goal_continuation => {
                Some(dure_app::AgentTimelineItemBodyV1::GoalContinuation {
                    objective: goal.objective.clone(),
                    goal_revision: goal.revision,
                })
            }
            // Dure's own words, not the person's.
            _ if repairs_fault => Some(dure_app::AgentTimelineItemBodyV1::Notice {
                notice: dure_app::AgentNoticeV1::cut_turn(),
                markdown: record.input.clone(),
            }),
            _ => None,
        };
        if let Some(receipt) =
            prepare_continuation_with_body_on(checks, connection, &request, body).await?
        {
            // A recovery gets a new ID. Carry only the authority of the exact
            // message the failed turn took, never a generated continuation.
            if let Some(original) = original_id
                && record.failure.user_input.as_deref() == Some(request.intent.input.as_str())
            {
                crate::agent_person_inputs::carry_cloud_check(
                    connection,
                    &request.intent,
                    &original,
                )
                .await?;
            }
            record.continuation = Some(request);
            save_on(
                connection,
                &AgentRecoveryAttemptV1::Conversation(Box::new(record)),
            )
            .await?;
            return Ok(Some(receipt));
        }
    }
    record.stopped = Some(AgentRecoveryStopV1::Superseded);
    save_on(
        connection,
        &AgentRecoveryAttemptV1::Conversation(Box::new(record)),
    )
    .await?;
    Ok(None)
}

/// Parameters for reselecting a recovery attempt's target under an optional
/// per-project effective recovery policy.
pub struct AgentRecoveryReselectInputV1<'a> {
    pub attempt_id: &'a str,
    pub set_aside: &'a AgentRecoverySetAsideV1,
    pub rooms: &'a [ProviderAccountRoomV1],
    pub failure_code: Option<&'a str>,
    pub observed_at_ms: i64,
    pub last_turn_finished_at_ms: Option<i64>,
    pub policy_override: Option<(
        &'a ProviderRecoveryPolicyV1,
        &'a dure_app::EffectiveAccountSetV1,
    )>,
}

async fn reselect_on(
    connection: &mut SqliteConnection,
    input: AgentRecoveryReselectInputV1<'_>,
) -> Result<AgentRecoveryAttemptV1, DomainStoreErrorV1> {
    let AgentRecoveryReselectInputV1 {
        attempt_id,
        set_aside,
        rooms,
        failure_code,
        observed_at_ms,
        last_turn_finished_at_ms,
        policy_override,
    } = input;
    let mut attempt = read_on(connection, attempt_id)
        .await?
        .ok_or_else(|| not_found(attempt_id))?;
    let provider_id = attempt.provider_id().clone();
    let agent_id = attempt.agent_id().clone();
    let view = attempt.source_interaction_profile();
    let replaces_list = policy_override.is_some_and(|(_, set)| set.is_restricted());
    let policy_override = policy_override.map(|(policy, _)| policy);
    // An attempt that waits for its reset looks at other providers alone.
    let waits = attempt.recorded_resume_at_ms().is_some();
    let login =
        RegisteredLogin::read_on(connection, &provider_id, attempt.source_execution_profile())
            .await?;
    let policy = match policy_override {
        Some(override_policy) => Some(override_policy.clone()),
        None => crate::provider_recovery::read_on(connection, &provider_id).await?,
    };
    let kept_now = kept_on(
        connection,
        attempt.agent_id(),
        &provider_id,
        login.profile(),
        policy_override.filter(|_| replaces_list),
    )
    .await?;
    let (target, unusable_targets, other_organization_targets, pinned, unlisted, stopped, started) =
        match &mut attempt {
            AgentRecoveryAttemptV1::Conversation(record) => (
                &mut record.target,
                &mut record.unusable_targets,
                &mut record.other_organization_targets,
                &mut record.pinned,
                &mut record.unlisted,
                &mut record.stopped,
                record.continuation.is_some(),
            ),
            AgentRecoveryAttemptV1::Native(record) => (
                &mut record.target,
                &mut record.unusable_targets,
                &mut record.other_organization_targets,
                &mut record.pinned,
                &mut record.unlisted,
                &mut record.stopped,
                record.continuation != AgentNativeRecoveryContinuationV1::NotStarted,
            ),
        };
    if stopped.is_some() || started {
        return Ok(attempt);
    }
    // A pin set, or the Agent's account taken off the list, since the
    // attempt began keeps the Agent on its account too. An account put on the
    // list since then no longer does.
    *pinned |= kept_now == Some(AgentRecoveryHoldV1::Pinned);
    *unlisted = kept_now == Some(AgentRecoveryHoldV1::Unlisted);
    let stays = *pinned || *unlisted;
    for (incoming, kept) in [
        (&set_aside.unusable, &mut *unusable_targets),
        (
            &set_aside.other_organization,
            &mut *other_organization_targets,
        ),
    ] {
        for profile in incoming {
            profile.validate()?;
            // A target that failed counts even once its provider is no longer
            // allowed: the next account's operation is named by the count.
            let offered = profile.provider_id == provider_id
                || target
                    .as_ref()
                    .is_some_and(|target| target.profile == *profile)
                || policy.as_ref().is_some_and(|policy| {
                    policy
                        .goes_on_with(view)
                        .iter()
                        .any(|account| account.profile.provider_id == profile.provider_id)
                });
            if offered && !kept.contains(profile) {
                kept.push(profile.clone());
            }
        }
    }
    *target = match &policy {
        Some(policy) if !waits && !stays && policy.enabled && pools_accounts(&provider_id) => {
            let skipped = [
                unusable_targets.as_slice(),
                other_organization_targets.as_slice(),
            ]
            .concat();
            crate::provider_recovery_usage::open_accounts_on(
                connection,
                &policy.accounts,
                observed_at_ms,
            )
            .await?
            .usable_from(&login, &skipped)
            .with_rooms(rooms)
            .best_on(connection, Some(Run::Agent(&agent_id)), observed_at_ms)
            .await?
        }
        _ => None,
    };
    if let AgentRecoveryAttemptV1::Native(record) = &mut attempt {
        record.kept_for_text += u32::from(set_aside.kept_for_text);
        if set_aside.limit_over
            && let Some(window) = &mut record.native_failure.go_on_window
        {
            window.limit_ends_at_ms = window.limit_ends_at_ms.min(observed_at_ms);
            // Its own provider goes on from now, not from a later reset.
            if let Some(resets_at_ms) = &mut record.native_failure.limit_resets_at_ms {
                *resets_at_ms = (*resets_at_ms).min(observed_at_ms);
            }
        }
    }
    if attempt.target().is_none()
        && !stays
        && let Some(policy) = &policy
    {
        let target = go_on_target_on(
            connection,
            policy,
            &attempt,
            &login,
            (&set_aside.used_up, rooms),
            observed_at_ms,
            policy_override.is_some(),
        )
        .await?;
        *attempt.target_mut() = target;
    }
    if attempt.target().is_none() {
        settle_without_target_on(
            connection,
            &mut attempt,
            policy.as_ref(),
            failure_code,
            last_turn_finished_at_ms,
            None,
        )
        .await?;
    }
    save_on(connection, &attempt).await?;
    Ok(attempt)
}

pub(crate) async fn latest_on(
    connection: &mut SqliteConnection,
    binding: &dure_app::AgentInteractionBindingV1,
) -> Result<Option<dure_app::AgentRecoveryObservationV1>, DomainStoreErrorV1> {
    let source = sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_recoveries WHERE agent_id = ?1 \
        AND json_extract(record_json, '$.source.interactionSessionId') = ?2 \
        AND json_extract(record_json, '$.source.timelineEpoch') = ?3 \
        ORDER BY json_extract(record_json, '$.createdAtMs') DESC, rowid DESC LIMIT 1",
    )
    .bind(binding.agent_id.as_str())
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_recovery", error))?;
    let Some(record) = source
        .map(|source| decode(&source))
        .transpose()?
        .and_then(AgentRecoveryAttemptV1::into_conversation)
    else {
        return Ok(None);
    };
    let turn_state = match &record.continuation {
        Some(request) => crate::agent_timeline::turn_effect_on(
            connection,
            &request.intent.interaction_session_id,
            &request.intent.client_message_id,
        )
        .await?
        .map(|receipt| receipt.state),
        None => None,
    };
    let Some(boundary) =
        crate::agent_timeline::latest_turn_boundary_on(connection, binding).await?
    else {
        return Ok(None);
    };
    let continuation_owns_boundary = record.continuation.as_ref().is_some_and(|request| {
        let item = &boundary.item;
        (item.turn_id.is_some() || item.client_message_id.is_some())
            && item
                .turn_id
                .as_ref()
                .is_none_or(|id| id == &request.intent.turn_id)
            && item
                .client_message_id
                .as_ref()
                .is_none_or(|id| id == &request.intent.client_message_id)
    });
    // The retained receipt stays visible through a rejected or uncertain resend.
    // A later human/goal turn replaces it using the same canonical boundary as
    // latest_failure, so clients never need a second stale-outcome heuristic.
    if boundary.item.item_id != record.failure.item_id && !continuation_owns_boundary {
        return Ok(None);
    }
    if continuation_owns_boundary
        && turn_state == Some(dure_app::AgentTurnEffectStateV1::Accepted)
        && matches!(
            boundary.item.body,
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                ..
            }
        )
    {
        // Delivery of the retained input cannot mask its later provider failure.
        return Ok(None);
    }
    Ok(Some(dure_app::AgentRecoveryObservationV1 {
        attempt_id: record.attempt_id,
        failure_item_id: record.failure.item_id,
        target: record.target.clone(),
        resume_at_ms: record.resume_at_ms.filter(|_| record.target.is_none()),
        stopped: record.stopped,
        turn_state,
        created_at_ms: record.created_at_ms,
    }))
}

/// Each Agent's latest native attempt as stored, and whether it is unfinished.
async fn latest_native_attempts_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<(String, bool, String)>, DomainStoreErrorV1> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT agent_id, {UNFINISHED}, record_json FROM (SELECT agent_id, record_json, \
         ROW_NUMBER() OVER (PARTITION BY agent_id \
         ORDER BY json_extract(record_json, '$.createdAtMs') DESC, rowid DESC) AS age \
         FROM agent_recoveries WHERE json_extract(record_json, '$.nativeFailure') IS NOT NULL) \
         WHERE age = 1"
    )))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_latest_native_recoveries", error))
}

/// Per-agent effective recovery policies for [`SqliteDomainStore::agent_signed_out_switches_with_policies`].
#[derive(Default)]
pub struct SignedOutSwitchPoliciesV1 {
    /// These policies only remove destinations. Global source eligibility and groups still apply.
    pub filtered_agents: std::collections::HashSet<AgentIdV1>,
    /// Effective per-project recovery policies overriding the global policy.
    pub overrides: HashMap<AgentIdV1, ProviderRecoveryPolicyV1>,
    /// Agents whose project account set is unreadable or leaves no policy.
    pub blocked_agents: std::collections::HashSet<AgentIdV1>,
    /// True when the `project-accounts` directory itself is untrusted/unreadable:
    /// no new automatic sign-out moves are reported while active moves keep reporting.
    pub block_all: bool,
}

/// The Agents whose expired sign-in the owner would move now, or is moving,
/// in Agent order. It would move one within its native scope, with switching
/// accounts on, the Agent not kept on its account, a login in the pool the
/// store does not know to be unusable, and a conversation to move: an Agent
/// still at its first sign-in has none (#4102).
async fn signed_out_switches_on(
    connection: &mut SqliteConnection,
    at_ms: i64,
    identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
    project_policies: &SignedOutSwitchPoliciesV1,
) -> Result<Vec<AgentSignedOutSwitchV1>, DomainStoreErrorV1> {
    let mut pools = RecoveryPools::at(at_ms);
    let mut switches = BTreeMap::new();
    let empty_identities = ProviderRecoveryAccountIdentitiesV1::default();
    for scope in native_scopes_on(connection, &mut pools, None).await? {
        if !scope.has_conversation {
            continue;
        }
        let agent_id = &scope.selection.agent_id;
        if project_policies.block_all || project_policies.blocked_agents.contains(agent_id) {
            continue;
        }
        let has_target = if let Some(override_policy) = project_policies.overrides.get(agent_id) {
            let kept = if project_policies.filtered_agents.contains(agent_id) {
                AgentRecoveryHoldV1::kept(
                    scope.pin.as_ref(),
                    Some(&scope.policy),
                    scope.login.profile(),
                )
            } else {
                scope
                    .pin
                    .as_ref()
                    .filter(|pin| pin.pinned)
                    .map(|_| AgentRecoveryHoldV1::Pinned)
            };
            if override_policy.enabled
                && kept.is_none()
                && pools_accounts(&override_policy.provider_id)
            {
                let open = crate::provider_recovery_usage::open_accounts_on(
                    connection,
                    &override_policy.accounts,
                    at_ms,
                )
                .await?;
                let registered = pools
                    .registered_on(connection, &scope.policy.provider_id)
                    .await?
                    .profiles(&scope.policy.provider_id);
                let ids = identities
                    .get(&scope.policy.provider_id)
                    .unwrap_or(&empty_identities);
                !open
                    .usable_from(&scope.login, &[])
                    .retain_group_allowed(
                        override_policy,
                        &registered,
                        ids,
                        &scope.selection.execution_profile,
                    )
                    .is_empty()
            } else {
                false
            }
        } else {
            let registered = pools
                .registered_on(connection, &scope.policy.provider_id)
                .await?
                .profiles(&scope.policy.provider_id);
            let provider_identities = identities
                .get(&scope.policy.provider_id)
                .unwrap_or(&empty_identities);
            let (targets, _) = first_targets_on(
                connection,
                &mut pools,
                &scope.policy,
                &scope.login,
                scope.pin.as_ref(),
                Some(&scope.policy),
            )
            .await?;
            let targets = targets.retain_group_allowed(
                &scope.policy,
                &registered,
                provider_identities,
                &scope.selection.execution_profile,
            );
            !targets.is_empty()
        };
        if has_target {
            let agent_id = scope.selection.agent_id;
            switches.insert(
                agent_id.clone(),
                AgentSignedOutSwitchV1 {
                    agent_id,
                    terminal_epoch: scope.terminal_epoch,
                    moving_attention_id: None,
                    stopped_attention_id: None,
                },
            );
        }
    }
    // The episode the latest attempt took in that terminal, if it moved an
    // expired sign-in: moving while it is unfinished, waiting for a person once
    // it stopped. A later attempt of another cause means the Agent got past
    // that sign-in. The finished attempt of an Agent not listed is history.
    for (agent_id, moving, source) in latest_native_attempts_on(connection).await? {
        let agent_id = AgentIdV1::new(agent_id)
            .map_err(|error| corrupt_identifier("native recovery attempt", error))?;
        if !moving && !switches.contains_key(&agent_id) {
            continue;
        }
        let AgentRecoveryAttemptV1::Native(record) = decode(&source)? else {
            continue;
        };
        let failure = record.native_failure;
        if failure.reason.account_recovery_cause() != Some(AccountRecoveryCauseV1::SignedOut) {
            continue;
        }
        if moving {
            // Its own runtime change owns the Agent while it moves.
            let Some(authority) =
                crate::checkpoint_bindings::authority_on(connection, &agent_id).await?
            else {
                switches.remove(&agent_id);
                continue;
            };
            switches.insert(
                agent_id.clone(),
                AgentSignedOutSwitchV1 {
                    agent_id: agent_id.clone(),
                    terminal_epoch: authority.terminal_epoch,
                    moving_attention_id: None,
                    stopped_attention_id: None,
                },
            );
        }
        if let Some(switch) = switches.get_mut(&agent_id)
            && switch.terminal_epoch == failure.terminal_epoch
        {
            if moving {
                switch.moving_attention_id = Some(failure.attention_id);
            } else if record.stopped.is_some() {
                switch.stopped_attention_id = Some(failure.attention_id);
            }
        }
    }
    Ok(switches.into_values().collect())
}

/// Per-provider cache for resolving wait hold reasons and account names with
/// at most one read per provider across any number of waiting Agents.
#[derive(Default)]
struct WaitHoldCache {
    policies: HashMap<ProviderIdV1, Option<ProviderRecoveryPolicyV1>>,
    accounts: HashMap<ProviderIdV1, RegisteredAccounts>,
    names: HashMap<ProviderIdV1, Vec<ProviderAccountNameV1>>,
    #[cfg(test)]
    policy_reads: usize,
    #[cfg(test)]
    account_reads: usize,
    #[cfg(test)]
    name_reads: usize,
}

impl WaitHoldCache {
    async fn policy_on(
        &mut self,
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
    ) -> Result<Option<&ProviderRecoveryPolicyV1>, DomainStoreErrorV1> {
        if !self.policies.contains_key(provider_id) {
            #[cfg(test)]
            {
                self.policy_reads += 1;
            }
            let policy = crate::provider_recovery::read_on(connection, provider_id).await?;
            self.policies.insert(provider_id.clone(), policy);
        }
        Ok(self.policies.get(provider_id).and_then(Option::as_ref))
    }

    async fn accounts_on(
        &mut self,
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
    ) -> Result<&RegisteredAccounts, DomainStoreErrorV1> {
        if !self.accounts.contains_key(provider_id) {
            #[cfg(test)]
            {
                self.account_reads += 1;
            }
            let accounts = RegisteredAccounts::read_on(connection, provider_id).await?;
            self.accounts.insert(provider_id.clone(), accounts);
        }
        Ok(self.accounts.get(provider_id).expect("inserted above"))
    }

    async fn names_on(
        &mut self,
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
    ) -> Result<&[ProviderAccountNameV1], DomainStoreErrorV1> {
        if !self.names.contains_key(provider_id) {
            #[cfg(test)]
            {
                self.name_reads += 1;
            }
            let names = crate::provider_account_names::read_on(connection, provider_id).await?;
            self.names.insert(provider_id.clone(), names);
        }
        Ok(self.names.get(provider_id).expect("inserted above"))
    }
}

/// Derives the hold reason for `attempt` using per-provider cached policy and
/// registered accounts. Shared by single-attempt and bulk wait-hold reads.
async fn held_on_cache(
    connection: &mut SqliteConnection,
    cache: &mut WaitHoldCache,
    attempt: &AgentRecoveryAttemptV1,
    pin: Option<&AgentRecoveryPinV1>,
    identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> Result<Option<AgentRecoveryHoldV1>, DomainStoreErrorV1> {
    let held = attempt.held();
    // A stopped attempt keeps the reason it stopped for, except that group
    // boundary holds are derived from the policy's groups with no extra stored
    // field.
    if held == Some(AgentRecoveryHoldV1::Unlisted) && attempt.stopped().is_none() {
        let provider_id = attempt.provider_id();
        let policy = cache.policy_on(connection, provider_id).await?.cloned();
        let login = cache
            .accounts_on(connection, provider_id)
            .await?
            .login(attempt.source_execution_profile());
        return Ok(AgentRecoveryHoldV1::kept(
            pin,
            policy.as_ref(),
            login.profile(),
        ));
    }
    if matches!(held, Some(AgentRecoveryHoldV1::OtherOrganization) | None)
        && attempt.target().is_none()
    {
        let provider_id = attempt.provider_id();
        let policy = cache
            .policy_on(connection, provider_id)
            .await?
            .filter(|policy| policy.enabled && !policy.groups.is_empty())
            .cloned();
        if let Some(policy) = policy {
            let accounts = cache.accounts_on(connection, provider_id).await?;
            let registered = accounts.profiles(provider_id);
            let source_login = attempt.source_login();
            let empty_identities = ProviderRecoveryAccountIdentitiesV1::default();
            let provider_identities = identities.get(provider_id).unwrap_or(&empty_identities);
            let refused_by_group = attempt.other_organization_targets().iter().any(|t| {
                !policy.group_allows(
                    &registered,
                    provider_identities,
                    &source_login,
                    &t.execution_profile(),
                )
            });
            if refused_by_group {
                return Ok(Some(AgentRecoveryHoldV1::OutsideGroup));
            }
            // Every other account in the Agent's own group is off the recovery
            // list, even when no outside account was listed.
            if held.is_none() && policy.in_group(&source_login, &registered, provider_identities) {
                let mates = policy.group_mates(&source_login, &registered, provider_identities);
                if !mates.is_empty()
                    && mates.iter().all(|mate| {
                        !policy.is_account_listed(mate, &registered, provider_identities)
                    })
                {
                    return Ok(Some(AgentRecoveryHoldV1::OutsideGroup));
                }
            }
        }
    }
    Ok(held)
}

async fn wait_holds_on(
    connection: &mut SqliteConnection,
    cache: &mut WaitHoldCache,
    identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> Result<Vec<AgentRecoveryHeldWaitV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT recoveries.record_json, pins.pinned, pins.pinned_at_ms, selections.selection_json \
        FROM agent_recoveries AS recoveries \
        LEFT JOIN agent_recovery_pins AS pins ON pins.agent_id = recoveries.agent_id \
        LEFT JOIN agent_runtime_selections AS selections ON selections.agent_id = recoveries.agent_id \
        WHERE {UNFINISHED} AND json_type(recoveries.record_json, '$.resumeAtMs') = 'integer' \
        ORDER BY recoveries.agent_id, recoveries.attempt_id"
    )))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_recovery_wait_holds", error))?;
    let mut holds = Vec::new();
    for row in rows {
        let source: String = row.get("record_json");
        let attempt = decode(&source)?;
        if attempt.resume_at_ms().is_none() || attempt.repairs_passing_fault() {
            continue;
        }
        let pin = row
            .get::<Option<bool>, _>("pinned")
            .map(|_| crate::agent_recovery_pin::choice(&row));
        let Some(reason) =
            held_on_cache(connection, cache, &attempt, pin.as_ref(), identities).await?
        else {
            continue;
        };
        let selection_json: Option<String> = row.get("selection_json");
        let account = if let Some(selection) = selection_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<AgentRuntimeSelectionV1>(json).ok())
        {
            let login = &selection.execution_profile;
            let policy = cache
                .policy_on(connection, &selection.provider_id)
                .await?
                .cloned();
            let names = match login {
                AgentExecutionProfileV1::CredentialReference {
                    credential_generation: Some(_),
                    ..
                } => cache.names_on(connection, &selection.provider_id).await?,
                _ => &[],
            };
            dure_app::resolve_account_name(names, policy.as_ref(), login).or_else(|| match login {
                AgentExecutionProfileV1::ProviderDefault => None,
                AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
                    Some(reference_id.clone())
                }
            })
        } else {
            None
        };
        holds.push(AgentRecoveryHeldWaitV1 {
            agent_id: attempt.agent_id().clone(),
            attempt_id: attempt.attempt_id().to_owned(),
            reason,
            account,
        });
    }
    Ok(holds)
}

impl SqliteDomainStore {
    /// Like [`AgentRecoveryStore::agent_recovery_held`], resolving recovery
    /// group membership with observed provider account identities.
    pub async fn agent_recovery_held_with(
        &self,
        attempt_id: &str,
        identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
    ) -> Result<Option<AgentRecoveryHoldV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_recovery_held", error))?;
        let Some(attempt) = read_on(&mut connection, attempt_id).await? else {
            return Ok(None);
        };
        let pin = if attempt.held() == Some(AgentRecoveryHoldV1::Unlisted)
            && attempt.stopped().is_none()
        {
            crate::agent_recovery_pin::read_on(&mut connection, attempt.agent_id()).await?
        } else {
            None
        };
        let mut cache = WaitHoldCache::default();
        held_on_cache(
            &mut connection,
            &mut cache,
            &attempt,
            pin.as_ref(),
            identities,
        )
        .await
    }

    /// Like [`AgentRecoveryStore::agent_recovery_wait_holds`], resolving
    /// recovery group membership with observed provider account identities.
    pub async fn agent_recovery_wait_holds_with(
        &self,
        identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
    ) -> Result<Vec<AgentRecoveryHeldWaitV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_recovery_wait_holds", error))?;
        let mut cache = WaitHoldCache::default();
        wait_holds_on(&mut connection, &mut cache, identities).await
    }

    /// Like [`AgentRecoveryStore::agent_signed_out_switches`], resolving
    /// recovery group membership with observed provider account identities.
    pub async fn agent_signed_out_switches_with(
        &self,
        observed_at_ms: i64,
        identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
    ) -> Result<Vec<AgentSignedOutSwitchV1>, DomainStoreErrorV1> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| map_sqlx("read_signed_out_switches", error))?;
        let switches = signed_out_switches_on(
            &mut transaction,
            observed_at_ms,
            identities,
            &SignedOutSwitchPoliciesV1::default(),
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("read_signed_out_switches", error))?;
        Ok(switches)
    }

    /// Open native terminal Agents eligible for account recovery, so callers
    /// can compute per-project effective recovery policies without scanning
    /// unrelated Agents.
    pub async fn open_native_recovery_agents(
        &self,
        observed_at_ms: i64,
    ) -> Result<Vec<(AgentIdV1, ProviderIdV1)>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_open_native_recovery_agents", error))?;
        let mut pools = RecoveryPools::at(observed_at_ms);
        let scopes = native_scopes_on(&mut connection, &mut pools, None).await?;
        Ok(scopes
            .into_iter()
            .filter(|scope| scope.has_conversation)
            .map(|scope| (scope.selection.agent_id, scope.selection.provider_id))
            .collect())
    }

    /// Like [`SqliteDomainStore::agent_signed_out_switches_with`], applying
    /// per-project effective recovery policies and fail-closed blocks.
    pub async fn agent_signed_out_switches_with_policies(
        &self,
        observed_at_ms: i64,
        identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
        project_policies: &SignedOutSwitchPoliciesV1,
    ) -> Result<Vec<AgentSignedOutSwitchV1>, DomainStoreErrorV1> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| map_sqlx("read_signed_out_switches", error))?;
        let switches = signed_out_switches_on(
            &mut transaction,
            observed_at_ms,
            identities,
            project_policies,
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("read_signed_out_switches", error))?;
        Ok(switches)
    }

    /// Like [`AgentRecoveryStore::prepare_agent_recovery`], applying an
    /// effective per-project recovery policy when the Agent's project has a
    /// restricted account set.
    pub async fn prepare_agent_recovery_with_policy(
        &self,
        agent_id: &AgentIdV1,
        observed_at_ms: i64,
        observed: Option<AgentFailureObservationV1<'_>>,
        policy_override: Option<(&ProviderRecoveryPolicyV1, &dure_app::EffectiveAccountSetV1)>,
    ) -> Result<RecoveryPreparation, DomainStoreErrorV1> {
        let mut transaction = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("prepare_agent_recovery", error))?;
        let result = prepare_on(
            &self.history_checks,
            &mut transaction,
            agent_id,
            observed_at_ms,
            observed,
            policy_override,
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("prepare_agent_recovery", error))?;
        Ok(result)
    }

    /// Like [`AgentRecoveryStore::reselect_agent_recovery_target`], applying
    /// an effective per-project recovery policy when the Agent's project has a
    /// restricted account set.
    pub async fn reselect_agent_recovery_target_with_policy(
        &self,
        input: AgentRecoveryReselectInputV1<'_>,
    ) -> Result<AgentRecoveryAttemptV1, DomainStoreErrorV1> {
        let mut transaction = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("reselect_agent_recovery_target", error))?;
        let attempt = reselect_on(&mut transaction, input).await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("reselect_agent_recovery_target", error))?;
        Ok(attempt)
    }

    /// Like [`AgentRecoveryStore::prepare_agent_recovery_turn`], applying an
    /// effective per-project recovery policy when the Agent's project has a
    /// restricted account set.
    pub async fn prepare_agent_recovery_turn_with_policy(
        &self,
        attempt_id: &str,
        observed_at_ms: i64,
        policy_override: Option<&ProviderRecoveryPolicyV1>,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
        let mut transaction = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("prepare_agent_recovery_turn", error))?;
        let result = prepare_turn_on(
            &self.history_checks,
            &mut transaction,
            attempt_id,
            observed_at_ms,
            policy_override,
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("prepare_agent_recovery_turn", error))?;
        Ok(result)
    }

    /// Like [`AgentRecoveryStore::agent_recovery_kept`], applying an effective
    /// per-project recovery policy when the Agent's project has a restricted
    /// account set.
    pub async fn agent_recovery_kept_with_policy(
        &self,
        agent_id: &AgentIdV1,
        policy_override: Option<&ProviderRecoveryPolicyV1>,
    ) -> Result<Option<AgentRecoveryHoldV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_recovery_kept", error))?;
        let Some(selection) =
            crate::agent_runtime_transition::selection_on(&mut connection, agent_id).await?
        else {
            let pin = crate::agent_recovery_pin::read_on(&mut connection, agent_id).await?;
            return Ok(AgentRecoveryHoldV1::kept(
                pin.as_ref(),
                None,
                &dure_app::AgentExecutionProfileV1::ProviderDefault,
            ));
        };
        kept_on(
            &mut connection,
            agent_id,
            &selection.provider_id,
            &selection.execution_profile,
            policy_override,
        )
        .await
    }
}

#[cfg(test)]
impl SqliteDomainStore {
    pub(crate) async fn wait_holds_with_read_counts(
        &self,
    ) -> Result<(Vec<AgentRecoveryHeldWaitV1>, usize, usize, usize), DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_recovery_wait_holds", error))?;
        let mut cache = WaitHoldCache::default();
        let empty = HashMap::new();
        let holds = wait_holds_on(&mut connection, &mut cache, &empty).await?;
        Ok((
            holds,
            cache.policy_reads,
            cache.account_reads,
            cache.name_reads,
        ))
    }
}

impl AgentRecoveryStore for SqliteDomainStore {
    fn agent_recovery_pin<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryPinV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery_pin", error))?;
            crate::agent_recovery_pin::read_on(&mut connection, agent_id).await
        })
    }

    fn put_agent_recovery_pin<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        pinned: bool,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentRecoveryPinV1> {
        Box::pin(async move {
            let mut transaction = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("put_agent_recovery_pin", error))?;
            let pin = crate::agent_recovery_pin::put_on(
                &mut transaction,
                agent_id,
                pinned,
                observed_at_ms,
            )
            .await?;
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("put_agent_recovery_pin", error))?;
            Ok(pin)
        })
    }

    fn agent_recovery_kept<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryHoldV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery_kept", error))?;
            let Some(selection) =
                crate::agent_runtime_transition::selection_on(&mut connection, agent_id).await?
            else {
                // A planned Agent has no account yet, so only a pin keeps it.
                let pin = crate::agent_recovery_pin::read_on(&mut connection, agent_id).await?;
                return Ok(AgentRecoveryHoldV1::kept(
                    pin.as_ref(),
                    None,
                    &dure_app::AgentExecutionProfileV1::ProviderDefault,
                ));
            };
            kept_on(
                &mut connection,
                agent_id,
                &selection.provider_id,
                &selection.execution_profile,
                None,
            )
            .await
        })
    }

    fn agent_recovery_held<'a>(
        &'a self,
        attempt_id: &'a str,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryHoldV1>> {
        Box::pin(async move {
            let empty = HashMap::new();
            self.agent_recovery_held_with(attempt_id, &empty).await
        })
    }

    fn agent_recovery_kept_agents(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("list_agent_recovery_kept", error))?;
            kept_agents_on(&mut connection).await
        })
    }

    fn agent_recovery_pinned(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("list_agent_recovery_pins", error))?;
            crate::agent_recovery_pin::list_on(&mut connection).await
        })
    }

    fn latest_agent_recovery<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentRecoveryObservationV1>> {
        Box::pin(async move {
            let mut transaction = self
                .pool
                .begin()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery", error))?;
            let Some(binding) = binding_for_agent_on(&mut transaction, agent_id).await? else {
                return Ok(None);
            };
            let observation = latest_on(&mut transaction, &binding).await?;
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery", error))?;
            Ok(observation)
        })
    }

    fn prepare_agent_recovery<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        observed_at_ms: i64,
        observed: Option<AgentFailureObservationV1<'a>>,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryAttemptV1>> {
        Box::pin(async move {
            match self
                .prepare_agent_recovery_with_policy(agent_id, observed_at_ms, observed, None)
                .await?
            {
                RecoveryPreparation::Ready(attempt) => Ok(attempt),
                RecoveryPreparation::CheckingHistory => Ok(None),
            }
        })
    }

    fn agent_recovery<'a>(
        &'a self,
        attempt_id: &'a str,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryAttemptV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery", error))?;
            read_on(&mut connection, attempt_id).await
        })
    }

    fn agent_recovery_attempts<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Vec<AgentRecoveryAttemptV1>> {
        Box::pin(async move {
            sqlx::query_scalar::<_, String>(
                "SELECT record_json FROM agent_recoveries WHERE agent_id = ?1 \
                ORDER BY json_extract(record_json, '$.createdAtMs'), attempt_id",
            )
            .bind(agent_id.as_str())
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_recovery_attempts", error))?
            .iter()
            .map(|source| decode(source))
            .collect()
        })
    }

    fn agent_recovery_waits(&self) -> DomainStoreFuture<'_, Vec<dure_app::AgentRecoveryWaitV1>> {
        Box::pin(async move {
            let rows = sqlx::query_scalar::<_, String>(AssertSqlSafe(format!(
                "SELECT record_json FROM agent_recoveries WHERE {UNFINISHED} \
                AND json_type(record_json, '$.resumeAtMs') = 'integer' \
                ORDER BY agent_id, attempt_id"
            )))
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_recovery_waits", error))?;
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery_waits", error))?;
            let mut waits = Vec::with_capacity(rows.len());
            for source in &rows {
                let attempt = decode(source)?;
                if let Some(resume_at_ms) = attempt.resume_at_ms() {
                    let (fault_cause, native_failure) = match &attempt {
                        AgentRecoveryAttemptV1::Conversation(record) => {
                            // A newer turn took over: nothing waits any more.
                            if attempt.repairs_passing_fault()
                                && !latest_failure_on(&mut connection, &record.source)
                                    .await?
                                    .is_some_and(|failure| failure.is_still(&record.failure))
                            {
                                continue;
                            }
                            let cause =
                                passing_cause_on(&mut connection, &record.source, &record.failure)
                                    .await?;
                            (cause, None)
                        }
                        AgentRecoveryAttemptV1::Native(record) => {
                            (None, Some(record.native_failure.clone()))
                        }
                    };
                    waits.push(dure_app::AgentRecoveryWaitV1 {
                        agent_id: attempt.agent_id().clone(),
                        attempt_id: attempt.attempt_id().to_owned(),
                        resume_at_ms,
                        repairs_passing_fault: attempt.repairs_passing_fault(),
                        fault_cause,
                        native_failure,
                    });
                }
            }
            Ok(waits)
        })
    }

    fn agent_recovery_wait_holds(&self) -> DomainStoreFuture<'_, Vec<AgentRecoveryHeldWaitV1>> {
        Box::pin(async move {
            let empty = HashMap::new();
            self.agent_recovery_wait_holds_with(&empty).await
        })
    }

    fn settle_passing_fault<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        attempt_id: &'a str,
        go_on: bool,
        now_ms: i64,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(async move {
            let mut transaction = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("settle_passing_fault", error))?;
            let Some(mut attempt) = read_on(&mut transaction, attempt_id).await? else {
                return Ok(false);
            };
            let repairs = attempt.repairs_passing_fault() && attempt.agent_id() == agent_id;
            let (resume_at_ms, stopped, went_on) = match &mut attempt {
                AgentRecoveryAttemptV1::Conversation(record) => (
                    &mut record.resume_at_ms,
                    &mut record.stopped,
                    record.continuation.is_some(),
                ),
                AgentRecoveryAttemptV1::Native(record) => (
                    &mut record.resume_at_ms,
                    &mut record.stopped,
                    record.continuation != AgentNativeRecoveryContinuationV1::NotStarted,
                ),
            };
            if !repairs || stopped.is_some() || went_on {
                return Ok(false);
            }
            if go_on {
                *resume_at_ms = resume_at_ms.map(|at| at.min(now_ms));
            } else {
                *stopped = Some(AgentRecoveryStopV1::Failed {
                    code: dure_app::AGENT_RECOVERY_LEFT_STOPPED_V1.into(),
                });
            }
            save_on(&mut transaction, &attempt).await?;
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("settle_passing_fault", error))?;
            Ok(true)
        })
    }

    fn settled_passing_faults(&self) -> DomainStoreFuture<'_, Vec<AgentRecoveryAttemptV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_settled_passing_faults", error))?;
            // No attempt is ever deleted, so only one whose terminal its Agent
            // still has can be on a screen, also while a close stops it.
            let terminals: BTreeMap<String, String> = sqlx::query_as(AssertSqlSafe(format!(
                "SELECT sb.agent_id, authority.terminal_epoch FROM {AUTHORITY_TABLES} \
                 WHERE NOT EXISTS (SELECT 1 FROM agent_runtime_selections AS selections \
                 JOIN agent_runtime_closes AS closes ON {EFFECTIVE_CLOSE} \
                 WHERE selections.agent_id = sb.agent_id AND closes.state = 'stopped')"
            )))
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_open_agent_terminals", error))?
            .into_iter()
            .collect();
            let mut settled = Vec::new();
            for (agent_id, unfinished, source) in latest_native_attempts_on(&mut connection).await?
            {
                let Some(terminal_epoch) = terminals.get(&agent_id) else {
                    continue;
                };
                let attempt = decode(&source)?;
                if unfinished || !attempt.repairs_passing_fault() {
                    continue;
                }
                if matches!(&attempt, AgentRecoveryAttemptV1::Native(record)
                    if record.native_failure.terminal_epoch == *terminal_epoch)
                {
                    settled.push(attempt);
                }
            }
            let left = sqlx::query_scalar::<_, String>(
                "SELECT record_json FROM agent_recoveries AS attempts \
                 WHERE json_extract(record_json, '$.stopped.code') = ?1 \
                 AND json_type(record_json, '$.source') = 'object' \
                 AND NOT EXISTS (SELECT 1 FROM agent_recoveries AS later \
                 WHERE later.agent_id = attempts.agent_id AND later.rowid > attempts.rowid) \
                 ORDER BY agent_id",
            )
            .bind(dure_app::AGENT_RECOVERY_LEFT_STOPPED_V1)
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_chats_left_stopped", error))?;
            for source in &left {
                settled.push(decode(source)?);
            }
            Ok(settled)
        })
    }

    fn agent_signed_out_switches(
        &self,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'_, Vec<AgentSignedOutSwitchV1>> {
        Box::pin(async move {
            let empty = HashMap::new();
            self.agent_signed_out_switches_with(observed_at_ms, &empty)
                .await
        })
    }

    fn agents_with_recovery(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>> {
        Box::pin(async move {
            let rows = sqlx::query_scalar::<_, String>(AssertSqlSafe(format!("SELECT DISTINCT sessions.agent_id FROM agent_interaction_sessions AS sessions \
                JOIN provider_recovery_policies AS policies ON sessions.provider_id = policies.provider_id \
                WHERE ({RECOVERS} OR json_array_length(policies.record_json, '$.goOnWith') > 0) \
                  AND NOT EXISTS (SELECT 1 FROM agent_runtime_selections AS selections \
                      WHERE selections.agent_id = sessions.agent_id \
                        AND selections.interaction_profile != 'structured_protocol') \
                  AND NOT EXISTS (SELECT 1 FROM agent_runtime_selections AS selections \
                      JOIN agent_runtime_closes AS closes ON {EFFECTIVE_CLOSE} \
                      WHERE selections.agent_id = sessions.agent_id AND closes.state = 'stopped') \
                  AND NOT EXISTS (SELECT 1 FROM agent_runtime_transitions AS transitions \
                      WHERE transitions.agent_id = sessions.agent_id AND transitions.{ACTIVE_TRANSITION}) \
                UNION SELECT agent_id FROM agent_recoveries WHERE {UNFINISHED}")))
                .fetch_all(&self.pool).await.map_err(|error| map_sqlx("agents_with_recovery", error))?;
            rows.into_iter()
                .map(|id| {
                    AgentIdV1::new(id).map_err(|error| corrupt_identifier("recovery agent", error))
                })
                .collect()
        })
    }

    fn agent_recovery_wait_unwritten<'a>(
        &'a self,
        attempt_id: &'a str,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(async move {
            let mut transaction = self
                .pool
                .begin()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery_wait", error))?;
            let unwritten = match read_on(&mut transaction, attempt_id).await? {
                Some(AgentRecoveryAttemptV1::Conversation(record)) => {
                    wait_unwritten_on(&mut transaction, &record).await?
                }
                _ => false,
            };
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("read_agent_recovery_wait", error))?;
            Ok(unwritten)
        })
    }

    fn prepare_agent_recovery_turn<'a>(
        &'a self,
        attempt_id: &'a str,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(async move {
            self.prepare_agent_recovery_turn_with_policy(attempt_id, observed_at_ms, None)
                .await
        })
    }

    fn prepare_agent_recovery_turn_with_policy<'a>(
        &'a self,
        attempt_id: &'a str,
        observed_at_ms: i64,
        policy_override: Option<&'a ProviderRecoveryPolicyV1>,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(async move {
            SqliteDomainStore::prepare_agent_recovery_turn_with_policy(
                self,
                attempt_id,
                observed_at_ms,
                policy_override,
            )
            .await
        })
    }

    fn reselect_agent_recovery_target<'a>(
        &'a self,
        attempt_id: &'a str,
        set_aside: &'a AgentRecoverySetAsideV1,
        rooms: &'a [ProviderAccountRoomV1],
        failure_code: Option<&'a str>,
        observed_at_ms: i64,
        last_turn_finished_at_ms: Option<i64>,
    ) -> DomainStoreFuture<'a, AgentRecoveryAttemptV1> {
        Box::pin(async move {
            self.reselect_agent_recovery_target_with_policy(AgentRecoveryReselectInputV1 {
                attempt_id,
                set_aside,
                rooms,
                failure_code,
                observed_at_ms,
                last_turn_finished_at_ms,
                policy_override: None,
            })
            .await
        })
    }

    fn stop_agent_recovery<'a>(
        &'a self,
        attempt_id: &'a str,
        reason: &'a AgentRecoveryStopV1,
    ) -> DomainStoreFuture<'a, AgentRecoveryAttemptV1> {
        Box::pin(async move {
            let mut transaction = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("stop_agent_recovery", error))?;
            let mut record = read_on(&mut transaction, attempt_id)
                .await?
                .ok_or_else(|| not_found(attempt_id))?;
            let (stopped, owned_elsewhere) = match &mut record {
                AgentRecoveryAttemptV1::Conversation(record) => {
                    (&mut record.stopped, record.continuation.is_some())
                }
                AgentRecoveryAttemptV1::Native(record) => (
                    &mut record.stopped,
                    matches!(
                        record.continuation,
                        AgentNativeRecoveryContinuationV1::Delivered { .. }
                    ),
                ),
            };
            if stopped.is_none() && !owned_elsewhere {
                *stopped = Some(reason.clone());
                save_on(&mut transaction, &record).await?;
            }
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("stop_agent_recovery", error))?;
            Ok(record)
        })
    }

    fn claim_native_agent_recovery_continuation<'a>(
        &'a self,
        attempt_id: &'a str,
        delivery_idempotency_key: &'a str,
    ) -> DomainStoreFuture<'a, AgentNativeRecoveryRecordV1> {
        Box::pin(async move {
            update_native_continuation(&self.pool, attempt_id, |record| {
                (record.stopped.is_none()
                    && record.continuation == AgentNativeRecoveryContinuationV1::NotStarted)
                    .then(|| AgentNativeRecoveryContinuationV1::Claimed {
                        delivery_idempotency_key: delivery_idempotency_key.into(),
                    })
            })
            .await
        })
    }

    fn settle_native_agent_recovery_continuation<'a>(
        &'a self,
        attempt_id: &'a str,
        evidence: Option<&'a WorkflowPromptDeliveryEvidenceV1>,
    ) -> DomainStoreFuture<'a, AgentNativeRecoveryRecordV1> {
        Box::pin(async move {
            update_native_continuation(&self.pool, attempt_id, |record| {
                matches!(
                    record.continuation,
                    AgentNativeRecoveryContinuationV1::Claimed { .. }
                )
                .then(|| match evidence {
                    Some(evidence) => AgentNativeRecoveryContinuationV1::Delivered {
                        evidence: evidence.clone(),
                    },
                    None => AgentNativeRecoveryContinuationV1::NotStarted,
                })
            })
            .await
        })
    }
}

fn not_found(attempt_id: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::NotFound {
        entity: "agent_recovery",
        id: attempt_id.into(),
    }
}

/// Moves a native attempt's continuation in one immediate transaction when
/// `next` allows it from the stored state; otherwise returns it unchanged.
async fn update_native_continuation(
    pool: &sqlx::SqlitePool,
    attempt_id: &str,
    next: impl FnOnce(&AgentNativeRecoveryRecordV1) -> Option<AgentNativeRecoveryContinuationV1>,
) -> Result<AgentNativeRecoveryRecordV1, DomainStoreErrorV1> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("update_agent_recovery_continuation", error))?;
    let Some(AgentRecoveryAttemptV1::Native(mut record)) =
        read_on(&mut transaction, attempt_id).await?
    else {
        return Err(not_found(attempt_id));
    };
    if let Some(continuation) = next(&record) {
        record.continuation = continuation;
        let attempt = AgentRecoveryAttemptV1::Native(record);
        save_on(&mut transaction, &attempt).await?;
        let AgentRecoveryAttemptV1::Native(saved) = attempt else {
            unreachable!("a native attempt stays native");
        };
        record = saved;
    }
    transaction
        .commit()
        .await
        .map_err(|error| map_sqlx("update_agent_recovery_continuation", error))?;
    Ok(*record)
}

/// One Agent native account recovery reads in the Host pass, or wakes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeRecoveryCandidateV1 {
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    /// The Agent has a native attempt that still owns work.
    pub unfinished_attempt: bool,
    /// See `NativeTerminalAgentV1::recovery_candidate`: `false` for an Agent
    /// listed only because its provider reports quotas per group of models.
    pub recovers: bool,
    /// See `NativeTerminalAgentV1::reads_quota_groups`.
    pub reads_quota_groups: bool,
}

/// Every Agent a person pinned, and every open Agent on a registered account
/// its provider's switching policy leaves off the list with no choice made for
/// it, in Agent order: the Agents `AgentRecoveryHoldV1::kept` keeps.
async fn kept_agents_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    let mut kept = crate::agent_recovery_pin::list_on(connection).await?;
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SELECTION_COLUMNS} FROM agent_runtime_selections AS selections \
         JOIN provider_recovery_policies AS policies \
         ON selections.provider_id = policies.provider_id \
         WHERE json_extract(policies.record_json, '$.enabled') = 1 \
         AND json_extract(selections.selection_json, '$.executionProfile.kind') \
         = 'credential_reference' \
         AND NOT EXISTS (SELECT 1 FROM agent_recovery_pins AS pins \
         WHERE pins.agent_id = selections.agent_id) \
         AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE})"
    )))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("list_agent_recovery_kept", error))?;
    let mut providers = BTreeMap::new();
    for row in rows {
        let selection = selection_from_row(row)?;
        let provider_id = &selection.provider_id;
        if !providers.contains_key(provider_id) {
            let policy = crate::provider_recovery::read_on(connection, provider_id).await?;
            let accounts = RegisteredAccounts::read_on(connection, provider_id).await?;
            providers.insert(provider_id.clone(), (policy, accounts));
        }
        let (policy, accounts) = &providers[provider_id];
        let login = accounts.login(&selection.execution_profile);
        if AgentRecoveryHoldV1::kept(None, policy.as_ref(), login.profile()).is_some() {
            kept.push(selection.agent_id);
        }
    }
    kept.sort();
    Ok(kept)
}

/// The selection's provider reports its quotas per group of models; `?3` is
/// those providers as a JSON array.
const READS_QUOTA_GROUPS: &str = "(selections.provider_id IN (SELECT value FROM json_each(?3)))";

/// One Agent whose Host the backend's Host pass may read: an open native
/// terminal Agent, or one with an unfinished native attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeTerminalAgentV1 {
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    /// Native account recovery lists the Agent too, as
    /// `agent_native_recovery_candidates` does, for its provider's switching
    /// or continuing policy or its unfinished attempt. Not for an Agent that
    /// list holds only because its provider reports quotas per group of
    /// models: the Host pass skips that one alone when it cannot read it.
    pub recovery_candidate: bool,
    /// The Agent has a native attempt that still owns work.
    pub unfinished_attempt: bool,
    /// Its provider reports its quotas per group of models (agy, #1925), so
    /// recovery also reads a turn its Host saw end on an error with no typed
    /// reason, which the agent's group may have run out of.
    /// `agent_native_recovery_candidates` lists such an Agent whatever its
    /// provider's policy.
    pub reads_quota_groups: bool,
}

impl From<NativeRecoveryCandidateV1> for NativeTerminalAgentV1 {
    fn from(candidate: NativeRecoveryCandidateV1) -> Self {
        Self {
            agent_id: candidate.agent_id,
            provider_id: candidate.provider_id,
            recovery_candidate: candidate.recovers,
            unfinished_attempt: candidate.unfinished_attempt,
            reads_quota_groups: candidate.reads_quota_groups,
        }
    }
}

/// Open native terminal Agents whose provider switches accounts, continues
/// after a reset or reports its quotas per group of models, and Agents with
/// an unfinished native attempt, in Agent order after `after`. Recovery
/// starts nothing for a closed Agent; its owner only settles what the close
/// interrupted. Selection proves nothing about a failure.
async fn native_recovery_candidates_on(
    connection: &mut SqliteConnection,
    after: Option<&AgentIdV1>,
    limit: u32,
) -> Result<Vec<NativeRecoveryCandidateV1>, DomainStoreErrorV1> {
    Ok(native_terminal_agents_on(connection, after, limit, false)
        .await?
        .into_iter()
        .map(|agent| NativeRecoveryCandidateV1 {
            agent_id: agent.agent_id,
            provider_id: agent.provider_id,
            unfinished_attempt: agent.unfinished_attempt,
            recovers: agent.recovery_candidate,
            reads_quota_groups: agent.reads_quota_groups,
        })
        .collect())
}

/// Recovery's candidates, or with `every_provider` also the open native
/// terminal Agents of every other provider, each marked with whether recovery
/// lists it. One query for both, so the wider list always holds the narrower.
async fn native_terminal_agents_on(
    connection: &mut SqliteConnection,
    after: Option<&AgentIdV1>,
    limit: u32,
    every_provider: bool,
) -> Result<Vec<NativeTerminalAgentV1>, DomainStoreErrorV1> {
    // Recovery also lists the Agents of a provider that reports quotas per
    // group of models whatever its policy: with recovery off it still says
    // when such an Agent's group runs again.
    let (open, operation) = if every_provider {
        (
            format!(
                "SELECT selections.agent_id AS agent_id, \
                 selections.provider_id AS selection_provider, NULL AS recovery_provider, \
                 COALESCE({RECOVERS}, 0) AS candidate, \
                 0 AS unfinished, {READS_QUOTA_GROUPS} AS quota_groups \
                 FROM agent_runtime_selections AS selections \
                 LEFT JOIN provider_recovery_policies AS policies \
                 ON selections.provider_id = policies.provider_id \
                 WHERE selections.interaction_profile = 'native_cli'"
            ),
            "read_native_terminal_agents",
        )
    } else {
        (
            format!(
                "SELECT selections.agent_id AS agent_id, \
                 selections.provider_id AS selection_provider, NULL AS recovery_provider, \
                 COALESCE({RECOVERS}, 0) AS candidate, \
                 0 AS unfinished, {READS_QUOTA_GROUPS} AS quota_groups \
                 FROM agent_runtime_selections AS selections \
                 LEFT JOIN provider_recovery_policies AS policies \
                 ON selections.provider_id = policies.provider_id \
                 WHERE selections.interaction_profile = 'native_cli' \
                 AND (COALESCE({RECOVERS}, 0) OR {READS_QUOTA_GROUPS})"
            ),
            "read_native_recovery_candidates",
        )
    };
    let quota_group_providers =
        serde_json::to_string(&dure_app::quota_group_providers_v1().collect::<Vec<_>>())
            .map_err(|error| serialization("quota group providers", error))?;
    let rows = sqlx::query_as::<_, (String, String, bool, bool, bool)>(AssertSqlSafe(format!(
        "SELECT agent_id, COALESCE(MAX(selection_provider), MAX(recovery_provider)), \
         MAX(candidate), MAX(unfinished), MAX(quota_groups) FROM ({open} \
         AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}) \
         UNION ALL SELECT agent_id, NULL, json_extract(record_json, '$.providerId'), 1, 1, 0 \
         FROM agent_recoveries \
         WHERE json_extract(record_json, '$.nativeFailure') IS NOT NULL AND {UNFINISHED}) \
         WHERE ?1 IS NULL OR agent_id > ?1 GROUP BY agent_id ORDER BY agent_id LIMIT ?2"
    )))
    .bind(after.map(AgentIdV1::as_str))
    .bind(limit)
    .bind(quota_group_providers)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    rows.into_iter()
        .map(
            |(
                agent_id,
                provider_id,
                recovery_candidate,
                unfinished_attempt,
                reads_quota_groups,
            )| {
                Ok(NativeTerminalAgentV1 {
                    agent_id: AgentIdV1::new(agent_id)
                        .map_err(|error| corrupt_identifier("native recovery candidate", error))?,
                    provider_id: ProviderIdV1::new(provider_id).map_err(|error| {
                        corrupt_identifier("native recovery candidate provider", error)
                    })?,
                    recovery_candidate,
                    unfinished_attempt,
                    reads_quota_groups,
                })
            },
        )
        .collect()
}

impl SqliteDomainStore {
    /// When the limit that failed a conversation's turn resets, as its
    /// provider named it in that turn.
    pub async fn reported_limit_reset(
        &self,
        conversation: &dure_app::AgentInteractionBindingV1,
        failure: &dure_app::AgentTimelineFailureV1,
    ) -> Result<Option<i64>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_recovery_reported_reset", error))?;
        Ok(reported_reset_on(&mut connection, conversation, failure)
            .await?
            .filter(|reset| credible_reset(*reset, failure.created_at_ms)))
    }

    /// Whether the conversation's failed turn is one that recovery sent after
    /// it had waited for a reset, so it waits for no other.
    pub async fn waited_for_a_reset(
        &self,
        conversation: &dure_app::AgentInteractionBindingV1,
        failure: &dure_app::AgentTimelineFailureV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_recovery_chain", error))?;
        chain_waited_on(&mut connection, conversation, failure).await
    }

    /// Candidate enumeration for native account recovery, in pages: open
    /// native terminal Agents whose provider switches accounts, continues
    /// after a reset or reports its quotas per group of models, and Agents
    /// with an unfinished native attempt. Selection
    /// proves nothing about a failure; the Host observation and the owner
    /// decide.
    pub async fn agent_native_recovery_candidates(
        &self,
        after: Option<&AgentIdV1>,
        limit: u32,
    ) -> Result<Vec<NativeRecoveryCandidateV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_native_recovery_candidates", error))?;
        native_recovery_candidates_on(&mut connection, after, limit).await
    }

    /// Every open native terminal Agent, whatever its provider, and Agents
    /// with an unfinished native attempt, in pages, each marked with whether
    /// `agent_native_recovery_candidates` lists it too. For the Host pass
    /// when a reader needs more than recovery's candidates.
    pub async fn agent_native_terminal_agents(
        &self,
        after: Option<&AgentIdV1>,
        limit: u32,
    ) -> Result<Vec<NativeTerminalAgentV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_native_terminal_agents", error))?;
        native_terminal_agents_on(&mut connection, after, limit, true).await
    }
}
