use super::{CLAIM_AGENT, CLAIMS, ClaimRow, decode};
use crate::error::{corrupt_identifier, map_sqlx, serialization};
use crate::{
    SqliteDomainStore, agent_runtime_close::EFFECTIVE_CLOSE, agent_timeline, checkpoint_bindings,
};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentInteractionBindingV1,
    AgentRuntimeTransitionRecordV1, DomainStoreErrorV1, OperationIdV1, WorkClaimRecordV1,
};
use sqlx::{AssertSqlSafe, Row};

pub struct ClaimRun {
    pub agent: AgentIdV1,
    pub operation: OperationIdV1,
    pub worker: bool,
    pub interrupted: bool,
    pub repository: Option<String>,
    pub runtime: ClaimRuntime,
}

pub enum ClaimRuntime {
    Terminal(Box<AgentCheckpointBindingAuthorityV1>),
    Chat {
        binding: Box<AgentInteractionBindingV1>,
        active: bool,
    },
    Resting,
    Ended,
    Unknown,
}

impl SqliteDomainStore {
    /// Resolve proof and historical sessions before grouping by issue. The
    /// public claim listing's page boundary must never split a group.
    pub async fn issue_claims(
        &self,
        repository: Option<&str>,
    ) -> Result<Vec<WorkClaimRecordV1>, DomainStoreErrorV1> {
        sqlx::query_as::<_, ClaimRow>(AssertSqlSafe(format!(
            "{CLAIMS} SELECT record_json, {CLAIM_AGENT}
             FROM claims WHERE (?1 IS NULL OR repository=?1)
             AND json_extract(record_json,'$.claim.issue') IS NOT NULL
             ORDER BY repository, holder, position"
        )))
        .bind(repository)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_work_claims", e))?
        .into_iter()
        .map(decode)
        .collect()
    }

    /// One lookup for the distinct agents, including children that have not
    /// made claims themselves. A parent may have no claim on its child's issue.
    pub async fn claim_runs(&self, agents: &[&str]) -> Result<Vec<ClaimRun>, DomainStoreErrorV1> {
        let ids = serde_json::to_string(agents).map_err(|e| serialization("claim agents", e))?;
        let children = crate::agent_spawn_lookup::CLAIM_CHILDREN;
        let active = agent_timeline::ACTIVE_TURN_SQL
            .replace("?1", "chat.interaction_session_id")
            .replace("?2", "chat.timeline_epoch");
        let query = format!(
            r#"
            SELECT e.agent_id AS planned_agent_id, e.operation_id, r.state,
                json_extract(r.receipt_json,'$.checkoutRegistration.instance.gitCommonDir') AS repository,
                (e.started_by_agent IS 1 OR
                    json_extract(r.receipt_json,'$.plan.request.parentAgent') IS NOT NULL OR
                    json_extract(r.receipt_json,'$.plan.request.parent') IS NOT NULL OR
                    json_extract(r.receipt_json,'$.plan.request.parentClient') IS NOT NULL)
                    AND NOT EXISTS ({children}) AS worker,
                selections.interaction_profile, selections.revision AS selected_revision,
                closes.state AS closing, transition.record_json AS transition_json,
                transition.state AS transition_state,
                {columns}, chat.*, EXISTS({active}) AS active,
                (SELECT lifecycle_state FROM agent_timeline_rows
                  WHERE interaction_session_id=chat.interaction_session_id AND timeline_epoch=chat.timeline_epoch
                    AND body_type='lifecycle' AND lifecycle_state IN ('session_ready','session_exited','session_failed')
                  ORDER BY sequence DESC LIMIT 1) AS latest
            FROM agent_spawn_events e
            LEFT JOIN agent_spawn_receipts r ON r.operation_id=e.operation_id
                AND CASE WHEN json_valid(r.receipt_json) THEN {valid} ELSE 0 END
            LEFT JOIN agent_runtime_selections selections ON selections.agent_id=r.planned_agent_id
            LEFT JOIN agent_runtime_closes closes ON {EFFECTIVE_CLOSE}
            LEFT JOIN (SELECT agent_id, record_json, state FROM agent_runtime_transitions
                       WHERE {active_transition}) transition ON transition.agent_id=selections.agent_id
            LEFT JOIN ({tables}) ON sb.agent_id=r.planned_agent_id
            LEFT JOIN agent_interaction_sessions chat ON chat.agent_id=r.planned_agent_id
            WHERE e.agent_id IN (SELECT value FROM json_each(?1))"#,
            active_transition = crate::agent_runtime_transition::ACTIVE_TRANSITION,
            valid = crate::agent_spawn::valid_start_receipt!(),
            columns = checkpoint_bindings::AUTHORITY_COLUMNS,
            tables = checkpoint_bindings::AUTHORITY_TABLES
        );
        let rows = sqlx::query(AssertSqlSafe(query))
            .bind(ids)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| map_sqlx("read_claim_runs", e))?;
        rows.into_iter()
            .map(|row| {
                let agent = AgentIdV1::new(row.get::<String, _>("planned_agent_id"))
                    .map_err(|e| corrupt_identifier("agent_id", e))?;
                let operation = OperationIdV1::new(row.get::<String, _>("operation_id"))
                    .map_err(|e| corrupt_identifier("operation_id", e))?;
                let state = row.get::<Option<&str>, _>("state");
                let interrupted = matches!(
                    state,
                    Some("failed" | "retry_required" | "manual_intervention_required")
                );
                let worker = row.get("worker");
                let repository = row.get("repository");
                let runtime = match (
                    row.get::<Option<&str>, _>("closing"),
                    row.get::<Option<&str>, _>("transition_json"),
                    row.get::<Option<&str>, _>("interaction_profile"),
                ) {
                    _ if state.is_none() => ClaimRuntime::Unknown,
                    (Some("stopped"), _, _) => ClaimRuntime::Ended,
                    (Some(_), _, _) => ClaimRuntime::Unknown,
                    (None, Some(json), _) => {
                        // A resting source has no live binding to probe. During other
                        // transitions the source alone cannot prove what's running.
                        match serde_json::from_str::<AgentRuntimeTransitionRecordV1>(json) {
                            Ok(t)
                                if t.intent.source.agent_id == agent
                                    && t.intent.source.revision
                                        == row.get::<i64, _>("selected_revision")
                                    && t.state.as_str()
                                        == row.get::<&str, _>("transition_state")
                                    && t.validate().is_ok()
                                    && t.is_resting() =>
                            {
                                ClaimRuntime::Resting
                            }
                            _ => ClaimRuntime::Unknown,
                        }
                    }
                    (None, None, Some("structured_protocol")) => {
                        let active = row.get("active");
                        if matches!(
                            row.get::<Option<&str>, _>("latest"),
                            Some("session_exited" | "session_failed")
                        ) {
                            ClaimRuntime::Ended
                        } else if let Ok(binding) = agent_timeline::binding_from_row(row) {
                            ClaimRuntime::Chat {
                                binding: Box::new(binding),
                                active,
                            }
                        } else {
                            ClaimRuntime::Unknown
                        }
                    }
                    _ => checkpoint_bindings::authority_from_row(&row)
                        .map_or(ClaimRuntime::Unknown, |authority| {
                            ClaimRuntime::Terminal(Box::new(authority))
                        }),
                };
                Ok(ClaimRun {
                    agent,
                    operation,
                    worker,
                    interrupted,
                    repository,
                    runtime,
                })
            })
            .collect()
    }
}
