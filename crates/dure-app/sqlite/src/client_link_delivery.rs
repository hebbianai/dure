//! What this computer keeps about delivering remote backends' messages
//! (#1799, slice 3c): the agents it introduced to each profile's backend,
//! the Runs they started there (slice 4), and what became of each entry it
//! read.

use dure_app::{
    AgentIdV1, CLIENT_LINK_MAX_AGENTS_NAMED_V1, CLIENT_LINK_MAX_INTRODUCTIONS_PER_PROFILE_V1,
    CLIENT_LINK_MAX_RUNS_PER_PROFILE_V1, ClientLinkDeliveryOutcomeV1, ClientLinkDeliveryV1,
    ClientLinkIntroductionV1, ClientLinkRunV1, DomainStoreErrorV1, OperationIdV1, agent_name_key,
};
use sqlx::SqliteConnection;
use std::collections::BTreeMap;

use crate::SqliteDomainStore;
use crate::agent_queue::not_unconfirmed_fallback_sql;
use crate::agent_runtime_removal::completed_removal_predicate;
use crate::error::{corrupt_identifier, map_sqlx};
use crate::remote_servers::{agent_ids_json, agent_pairs, forget_ended_servers};

pub(crate) const AGENTS_NAMED_SQL: &str = concat!(
    "SELECT agent_id, display_name, given_name FROM agents ",
    "WHERE NOT EXISTS (",
    " SELECT 1 FROM agent_runtime_closes AS closed ",
    " INDEXED BY agent_runtime_closes_completed_removal_idx ",
    " WHERE closed.agent_id = agents.agent_id AND ",
    completed_removal_predicate!("closed.removal_json"),
    ") ORDER BY agent_id",
);

pub(crate) const AGENTS_WITH_ID_BEGINNING_SQL: &str = concat!(
    "SELECT agent_id FROM agents ",
    "WHERE agent_id >= ?1 AND agent_id < ?2 ",
    "AND NOT EXISTS (",
    " SELECT 1 FROM agent_runtime_closes AS closed ",
    " INDEXED BY agent_runtime_closes_completed_removal_idx ",
    " WHERE closed.agent_id = agents.agent_id AND ",
    completed_removal_predicate!("closed.removal_json"),
    ") ORDER BY agent_id LIMIT ?3",
);

/// The first string after every string that starts with `prefix`, for a
/// range that an index serves: `prefix` with its last byte one higher. Every
/// prefix here ends in `.` or `-`.
fn after_all(prefix: &str) -> String {
    let mut bytes = prefix.as_bytes().to_vec();
    if let Some(last) = bytes.last_mut() {
        *last += 1;
    }
    String::from_utf8(bytes).unwrap_or_default()
}

fn count_queued_inputs_sql() -> String {
    let eligible = not_unconfirmed_fallback_sql(5);
    format!(
        "SELECT COUNT(*) FROM agent_queued_turns AS queued \
    INDEXED BY agent_queued_turns_client_message_id \
    WHERE client_message_id >= ?1 AND client_message_id < ?2 \
      AND (substr(client_message_id, -length(?3)) = ?3 \
        OR substr(client_message_id, -length(?4)) = ?4) \
      AND state = 'queued' AND {eligible}"
    )
}

pub(crate) const CREATE_INTRODUCTIONS: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_introductions (
    profile_id TEXT NOT NULL,
    backend_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    introduced_at_ms INTEGER NOT NULL,
    PRIMARY KEY (profile_id, backend_id, agent_id)
)
"#;

/// The Runs this computer's agents started on each profile's backend, by
/// the operation that backend gave them (schema 73).
pub(crate) const CREATE_RUNS: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_runs (
    profile_id TEXT NOT NULL,
    backend_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    parent_agent_id TEXT NOT NULL,
    child_agent_id TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY (profile_id, backend_id, operation_id)
)
"#;

pub(crate) const CREATE_DELIVERIES: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_deliveries (
    digest TEXT PRIMARY KEY NOT NULL,
    profile_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('delivered', 'not_delivered')),
    decided_at_ms INTEGER NOT NULL
)
"#;

pub(crate) const CREATE_DELIVERIES_DECIDED_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS client_link_deliveries_decided
    ON client_link_deliveries (decided_at_ms)
"#;

/// Finds an inbox Message by its interaction ID alone, whichever Dispatch
/// it is under: a delivered entry's Message, whoever got it.
pub(crate) const CREATE_INTERACTION_ID_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS workflow_interactions_interaction_id
    ON workflow_interactions (interaction_id)
"#;

/// Finds queued conversation input by its ID alone, whichever conversation
/// it is in.
pub(crate) const CREATE_QUEUED_INPUT_ID_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS agent_queued_turns_client_message_id
    ON agent_queued_turns (client_message_id)
"#;

pub(crate) const CREATE_ALL: [&str; 5] = [
    CREATE_INTRODUCTIONS,
    CREATE_DELIVERIES,
    CREATE_DELIVERIES_DECIDED_INDEX,
    CREATE_INTERACTION_ID_INDEX,
    CREATE_QUEUED_INPUT_ID_INDEX,
];

/// Forgets the Runs recorded for `profile_id`: its consent was withdrawn,
/// so a consent given again doesn't bring them back. Runs in the caller's
/// transaction.
pub(crate) async fn forget_client_link_runs(
    connection: &mut SqliteConnection,
    profile_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query("DELETE FROM client_link_runs WHERE profile_id = ?1")
        .bind(profile_id)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("forget_client_link_runs", error))?;
    Ok(())
}

/// Forget what is kept for a profile beside its consent: who was introduced to
/// its backend, the Runs started there and the ID of its server. For each
/// `[profile, until]` in `?1`: what was kept until then, or after `?2`, which
/// is now: by a clock that was ahead, and no telling when.
const FORGET_REMOVED: [&str; 3] = [
    "DELETE FROM client_link_introductions WHERE EXISTS ( \
       SELECT 1 FROM json_each(?1) WHERE json_extract(value, '$[0]') = profile_id \
         AND (introduced_at_ms <= json_extract(value, '$[1]') OR introduced_at_ms > ?2))",
    "DELETE FROM client_link_runs WHERE EXISTS ( \
       SELECT 1 FROM json_each(?1) WHERE json_extract(value, '$[0]') = profile_id \
         AND (recorded_at_ms <= json_extract(value, '$[1]') OR recorded_at_ms > ?2))",
    "DELETE FROM remote_servers WHERE EXISTS ( \
       SELECT 1 FROM json_each(?1) WHERE json_extract(value, '$[0]') = profile_id \
         AND (recorded_at_ms <= json_extract(value, '$[1]') OR recorded_at_ms > ?2))",
];

/// The same, for every profile that isn't in `?1`.
const FORGET_OTHERS: [&str; 3] = [
    "DELETE FROM client_link_introductions \
     WHERE profile_id NOT IN (SELECT value FROM json_each(?1))",
    "DELETE FROM client_link_runs \
     WHERE profile_id NOT IN (SELECT value FROM json_each(?1))",
    "DELETE FROM remote_servers \
     WHERE profile_id NOT IN (SELECT value FROM json_each(?1))",
];

fn outcome_name(outcome: ClientLinkDeliveryOutcomeV1) -> &'static str {
    match outcome {
        ClientLinkDeliveryOutcomeV1::Delivered => "delivered",
        ClientLinkDeliveryOutcomeV1::NotDelivered => "not_delivered",
    }
}

impl SqliteDomainStore {
    /// Records that `introduction`'s agent was introduced to its profile's
    /// backend, now. Past the bound, the profile's oldest introduction is
    /// forgotten.
    pub async fn introduce_client_link_agent(
        &self,
        introduction: &ClientLinkIntroductionV1,
    ) -> Result<(), DomainStoreErrorV1> {
        introduction.validate()?;
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| map_sqlx("introduce_client_link_agent", error))?;
        sqlx::query(
            "INSERT INTO client_link_introductions \
             (profile_id, backend_id, agent_id, introduced_at_ms) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (profile_id, backend_id, agent_id) DO UPDATE SET \
             introduced_at_ms = MAX(introduced_at_ms, excluded.introduced_at_ms)",
        )
        .bind(&introduction.profile_id)
        .bind(&introduction.backend_id)
        .bind(introduction.agent_id.as_str())
        .bind(introduction.introduced_at_ms)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("introduce_client_link_agent", error))?;
        sqlx::query(
            "DELETE FROM client_link_introductions WHERE profile_id = ?1 AND rowid NOT IN ( \
               SELECT rowid FROM client_link_introductions WHERE profile_id = ?1 \
               ORDER BY introduced_at_ms DESC, backend_id, agent_id LIMIT ?2)",
        )
        .bind(&introduction.profile_id)
        .bind(i64::from(CLIENT_LINK_MAX_INTRODUCTIONS_PER_PROFILE_V1))
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("introduce_client_link_agent", error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("introduce_client_link_agent", error))
    }

    /// Forgets who was introduced to the backend of each profile in `removed`
    /// by the moment beside it, when it was removed, and the Runs started
    /// there by then. What was kept since, until now, is for a profile added
    /// again under the same ID.
    pub async fn forget_client_link_profiles(
        &self,
        removed: &[(&str, i64)],
        now_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        self.forget_profiles(FORGET_REMOVED, &removed, Some(now_ms))
            .await
    }

    /// Forgets who was introduced to the backend of any profile but
    /// `profiles`, and the Runs started there.
    pub async fn forget_client_link_profiles_but(
        &self,
        profiles: &[&str],
    ) -> Result<(), DomainStoreErrorV1> {
        self.forget_profiles(FORGET_OTHERS, &profiles, None).await
    }

    async fn forget_profiles(
        &self,
        forget: [&'static str; 3],
        which: &impl serde::Serialize,
        now_ms: Option<i64>,
    ) -> Result<(), DomainStoreErrorV1> {
        let failed = |error| map_sqlx("forget_client_link_profiles", error);
        let which = serde_json::to_string(which)
            .map_err(|error| crate::error::serialization("client link profiles", error))?;
        let mut transaction = self.pool.begin().await.map_err(failed)?;
        for forget in forget {
            let mut query = sqlx::query(forget).bind(&which);
            if let Some(now_ms) = now_ms {
                query = query.bind(now_ms);
            }
            query.execute(&mut *transaction).await.map_err(failed)?;
        }
        forget_ended_servers(&mut transaction).await?;
        transaction.commit().await.map_err(failed)
    }

    /// Records `run`, which an agent of this computer started on its
    /// profile's backend. Recorded again, the same operation keeps its first
    /// parent and child. Past the bound, the profile's oldest Run is
    /// forgotten.
    pub async fn record_client_link_run(
        &self,
        run: &ClientLinkRunV1,
    ) -> Result<(), DomainStoreErrorV1> {
        run.validate()?;
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| map_sqlx("record_client_link_run", error))?;
        sqlx::query(
            "INSERT INTO client_link_runs (profile_id, backend_id, operation_id, \
             parent_agent_id, child_agent_id, recorded_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (profile_id, backend_id, operation_id) DO NOTHING",
        )
        .bind(&run.profile_id)
        .bind(&run.backend_id)
        .bind(run.operation_id.as_str())
        .bind(run.parent_agent_id.as_str())
        .bind(run.child_agent_id.as_str())
        .bind(run.recorded_at_ms)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("record_client_link_run", error))?;
        sqlx::query(
            "DELETE FROM client_link_runs WHERE profile_id = ?1 AND rowid NOT IN ( \
               SELECT rowid FROM client_link_runs WHERE profile_id = ?1 \
               ORDER BY recorded_at_ms DESC, backend_id, operation_id LIMIT ?2)",
        )
        .bind(&run.profile_id)
        .bind(i64::from(CLIENT_LINK_MAX_RUNS_PER_PROFILE_V1))
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("record_client_link_run", error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("record_client_link_run", error))
    }

    /// The Run recorded for `operation_id` on `profile_id`'s backend while
    /// the profile expected `backend_id`.
    pub async fn client_link_run(
        &self,
        profile_id: &str,
        backend_id: &str,
        operation_id: &OperationIdV1,
    ) -> Result<Option<ClientLinkRunV1>, DomainStoreErrorV1> {
        let Some((parent, child, recorded_at_ms)) = sqlx::query_as::<_, (String, String, i64)>(
            "SELECT parent_agent_id, child_agent_id, recorded_at_ms FROM client_link_runs \
             WHERE profile_id = ?1 AND backend_id = ?2 AND operation_id = ?3",
        )
        .bind(profile_id)
        .bind(backend_id)
        .bind(operation_id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_run", error))?
        else {
            return Ok(None);
        };
        let agent = |field: &'static str, value: String| {
            AgentIdV1::new(value).map_err(|_| DomainStoreErrorV1::InvalidRecord {
                field,
                reason: "is not an Agent ID".into(),
            })
        };
        Ok(Some(ClientLinkRunV1 {
            profile_id: profile_id.to_owned(),
            backend_id: backend_id.to_owned(),
            operation_id: operation_id.clone(),
            parent_agent_id: agent("parentAgentId", parent)?,
            child_agent_id: agent("childAgentId", child)?,
            recorded_at_ms,
        }))
    }

    /// Which of `children` a Run started on `profile_id`'s backend while the
    /// profile expected `backend_id`, each with the agent that started it.
    pub async fn client_link_run_parents(
        &self,
        (profile_id, backend_id): (&str, &str),
        children: &[AgentIdV1],
    ) -> Result<BTreeMap<AgentIdV1, AgentIdV1>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT child_agent_id, parent_agent_id FROM client_link_runs \
             WHERE profile_id = ?1 AND backend_id = ?2 \
               AND child_agent_id IN (SELECT value FROM json_each(?3)) \
             ORDER BY recorded_at_ms, operation_id",
        )
        .bind(profile_id)
        .bind(backend_id)
        .bind(agent_ids_json(children)?)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_runs", error))?;
        agent_pairs(rows)
    }

    /// Whether `agent_id` was introduced to `profile_id`'s backend while the
    /// profile expected `backend_id`.
    pub async fn client_link_introduced(
        &self,
        profile_id: &str,
        backend_id: &str,
        agent_id: &AgentIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let found = sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM client_link_introductions \
             WHERE profile_id = ?1 AND backend_id = ?2 AND agent_id = ?3",
        )
        .bind(profile_id)
        .bind(backend_id)
        .bind(agent_id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_introduction", error))?;
        Ok(found.is_some())
    }

    /// What became of the entry `digest` names, once decided.
    pub async fn client_link_delivery(
        &self,
        digest: &str,
    ) -> Result<Option<ClientLinkDeliveryV1>, DomainStoreErrorV1> {
        let row = sqlx::query_as::<_, (String, String, String, i64)>(
            "SELECT digest, profile_id, outcome, decided_at_ms FROM client_link_deliveries \
             WHERE digest = ?1",
        )
        .bind(digest)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_delivery", error))?;
        let Some((digest, profile_id, outcome, decided_at_ms)) = row else {
            return Ok(None);
        };
        let outcome = match outcome.as_str() {
            "delivered" => ClientLinkDeliveryOutcomeV1::Delivered,
            _ => ClientLinkDeliveryOutcomeV1::NotDelivered,
        };
        let delivery = ClientLinkDeliveryV1 {
            digest,
            profile_id,
            outcome,
            decided_at_ms,
        };
        delivery.validate()?;
        Ok(Some(delivery))
    }

    /// Keeps what became of an entry. The first outcome kept stands: it is
    /// what this returns.
    pub async fn record_client_link_delivery(
        &self,
        delivery: &ClientLinkDeliveryV1,
    ) -> Result<ClientLinkDeliveryV1, DomainStoreErrorV1> {
        delivery.validate()?;
        sqlx::query(
            "INSERT INTO client_link_deliveries (digest, profile_id, outcome, decided_at_ms) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT (digest) DO NOTHING",
        )
        .bind(&delivery.digest)
        .bind(&delivery.profile_id)
        .bind(outcome_name(delivery.outcome))
        .bind(delivery.decided_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("record_client_link_delivery", error))?;
        self.client_link_delivery(&delivery.digest)
            .await?
            .ok_or_else(|| DomainStoreErrorV1::InvalidRecord {
                field: "digest",
                reason: "was not kept".into(),
            })
    }

    /// A message delivered and then taken back before it started a turn:
    /// what became of it is that it wasn't delivered. Only an outcome kept
    /// is changed.
    pub async fn withdraw_client_link_delivery(
        &self,
        digest: &str,
        at_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "UPDATE client_link_deliveries SET outcome = 'not_delivered', decided_at_ms = ?2 \
             WHERE digest = ?1",
        )
        .bind(digest)
        .bind(at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("withdraw_client_link_delivery", error))?;
        Ok(())
    }

    /// Forgets what became of entries decided before `before_ms`.
    pub async fn forget_client_link_deliveries(
        &self,
        before_ms: i64,
    ) -> Result<u64, DomainStoreErrorV1> {
        let done = sqlx::query("DELETE FROM client_link_deliveries WHERE decided_at_ms < ?1")
            .bind(before_ms)
            .execute(&self.pool)
            .await
            .map_err(|error| map_sqlx("forget_client_link_deliveries", error))?;
        Ok(done.rows_affected())
    }

    /// Whether a message was delivered under one of these IDs, whoever it
    /// went to: an inbox Message whose interaction ID starts with
    /// `interaction_prefix`, or conversation input whose ID starts with
    /// `input_prefix`.
    pub async fn client_link_message_exists(
        &self,
        interaction_prefix: &str,
        input_prefix: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let found = sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS ( \
               SELECT 1 FROM workflow_interactions \
               WHERE interaction_id >= ?1 AND interaction_id < ?2) \
             OR EXISTS ( \
               SELECT 1 FROM agent_queued_turns \
               WHERE client_message_id >= ?3 AND client_message_id < ?4)",
        )
        .bind(interaction_prefix)
        .bind(after_all(interaction_prefix))
        .bind(input_prefix)
        .bind(after_all(input_prefix))
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_message", error))?;
        Ok(found != 0)
    }

    /// Unread inbox Messages from one profile opened since `since_ms` and not
    /// yet acknowledged whose interaction IDs match `interactions` (a `LIKE`
    /// pattern). Messages older than that, such as ones left in a Session that
    /// ended, no longer hold the next back.
    pub async fn client_link_unread(
        &self,
        interactions: &str,
        since_ms: i64,
    ) -> Result<u32, DomainStoreErrorV1> {
        let unread = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(DISTINCT json_extract(event.event_json, '$.kind.interactionId')) \
             FROM workflow_interaction_deliveries AS delivery \
                 INDEXED BY workflow_interaction_deliveries_unacknowledged \
             JOIN workflow_interaction_events AS event \
               ON event.authority_key = delivery.authority_key \
              AND event.cursor = delivery.event_cursor \
             WHERE delivery.delivery_state <> 'acknowledged' \
               AND json_extract(event.event_json, '$.kind.kind') = 'interaction_opened' \
               AND json_extract(event.event_json, '$.kind.interactionId') LIKE ?1 \
               AND json_extract(event.event_json, '$.recordedAtMs') >= ?2",
        )
        .bind(interactions)
        .bind(since_ms)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("count_client_link_unread", error))?;
        Ok(u32::try_from(unread).unwrap_or(u32::MAX))
    }

    /// Queued conversation input from one profile not yet started whose IDs
    /// start with `input_prefix` and end with `input_suffix` or its
    /// refused-steer fallback.
    pub async fn client_link_queued(
        &self,
        (input_prefix, input_suffix): (&str, &str),
    ) -> Result<u32, DomainStoreErrorV1> {
        let queued = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_queued_inputs_sql()))
            .bind(input_prefix)
            .bind(after_all(input_prefix))
            .bind(input_suffix)
            .bind(format!("{input_suffix}-queued"))
            .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            .fetch_one(&self.pool)
            .await
            .map_err(|error| map_sqlx("count_client_link_queued", error))?;
        Ok(u32::try_from(queued).unwrap_or(u32::MAX))
    }

    /// The queued conversation input not yet started whose IDs start with
    /// `input_prefix`, by conversation and input ID.
    pub async fn client_link_queued_inputs(
        &self,
        input_prefix: &str,
    ) -> Result<Vec<(String, String)>, DomainStoreErrorV1> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT interaction_session_id, client_message_id FROM agent_queued_turns \
             WHERE state = 'queued' AND client_message_id >= ?1 AND client_message_id < ?2 \
             ORDER BY interaction_session_id, queued_sequence",
        )
        .bind(input_prefix)
        .bind(after_all(input_prefix))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_queued_inputs", error))
    }

    /// The present agents whose display name or given name matches `name` (as
    /// [`agent_name_key`] compares names), at most a few: enough to tell one
    /// from several. Completed removals are excluded so removed agents cannot
    /// exhaust the cap.
    pub async fn agents_named(&self, name: &str) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        Ok(self.agents_named_with_fallback(name, None).await?.0)
    }

    /// Single-scan lookup for link delivery: returns present agents directly
    /// matching `name` (capped at [`CLIENT_LINK_MAX_AGENTS_NAMED_V1`]) and,
    /// when `fallback_local_name` is set (the name part of `project/name`), all
    /// present agents matching that local name so the caller can narrow by
    /// project before applying the cap.
    pub async fn agents_named_with_fallback(
        &self,
        name: &str,
        fallback_local_name: Option<&str>,
    ) -> Result<(Vec<AgentIdV1>, Vec<AgentIdV1>), DomainStoreErrorV1> {
        let direct_key = agent_name_key(name);
        let fallback_key = fallback_local_name
            .map(agent_name_key)
            .filter(|key| !key.is_empty());
        if direct_key.is_empty() && fallback_key.is_none() {
            return Ok((Vec::new(), Vec::new()));
        }
        let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(AGENTS_NAMED_SQL)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agents_named", error))?;
        let mut direct = Vec::new();
        let mut fallback = Vec::new();
        for (raw_id, display_name, given_name) in rows {
            let display_key = agent_name_key(&display_name);
            let given_key = given_name.as_deref().map(agent_name_key);
            let matches_key =
                |target: &str| display_key == target || given_key.as_deref() == Some(target);
            let mut parsed: Option<AgentIdV1> = None;
            let mut parse_id = || -> Result<AgentIdV1, DomainStoreErrorV1> {
                if let Some(id) = &parsed {
                    return Ok(id.clone());
                }
                let id = AgentIdV1::new(raw_id.clone())
                    .map_err(|error| corrupt_identifier("agent", error))?;
                parsed = Some(id.clone());
                Ok(id)
            };
            if !direct_key.is_empty() && matches_key(&direct_key) {
                direct.push(parse_id()?);
                if direct.len() >= CLIENT_LINK_MAX_AGENTS_NAMED_V1 {
                    break;
                }
            }
            if let Some(local_key) = fallback_key.as_deref()
                && matches_key(local_key)
            {
                fallback.push(parse_id()?);
            }
        }
        Ok((direct, fallback))
    }

    /// The present agents whose ID begins with `beginning`, at most a few:
    /// enough to tell one from several.
    pub async fn agents_with_id_beginning(
        &self,
        beginning: &str,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        let rows: Vec<String> = sqlx::query_scalar(AGENTS_WITH_ID_BEGINNING_SQL)
            .bind(beginning)
            .bind(after_all(beginning))
            .bind(i64::try_from(CLIENT_LINK_MAX_AGENTS_NAMED_V1).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agents_with_id_beginning", error))?;
        rows.into_iter()
            .map(|id| AgentIdV1::new(id).map_err(|error| corrupt_identifier("agent", error)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, ProjectIdV1, ProjectRecordV1,
        ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
    };
    use tempfile::TempDir;

    use super::*;

    async fn store() -> (TempDir, SqliteDomainStore) {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        (root, store)
    }

    #[tokio::test]
    async fn queue_budget_uses_the_existing_message_id_index() {
        use sqlx::Row as _;

        let (_root, store) = store().await;
        let prefix = "client-link-01234567-";
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {}",
            count_queued_inputs_sql()
        )))
        .bind(prefix)
        .bind(after_all(prefix))
        .bind("-89abcdef")
        .bind("-89abcdef-queued")
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_all(&store.pool)
        .await
        .unwrap();
        let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
        let plan = details.join("\n");
        assert!(
            plan.contains("SEARCH queued USING INDEX agent_queued_turns_client_message_id"),
            "{plan}"
        );
        assert!(
            plan.contains("client_message_id>? AND client_message_id<?"),
            "{plan}"
        );
        assert!(!plan.contains("SCAN "), "{plan}");
        assert!(
            details
                .iter()
                .any(|line| line.contains("SEARCH source USING INDEX")
                    && line.contains("interaction_session_id=? AND client_message_id=?")),
            "{plan}"
        );
    }

    fn agent(n: u32) -> AgentIdV1 {
        AgentIdV1::new(format!("agent-{n}")).unwrap()
    }

    fn run(profile: &str, n: u32, parent: u32, at: i64) -> ClientLinkRunV1 {
        ClientLinkRunV1 {
            profile_id: profile.into(),
            backend_id: "backend-a".into(),
            operation_id: OperationIdV1::new(format!("operation-{n}")).unwrap(),
            parent_agent_id: agent(parent),
            child_agent_id: AgentIdV1::new(format!("child-{n}")).unwrap(),
            recorded_at_ms: at,
        }
    }

    /// A Run is recorded for one profile and the backend it expected, keeps
    /// the parent and child it was first recorded with, and past the bound
    /// the profile's oldest is forgotten.
    #[tokio::test]
    async fn a_run_is_recorded_once_per_profile_and_backend() {
        let (_root, store) = store().await;
        store
            .record_client_link_run(&run("build-box", 1, 1, 10))
            .await
            .unwrap();
        // Recorded again with another parent: the first stands.
        store
            .record_client_link_run(&run("build-box", 1, 9, 20))
            .await
            .unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        assert_eq!(
            store
                .client_link_run("build-box", "backend-a", &operation)
                .await
                .unwrap(),
            Some(run("build-box", 1, 1, 10))
        );
        for (profile, backend) in [("gpu-box", "backend-a"), ("build-box", "backend-b")] {
            assert_eq!(
                store
                    .client_link_run(profile, backend, &operation)
                    .await
                    .unwrap(),
                None
            );
        }
        for n in 2..=CLIENT_LINK_MAX_RUNS_PER_PROFILE_V1 + 1 {
            store
                .record_client_link_run(&run("build-box", n, 1, 10 + i64::from(n)))
                .await
                .unwrap();
        }
        assert_eq!(
            store
                .client_link_run("build-box", "backend-a", &operation)
                .await
                .unwrap(),
            None
        );
        let mut bad = run("build-box", 1, 1, 10);
        bad.backend_id = "has space".into();
        assert!(store.record_client_link_run(&bad).await.is_err());
    }

    fn introduction(profile: &str, n: u32, at: i64) -> ClientLinkIntroductionV1 {
        ClientLinkIntroductionV1 {
            profile_id: profile.into(),
            backend_id: "backend-a".into(),
            agent_id: agent(n),
            introduced_at_ms: at,
        }
    }

    /// A profile that is gone takes the introductions and Runs kept until it
    /// was removed with it, and leaves the others theirs.
    #[tokio::test]
    async fn a_profile_that_is_gone_takes_its_introductions_and_runs_with_it() {
        let (_root, store) = store().await;
        let kept = async || {
            let mut kept = Vec::new();
            for profile in ["build-box", "gone-box", "other-box"] {
                let introduced = store
                    .client_link_introduced(profile, "backend-a", &agent(0))
                    .await
                    .unwrap();
                let run = store
                    .client_link_run(profile, "backend-a", &run(profile, 0, 1, 1).operation_id)
                    .await
                    .unwrap();
                assert_eq!(introduced, run.is_some(), "{profile}");
                if introduced {
                    kept.push(profile);
                }
            }
            kept
        };
        for profile in ["build-box", "gone-box", "other-box"] {
            store
                .introduce_client_link_agent(&introduction(profile, 0, 10))
                .await
                .unwrap();
            store
                .record_client_link_run(&run(profile, 0, 1, 10))
                .await
                .unwrap();
        }
        for removed in [&[][..], &[("gone-box", 9)], &[("never-was", 20)]] {
            store
                .forget_client_link_profiles(removed, 30)
                .await
                .unwrap();
            assert_eq!(kept().await, ["build-box", "gone-box", "other-box"]);
        }
        store
            .forget_client_link_profiles(&[("gone-box", 10), ("build-box", 1)], 30)
            .await
            .unwrap();
        assert_eq!(kept().await, ["build-box", "other-box"]);
        store
            .forget_client_link_profiles_but(&["build-box"])
            .await
            .unwrap();
        assert_eq!(kept().await, ["build-box"]);
        // Kept by a clock that was ahead of now.
        store
            .forget_client_link_profiles(&[("build-box", 1)], 9)
            .await
            .unwrap();
        assert!(kept().await.is_empty());
        store
            .introduce_client_link_agent(&introduction("build-box", 0, 10))
            .await
            .unwrap();
        store
            .record_client_link_run(&run("build-box", 0, 1, 10))
            .await
            .unwrap();
        store.forget_client_link_profiles_but(&[]).await.unwrap();
        assert!(kept().await.is_empty());
    }

    fn delivery(
        digest: &str,
        outcome: ClientLinkDeliveryOutcomeV1,
        at: i64,
    ) -> ClientLinkDeliveryV1 {
        ClientLinkDeliveryV1 {
            digest: digest.into(),
            profile_id: "build-box".into(),
            outcome,
            decided_at_ms: at,
        }
    }

    #[tokio::test]
    async fn an_introduction_is_to_one_profile_and_the_oldest_past_the_bound_is_forgotten() {
        let (_root, store) = store().await;
        store
            .introduce_client_link_agent(&introduction("build-box", 0, 1))
            .await
            .unwrap();
        assert!(
            store
                .client_link_introduced("build-box", "backend-a", &agent(0))
                .await
                .unwrap()
        );
        assert!(
            !store
                .client_link_introduced("other-box", "backend-a", &agent(0))
                .await
                .unwrap()
        );
        // The same profile pointed at another backend has no introductions.
        assert!(
            !store
                .client_link_introduced("build-box", "backend-b", &agent(0))
                .await
                .unwrap()
        );
        for n in 1..=CLIENT_LINK_MAX_INTRODUCTIONS_PER_PROFILE_V1 {
            store
                .introduce_client_link_agent(&introduction("build-box", n, i64::from(n) + 1))
                .await
                .unwrap();
        }
        assert!(
            !store
                .client_link_introduced("build-box", "backend-a", &agent(0))
                .await
                .unwrap()
        );
        assert!(
            store
                .client_link_introduced("build-box", "backend-a", &agent(1))
                .await
                .unwrap()
        );
        // Introduced again, an agent is the newest.
        store
            .introduce_client_link_agent(&introduction("build-box", 1, 10_000))
            .await
            .unwrap();
        store
            .introduce_client_link_agent(&introduction("build-box", 9_999, 10_001))
            .await
            .unwrap();
        assert!(
            store
                .client_link_introduced("build-box", "backend-a", &agent(1))
                .await
                .unwrap()
        );
        assert!(
            !store
                .client_link_introduced("build-box", "backend-a", &agent(2))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn the_first_outcome_kept_stands_until_it_is_forgotten() {
        let (_root, store) = store().await;
        let digest = "0123456789abcdef0123456789abcdef";
        let kept = store
            .record_client_link_delivery(&delivery(
                digest,
                ClientLinkDeliveryOutcomeV1::Delivered,
                5,
            ))
            .await
            .unwrap();
        assert_eq!(kept.outcome, ClientLinkDeliveryOutcomeV1::Delivered);
        let again = store
            .record_client_link_delivery(&delivery(
                digest,
                ClientLinkDeliveryOutcomeV1::NotDelivered,
                6,
            ))
            .await
            .unwrap();
        assert_eq!(again, kept);
        assert_eq!(store.forget_client_link_deliveries(5).await.unwrap(), 0);
        assert_eq!(store.forget_client_link_deliveries(6).await.unwrap(), 1);
        assert_eq!(store.client_link_delivery(digest).await.unwrap(), None);
        assert!(
            store
                .record_client_link_delivery(&delivery(
                    "NOT-HEX",
                    ClientLinkDeliveryOutcomeV1::Delivered,
                    1
                ))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn agents_are_found_by_their_name_or_the_beginning_of_their_id() {
        let (_root, store) = store().await;
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: "/workspace/project".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: "/workspace/project".into(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        for (n, name) in [(1, "builder"), (2, "builder"), (3, "reviewer")] {
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent(n),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: ProviderIdV1::new("provider.codex").unwrap(),
                    display_name: name.into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
        }
        assert_eq!(
            store.agents_named("builder").await.unwrap(),
            [agent(1), agent(2)]
        );
        assert_eq!(store.agents_named("reviewer").await.unwrap(), [agent(3)]);
        assert!(store.agents_named("nobody").await.unwrap().is_empty());
        // Nothing in a name reads as a pattern.
        assert!(store.agents_named("%").await.unwrap().is_empty());
        // The beginning of an Agent ID is a range of IDs, never a pattern.
        assert_eq!(
            store.agents_with_id_beginning("agent-").await.unwrap(),
            [agent(1), agent(2), agent(3)]
        );
        assert_eq!(
            store.agents_with_id_beginning("agent-2").await.unwrap(),
            [agent(2)]
        );
        for nothing in ["agent-4", "agent-%", "agent-_"] {
            assert!(
                store
                    .agents_with_id_beginning(nothing)
                    .await
                    .unwrap()
                    .is_empty(),
                "{nothing}"
            );
        }
    }

    #[tokio::test]
    async fn agents_named_matches_given_names_case_insensitively_and_skips_removed() {
        use dure_app::{AgentNameInputV1, AgentNamedByV1};

        let (_root, store) = store().await;
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: "/workspace/project".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: "/workspace/project".into(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        for (id, display) in [
            ("agent-renamed-1", "claude-1"),
            ("agent-renamed-2", "claude-2"),
            ("agent-present-worker", "worker"),
            ("agent-00000001ffff00000000000000000000", "prefix-live"),
        ] {
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: AgentIdV1::new(id).unwrap(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: ProviderIdV1::new("provider.codex").unwrap(),
                    display_name: display.into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
        }
        store
            .rename_agent(
                &AgentIdV1::new("agent-renamed-1").unwrap(),
                Some(&AgentNameInputV1::new("lead-agents").unwrap()),
                AgentNamedByV1::Person,
                false,
            )
            .await
            .unwrap();
        store
            .rename_agent(
                &AgentIdV1::new("agent-renamed-2").unwrap(),
                Some(&AgentNameInputV1::new("dure lead").unwrap()),
                AgentNamedByV1::Person,
                false,
            )
            .await
            .unwrap();
        // Unicode given names (case-folded and non-Latin).
        for (id, given) in [
            ("agent-unicode-1", "Ärger im Büro"),
            ("agent-unicode-2", "서버 메시지"),
        ] {
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: AgentIdV1::new(id).unwrap(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: ProviderIdV1::new("provider.codex").unwrap(),
                    display_name: id.into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            store
                .rename_agent(
                    &AgentIdV1::new(id).unwrap(),
                    Some(&AgentNameInputV1::new(given).unwrap()),
                    AgentNamedByV1::Person,
                    false,
                )
                .await
                .unwrap();
        }
        // Malformed removal_json on a present agent must neither break name
        // reads nor exclude the agent as removed.
        sqlx::query(
            "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
             journal_revision, record_json, removal_json, created_at_ms, updated_at_ms) \
             VALUES ('close-corrupt', 'close-corrupt', 'agent-present-worker', 'stopped', 2, '{}', '{', 1, 2)",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        // Seed 70 completed-removal agents sharing both the name `worker` and
        // the prefix `agent-00000001` (exceeding CLIENT_LINK_MAX_AGENTS_NAMED_V1).
        for n in 0..70_u32 {
            let id = format!("agent-00000001{n:024x}");
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: AgentIdV1::new(id.clone()).unwrap(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: ProviderIdV1::new("provider.codex").unwrap(),
                    display_name: "worker".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
                 journal_revision, record_json, removal_json, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?1, ?2, 'stopped', 2, '{}', '{\"completedAtMs\":500}', 1, 2)",
            )
            .bind(format!("close-removed-{n}"))
            .bind(&id)
            .execute(&store.pool)
            .await
            .unwrap();
        }
        let ids = |ids: Vec<AgentIdV1>| {
            ids.into_iter()
                .map(|id| id.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(store.agents_named("lead-agents").await.unwrap()),
            ["agent-renamed-1"]
        );
        assert_eq!(
            ids(store.agents_named("LEAD-AGENTS").await.unwrap()),
            ["agent-renamed-1"]
        );
        assert_eq!(
            ids(store.agents_named("claude-1").await.unwrap()),
            ["agent-renamed-1"]
        );
        assert_eq!(
            ids(store.agents_named("dure lead").await.unwrap()),
            ["agent-renamed-2"]
        );
        assert_eq!(
            ids(store.agents_named("Dure  Lead").await.unwrap()),
            ["agent-renamed-2"]
        );
        assert_eq!(
            ids(store.agents_named("ärger im büro").await.unwrap()),
            ["agent-unicode-1"]
        );
        assert_eq!(
            ids(store.agents_named("서버 메시지").await.unwrap()),
            ["agent-unicode-2"]
        );
        assert_eq!(
            ids(store.agents_named("worker").await.unwrap()),
            ["agent-present-worker"]
        );
        assert_eq!(
            ids(store
                .agents_with_id_beginning("agent-00000001")
                .await
                .unwrap()),
            ["agent-00000001ffff00000000000000000000"]
        );
        // Single-scan fallback returns direct and local-name candidates together.
        let (direct, fallback) = store
            .agents_named_with_fallback("Project/worker", Some("worker"))
            .await
            .unwrap();
        assert!(direct.is_empty());
        assert_eq!(ids(fallback), ["agent-present-worker"]);

        // Both SQL statements keep their index plans before and after ANALYZE.
        use sqlx::Row as _;
        for analyzed in [false, true] {
            if analyzed {
                sqlx::query("ANALYZE").execute(&store.pool).await.unwrap();
            }
            let named_plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {AGENTS_NAMED_SQL}"
            )))
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
            assert!(
                named_plan.iter().any(|step| {
                    step == "SEARCH closed USING INDEX agent_runtime_closes_completed_removal_idx (agent_id=?)"
                }),
                "analyzed={analyzed}, plan={named_plan:#?}"
            );
            assert!(
                !named_plan
                    .iter()
                    .any(|step| step == "SCAN closed" || step == "SCAN agent_runtime_closes"),
                "analyzed={analyzed}, plan={named_plan:#?}"
            );

            let prefix_plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {AGENTS_WITH_ID_BEGINNING_SQL}"
            )))
            .bind("agent-00000001")
            .bind(after_all("agent-00000001"))
            .bind(i64::try_from(CLIENT_LINK_MAX_AGENTS_NAMED_V1).unwrap())
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
            assert!(
                prefix_plan.iter().any(|step| {
                    step.contains("SEARCH agents USING COVERING INDEX sqlite_autoindex_agents_1")
                }),
                "analyzed={analyzed}, plan={prefix_plan:#?}"
            );
            assert!(
                prefix_plan.iter().any(|step| {
                    step == "SEARCH closed USING INDEX agent_runtime_closes_completed_removal_idx (agent_id=?)"
                }),
                "analyzed={analyzed}, plan={prefix_plan:#?}"
            );
            assert!(
                !prefix_plan.iter().any(|step| step.contains("SCAN ")),
                "analyzed={analyzed}, plan={prefix_plan:#?}"
            );
        }
    }

    #[tokio::test]
    async fn schema_seventy_two_gains_runs() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_link_runs",
            "UPDATE store_metadata SET schema_version = 72",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        migrated
            .record_client_link_run(&run("build-box", 1, 1, 1))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn schema_seventy_one_gains_introductions_and_deliveries() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_link_introductions",
            "DROP TABLE client_link_deliveries",
            "UPDATE store_metadata SET schema_version = 71",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        migrated
            .introduce_client_link_agent(&introduction("build-box", 1, 1))
            .await
            .unwrap();
        migrated
            .record_client_link_delivery(&delivery(
                "0123456789abcdef0123456789abcdef",
                ClientLinkDeliveryOutcomeV1::Delivered,
                1,
            ))
            .await
            .unwrap();
    }
}
