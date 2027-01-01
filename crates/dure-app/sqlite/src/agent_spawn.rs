use std::collections::{BTreeSet, HashMap};

use dure_app::{
    AgentIdV1, AgentSpawnJournalEventBodyV1, AgentSpawnJournalEventV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStateV1, AgentSpawnParentV1, AgentSpawnPlanIntentDraftV1,
    AgentSpawnPlanTokenV1, AgentSpawnPlanV1, DomainStoreErrorV1, OperationEventIdV1, OperationIdV1,
    ProviderLaunchFeatureIdV1, create_agent_spawn_plan_from_defaults_v1,
    fold_agent_spawn_journal_v1, validate_agent_spawn_plan_intent_v1,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, corrupt_row, map_sqlx, serialization, storage};
use crate::schema::{begin_immediate, finish_transaction};
use crate::session_checkout::commit_or_rollback;
use crate::stored_projection::already_holds;

/// Only the fields Work needs before a runtime exists. Removal and retry
/// always read the full, validated journal under the agent lock.
#[derive(Debug, serde::Deserialize)]
pub struct RecentAgentStart {
    pub backend_id: String,
    pub state: AgentSpawnJournalStateV1,
    pub updated_at_ms: i64,
    pub stage: Option<dure_app::AgentSpawnStageV1>,
    pub code: Option<String>,
    pub launched: bool,
}

/// Start at the unique planned event. Even a missing or malformed receipt
/// can then be distinguished from an agent which has no Run.
macro_rules! valid_start_receipt {
    () => {
        r#"json_valid(r.receipt_json) AND r.plan_token = e.plan_token
        AND r.planned_agent_id = e.agent_id
        AND r.state = json_extract(r.receipt_json, '$.state')
        AND (r.state != 'failed' OR json_type(r.receipt_json, '$.terminalCode') = 'text')
        AND r.updated_at_ms = json_extract(r.receipt_json, '$.updatedAtMs')
        AND r.last_sequence = json_extract(r.receipt_json, '$.lastSequence')
        AND r.operation_id = json_extract(r.receipt_json, '$.operationId')"#
    };
}
pub(crate) use valid_start_receipt;

pub(crate) const RECENT_AGENT_START: &str = concat!(
    "SELECT CASE WHEN ",
    valid_start_receipt!(),
    r#"
    THEN json_object(
        'backend_id', json_extract(r.receipt_json, '$.plan.authority.backendId'),
        'state', r.state, 'updated_at_ms', r.updated_at_ms,
        'stage', json_extract(r.receipt_json, '$.recovery.stage'),
        'code', coalesce(json_extract(r.receipt_json, '$.terminalCode'),
                         json_extract(r.receipt_json, '$.recovery.error_code')),
        'launched', json(CASE WHEN EXISTS (
            SELECT 1 FROM json_each(r.receipt_json, '$.completed') AS step
            WHERE json_extract(step.value, '$.stage') IN ('runtime_launch','structured_launch')
        ) THEN 'true' ELSE 'false' END)
    ) END
    FROM agent_spawn_events e LEFT JOIN agent_spawn_receipts r ON r.operation_id = e.operation_id
    WHERE e.agent_id = ?1"#
);

impl SqliteDomainStore {
    /// Only the first plan can establish this fact. NULL leaves old starts
    /// and callers that supplied no origin to the existing parent rules.
    pub async fn agent_spawn_started_by_agent(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let origin: Option<i64> = sqlx::query_scalar(
            "SELECT started_by_agent FROM agent_spawn_events WHERE operation_id = ?1 AND sequence = 1",
        )
        .bind(operation_id.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_spawn_origin", error))?;
        match origin {
            None => Ok(false),
            Some(1) => Ok(true),
            Some(_) => Err(storage("corrupt_agent_spawn_event", "invalid start origin")),
        }
    }

    pub async fn recent_agent_start(
        &self,
        agent: &AgentIdV1,
    ) -> Result<Option<RecentAgentStart>, DomainStoreErrorV1> {
        let row: Option<Option<String>> = sqlx::query_scalar(RECENT_AGENT_START)
            .bind(agent.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_recent_agent_start", error))?;
        row.map(|value| {
            value
                .and_then(|text| serde_json::from_str(&text).ok())
                .ok_or_else(|| storage("corrupt_agent_spawn_receipt", "unreadable start in Work"))
        })
        .transpose()
    }
}

/// The launch features a Run's plan resolved from the provider launch
/// defaults, as its permission mode is, on the Run's own planned event: they
/// leave with the Run's record. They sit beside the plan rather than in it, so
/// every reader of the plan's contract reads it unchanged, and the Run's apply
/// launches with them however often it is retried.
pub(crate) const ADD_LAUNCH_FEATURES: &str =
    "ALTER TABLE agent_spawn_events ADD COLUMN launch_features_json TEXT";

/// Like launch features, origin belongs to the planned event. Version one
/// readers reject extra fields in the plan and verify its original token.
pub(crate) const ADD_STARTED_BY_AGENT: &str =
    "ALTER TABLE agent_spawn_events ADD COLUMN started_by_agent INTEGER";

/// The subfolder inside a checkout that a resumed Claude terminal Run starts
/// in (#2062). Frozen beside the plan at preview so every retry sends the same
/// Hmux create request, and omitted on plans recorded before this step.
pub(crate) const ADD_START_FOLDER: &str =
    "ALTER TABLE agent_spawn_events ADD COLUMN start_folder TEXT";

/// The Agent and the name each Run was planned with, as columns an index can
/// hold: a lookup by either would otherwise read every Run's JSON. Virtual, so
/// the JSON stays the only copy. A row whose JSON is not valid has none.
pub(crate) const ADD_PLANNED_AGENT_ID: &str = r#"
ALTER TABLE agent_spawn_receipts ADD COLUMN planned_agent_id TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(receipt_json)
        THEN json_extract(receipt_json, '$.plan.agentId')
    END
) VIRTUAL
"#;
pub(crate) const ADD_PLANNED_AGENT_NAME: &str = r#"
ALTER TABLE agent_spawn_receipts ADD COLUMN planned_agent_name TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(receipt_json)
        THEN json_extract(receipt_json, '$.plan.request.agentName')
    END
) VIRTUAL
"#;
pub(crate) const CREATE_PLANNED_AGENT_ID_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    agent_spawn_receipts_planned_agent_id ON agent_spawn_receipts(planned_agent_id)";
pub(crate) const CREATE_PLANNED_AGENT_NAME_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    agent_spawn_receipts_planned_agent_name ON agent_spawn_receipts(planned_agent_name)";
/// Covers Run state with the planned Agent ID and name so occupied-name reads
/// and failed-Run exclusions stay in the index instead of parsing every
/// `receipt_json` (#4890).
pub(crate) const CREATE_STATE_AGENT_NAME_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    agent_spawn_receipts_state_agent_name_idx \
    ON agent_spawn_receipts (state, planned_agent_id, planned_agent_name)";

/// The Runs whose operation ID (`?2`), Agent ID (a JSON array, `?3`) or name
/// (`?2` or `?4`) a selector equals, each found through its index.
pub(crate) const SELECTED_RECEIPTS: &str = r#"SELECT operation_id FROM agent_spawn_receipts
    WHERE (?1 IS NULL OR operation_id > ?1) AND operation_id IN (
        SELECT ?2
        UNION SELECT operation_id FROM agent_spawn_receipts
            INDEXED BY agent_spawn_receipts_planned_agent_id
            WHERE planned_agent_id IN (SELECT value FROM json_each(?3))
        UNION SELECT operation_id FROM agent_spawn_receipts
            INDEXED BY agent_spawn_receipts_planned_agent_name
            WHERE planned_agent_name IN (?2, ?4))
    ORDER BY operation_id LIMIT 65"#;

/// Optional facts recorded beside a plan without changing the strict journal record.
#[derive(Default)]
pub struct AgentSpawnOptions<'a> {
    pub start_folder: Option<&'a str>,
    pub work_level: Option<&'a dure_app::WorkLevelStartV1>,
}

/// Plans a Run. Like every journal append, it waits out a write lock held past
/// the busy timeout on the store's retry schedule; only the start is retried,
/// so `admit` still runs at most once.
pub(crate) async fn append_planned_resolving_provider_defaults<F>(
    store: &SqliteDomainStore,
    draft: AgentSpawnPlanIntentDraftV1,
    event_id: OperationEventIdV1,
    recorded_at_ms: i64,
    started_by_agent: bool,
    options: AgentSpawnOptions<'_>,
    admit: F,
) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1>
where
    F: FnOnce(AgentSpawnPlanV1) -> Result<AgentSpawnPlanV1, DomainStoreErrorV1>,
{
    let AgentSpawnOptions {
        start_folder,
        work_level: choice,
    } = options;
    validate_agent_spawn_plan_intent_v1(&draft).map_err(|error| {
        DomainStoreErrorV1::InvalidRecord {
            field: "agentSpawnPlan",
            reason: error.to_string(),
        }
    })?;
    let mut transaction = store
        .begin_immediate_with_retry("preview_agent_spawn")
        .await?;
    let result = async {
        if let Some(operation_id) =
            planned_operation_by_idempotency_key(&mut transaction, &draft.request.idempotency_key)
                .await?
        {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: format!(
                    "agent spawn key {:?} already belongs to operation {operation_id}",
                    draft.request.idempotency_key
                ),
            });
        }
        // An edit while the provider checks ran cannot authorize a different
        // choice. Compare only this level, under the plan's write lock.
        if let Some(choice) = choice {
            let current = crate::work_levels::read_on(&mut transaction).await?;
            if current.level_revisions.get(choice.request.kind.as_str())
                != Some(&choice.level_revision)
            {
                return Err(DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
                    code: "agent_spawn_revision_conflict",
                });
            }
        }
        let defaults = crate::provider_launch_defaults::read_on(&mut transaction).await?;
        let plan = create_agent_spawn_plan_from_defaults_v1(draft, &defaults).map_err(|error| {
            DomainStoreErrorV1::InvalidRecord {
                field: "agentSpawnPlan",
                reason: error.to_string(),
            }
        })?;
        let plan = admit(plan)?;
        plan.validate()
            .map_err(|error| DomainStoreErrorV1::InvalidRecord {
                field: "agentSpawnPlan",
                reason: error.to_string(),
            })?;
        let operation_id = plan.operation_id.clone();
        let start_folder = matches!(
            plan.launch,
            dure_app::AgentSpawnLaunchPlanV1::NativeCli { .. }
        )
        .then_some(start_folder)
        .flatten()
        .filter(|folder| !folder.is_empty());
        let features = defaults.launch_features(&plan.request.provider_id).clone();
        let event = AgentSpawnJournalEventV1 {
            event_id,
            operation_id: plan.operation_id.clone(),
            sequence: 1,
            plan_token: plan.plan_token.clone(),
            body: AgentSpawnJournalEventBodyV1::Planned {
                plan: Box::new(plan),
            },
            recorded_at_ms,
        };
        let receipt = append_event_on(&mut transaction, &event).await?;
        if let Some(choice) = choice {
            let document =
                serde_json::to_string(choice).map_err(|e| serialization("start choice", e))?;
            sqlx::query(
                "INSERT INTO agent_spawn_work_levels (operation_id, plan_sequence, selection_json) \
                 VALUES (?1, 1, ?2)",
            )
            .bind(operation_id.as_str())
            .bind(document)
            .execute(&mut *transaction)
            .await
            .map_err(|e| map_sqlx("save_start_choice", e))?;
        }
        if started_by_agent || !features.is_empty() || start_folder.is_some() {
            let features_json = (!features.is_empty())
                .then(|| serde_json::to_string(&features))
                .transpose()
                .map_err(|error| serialization("agent_spawn_launch_features", error))?;
            sqlx::query(
                "UPDATE agent_spawn_events SET launch_features_json = ?2, started_by_agent = ?3, start_folder = ?4 \
                 WHERE operation_id = ?1 AND sequence = 1",
            )
            .bind(operation_id.as_str())
            .bind(features_json)
            .bind(started_by_agent.then_some(true))
            .bind(start_folder)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("preview_agent_spawn", error))?;
        }
        Ok(receipt)
    }
    .await;
    commit_or_rollback(transaction, "preview_agent_spawn", result).await
}

/// The subfolder inside a checkout recorded at preview for Run `operation_id`,
/// or `None` when the Run starts at its workspace root or predates this field.
pub(crate) async fn start_folder(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
) -> Result<Option<String>, DomainStoreErrorV1> {
    let folder: Option<String> = sqlx::query_scalar(
        "SELECT start_folder FROM agent_spawn_events WHERE operation_id = ?1 AND sequence = 1",
    )
    .bind(operation_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_start_folder", error))?
    .flatten();
    Ok(folder.filter(|folder| !folder.is_empty()))
}

/// The launch features the plan of Run `operation_id` resolved; none for a Run
/// planned while none was on, or before launch features existed.
pub(crate) async fn launch_features(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
) -> Result<BTreeSet<ProviderLaunchFeatureIdV1>, DomainStoreErrorV1> {
    let features: Option<String> = sqlx::query_scalar(
        "SELECT launch_features_json FROM agent_spawn_events WHERE operation_id = ?1 AND sequence = 1",
    )
    .bind(operation_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_launch_features", error))?
    .flatten();
    features
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|error| serialization("agent_spawn_launch_features", error))
        .map(Option::unwrap_or_default)
}

/// Records one step of a Run. Each stage of an apply commits through here, so
/// a write lock held past the busy timeout waits on the store's retry schedule
/// instead of failing a Run whose worktree or session may already exist.
pub(crate) async fn append_event(
    store: &SqliteDomainStore,
    event: &AgentSpawnJournalEventV1,
) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1> {
    let mut transaction = store
        .begin_immediate_with_retry("append_agent_spawn_event")
        .await?;
    let result = append_event_on(&mut transaction, event).await;
    commit_or_rollback(transaction, "append_agent_spawn_event", result).await
}

/// Which Run records a catalog page holds.
#[derive(Clone, Copy, Debug)]
pub enum AgentSpawnListing<'a> {
    All,
    /// Runs whose operation ID, Agent ID or name equals this selector, or whose
    /// Agent somebody gave that name.
    Selected(&'a str),
    /// Runs still reporting to this exact Session.
    ChildrenOfSession(&'a AgentSpawnParentV1),
    /// Original launches by this Agent, directly or through its unique
    /// Session. Claim ownership survives notice transfers.
    StartedByAgent(&'a AgentIdV1),
    /// Runs whose notices this Agent receives now.
    ChildrenOfAgent(&'a AgentIdV1),
}

/// Durable catalog page, independent of runtime discovery and client panes.
/// Validate every returned receipt against its journal in one read snapshot.
pub(crate) async fn list_receipts(
    pool: &SqlitePool,
    after: Option<&OperationIdV1>,
    listing: AgentSpawnListing<'_>,
) -> Result<Vec<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    Ok(list_with_routes(pool, after, listing, false).await?.0)
}

impl crate::SqliteDomainStore {
    pub async fn child_receipts(
        &self,
        after: Option<&OperationIdV1>,
        listing: AgentSpawnListing<'_>,
    ) -> Result<
        (
            Vec<AgentSpawnJournalReceiptV1>,
            std::collections::BTreeMap<dure_app::AgentIdV1, dure_app::AgentIdV1>,
        ),
        DomainStoreErrorV1,
    > {
        list_with_routes(&self.pool, after, listing, true).await
    }
}

async fn list_with_routes(
    pool: &SqlitePool,
    after: Option<&OperationIdV1>,
    listing: AgentSpawnListing<'_>,
    include_routes: bool,
) -> Result<
    (
        Vec<AgentSpawnJournalReceiptV1>,
        std::collections::BTreeMap<dure_app::AgentIdV1, dure_app::AgentIdV1>,
    ),
    DomainStoreErrorV1,
> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("list_agent_spawn_receipts", error))?;
    begin_read(&mut connection, "list_agent_spawn_receipts").await?;
    let result = async {
        let ids = crate::agent_spawn_lookup::page_on(&mut connection, after, listing).await?;
        let mut receipts = Vec::with_capacity(ids.len());
        for id in ids {
            let id = OperationIdV1::new(id)
                .map_err(|error| corrupt_identifier("agent_spawn_receipts.operation_id", error))?;
            let receipt = validated_receipt_by_operation(&mut connection, &id)
                .await?
                .ok_or_else(|| storage("missing_agent_spawn_receipt", "catalog receipt missing"))?;
            receipts.push(receipt);
        }
        let routes = if include_routes {
            crate::SqliteDomainStore::notice_parents_on(&mut connection).await?
        } else {
            Default::default()
        };
        Ok((receipts, routes))
    }
    .await;
    finish_transaction(&mut connection, "list_agent_spawn_receipts", result).await
}

/// The Runs whose launch is over and left a child running: every succeeded
/// one, and one whose child was launched but whose first prompt failed. The
/// provider refused it, or whether it arrived is not known; the child runs
/// either way. A Run that is still launching is not one yet.
const LAUNCHED: &str = "(state = 'succeeded'
    OR (state = 'prompt_delivery_uncertain'
        AND json_extract(receipt_json, '$.recovery.error_code') IS NOT NULL)
    OR (state = 'retry_required'
        AND json_extract(receipt_json, '$.recovery.stage')
            IN ('prompt_delivery', 'structured_prompt_delivery')))";

/// Lightweight change watermark for [`LAUNCHED`] Run receipts, allowing
/// periodic readers to skip listing them when none was added or updated since
/// the previous refresh.
pub(crate) async fn launched_watermark(
    pool: &SqlitePool,
) -> Result<(i64, i64), DomainStoreErrorV1> {
    sqlx::query_as::<_, (i64, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*), COALESCE(MAX(updated_at_ms), 0) \
         FROM agent_spawn_receipts WHERE {LAUNCHED}"
    )))
    .fetch_one(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_watermark", error))
}

/// [`LAUNCHED`] Runs that recorded who started them, in operation order: the
/// agent Session or Agent here, or an agent of a computer that uses this
/// backend. The parent link is part of the Run's immutable request.
pub(crate) async fn parent_linked_operations(
    pool: &SqlitePool,
    after: Option<&OperationIdV1>,
    limit: u32,
) -> Result<Vec<OperationIdV1>, DomainStoreErrorV1> {
    let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        r#"SELECT operation_id FROM agent_spawn_receipts
           WHERE {LAUNCHED}
             AND (json_extract(receipt_json, '$.plan.request.parent') IS NOT NULL
               OR json_extract(receipt_json, '$.plan.request.parentAgent') IS NOT NULL
               OR json_extract(receipt_json, '$.plan.request.parentClient') IS NOT NULL)
             AND (?1 IS NULL OR operation_id > ?1)
           ORDER BY operation_id LIMIT ?2"#
    )))
    .bind(after.map(OperationIdV1::as_str))
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("list_parent_linked_agent_spawns", error))?;
    ids.into_iter()
        .map(|id| {
            OperationIdV1::new(id)
                .map_err(|error| corrupt_identifier("agent_spawn_receipts.operation_id", error))
        })
        .collect()
}

pub(crate) async fn receipt(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_agent_spawn_receipt", error))?;
    begin_read(&mut connection, "read_agent_spawn_receipt").await?;
    let result = validated_receipt_by_operation(&mut connection, operation_id).await;
    finish_transaction(&mut connection, "read_agent_spawn_receipt", result).await
}

pub(crate) async fn receipt_by_idempotency_key(
    pool: &SqlitePool,
    idempotency_key: &str,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_agent_spawn_receipt", error))?;
    begin_read(&mut connection, "read_agent_spawn_receipt").await?;
    let result = async {
        let event_owner = planned_operation_by_idempotency_key(&mut connection, idempotency_key)
            .await?;
        let projected = receipt_by_key(&mut connection, idempotency_key).await?;
        let operation_id = match (event_owner, projected) {
            (None, None) => return Ok(None),
            (Some(operation_id), None) => {
                return Err(storage(
                    "missing_agent_spawn_receipt",
                    format!(
                        "idempotency key {idempotency_key:?} belongs to operation {operation_id} but has no receipt"
                    ),
                ));
            }
            (None, Some(receipt)) => {
                return Err(storage(
                    "orphan_agent_spawn_receipt",
                    format!(
                        "idempotency key {idempotency_key:?} projects operation {} without a planned event",
                        receipt.operation_id
                    ),
                ));
            }
            (Some(operation_id), Some(receipt)) => {
                if receipt.operation_id != operation_id {
                    return Err(storage(
                        "stale_agent_spawn_receipt",
                        format!(
                            "idempotency key {idempotency_key:?} event and projection owners differ"
                        ),
                    ));
                }
                operation_id
            }
        };
        validated_receipt_by_operation(&mut connection, &operation_id).await
    }
    .await;
    finish_transaction(&mut connection, "read_agent_spawn_receipt", result).await
}

pub(crate) async fn receipt_by_agent_id(
    pool: &SqlitePool,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_agent_spawn_receipt", error))?;
    begin_read(&mut connection, "read_agent_spawn_receipt").await?;
    let result = receipt_by_agent_id_on(&mut connection, agent_id).await;
    finish_transaction(&mut connection, "read_agent_spawn_receipt", result).await
}

/// Whether the agent was started in a cloud of its provider. Only a candidate
/// needs its journal replayed.
pub(crate) async fn runs_in_cloud_on(
    connection: &mut SqliteConnection,
    agent: &AgentIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let candidate: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM agent_spawn_events
             WHERE agent_id = ?1 AND json_extract(body_json, '$.plan.request.worktree.kind') = 'cloud')"#,
    )
    .bind(agent.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("agent_runs_in_cloud", error))?;
    Ok(candidate
        && receipt_by_agent_id_on(connection, agent)
            .await?
            .is_some_and(|receipt| {
                matches!(
                    receipt.plan.request.worktree,
                    dure_app::AgentSpawnWorktreePolicyV1::Cloud { .. }
                )
            }))
}

pub(crate) async fn receipt_by_agent_id_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    let Some(operation_id) = planned_operation_by_agent_id(connection, agent_id).await? else {
        return Ok(None);
    };
    let receipt = validated_receipt_by_operation(connection, &operation_id).await?;
    if receipt
        .as_ref()
        .is_some_and(|receipt| &receipt.plan.agent_id != agent_id)
    {
        return Err(storage(
            "corrupt_agent_spawn_event",
            "agent index resolved a plan for another agent",
        ));
    }
    Ok(receipt)
}

pub(crate) async fn rebuild_receipts(pool: &SqlitePool) -> Result<usize, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("rebuild_agent_spawn_receipts", error))?;
    begin_immediate(&mut connection, "rebuild_agent_spawn_receipts").await?;
    let result = async {
        let events = load_all_events(&mut connection).await?;
        let mut streams: Vec<Vec<AgentSpawnJournalEventV1>> = Vec::new();
        for event in events {
            match streams.last_mut() {
                Some(stream)
                    if stream
                        .first()
                        .is_some_and(|first| first.operation_id == event.operation_id) =>
                {
                    stream.push(event);
                }
                _ => streams.push(vec![event]),
            }
        }

        let mut receipts = Vec::with_capacity(streams.len());
        let mut idempotency_owners = HashMap::<String, OperationIdV1>::new();
        let mut agent_owners = HashMap::<String, OperationIdV1>::new();
        for stream in streams {
            let receipt = fold(&stream)?;
            let idempotency_key = receipt.plan.request.idempotency_key.clone();
            if let Some(owner) =
                idempotency_owners.insert(idempotency_key.clone(), receipt.operation_id.clone())
            {
                if owner != receipt.operation_id {
                    return Err(DomainStoreErrorV1::IdempotencyConflict {
                        reason: format!(
                            "agent spawn key {idempotency_key:?} is claimed by operations {owner} and {}",
                            receipt.operation_id
                        ),
                    });
                }
            }
            let agent_id = receipt.plan.agent_id.as_str().to_owned();
            if let Some(owner) = agent_owners.insert(agent_id.clone(), receipt.operation_id.clone())
            {
                if owner != receipt.operation_id {
                    return Err(DomainStoreErrorV1::IdentityConflict {
                        entity: "agent_spawn_agent",
                        id: agent_id,
                        reason: format!(
                            "planned spawn is claimed by operations {owner} and {}",
                            receipt.operation_id
                        ),
                    });
                }
            }
            receipts.push(receipt);
        }

        let rows = receipts
            .iter()
            .map(stored_receipt)
            .collect::<Result<Vec<_>, _>>()?;
        if already_holds(
            &mut connection,
            STORED_RECEIPTS,
            &rows,
            "rebuild_agent_spawn_receipts",
        )
        .await?
        {
            return Ok(rows.len());
        }
        sqlx::query("DELETE FROM agent_spawn_receipts")
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("rebuild_agent_spawn_receipts", error))?;
        for row in &rows {
            write_receipt(&mut connection, row).await?;
        }
        Ok(receipts.len())
    }
    .await;
    finish_transaction(&mut connection, "rebuild_agent_spawn_receipts", result).await
}

async fn begin_read(
    connection: &mut SqliteConnection,
    operation: &'static str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query("BEGIN DEFERRED")
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx(operation, error))?;
    Ok(())
}

async fn append_event_on(
    connection: &mut SqliteConnection,
    event: &AgentSpawnJournalEventV1,
) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1> {
    if let Some(existing) = event_by_id(connection, &event.event_id).await? {
        if existing != *event {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: format!(
                    "agent spawn event id {} was replayed with a different payload",
                    event.event_id
                ),
            });
        }
        let events = events_for_operation(connection, &event.operation_id).await?;
        let receipt = fold(&events)?;
        persist_receipt(connection, &receipt).await?;
        return Ok(receipt);
    }

    if let Some(existing) =
        event_by_operation_sequence(connection, &event.operation_id, event.sequence).await?
    {
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: format!(
                "agent spawn operation {} sequence {} is already owned by event {}",
                event.operation_id, event.sequence, existing.event_id
            ),
        });
    }

    let idempotency_key = planned_idempotency_key(event);
    if let Some(idempotency_key) = idempotency_key {
        if let Some(owner) =
            planned_operation_by_idempotency_key(connection, idempotency_key).await?
        {
            if owner != event.operation_id {
                return Err(DomainStoreErrorV1::IdempotencyConflict {
                    reason: format!(
                        "agent spawn key {idempotency_key:?} already belongs to operation {owner}"
                    ),
                });
            }
        }
    }

    let agent_id = planned_agent_id(event);
    if let Some(agent_id) = agent_id {
        if let Some(owner) = planned_operation_by_agent_id(connection, agent_id).await? {
            if owner != event.operation_id {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "agent_spawn_agent",
                    id: agent_id.as_str().into(),
                    reason: format!("planned spawn already belongs to operation {owner}"),
                });
            }
        }
    }

    let mut events = events_for_operation(connection, &event.operation_id).await?;
    events.push(event.clone());
    events.sort_by_key(|candidate| candidate.sequence);
    let receipt = fold(&events)?;
    let body_json = serde_json::to_string(&event.body)
        .map_err(|error| serialization("agent_spawn_event", error))?;

    sqlx::query(
        r#"
        INSERT INTO agent_spawn_events (
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            agent_id,
            body_json,
            recorded_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        "#,
    )
    .bind(event.event_id.as_str())
    .bind(event.operation_id.as_str())
    .bind(i64::from(event.sequence))
    .bind(event.plan_token.as_str())
    .bind(idempotency_key)
    .bind(agent_id.map(AgentIdV1::as_str))
    .bind(body_json)
    .bind(event.recorded_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("append_agent_spawn_event", error))?;
    persist_receipt(connection, &receipt).await?;
    // The continuation can hold both a transition and a close. Keep those
    // journals out of the future every spawn append carries, even a preview.
    if receipt
        .plan
        .request
        .provider_conversation_ref
        .as_option()
        .is_some()
        && matches!(
            event.body,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                evidence: dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { .. },
                ..
            }
        )
    {
        Box::pin(crate::agent_runtime_transition::continuation::continued_on(
            connection, &receipt,
        ))
        .await?;
    }
    if receipt.state == AgentSpawnJournalStateV1::Failed {
        crate::agent_start_names::forget_on(connection, &receipt.plan.agent_id).await?;
    }
    Ok(receipt)
}

fn planned_idempotency_key(event: &AgentSpawnJournalEventV1) -> Option<&str> {
    match &event.body {
        AgentSpawnJournalEventBodyV1::Planned { plan } => {
            Some(plan.request.idempotency_key.as_str())
        }
        _ => None,
    }
}

fn planned_agent_id(event: &AgentSpawnJournalEventV1) -> Option<&AgentIdV1> {
    match &event.body {
        AgentSpawnJournalEventBodyV1::Planned { plan } => Some(&plan.agent_id),
        _ => None,
    }
}

/// A receipt's columns, in the order [`STORED_RECEIPTS`] reads them.
type StoredReceipt = (String, String, String, String, i64, String, i64, i64);

/// Every receipt, in the order the events are folded in.
const STORED_RECEIPTS: &str = r#"
    SELECT
        operation_id,
        idempotency_key,
        plan_token,
        state,
        last_sequence,
        receipt_json,
        created_at_ms,
        updated_at_ms
    FROM agent_spawn_receipts
    ORDER BY operation_id
"#;

fn stored_receipt(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<StoredReceipt, DomainStoreErrorV1> {
    Ok((
        receipt.operation_id.as_str().into(),
        receipt.plan.request.idempotency_key.clone(),
        receipt.plan.plan_token.as_str().into(),
        state_name(&receipt.state).into(),
        i64::from(receipt.last_sequence),
        serde_json::to_string(receipt)
            .map_err(|error| serialization("agent_spawn_receipt", error))?,
        receipt.created_at_ms,
        receipt.updated_at_ms,
    ))
}

async fn persist_receipt(
    connection: &mut SqliteConnection,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), DomainStoreErrorV1> {
    write_receipt(connection, &stored_receipt(receipt)?).await
}

async fn write_receipt(
    connection: &mut SqliteConnection,
    row: &StoredReceipt,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        r#"
        INSERT INTO agent_spawn_receipts (
            operation_id,
            idempotency_key,
            plan_token,
            state,
            last_sequence,
            receipt_json,
            created_at_ms,
            updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(operation_id) DO UPDATE SET
            idempotency_key = excluded.idempotency_key,
            plan_token = excluded.plan_token,
            state = excluded.state,
            last_sequence = excluded.last_sequence,
            receipt_json = excluded.receipt_json,
            created_at_ms = excluded.created_at_ms,
            updated_at_ms = excluded.updated_at_ms
        "#,
    )
    .bind(&row.0)
    .bind(&row.1)
    .bind(&row.2)
    .bind(&row.3)
    .bind(row.4)
    .bind(&row.5)
    .bind(row.6)
    .bind(row.7)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("persist_agent_spawn_receipt", error))?;
    Ok(())
}

pub(crate) async fn validated_receipt_by_operation(
    connection: &mut SqliteConnection,
    operation_id: &OperationIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    let events = events_for_operation(connection, operation_id).await?;
    if events.is_empty() {
        if receipt_by_operation(connection, operation_id)
            .await?
            .is_some()
        {
            return Err(storage(
                "orphan_agent_spawn_receipt",
                format!("operation {operation_id} has a receipt but no events"),
            ));
        }
        return Ok(None);
    }
    let folded = fold(&events)?;
    let stored = receipt_by_operation(connection, operation_id)
        .await?
        .ok_or_else(|| {
            storage(
                "missing_agent_spawn_receipt",
                format!("operation {operation_id} has events but no receipt"),
            )
        })?;
    if stored != folded {
        return Err(storage(
            "stale_agent_spawn_receipt",
            format!("operation {operation_id} projection differs from its event stream"),
        ));
    }
    Ok(Some(stored))
}

async fn receipt_by_operation(
    connection: &mut SqliteConnection,
    operation_id: &OperationIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    receipt_row(
        sqlx::query(
            r#"
            SELECT
                operation_id,
                idempotency_key,
                plan_token,
                state,
                last_sequence,
                receipt_json,
                created_at_ms,
                updated_at_ms
            FROM agent_spawn_receipts
            WHERE operation_id = ?1
            "#,
        )
        .bind(operation_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_spawn_receipt", error))?,
    )
}

async fn receipt_by_key(
    connection: &mut SqliteConnection,
    idempotency_key: &str,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    receipt_row(
        sqlx::query(
            r#"
            SELECT
                operation_id,
                idempotency_key,
                plan_token,
                state,
                last_sequence,
                receipt_json,
                created_at_ms,
                updated_at_ms
            FROM agent_spawn_receipts
            WHERE idempotency_key = ?1
            "#,
        )
        .bind(idempotency_key)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_spawn_receipt", error))?,
    )
}

fn receipt_row(
    row: Option<SqliteRow>,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    row.map(receipt_from_row).transpose()
}

async fn planned_operation_by_idempotency_key(
    connection: &mut SqliteConnection,
    idempotency_key: &str,
) -> Result<Option<OperationIdV1>, DomainStoreErrorV1> {
    let operation_id: Option<String> = sqlx::query_scalar(
        "SELECT operation_id FROM agent_spawn_events WHERE idempotency_key = ?1",
    )
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_event", error))?;
    operation_id
        .map(|value| {
            OperationIdV1::new(value)
                .map_err(|error| corrupt_identifier("agent_spawn_events.operation_id", error))
        })
        .transpose()
}

async fn planned_operation_by_agent_id(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<OperationIdV1>, DomainStoreErrorV1> {
    let operation_id: Option<String> =
        sqlx::query_scalar("SELECT operation_id FROM agent_spawn_events WHERE agent_id = ?1")
            .bind(agent_id.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_spawn_event", error))?;
    operation_id
        .map(|value| {
            OperationIdV1::new(value)
                .map_err(|error| corrupt_identifier("agent_spawn_events.operation_id", error))
        })
        .transpose()
}

async fn event_by_id(
    connection: &mut SqliteConnection,
    event_id: &OperationEventIdV1,
) -> Result<Option<AgentSpawnJournalEventV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            agent_id,
            body_json,
            recorded_at_ms
        FROM agent_spawn_events
        WHERE event_id = ?1
        "#,
    )
    .bind(event_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_event", error))?;
    row.map(event_from_row).transpose()
}

async fn event_by_operation_sequence(
    connection: &mut SqliteConnection,
    operation_id: &OperationIdV1,
    sequence: u32,
) -> Result<Option<AgentSpawnJournalEventV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            agent_id,
            body_json,
            recorded_at_ms
        FROM agent_spawn_events
        WHERE operation_id = ?1 AND sequence = ?2
        "#,
    )
    .bind(operation_id.as_str())
    .bind(i64::from(sequence))
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_event", error))?;
    row.map(event_from_row).transpose()
}

async fn events_for_operation(
    connection: &mut SqliteConnection,
    operation_id: &OperationIdV1,
) -> Result<Vec<AgentSpawnJournalEventV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            agent_id,
            body_json,
            recorded_at_ms
        FROM agent_spawn_events
        WHERE operation_id = ?1
        ORDER BY sequence
        "#,
    )
    .bind(operation_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_events", error))?;
    rows.into_iter().map(event_from_row).collect()
}

async fn load_all_events(
    connection: &mut SqliteConnection,
) -> Result<Vec<AgentSpawnJournalEventV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            agent_id,
            body_json,
            recorded_at_ms
        FROM agent_spawn_events
        ORDER BY operation_id, sequence
        "#,
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_spawn_events", error))?;
    rows.into_iter().map(event_from_row).collect()
}

fn event_from_row(row: SqliteRow) -> Result<AgentSpawnJournalEventV1, DomainStoreErrorV1> {
    let sequence: i64 = row
        .try_get("sequence")
        .map_err(|error| corrupt_row("agent_spawn_events", error))?;
    let sequence = u32::try_from(sequence)
        .map_err(|_| storage("corrupt_agent_spawn_event", "event sequence is outside u32"))?;
    let body_json: String = row
        .try_get("body_json")
        .map_err(|error| corrupt_row("agent_spawn_events", error))?;
    let body: AgentSpawnJournalEventBodyV1 = serde_json::from_str(&body_json)
        .map_err(|error| serialization("agent_spawn_event", error))?;
    let stored_idempotency_key: Option<String> = row
        .try_get("idempotency_key")
        .map_err(|error| corrupt_row("agent_spawn_events", error))?;
    let expected_idempotency_key = match &body {
        AgentSpawnJournalEventBodyV1::Planned { plan } if sequence == 1 => {
            Some(plan.request.idempotency_key.as_str())
        }
        _ => None,
    };
    if stored_idempotency_key.as_deref() != expected_idempotency_key {
        return Err(storage(
            "corrupt_agent_spawn_event",
            "idempotency index differs from the planned event body",
        ));
    }
    let stored_agent_id: Option<String> = row
        .try_get("agent_id")
        .map_err(|error| corrupt_row("agent_spawn_events", error))?;
    let expected_agent_id = match &body {
        AgentSpawnJournalEventBodyV1::Planned { plan } if sequence == 1 => {
            Some(plan.agent_id.as_str())
        }
        _ => None,
    };
    if stored_agent_id.as_deref() != expected_agent_id {
        return Err(storage(
            "corrupt_agent_spawn_event",
            "agent index differs from the planned event body",
        ));
    }
    Ok(AgentSpawnJournalEventV1 {
        event_id: OperationEventIdV1::new(
            row.try_get::<String, _>("event_id")
                .map_err(|error| corrupt_row("agent_spawn_events", error))?,
        )
        .map_err(|error| corrupt_identifier("agent_spawn_events.event_id", error))?,
        operation_id: OperationIdV1::new(
            row.try_get::<String, _>("operation_id")
                .map_err(|error| corrupt_row("agent_spawn_events", error))?,
        )
        .map_err(|error| corrupt_identifier("agent_spawn_events.operation_id", error))?,
        sequence,
        plan_token: AgentSpawnPlanTokenV1::new(
            row.try_get::<String, _>("plan_token")
                .map_err(|error| corrupt_row("agent_spawn_events", error))?,
        )
        .map_err(|error| corrupt_identifier("agent_spawn_events.plan_token", error))?,
        body,
        recorded_at_ms: row
            .try_get("recorded_at_ms")
            .map_err(|error| corrupt_row("agent_spawn_events", error))?,
    })
}

fn receipt_from_row(row: SqliteRow) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1> {
    let receipt_json: String = row
        .try_get("receipt_json")
        .map_err(|error| corrupt_row("agent_spawn_receipts", error))?;
    let receipt: AgentSpawnJournalReceiptV1 = serde_json::from_str(&receipt_json)
        .map_err(|error| serialization("agent_spawn_receipt", error))?;
    let stored_identity = (
        row.try_get::<String, _>("operation_id")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
        row.try_get::<String, _>("idempotency_key")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
        row.try_get::<String, _>("plan_token")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
        row.try_get::<String, _>("state")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
        row.try_get::<i64, _>("last_sequence")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
        row.try_get::<i64, _>("created_at_ms")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
        row.try_get::<i64, _>("updated_at_ms")
            .map_err(|error| corrupt_row("agent_spawn_receipts", error))?,
    );
    let receipt_identity = (
        receipt.operation_id.as_str().to_owned(),
        receipt.plan.request.idempotency_key.clone(),
        receipt.plan.plan_token.as_str().to_owned(),
        state_name(&receipt.state).to_owned(),
        i64::from(receipt.last_sequence),
        receipt.created_at_ms,
        receipt.updated_at_ms,
    );
    if stored_identity != receipt_identity {
        return Err(storage(
            "corrupt_agent_spawn_receipt",
            "receipt projection columns do not match receipt_json",
        ));
    }
    Ok(receipt)
}

fn state_name(state: &AgentSpawnJournalStateV1) -> &'static str {
    match state {
        AgentSpawnJournalStateV1::Applying => "applying",
        AgentSpawnJournalStateV1::ReadyToSucceed => "ready_to_succeed",
        AgentSpawnJournalStateV1::InspectBeforeRetry => "inspect_before_retry",
        AgentSpawnJournalStateV1::RetryRequired => "retry_required",
        AgentSpawnJournalStateV1::PromptDeliveryUncertain => "prompt_delivery_uncertain",
        AgentSpawnJournalStateV1::Succeeded => "succeeded",
        AgentSpawnJournalStateV1::Failed => "failed",
        AgentSpawnJournalStateV1::ManualInterventionRequired => "manual_intervention_required",
    }
}

fn fold(
    events: &[AgentSpawnJournalEventV1],
) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1> {
    fold_agent_spawn_journal_v1(events).map_err(|error| DomainStoreErrorV1::InvalidEventStream {
        reason: error.to_string(),
    })
}

/// The immutable part of a Run plan needed to identify a start's author.
/// Skip the runtime, provider defaults and stages when reading many Runs.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunParentage {
    pub operation_id: OperationIdV1,
    pub agent_id: AgentIdV1,
    pub authority: dure_app::AgentSpawnAuthorityV1,
    pub request: dure_app::AgentSpawnPreviewRequestV1,
}

impl SqliteDomainStore {
    /// A missing receipt or one that disagrees with the planned event
    /// cannot establish who wrote a note. Drive the read from receipts,
    /// probing only the first event instead of scanning the event journal.
    pub async fn parented_runs(&self) -> Result<Vec<RunParentage>, DomainStoreErrorV1> {
        let plans: Vec<String> = sqlx::query_scalar(
            r#"SELECT json_extract(r.receipt_json, '$.plan')
               FROM agent_spawn_receipts r
               WHERE json_valid(r.receipt_json)
                 AND (json_extract(r.receipt_json, '$.plan.request.parentAgent') IS NOT NULL
                   OR json_extract(r.receipt_json, '$.plan.request.parentClient') IS NOT NULL)
                 AND r.operation_id = json_extract(r.receipt_json, '$.plan.operationId')
                 AND r.idempotency_key = json_extract(r.receipt_json, '$.plan.request.idempotencyKey')
                 AND EXISTS (
                     SELECT 1 FROM agent_spawn_events e
                     WHERE e.operation_id = r.operation_id AND e.sequence = 1
                       AND e.plan_token = r.plan_token AND e.idempotency_key = r.idempotency_key
                       AND e.agent_id = json_extract(r.receipt_json, '$.plan.agentId')
                       AND json_valid(e.body_json)
                       AND json_extract(e.body_json, '$.plan') = json_extract(r.receipt_json, '$.plan')
                 )"#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_parented_runs", error))?;
        Ok(plans
            .iter()
            .filter_map(|plan| serde_json::from_str(plan).ok())
            .collect())
    }

    /// When the manager feed opens, scan each Run receipt once for child
    /// IDs. No index covers this filter. An open runtime can outlive any Run
    /// outcome. Before launch, offer a failure for one day, or a held folder
    /// until it is answered.
    /// Clients verify the link and runtime or failure.
    pub async fn current_run_children(&self) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        use crate::agent_runtime_close::EFFECTIVE_CLOSE;
        let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            r#"SELECT planned_agent_id FROM agent_spawn_receipts
               WHERE CASE WHEN json_valid(receipt_json) THEN
                 (json_extract(receipt_json, '$.plan.request.parentAgent') IS NOT NULL
                   OR json_extract(receipt_json, '$.plan.request.parentClient') IS NOT NULL
                   OR json_extract(receipt_json, '$.plan.request.parent') IS NOT NULL)
                 AND (EXISTS (
                    SELECT 1 FROM agent_runtime_selections AS selections
                    WHERE selections.agent_id = planned_agent_id
                      AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}))
                   OR (state = 'retry_required' AND json_extract(receipt_json, '$.recovery.stage')
                       IN ('worktree', 'runtime_launch', 'structured_launch')
                       AND (updated_at_ms > unixepoch('now', '-1 day', 'subsec') * 1000
                         OR EXISTS (SELECT 1 FROM held_agent_starts AS held
                                    WHERE held.operation_id = agent_spawn_receipts.operation_id))))
                 END"#
        )))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_current_run_children", error))?;
        ids.into_iter()
            .map(|id| {
                AgentIdV1::new(id)
                    .map_err(|error| corrupt_identifier("agent_spawn_receipts.agent_id", error))
            })
            .collect()
    }

    /// [`runs_in_cloud_on`], for a caller without a connection of its own.
    pub async fn agent_runs_in_cloud(&self, agent: &AgentIdV1) -> Result<bool, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("agent_runs_in_cloud", error))?;
        begin_read(&mut connection, "agent_runs_in_cloud").await?;
        let result = runs_in_cloud_on(&mut connection, agent).await;
        finish_transaction(&mut connection, "agent_runs_in_cloud", result).await
    }

    /// A Codex task limit has no reset time. Leave the login out for ten
    /// minutes from the failure itself, even if its agent has since been
    /// removed. This says nothing about whether Codex received that task.
    pub async fn codex_cloud_task_limited(
        &self,
        login: &dure_app::AgentExecutionProfileV1,
        now: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        use dure_app::AgentExecutionProfileV1::*;
        let generation = match login {
            ProviderDefault => None,
            CredentialReference {
                credential_generation: Some(id),
                ..
            } => Some(id),
            CredentialReference { .. } => return Ok(false),
        };
        sqlx::query_scalar(
            r#"SELECT EXISTS (
                SELECT 1 FROM agent_spawn_receipts r JOIN agent_spawn_events e USING (operation_id)
                WHERE r.updated_at_ms > ?1 AND e.recorded_at_ms > ?1 AND e.recorded_at_ms <= ?2
                  AND json_extract(e.body_json, '$.kind') = 'stage_failed'
                  AND json_extract(e.body_json, '$.stage') = 'structured_prompt_delivery'
                  AND json_extract(e.body_json, '$.error_code') = 'cloud_task_limit'
                  AND json_extract(r.receipt_json, '$.plan.request.providerId') = 'codex'
                  AND json_extract(r.receipt_json, '$.plan.request.worktree.kind') = 'cloud'
                  AND json_extract(r.receipt_json, '$.plan.request.executionProfile.credential_generation') IS ?3
                  AND (json_extract(r.receipt_json, '$.plan.request.executionProfile.kind') = 'provider_default') = (?3 IS NULL)
            )"#,
        )
        .bind(now.saturating_sub(10 * 60 * 1000))
        .bind(now)
        .bind(generation)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("codex_cloud_task_limited", error))
    }

    /// Why the cloud took nothing of this start; see `refused_cloud_start_v1`.
    /// None once its agent got a message that isn't the start's own, which can
    /// have brought the task there after all.
    pub async fn refused_cloud_start(
        &self,
        start: &AgentSpawnJournalReceiptV1,
    ) -> Result<Option<String>, DomainStoreErrorV1> {
        let failed = |error| map_sqlx("refused_cloud_start", error);
        let mut connection = self.pool.acquire().await.map_err(failed)?;
        let events = events_for_operation(&mut connection, &start.operation_id).await?;
        let Some(refused) = dure_app::refused_cloud_start_v1(&events) else {
            return Ok(None);
        };
        let messages: i64 = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM agent_turn_effects WHERE interaction_session_id = chat.interaction_session_id) \
                  + (SELECT COUNT(*) FROM agent_queued_turns WHERE interaction_session_id = chat.interaction_session_id AND state = 'queued') \
             FROM agent_interaction_sessions AS chat WHERE chat.agent_id = ?1",
        )
        .bind(start.plan.agent_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(failed)?
        .unwrap_or(0);
        Ok((messages <= refused.own_messages).then(|| refused.code.to_owned()))
    }

    /// Whether a Run of this project started in the provider's cloud before,
    /// with whatever login.
    pub async fn ran_in_cloud(
        &self,
        provider: &dure_app::ProviderIdV1,
        project: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            r#"SELECT EXISTS (SELECT 1 FROM agent_spawn_receipts WHERE state = 'succeeded'
                  AND json_extract(receipt_json, '$.plan.request.worktree.kind') = 'cloud'
                  AND json_extract(receipt_json, '$.plan.request.projectId') = ?2
                  AND json_extract(receipt_json, '$.plan.request.providerId') = ?1)"#,
        )
        .bind(provider.as_str())
        .bind(project)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("ran_in_cloud", error))
    }

    /// For a project, select its last successful Cloud Run, including Default.
    /// Otherwise, select up to ten different recently used non-default environments.
    /// As with listing, the index selects candidates and the journal proves them.
    pub async fn recent_cloud_runs(
        &self,
        provider: &dure_app::ProviderIdV1,
        login: &dure_app::AgentExecutionProfileV1,
        project: Option<&str>,
    ) -> Result<Vec<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
        let dure_app::AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation: Some(generation),
        } = login
        else {
            return Ok(vec![]);
        };
        let ids: Vec<String> = sqlx::query_scalar(
            r#"SELECT operation_id FROM (
                SELECT operation_id, created_at_ms,
                    row_number() OVER (
                        PARTITION BY json_extract(receipt_json, '$.plan.request.worktree.environmentId')
                        ORDER BY created_at_ms DESC, operation_id DESC
                    ) AS by_environment
                FROM agent_spawn_receipts WHERE state = 'succeeded'
                  AND json_extract(receipt_json, '$.plan.request.worktree.kind') = 'cloud'
                  AND ((?4 IS NULL AND json_extract(receipt_json, '$.plan.request.worktree.environmentId') IS NOT NULL)
                    OR json_extract(receipt_json, '$.plan.request.projectId') = ?4)
                  AND json_extract(receipt_json, '$.plan.request.providerId') = ?1
                  AND json_extract(receipt_json, '$.plan.request.executionProfile.reference_id') = ?2
                  AND json_extract(receipt_json, '$.plan.request.executionProfile.credential_generation') = ?3
            ) WHERE by_environment = 1 ORDER BY created_at_ms DESC, operation_id DESC LIMIT ?5"#,
        ).bind(provider.as_str()).bind(reference_id).bind(generation).bind(project)
            .bind(if project.is_some() { 1 } else { 10 })
            .fetch_all(&self.pool).await.map_err(|error| map_sqlx("recent_cloud_runs", error))?;
        let mut runs = Vec::with_capacity(ids.len());
        for id in ids {
            let id = OperationIdV1::new(id)
                .map_err(|error| corrupt_identifier("agent_spawn_receipts.operation_id", error))?;
            if let Some(run) = receipt(&self.pool, &id).await?
                && run.state == AgentSpawnJournalStateV1::Succeeded
                && &run.plan.request.provider_id == provider
                && &run.plan.request.execution_profile == login
                && project.is_none_or(|id| run.plan.request.project_id.as_str() == id)
            {
                runs.push(run);
            }
        }
        Ok(runs)
    }
}
