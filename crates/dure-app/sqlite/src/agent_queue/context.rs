//! A fence in the ordinary input queue. The terminal has no interaction
//! session, so its pending action must survive independently of that queue.
use super::*;
use serde::{Deserialize, Serialize};

pub(crate) const CREATE: &str = "CREATE TABLE IF NOT EXISTS agent_context_actions (
    agent_id TEXT PRIMARY KEY NOT NULL,
    chat TEXT UNIQUE,
    terminal TEXT UNIQUE,
    input_id TEXT NOT NULL,
    asked_at_ms INTEGER NOT NULL,
    active INTEGER NOT NULL,
    record_json TEXT NOT NULL
)";

/// Part of the commit of a new terminal, which a damaged record must not stop.
pub(crate) const REBIND_TERMINAL: &str = "UPDATE agent_context_actions SET terminal=?1,
    record_json=CASE WHEN json_valid(record_json)
        THEN json_set(record_json,'$.terminal',?1) ELSE record_json END
    WHERE agent_id=?2 AND terminal IS NOT NULL AND active";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub enum ContextStep {
    Waiting,
    Writing {
        turns: u64,
        offset: u64,
    },
    Ready(String),
    Starting(String),
    /// The handover has ended. Only messages for a terminal without
    /// a Dispatch remain, in arrival order.
    Draining,
    Uncertain(String),
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContextAction {
    pub asked_at_ms: i64,
    pub progress_at_ms: i64,
    pub attempts: u8,
    pub waiting: bool,
    pub agent: AgentIdV1,
    pub revision: i64,
    pub conversation: String,
    pub chat: Option<AgentInteractionSessionIdV1>,
    pub terminal: Option<String>,
    pub key: String,
    pub compact: bool,
    pub earlier: ContextAside,
    #[serde(default, skip_serializing_if = "std::collections::VecDeque::is_empty")]
    pub messages: std::collections::VecDeque<(String, String)>,
    pub step: ContextStep,
}

/// What a record holds beside the messages that wait. It is stored in
/// `earlier`, a list of strings that every version since the first handover
/// (#4785) reads and writes back whole: the wake receipts as they are, and the
/// rest as one JSON object, which no receipt ID can be. A field of its own
/// would make such a version discard the step, and with it a handover.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "BTreeSet<String>", into = "BTreeSet<String>")]
pub struct ContextAside {
    /// Wakes that came before a request and go ahead of it.
    pub receipts: BTreeSet<String>,
    /// The conversation the waiting messages are for, once it is known.
    pub meant_for: Option<String>,
    /// Messages that only a person may send again, in the order they wrote
    /// them.
    pub unconfirmed: Vec<UnconfirmedMessage>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnconfirmedMessage {
    pub id: String,
    pub text: String,
    /// The conversation it was typed into or meant for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Never typed: the agent goes on in another conversation. Otherwise it
    /// was about to be typed, and nobody knows whether it arrived.
    #[serde(default)]
    pub elsewhere: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredAside {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meant_for: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unconfirmed: Vec<UnconfirmedMessage>,
}

impl From<BTreeSet<String>> for ContextAside {
    fn from(stored: BTreeSet<String>) -> Self {
        let mut aside = Self::default();
        for entry in stored {
            match serde_json::from_str::<StoredAside>(&entry) {
                Ok(StoredAside {
                    meant_for,
                    unconfirmed,
                }) => {
                    aside.meant_for = meant_for.or(aside.meant_for);
                    aside.unconfirmed.extend(unconfirmed);
                }
                Err(_) => {
                    aside.receipts.insert(entry);
                }
            }
        }
        aside
    }
}

impl From<ContextAside> for BTreeSet<String> {
    fn from(aside: ContextAside) -> Self {
        let mut stored = aside.receipts;
        if aside.meant_for.is_some() || !aside.unconfirmed.is_empty() {
            let rest = StoredAside {
                meant_for: aside.meant_for,
                unconfirmed: aside.unconfirmed,
            };
            stored.insert(serde_json::to_string(&rest).expect("strings serialize"));
        }
        stored
    }
}

impl ContextAction {
    /// The conversation the waiting messages are for. Those kept during a
    /// handover that failed, or while compacting, are for the one it began in.
    /// `None` until the conversation after a handover is known.
    pub fn meant_for(&self) -> Option<&str> {
        self.earlier.meant_for.as_deref().or_else(|| {
            ((self.compact || matches!(self.step, ContextStep::Failed(_)))
                && !self.conversation.is_empty())
            .then_some(self.conversation.as_str())
        })
    }

    /// Whether a person's words are still in this record.
    pub fn keeps_messages(&self) -> bool {
        !self.messages.is_empty() || !self.earlier.unconfirmed.is_empty()
    }
}

fn error(error: sqlx::Error) -> DomainStoreErrorV1 {
    map_sqlx("agent_context_action", error)
}

// No input may join the writing turn or pass the request. Earlier input
// still starts normally. The request losing its place by cancellation
// also stops the drain until the worker has observed that cancellation.
pub(crate) async fn held(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    steer: bool,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_context_actions a
        WHERE chat=?1 AND active AND (?2 OR NOT EXISTS (
            SELECT 1 FROM agent_queued_turns q WHERE q.interaction_session_id=?1
            AND q.client_message_id=a.input_id AND q.state='queued')))",
    )
    .bind(session.as_str())
    .bind(steer)
    .fetch_one(connection)
    .await
    .map_err(error)
}

// Capture just receipt IDs from this terminal's outstanding inbox. Neither
// message text nor a scan of acknowledged history is needed. A claimed
// write can remain uncertain forever and is never eligible for retry.
async fn outstanding(
    connection: &mut SqliteConnection,
    session: &str,
    retries: Option<(&[&str], i64)>,
) -> Result<BTreeSet<String>, DomainStoreErrorV1> {
    let (reasons, since) = retries.unwrap_or_default();
    let reasons = serde_json::to_string(reasons).map_err(|e| serialization("wake reasons", e))?;
    sqlx::query_scalar::<_,String>("SELECT d.receipt_id
        FROM workflow_dispatch_launches l INDEXED BY workflow_dispatch_launches_active_session_idx
        CROSS JOIN workflow_interaction_authorities a ON a.dispatch_id=l.dispatch_id
        CROSS JOIN workflow_interaction_deliveries d INDEXED BY workflow_interaction_deliveries_unacknowledged
          ON d.authority_key=a.authority_key
        JOIN workflow_interaction_events e ON e.authority_key=d.authority_key AND e.cursor=d.event_cursor
        WHERE l.state='active' AND l.session_id=?1 AND d.delivery_state <> 'acknowledged'
          AND d.delivery_state='queued' AND json_extract(e.event_json,'$.target.dispatchId')=l.dispatch_id
          AND json_extract(d.delivery_json,'$.receipt.wake.state') IN ('pending','queued_until_next_turn')
          AND (?2 OR json_extract(d.delivery_json,'$.receipt.wake.state') <> 'queued_until_next_turn'
            OR (json_extract(d.delivery_json,'$.receipt.wake.reasonCode') IN (SELECT value FROM json_each(?3))
             AND (MAX(json_extract(e.event_json,'$.recordedAtMs'),COALESCE(d.wake_held_at_ms,0)) >= ?4
              OR json_extract(d.delivery_json,'$.receipt.wake.reasonCode') IN (?5,?6))))")
        .bind(session).bind(retries.is_none()).bind(reasons).bind(since)
        .bind(crate::WORK_REBOUND_WAKE_REASON).bind(crate::WORK_CHECK_AT_REST).fetch_all(connection).await.map(|rows|rows.into_iter().collect()).map_err(error)
}

/// A provider that exited before reading the turn can leave a second
/// queue receipt. Withdraw both without touching the surrounding messages.
async fn withdraw_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    key: &str,
) -> Result<bool, DomainStoreErrorV1> {
    let mut original = false;
    for raw in [key, &dure_app::refused_steer_queue_id(key)] {
        let id =
            AgentClientMessageIdV1::new(raw).map_err(|e| corrupt_identifier("context input", e))?;
        if let Some(queued) = receipt_on(connection, session, &id).await?
            && queued.state == AgentQueuedTurnStateV1::Queued
        {
            let binding = required_binding(connection, session).await?;
            record_state_on(
                connection,
                &binding,
                &queued.intent,
                AgentQueuedTurnStateV1::Canceled,
                binding.updated_at_ms.max(queued.intent.requested_at_ms),
            )
            .await?;
            original |= raw == key;
        }
    }
    Ok(original)
}

async fn write_on(
    connection: &mut SqliteConnection,
    action: &ContextAction,
    input: &str,
) -> Result<(), DomainStoreErrorV1> {
    let active = !matches!(
        action.step,
        ContextStep::Failed(_) | ContextStep::Uncertain(_) | ContextStep::Draining
    );
    sqlx::query(
        "INSERT INTO agent_context_actions(agent_id,chat,terminal,input_id,active,record_json,asked_at_ms)
        VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(agent_id) DO UPDATE SET
        chat=excluded.chat, terminal=excluded.terminal,input_id=excluded.input_id,
        active=excluded.active,record_json=excluded.record_json,asked_at_ms=excluded.asked_at_ms",
    )
    .bind(action.agent.as_str())
    .bind(action.chat.as_ref().map(|s| s.as_str()))
    .bind(&action.terminal)
    .bind(input)
    .bind(active)
    .bind(serde_json::to_string(action).map_err(|e| serialization("agent_context_action", e))?)
    .bind(action.asked_at_ms)
    .execute(connection)
    .await
    .map_err(error)?;
    Ok(())
}

/// Part of the commit that gives the agent another runtime. A running request
/// goes on in the new terminal. Messages that only wait for their turn
/// remember the conversation of the terminal they lose, so that they are typed
/// into that one alone (#4782). `own` names the change: one the handover asked
/// for itself brings the conversation they wait for. A record that can't be
/// read stops nothing.
pub(crate) async fn runtime_replaced_on(
    connection: &mut SqliteConnection,
    agent: &AgentIdV1,
    own: Option<&str>,
    source: &dure_app::AgentRuntimeBindingAuthorityV1,
    conversation: Option<&str>,
    terminal: Option<&str>,
) -> Result<(), DomainStoreErrorV1> {
    if let Some(terminal) = terminal {
        sqlx::query(REBIND_TERMINAL)
            .bind(terminal)
            .bind(agent.as_str())
            .execute(&mut *connection)
            .await
            .map_err(error)?;
    }
    let raw = sqlx::query_as::<_, (String, String)>(
        "SELECT record_json,input_id FROM agent_context_actions
        WHERE agent_id=?1 AND NOT active AND terminal IS NOT NULL",
    )
    .bind(agent.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(error)?;
    let Some((raw, input)) = raw else {
        return Ok(());
    };
    let Ok(mut action) = serde_json::from_str::<ContextAction>(&raw) else {
        return Ok(());
    };
    if action.messages.is_empty() || action.meant_for().is_some() {
        return Ok(());
    }
    if own == Some(action.key.as_str()) {
        let Some(terminal) = terminal else {
            return Ok(());
        };
        action.terminal = Some(terminal.to_owned());
    } else if let dure_app::AgentRuntimeBindingAuthorityV1::NativeCli { authority } = source
        && action.terminal.as_ref() == Some(&authority.binding.session_id)
        && let Some(conversation) = conversation
    {
        action.earlier.meant_for = Some(conversation.to_owned());
    } else {
        return Ok(());
    }
    write_on(connection, &action, &input).await
}

/// The messages of a record this version can't read otherwise.
fn kept_messages(raw: &str) -> (std::collections::VecDeque<(String, String)>, ContextAside) {
    let record: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    let messages = record["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|message| serde_json::from_value(message.clone()).ok())
        .collect();
    let mut aside: ContextAside =
        serde_json::from_value(record["earlier"].clone()).unwrap_or_default();
    // Those wakes belonged to the request that is gone.
    aside.receipts.clear();
    (messages, aside)
}

impl SqliteDomainStore {
    pub async fn context_action(
        &self,
        id: &AgentIdV1,
    ) -> Result<Option<ContextAction>, DomainStoreErrorV1> {
        loop {
            let Some((raw, chat, terminal, key, asked_at_ms)) =
                sqlx::query_as::<_, (String, Option<String>, Option<String>, String, i64)>(
                    "SELECT record_json,chat,terminal,input_id,asked_at_ms
                FROM agent_context_actions WHERE agent_id=?1
                AND (chat IS NOT NULL OR terminal IS NOT NULL)",
                )
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await
                .map_err(error)?
            else {
                return Ok(None);
            };
            if let Ok(action) = serde_json::from_str::<ContextAction>(&raw) {
                return Ok(Some(action));
            }
            let chat = chat.and_then(|s| AgentInteractionSessionIdV1::new(s).ok());
            // What a person wrote must still arrive. An unknown record without
            // messages stays intact for a newer reader. Detach its queue fence
            // once, even if several readers discover it together.
            let (messages, earlier) = kept_messages(&raw);
            let kept = !messages.is_empty() || !earlier.unconfirmed.is_empty();
            let left = kept.then(|| ContextAction {
                asked_at_ms,
                progress_at_ms: asked_at_ms,
                attempts: 0,
                waiting: false,
                agent: id.clone(),
                revision: 0,
                conversation: String::new(),
                chat: chat.clone(),
                terminal,
                key: key.clone(),
                compact: false,
                earlier,
                messages,
                step: ContextStep::Draining,
            });
            let record = left
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| serialization("agent_context_action", e))?;
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(error)?;
            let changed = sqlx::query(
                "UPDATE agent_context_actions SET active=0,
            chat=CASE WHEN ?3 IS NOT NULL THEN chat END,
            terminal=CASE WHEN ?3 IS NOT NULL THEN terminal END,
            record_json=COALESCE(?3,record_json)
            WHERE agent_id=?1 AND record_json=?2 AND (chat IS NOT NULL OR terminal IS NOT NULL)",
            )
            .bind(id.as_str())
            .bind(raw)
            .bind(record)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
            if changed.rows_affected() == 0 {
                // Another reader set it aside first. Its messages may still wait.
                continue;
            }
            if let Some(session) = &chat {
                withdraw_on(&mut tx, session, &key).await?;
            }
            tx.commit().await.map_err(error)?;
            log::warn!("Set aside an unreadable context action for agent {id}");
            return Ok(left);
        }
    }

    /// A cancel racing with the Chat drain may win only before the claim.
    pub async fn cancel_waiting_context_action(
        &self,
        action: &ContextAction,
    ) -> Result<bool, DomainStoreErrorV1> {
        if action.step != ContextStep::Waiting {
            return Ok(false);
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(error)?;
        let ended=sqlx::query("UPDATE agent_context_actions SET active=0,chat=NULL,terminal=NULL,record_json='{}' WHERE agent_id=?1 AND active AND input_id=?2 AND CASE WHEN json_valid(record_json) THEN json_extract(record_json,'$.step')='Waiting' END")
            .bind(action.agent.as_str()).bind(&action.key).execute(&mut *tx).await.map_err(error)?;
        if ended.rows_affected() == 0 {
            return Ok(false);
        }
        if let Some(session) = &action.chat
            && !withdraw_on(&mut tx, session, &action.key).await?
        {
            return Ok(false);
        }
        if action.keeps_messages() {
            let mut left = action.clone();
            left.step = ContextStep::Draining;
            write_on(&mut tx, &left, &left.key).await?;
        }
        tx.commit().await.map_err(error)?;
        Ok(true)
    }

    pub async fn context_actions(&self) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        // Restore the worker independently of the queue fence. A Host may
        // confirm an uncertain first prompt after a backend restart.
        sqlx::query_scalar::<_, String>(
            "SELECT agent_id FROM agent_context_actions
            WHERE active OR (json_valid(record_json) AND (
                json_type(record_json,'$.messages') IS NOT NULL
                OR (terminal IS NOT NULL AND (
                    json_extract(record_json,'$.step') = 'Draining'
                    OR (json_type(record_json,'$.step.Uncertain') IS NOT NULL
                        AND json_extract(record_json,'$.attempts') > 0)))))",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(error)?
        .into_iter()
        .map(|s| AgentIdV1::new(s).map_err(|e| corrupt_identifier("context agent", e)))
        .collect()
    }

    /// Direct input joins any messages still being handed on, whichever
    /// terminal the agent runs in by now. Wakes themselves must be free to
    /// deliver those messages by then.
    pub async fn context_queues_input(
        &self,
        id: &AgentIdV1,
        session: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_context_actions WHERE agent_id=?1
            AND CASE WHEN json_valid(record_json)
                THEN (active AND terminal=?2)
                    OR json_type(record_json,'$.messages') IS NOT NULL END)",
        )
        .bind(id.as_str())
        .bind(session)
        .fetch_one(&self.pool)
        .await
        .map_err(error)
    }

    pub async fn context_holds_terminal(
        &self,
        session: &str,
        receipt: Option<&str>,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_context_actions WHERE terminal=?1 AND active
            AND CASE WHEN json_valid(record_json)
                THEN ?2 IS NULL OR NOT EXISTS (SELECT 1 FROM json_each(record_json,'$.earlier') WHERE value=?2) END)")
            .bind(session).bind(receipt).fetch_one(&self.pool).await.map_err(error)
    }
    pub async fn context_has_earlier(
        &self,
        session: &str,
        earlier: &ContextAside,
        reasons: &[&str],
        since: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        let mut conn = self.pool.acquire().await.map_err(error)?;
        Ok(!outstanding(&mut conn, session, Some((reasons, since)))
            .await?
            .is_disjoint(&earlier.receipts))
    }

    /// Caller holds the agent operation lock. A request and its queue
    /// position, or the answer and the first position, commit together.
    pub async fn keep_context_action(
        &self,
        action: &ContextAction,
        input: Option<&AgentStartTurnIntentV1>,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(error)?;
        let mut action = action.clone();
        if let Some(session) = &action.terminal
            && action.step == ContextStep::Waiting
            && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM agent_context_actions WHERE agent_id=?1 AND input_id=?2)")
                .bind(action.agent.as_str()).bind(&action.key).fetch_one(&mut *tx).await.map_err(error)?
        {
            action.earlier.receipts = outstanding(&mut tx, session, None).await?;
        }
        let failed = matches!(
            action.step,
            ContextStep::Failed(_) | ContextStep::Uncertain(_)
        );
        let first = matches!(
            action.step,
            ContextStep::Starting(_) | ContextStep::Uncertain(_)
        );
        let key = if first {
            format!("{}-first", action.key)
        } else {
            action.key.clone()
        };
        if let Some(intent) = input {
            intent.validate()?;
            let binding =
                validate_current_runtime(&mut tx, &intent.interaction_session_id, &intent.runtime)
                    .await?;
            if binding.agent_id != action.agent
                || action.chat.as_ref() != Some(&intent.interaction_session_id)
                || intent.client_message_id.as_str() != key
            {
                return Err(conflict(
                    &intent.client_message_id,
                    "context action does not match binding",
                ));
            }
            let place = if first {
                place_before_all_on(&mut tx, &intent.interaction_session_id).await?
            } else {
                None
            };
            record_on(
                &mut tx,
                &binding,
                intent,
                AgentQueuedTurnStateV1::Queued,
                intent.requested_at_ms,
                place,
            )
            .await?;
        } else if failed && let Some(session) = &action.chat {
            withdraw_on(&mut tx, session, &key).await?;
        }
        write_on(&mut tx, &action, &key).await?;
        tx.commit().await.map_err(error)
    }

    /// Leaves the row without a session, as one that was set aside, so that no
    /// reader takes it up. Only its key stays, never the summary or a message.
    pub async fn finish_context_action(&self, id: &AgentIdV1) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "UPDATE agent_context_actions SET active=0,chat=NULL,terminal=NULL,record_json='{}'
            WHERE agent_id=?1",
        )
        .bind(id.as_str())
        .execute(&self.pool)
        .await
        .map_err(error)?;
        Ok(())
    }

    /// The key of the agent's latest action, also after it ended, so that a
    /// request repeated after a backend restart starts nothing again.
    pub async fn latest_context_key(
        &self,
        id: &AgentIdV1,
    ) -> Result<Option<String>, DomainStoreErrorV1> {
        let input: Option<String> =
            sqlx::query_scalar("SELECT input_id FROM agent_context_actions WHERE agent_id=?1")
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await
                .map_err(error)?;
        Ok(input.map(|input| input.strip_suffix("-first").unwrap_or(&input).to_owned()))
    }
}
