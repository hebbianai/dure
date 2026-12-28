//! The change each Agent keeps until it rests (#3902), one row per Agent
//! (`dure_app::AgentRuntimeAtRestChangeV1`). The commit that applies or
//! replaces a change removes its row in the same transaction, and so does
//! the commit that records a stop. A commit that applied all of a change
//! but its move into Chat leaves the row with the move alone. A removal
//! that finishes deletes it explicitly: the Agent's own row stays, so
//! nothing cascades.

use dure_app::{
    AgentIdV1, AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestChoiceV1, AgentRuntimeAtRestEndV1,
    AgentRuntimeAtRestPickV1, AgentRuntimeAtRestPutV1, AgentRuntimeAtRestRowV1,
    AgentRuntimeAtRestStore, AgentRuntimeRequestOutcomeV1, AgentRuntimeRequestReceiptV1,
    AgentRuntimeTransitionEffectAuthorizationV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionSupersedeRequestV1,
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, DomainStoreErrorV1, DomainStoreFuture,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_close::effective_close_for_agent_on;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::agent_runtime_transition::{profile_name, request_replay};
use crate::error::{corrupt_identifier, corrupt_row, identity_conflict, map_sqlx, storage};

pub(crate) const CREATE_AT_REST_CHANGES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_runtime_at_rest_changes (
    agent_id TEXT PRIMARY KEY NOT NULL,
    change_id TEXT NOT NULL,
    asked_revision INTEGER NOT NULL CHECK (asked_revision >= 1),
    changes_account INTEGER NOT NULL CHECK (changes_account IN (0, 1)),
    account_id TEXT,
    changes_model INTEGER NOT NULL CHECK (changes_model IN (0, 1)),
    model TEXT,
    changes_effort INTEGER NOT NULL CHECK (changes_effort IN (0, 1)),
    effort TEXT,
    shares_conversations INTEGER NOT NULL CHECK (shares_conversations IN (0, 1)),
    asked_at_ms INTEGER NOT NULL CHECK (asked_at_ms >= 0),
    deadline_ms INTEGER NOT NULL CHECK (deadline_ms > asked_at_ms),
    cause TEXT,
    tries INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0)
)
"#;

/// The move into Chat a change may hold (#3902): the interaction profile its
/// Agent takes, by its name. `NULL` is no change of it.
pub(crate) const ADD_AT_REST_INTERACTION_PROFILE: &str =
    "ALTER TABLE agent_runtime_at_rest_changes ADD COLUMN interaction_profile TEXT";

/// The stop its Agent is told to go on from once the change applied (#4621).
/// `NULL` tells it nothing.
pub(crate) const ADD_AT_REST_GOES_ON_FROM: &str =
    "ALTER TABLE agent_runtime_at_rest_changes ADD COLUMN goes_on_from TEXT";

/// One row as [`change_from_row`] reads it, followed by `$tail`.
macro_rules! select_changes {
    ($tail:literal) => {
        concat!(
            "SELECT agent_id, change_id, asked_revision, changes_account, account_id, \
             changes_model, model, changes_effort, effort, interaction_profile, \
             shares_conversations, goes_on_from, asked_at_ms, deadline_ms, cause, tries \
             FROM agent_runtime_at_rest_changes ",
            $tail
        )
    };
}

const TABLE: &str = "agent_runtime_at_rest_changes";

fn pick<T>(
    row: &SqliteRow,
    changes: &str,
    value: &str,
    parse: impl FnOnce(String) -> Result<T, DomainStoreErrorV1>,
) -> Result<Option<AgentRuntimeAtRestPickV1<T>>, DomainStoreErrorV1> {
    let corrupt = |error| corrupt_row(TABLE, error);
    if !row.try_get::<bool, _>(changes).map_err(corrupt)? {
        return Ok(None);
    }
    let id = row
        .try_get::<Option<String>, _>(value)
        .map_err(corrupt)?
        .map(parse)
        .transpose()?;
    Ok(Some(AgentRuntimeAtRestPickV1 { id }))
}

fn change_from_row(row: &SqliteRow) -> Result<AgentRuntimeAtRestChangeV1, DomainStoreErrorV1> {
    let corrupt = |error| corrupt_row(TABLE, error);
    let unreadable = |detail: String| storage("corrupt_agent_runtime_at_rest_change", detail);
    let change = AgentRuntimeAtRestChangeV1 {
        agent_id: AgentIdV1::new(row.try_get::<String, _>("agent_id").map_err(corrupt)?)
            .map_err(|error| corrupt_identifier("at-rest agent", error))?,
        change_id: row.try_get("change_id").map_err(corrupt)?,
        asked_revision: row.try_get("asked_revision").map_err(corrupt)?,
        choice: AgentRuntimeAtRestChoiceV1 {
            account: pick(row, "changes_account", "account_id", Ok)?,
            model: pick(row, "changes_model", "model", |model| {
                AgentSpawnModelSelectionV1::parse(&model).map_err(unreadable)
            })?,
            effort: pick(row, "changes_effort", "effort", |effort| {
                AgentSpawnEffortSelectionV1::parse(&effort).map_err(unreadable)
            })?,
            interaction_profile: row
                .try_get::<Option<String>, _>("interaction_profile")
                .map_err(corrupt)?
                .map(|name| {
                    serde_json::from_value(serde_json::Value::String(name))
                        .map_err(|error| unreadable(error.to_string()))
                })
                .transpose()?,
        },
        shares_conversations: row.try_get("shares_conversations").map_err(corrupt)?,
        goes_on_from: row.try_get("goes_on_from").map_err(corrupt)?,
        asked_at_ms: row.try_get("asked_at_ms").map_err(corrupt)?,
        deadline_ms: row.try_get("deadline_ms").map_err(corrupt)?,
        cause: row.try_get("cause").map_err(corrupt)?,
        tries: row.try_get("tries").map_err(corrupt)?,
    };
    change.validate()?;
    Ok(change)
}

/// A row that can't be read, named by its Agent: each row is read by
/// itself, and its reader says which one it passed over.
fn unread_row(row: &SqliteRow, error: &DomainStoreErrorV1) -> DomainStoreErrorV1 {
    let agent_id = row.try_get::<String, _>("agent_id").unwrap_or_default();
    storage(
        "corrupt_agent_runtime_at_rest_change",
        format!("the change Agent {agent_id:?} keeps can't be read: {error}"),
    )
}

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRuntimeAtRestRowV1>, DomainStoreErrorV1> {
    let Some(row) = sqlx::query(select_changes!("WHERE agent_id = ?1"))
        .bind(agent_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_runtime_at_rest_change", error))?
    else {
        return Ok(None);
    };
    Ok(Some(match change_from_row(&row) {
        Ok(change) => AgentRuntimeAtRestRowV1::Change(change),
        Err(error) => AgentRuntimeAtRestRowV1::Unread {
            change_id: row.try_get("change_id").unwrap_or_default(),
            error: unread_row(&row, &error),
        },
    }))
}

/// Removes the Agent's change if it is `change_id`, in the caller's
/// transaction.
async fn remove_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    change_id: &str,
) -> Result<bool, DomainStoreErrorV1> {
    let removed = sqlx::query(
        "DELETE FROM agent_runtime_at_rest_changes WHERE agent_id = ?1 AND change_id = ?2",
    )
    .bind(agent_id.as_str())
    .bind(change_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("remove_agent_runtime_at_rest_change", error))?;
    Ok(removed.rows_affected() == 1)
}

/// `committed` just committed, in the caller's transaction: the change it
/// applied or replaced is over. A commit that names none leaves the row,
/// which the backend's own changes carry. So does the commit of a change
/// that applied itself without the move into Chat its row holds: prompts its
/// Agent scheduled for later hold that move, and only the move. What the
/// Agent runs on since that commit goes from the row: once the change has
/// applied its account, a change the backend makes later, such as a recovery
/// from that account's limit, is not undone at every rest. A successor under
/// the same mark takes from the row only what the Agent then runs on.
pub(crate) async fn settle_committed_on(
    connection: &mut SqliteConnection,
    committed: &AgentRuntimeTransitionRecordV1,
) -> Result<(), DomainStoreErrorV1> {
    let Some(end) = &committed.ends_at_rest else {
        return Ok(());
    };
    let Some(change_id) = &end.change_id else {
        return Ok(());
    };
    let agent_id = committed.intent.source.agent_id.as_str();
    let removed = sqlx::query(
        "DELETE FROM agent_runtime_at_rest_changes \
        WHERE agent_id = ?1 AND change_id = ?2 AND (?3 OR (cause IS NULL \
        AND (interaction_profile IS NULL OR interaction_profile = ?4)))",
    )
    .bind(agent_id)
    .bind(change_id)
    .bind(end.removes_an_ended_change())
    .bind(profile_name(committed.intent.target_interaction_profile))
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("commit_agent_runtime_transition", error))?;
    if removed.rows_affected() == 0 && !end.removes_an_ended_change() {
        // An ended change keeps what it chose, to be read with its cause.
        let runs_with = committed.intent.effective_launch_selection();
        sqlx::query(
            "UPDATE agent_runtime_at_rest_changes SET \
            changes_account = CASE WHEN account_id IS ?3 THEN 0 ELSE changes_account END, \
            account_id = CASE WHEN account_id IS ?3 THEN NULL ELSE account_id END, \
            changes_model = CASE WHEN model IS ?4 THEN 0 ELSE changes_model END, \
            model = CASE WHEN model IS ?4 THEN NULL ELSE model END, \
            changes_effort = CASE WHEN effort IS ?5 THEN 0 ELSE changes_effort END, \
            effort = CASE WHEN effort IS ?5 THEN NULL ELSE effort END, \
            goes_on_from = NULL \
            WHERE agent_id = ?1 AND change_id = ?2 AND cause IS NULL",
        )
        .bind(agent_id)
        .bind(change_id)
        .bind(committed.intent.target_execution_profile.reference_id())
        .bind(
            runs_with
                .model
                .as_ref()
                .map(AgentSpawnModelSelectionV1::as_str),
        )
        .bind(
            runs_with
                .effort
                .as_ref()
                .map(AgentSpawnEffortSelectionV1::as_str),
        )
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("commit_agent_runtime_transition", error))?;
    }
    Ok(())
}

/// A stop of `agent_id` just took effect, in the caller's transaction: a
/// stopped Agent keeps no change that could start it again.
pub(crate) async fn forget_stopped_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query("DELETE FROM agent_runtime_at_rest_changes WHERE agent_id = ?1")
        .bind(agent_id.as_str())
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("advance_agent_runtime_close", error))?;
    Ok(())
}

/// A person kept the login `declined` was about to move its Agent from, in
/// the caller's transaction. If that was a waiting change applying itself,
/// the change is over: it must not move the Agent at its next rest.
pub(crate) async fn forget_declined_on(
    connection: &mut SqliteConnection,
    declined: &AgentRuntimeTransitionRecordV1,
) -> Result<(), DomainStoreErrorV1> {
    let change_id = declined
        .ends_at_rest
        .as_ref()
        .filter(|_| declined.applies_at_rest())
        .and_then(|end| end.change_id.as_deref());
    if let Some(change_id) = change_id {
        remove_on(connection, &declined.intent.source.agent_id, change_id).await?;
    }
    Ok(())
}

/// Deletes the row of the Agent whose runtime close `operation_id` is, in the
/// caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_runtime_at_rest_changes WHERE agent_id = \
        (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

fn fenced(agent_id: &AgentIdV1) -> DomainStoreErrorV1 {
    identity_conflict(
        "agent runtime at-rest change",
        agent_id.as_str(),
        "the change this request was built on is not the one the Agent keeps",
    )
}

impl SqliteDomainStore {
    async fn put_at_rest_change(
        &self,
        put: &AgentRuntimeAtRestPutV1,
    ) -> Result<AgentRuntimeAtRestChangeV1, DomainStoreErrorV1> {
        const OPERATION: &str = "put_agent_runtime_at_rest_change";
        let change = &put.change;
        change.validate()?;
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        // The same request reads the answer it got, whatever became of the row.
        if let Some(stored) =
            request_replay::receipt_on(&mut transaction, &change.change_id).await?
        {
            return match stored.outcome {
                AgentRuntimeRequestOutcomeV1::AtRest {
                    change: stored_change,
                    ..
                } if stored.fingerprint == put.fingerprint => Ok(*stored_change),
                _ => Err(DomainStoreErrorV1::IdempotencyConflict {
                    reason: "runtime request is already bound to another outcome".into(),
                }),
            };
        }
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(change.agent_id.as_str())
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        if !present {
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: change.agent_id.as_str().to_owned(),
            });
        }
        if effective_close_for_agent_on(&mut transaction, &change.agent_id)
            .await?
            .is_some()
        {
            return Err(identity_conflict(
                "agent runtime at-rest change",
                change.agent_id.as_str(),
                "a stopped Agent keeps no change",
            ));
        }
        // A row no client could read is none a request has to name.
        let held = read_on(&mut transaction, &change.agent_id)
            .await?
            .and_then(AgentRuntimeAtRestRowV1::into_change);
        if held.map(|held| held.change_id) != put.replaces {
            return Err(fenced(&change.agent_id));
        }
        let choice = &change.choice;
        sqlx::query(
            // The whole row is replaced, so a column a newer build added
            // goes back to its default: what that build kept there is not
            // joined to this change.
            "INSERT OR REPLACE INTO agent_runtime_at_rest_changes (agent_id, change_id, \
            asked_revision, changes_account, account_id, changes_model, model, changes_effort, \
            effort, interaction_profile, shares_conversations, asked_at_ms, deadline_ms, cause, \
            tries, goes_on_from) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, \
            ?14, ?15, ?16)",
        )
        .bind(change.agent_id.as_str())
        .bind(&change.change_id)
        .bind(change.asked_revision)
        .bind(choice.account.is_some())
        .bind(choice.account.as_ref().and_then(|pick| pick.id.as_deref()))
        .bind(choice.model.is_some())
        .bind(
            choice
                .model
                .as_ref()
                .and_then(|pick| pick.id.as_ref())
                .map(AgentSpawnModelSelectionV1::as_str),
        )
        .bind(choice.effort.is_some())
        .bind(
            choice
                .effort
                .as_ref()
                .and_then(|pick| pick.id.as_ref())
                .map(AgentSpawnEffortSelectionV1::as_str),
        )
        .bind(choice.interaction_profile.map(profile_name))
        .bind(change.shares_conversations)
        .bind(change.asked_at_ms)
        .bind(change.deadline_ms)
        .bind(change.cause.as_deref())
        .bind(i64::from(change.tries))
        .bind(change.goes_on_from.as_deref())
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        request_replay::insert(
            &mut transaction,
            &change.change_id,
            &change.agent_id,
            &AgentRuntimeRequestReceiptV1 {
                fingerprint: put.fingerprint.clone(),
                outcome: AgentRuntimeRequestOutcomeV1::AtRest {
                    change: Box::new(change.clone()),
                    reason_code: put.reason_code.clone(),
                },
            },
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(change.clone())
    }
}

impl AgentRuntimeAtRestStore for SqliteDomainStore {
    fn agent_runtime_at_rest_row<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRuntimeAtRestRowV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_runtime_at_rest_change", error))?;
            read_on(&mut connection, agent_id).await
        })
    }

    fn agent_runtime_at_rest_changes(
        &self,
    ) -> DomainStoreFuture<'_, Vec<Result<AgentRuntimeAtRestChangeV1, DomainStoreErrorV1>>> {
        Box::pin(async move {
            let rows = sqlx::query(select_changes!("ORDER BY agent_id"))
                .fetch_all(&self.pool)
                .await
                .map_err(|error| map_sqlx("read_agent_runtime_at_rest_changes", error))?;
            Ok(rows
                .iter()
                .map(|row| change_from_row(row).map_err(|error| unread_row(row, &error)))
                .collect())
        })
    }

    fn put_agent_runtime_at_rest_change<'a>(
        &'a self,
        put: &'a AgentRuntimeAtRestPutV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeAtRestChangeV1> {
        Box::pin(self.put_at_rest_change(put))
    }

    fn remove_agent_runtime_at_rest_change<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        change_id: &'a str,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("remove_agent_runtime_at_rest_change", error))?;
            remove_on(&mut connection, agent_id, change_id).await
        })
    }

    fn count_agent_runtime_at_rest_try<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        change_id: &'a str,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(async move {
            sqlx::query(
                "UPDATE agent_runtime_at_rest_changes SET tries = tries + 1 \
                WHERE agent_id = ?1 AND change_id = ?2",
            )
            .bind(agent_id.as_str())
            .bind(change_id)
            .execute(&self.pool)
            .await
            .map_err(|error| map_sqlx("count_agent_runtime_at_rest_try", error))?;
            Ok(())
        })
    }

    fn end_agent_runtime_at_rest_change<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        change_id: &'a str,
        cause: &'a str,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(async move {
            sqlx::query(
                "UPDATE agent_runtime_at_rest_changes SET cause = ?3 \
                WHERE agent_id = ?1 AND change_id = ?2 AND cause IS NULL",
            )
            .bind(agent_id.as_str())
            .bind(change_id)
            .bind(cause)
            .execute(&self.pool)
            .await
            .map_err(|error| map_sqlx("end_agent_runtime_at_rest_change", error))?;
            Ok(())
        })
    }

    fn admit_agent_runtime_transition_ending_at_rest<'a>(
        &'a self,
        intent: &'a AgentRuntimeTransitionIntentV1,
        end: &'a AgentRuntimeAtRestEndV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeTransitionRecordV1> {
        Box::pin(crate::agent_runtime_transition::admit(
            &self.pool,
            intent,
            None,
            Some(end),
            None,
            None,
        ))
    }

    fn commit_agent_runtime_transition_in_place_ending_at_rest<'a>(
        &'a self,
        intent: &'a AgentRuntimeTransitionIntentV1,
        end: &'a AgentRuntimeAtRestEndV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeTransitionRecordV1> {
        Box::pin(crate::agent_runtime_transition::commit_in_place(
            &self.pool,
            intent,
            Some(end),
        ))
    }

    fn supersede_agent_runtime_transition_ending_at_rest<'a>(
        &'a self,
        request: &'a AgentRuntimeTransitionSupersedeRequestV1,
        end: &'a AgentRuntimeAtRestEndV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeTransitionEffectAuthorizationV1> {
        Box::pin(crate::agent_runtime_transition::supersede(
            &self.pool,
            request,
            Some(end),
            None,
        ))
    }
}
