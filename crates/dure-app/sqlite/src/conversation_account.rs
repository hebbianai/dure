//! Whether Dure moved a provider conversation to another account.

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentRecoveryStore as _, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionRecordV1, AgentSpawnJournalReceiptV1, AgentSpawnParentV1,
    DomainStoreErrorV1, OperationIdV1, ProviderIdV1,
};
use serde::de::DeserializeOwned;

use crate::SqliteDomainStore;
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::error::{map_sqlx, serialization};

const COMMITTED_TRANSITIONS: &str = "SELECT record_json FROM agent_runtime_transitions \
    WHERE state = 'committed' \
    AND json_extract(record_json, '$.intent.providerConversationRef') = ?1";
/// The first change committed after an instant, by the revision it replaced.
const LEFT_SINCE: &str = "SELECT record_json FROM agent_runtime_transitions \
    WHERE agent_id = ?1 AND state = 'committed' AND updated_at_ms > ?2 \
    ORDER BY json_extract(record_json, '$.intent.source.revision') LIMIT 1";
/// The last move of an Agent to another provider, or the one being made.
const LAST_PROVIDER_MOVE: &str = "SELECT operation_id FROM agent_runtime_transitions \
    WHERE agent_id = ?1 AND (state = 'committed' OR operation_id = ?2) \
    AND json_extract(record_json, '$.intent.targetProviderId') IS NOT NULL \
    ORDER BY json_extract(record_json, '$.intent.source.revision') DESC LIMIT 1";
/// Those of the named Agents that run in a terminal; where none is named, the
/// open ones whose terminal is on a conversation. Whatever mode their person
/// picked: the app's own start names Bypass itself and knows none but that and
/// Default, so one set to another, such as Plan, would start in the account's.
fn agents_in_terminals() -> String {
    format!(
        "SELECT selections.agent_id \
         FROM agent_runtime_selections AS selections \
         LEFT JOIN session_bindings AS bindings USING (agent_id) \
         WHERE selections.provider_id = ?1 AND selections.interaction_profile = 'native_cli' \
         AND CASE json_array_length(?3) \
             WHEN 0 THEN bindings.provider_conversation_id = ?2 AND NOT EXISTS \
                 (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}) \
             ELSE selections.agent_id IN (SELECT value FROM json_each(?3)) END"
    )
}
const SPAWNS: &str = "SELECT receipt_json FROM agent_spawn_receipts \
    WHERE COALESCE(json_extract(receipt_json, '$.plan.request.providerConversationRef'), \
                   json_extract(receipt_json, '$.plan.request.providerConversationFork.conversationRef')) = ?1";

impl SqliteDomainStore {
    /// A committed transition resumed the conversation on another account, or
    /// an Agent was started on it with a chosen account.
    ///
    /// The conversation is the key, not the Agent's current selection. A
    /// provider can keep the account a conversation began on as its owner
    /// through every later launch (Claude Code does), and a resume or a rehost
    /// replaces the selection without a transition of its own. This reads
    /// every transition and spawn, so ask it for a launch, not for a view.
    pub async fn conversation_moved_account(
        &self,
        provider_id: &ProviderIdV1,
        conversation: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let transitions: Vec<AgentRuntimeTransitionRecordV1> =
            self.records_of(COMMITTED_TRANSITIONS, conversation).await?;
        // A move to another provider (#2857) resumes no conversation there.
        if transitions.iter().any(|transition| {
            transition.intent.target_provider_id() == provider_id
                && transition.intent.moves_account()
        }) {
            return Ok(true);
        }
        let spawns: Vec<AgentSpawnJournalReceiptV1> = self.records_of(SPAWNS, conversation).await?;
        Ok(spawns.iter().any(|spawn| {
            &spawn.plan.request.provider_id == provider_id
                && spawn.plan.request.resumes_on_chosen_account()
        }))
    }

    /// The accounts Dure switched a conversation away from, each once. As
    /// [`Self::conversation_moved_account`], this reads every transition.
    pub async fn accounts_conversation_left(
        &self,
        provider_id: &ProviderIdV1,
        conversation: &str,
    ) -> Result<Vec<AgentExecutionProfileV1>, DomainStoreErrorV1> {
        let transitions: Vec<AgentRuntimeTransitionRecordV1> =
            self.records_of(COMMITTED_TRANSITIONS, conversation).await?;
        let mut left: Vec<AgentExecutionProfileV1> = Vec::new();
        for transition in transitions {
            let source = &transition.intent.source;
            if transition.intent.moves_account()
                && &source.provider_id == provider_id
                && !left.contains(&source.execution_profile)
            {
                left.push(source.execution_profile.clone());
            }
        }
        Ok(left)
    }

    /// Whether recovery, and nobody's press, put `agent_id` on the provider it
    /// runs on (#2857), or does so with `operation_id`. No committed change is
    /// ever removed, so this holds through every later start, whatever
    /// conversation or login it is on by then.
    pub async fn agent_changed_provider_by_itself(
        &self,
        agent_id: &AgentIdV1,
        operation_id: Option<&OperationIdV1>,
    ) -> Result<bool, DomainStoreErrorV1> {
        let Some(moved_by) = sqlx::query_scalar::<_, String>(LAST_PROVIDER_MOVE)
            .bind(agent_id.as_str())
            .bind(operation_id.map(OperationIdV1::as_str))
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_last_provider_move", error))?
        else {
            return Ok(false);
        };
        let moved_by = OperationIdV1::new(moved_by)
            .map_err(|error| crate::error::corrupt_identifier("transition operation_id", error))?;
        let attempts = self.agent_recovery_attempts(agent_id).await?;
        Ok(attempts
            .iter()
            .any(|attempt| attempt.owns_runtime_operation(&moved_by)))
    }

    /// The same of the Agent that ran in `session`, or else of the one whose
    /// terminal is on `conversation` now. For a start of the app's own in the
    /// Default mode, which doesn't know its Agent.
    pub async fn start_names_default_mode(
        &self,
        provider_id: &ProviderIdV1,
        session: Option<&AgentSpawnParentV1>,
        conversation: Option<&str>,
    ) -> Result<bool, DomainStoreErrorV1> {
        let session = session.map(std::slice::from_ref).unwrap_or_default();
        let ran = self.recorded_session_agents(session).await?;
        let ran: Vec<&str> = ran.iter().map(|(_, agent)| agent.as_str()).collect();
        let agents = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(agents_in_terminals()))
            .bind(provider_id.as_str())
            .bind(conversation)
            .bind(serde_json::json!(ran).to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_conversation_mode", error))?;
        for agent in agents {
            let agent = AgentIdV1::new(agent).map_err(|error| {
                crate::error::corrupt_identifier("conversation agent_id", error)
            })?;
            if self.agent_changed_provider_by_itself(&agent, None).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The provider and login `agent_id` ran on at `at_ms`, such as when a
    /// turn of it failed: what the first change committed since then left, or
    /// what it runs on now when none was. No committed change is ever
    /// removed, so this holds however often the Agent moved since. `None`
    /// where it came to that login only later: the instant is from before this
    /// Agent, in a conversation it resumed, or a native rehost, which keeps no
    /// such record, replaced the login.
    pub async fn agent_login_at(
        &self,
        agent_id: &AgentIdV1,
        at_ms: i64,
    ) -> Result<Option<(ProviderIdV1, AgentExecutionProfileV1)>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_login_at", error))?;
        let left = sqlx::query_scalar::<_, String>(LEFT_SINCE)
            .bind(agent_id.as_str())
            .bind(at_ms)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_login_at", error))?;
        let selection = match left {
            Some(record) => Some(
                serde_json::from_str::<AgentRuntimeTransitionRecordV1>(&record)
                    .map_err(|error| serialization("agent runtime transition", error))?
                    .intent
                    .source,
            ),
            None => {
                crate::agent_runtime_transition::selection_on(&mut connection, agent_id).await?
            }
        };
        Ok(selection
            .filter(|selection| selection.updated_at_ms <= at_ms)
            .map(|selection| (selection.provider_id, selection.execution_profile)))
    }

    async fn records_of<T: DeserializeOwned>(
        &self,
        query: &'static str,
        conversation: &str,
    ) -> Result<Vec<T>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(query)
            .bind(conversation)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_conversation_account", error))?
            .iter()
            .map(|record| {
                serde_json::from_str(record)
                    .map_err(|error| serialization("conversation account", error))
            })
            .collect()
    }
}

/// A point in a conversation's history. A later selection supersedes it
/// only for calls from that instant on.
pub struct UsageBinding {
    pub agent_id: String,
    pub name: String,
    pub conversation: String,
    pub account: String,
    pub at: i64,
}

impl SqliteDomainStore {
    /// Current assignments in one read: login, Agent ID, name and whether
    /// the Run started in its provider's cloud, outside the Host census.
    pub async fn login_agent_names(
        &self,
        provider: &ProviderIdV1,
    ) -> Result<Vec<(String, String, String, bool)>, DomainStoreErrorV1> {
        let query = sqlx::AssertSqlSafe(login_agent_query());
        sqlx::query_as(query)
            .bind(provider.as_str())
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("login_agent_names", error))
    }

    /// Candidates for a shared conversation, including agents on the default
    /// login. Only the selected surface counts. A binding alone says nothing
    /// about whether the provider still runs.
    pub async fn shared_conversation_agents(
        &self,
        provider: &ProviderIdV1,
        conversation: Option<&str>,
    ) -> Result<Vec<(AgentIdV1, String)>, DomainStoreErrorV1> {
        let query = sqlx::AssertSqlSafe(format!(
            "WITH current AS (
                SELECT selections.agent_id, COALESCE(a.given_name, a.display_name) AS name,
                       CASE selections.interaction_profile WHEN 'native_cli'
                           THEN b.provider_conversation_id ELSE i.provider_conversation_ref END AS conversation
                FROM agent_runtime_selections selections JOIN agents a USING(agent_id)
                LEFT JOIN session_bindings b USING(agent_id)
                LEFT JOIN agent_interaction_sessions i USING(agent_id)
                WHERE selections.provider_id = ?1 AND {}
             )
             SELECT agent_id, name FROM current WHERE conversation IN (
                 SELECT conversation FROM current WHERE conversation IS NOT NULL
                   AND (?2 IS NULL OR conversation = ?2)
                 GROUP BY conversation HAVING count(*) > 1
             )",
            active_assignment()
        ));
        sqlx::query_as::<_, (String, String)>(query)
            .bind(provider.as_str())
            .bind(conversation)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("shared_conversation_agents", error))?
            .into_iter()
            .map(|(id, name)| {
                AgentIdV1::new(id)
                    .map(|agent| (agent, name))
                    .map_err(|error| {
                        crate::error::corrupt_identifier("conversation agent_id", error)
                    })
            })
            .collect()
    }

    /// The same active assignments as the account list, including default
    /// logins and the selected model for limits that apply only to it.
    pub async fn active_login_agents(
        &self,
    ) -> Result<Vec<(AgentRuntimeSelectionV1, String)>, DomainStoreErrorV1> {
        use crate::agent_runtime_transition::{SELECTION_COLUMNS, selection_from_row};
        use sqlx::Row as _;

        let query = sqlx::AssertSqlSafe(format!(
            "SELECT {SELECTION_COLUMNS}, COALESCE(a.given_name, a.display_name) AS name
             FROM agent_runtime_selections AS selections JOIN agents a USING (agent_id)
             WHERE {}
             ORDER BY name, selections.agent_id",
            active_assignment()
        ));
        sqlx::query(query)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("active_login_agents", error))?
            .into_iter()
            .map(|row| {
                let name = row
                    .try_get("name")
                    .map_err(|error| map_sqlx("active_login_agents", error))?;
                Ok((selection_from_row(row)?, name))
            })
            .collect()
    }

    /// A restart replaces the selection timestamp. Earlier selections also
    /// survive in request, stop and transition receipts. Only a committed
    /// target is evidence of a change. A completed removal retires the
    /// Agent even while the store retains its receipts.
    pub async fn usage_bindings(
        &self,
        provider: &ProviderIdV1,
        limit: i64,
    ) -> Result<Vec<UsageBinding>, DomainStoreErrorV1> {
        let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(HISTORY)
            .bind(provider.as_str())
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("usage_bindings", error))?;
        Ok(rows
            .into_iter()
            .map(|(agent_id, name, conversation, account, at)| UsageBinding {
                agent_id,
                name,
                conversation,
                account,
                at,
            })
            .collect())
    }
}

pub(super) fn login_agent_query() -> String {
    format!(
        r#"
            SELECT json_extract(selection_json, '$.executionProfile.reference_id'), selections.agent_id,
                   COALESCE(a.given_name, a.display_name),
                   EXISTS (SELECT 1 FROM agent_spawn_receipts AS run
                           WHERE run.planned_agent_id = selections.agent_id
                             AND json_extract(run.receipt_json, '$.plan.request.worktree.kind') = 'cloud')
            FROM agent_runtime_selections AS selections JOIN agents a USING (agent_id)
            WHERE selections.provider_id = ?1
              AND json_extract(selection_json, '$.executionProfile.kind') = 'credential_reference'
              AND {}
            ORDER BY 3, selections.agent_id
        "#,
        active_assignment()
    )
}

fn active_assignment() -> String {
    format!(
        r#"NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes
                  WHERE {} AND closes.state = 'stopped')
              AND selections.agent_id NOT IN (
                  SELECT agent_id FROM agent_runtime_closes
                  WHERE json_extract(removal_json, '$.completedAtMs') IS NOT NULL)
              AND selections.agent_id NOT IN (
                  SELECT agent_id FROM agent_runtime_transitions
                  WHERE state IN ('source_stopped','repair_required','target_started'))
        "#,
        crate::agent_runtime_close::EFFECTIVE_CLOSE
    )
}

pub(super) const HISTORY: &str = r#"
        WITH current_binding(agent_id, conversation, account, at_ms) AS (
            SELECT s.agent_id, CASE s.interaction_profile WHEN 'native_cli'
                THEN b.provider_conversation_id ELSE i.provider_conversation_ref END,
                json_extract(s.selection_json,'$.executionProfile.reference_id'), s.updated_at_ms
            FROM agent_runtime_selections s
            LEFT JOIN session_bindings b USING(agent_id)
            LEFT JOIN agent_interaction_sessions i USING(agent_id)
            WHERE s.provider_id = ?1
            UNION ALL
            SELECT b.agent_id, b.provider_conversation_id, b.credential_reference_id, b.bound_at_ms
            FROM session_bindings b JOIN agents a USING(agent_id)
            WHERE a.provider_id = ?1 AND NOT EXISTS
                (SELECT 1 FROM agent_runtime_selections s WHERE s.agent_id=b.agent_id)
            UNION ALL
            SELECT i.agent_id, i.provider_conversation_ref, json_extract(i.execution_profile_json,'$.reference_id'), i.created_at_ms
            FROM agent_interaction_sessions i WHERE i.provider_id = ?1 AND NOT EXISTS
                (SELECT 1 FROM agent_runtime_selections s WHERE s.agent_id=i.agent_id)
        ), observed(agent_id, selection, authority, conversation) AS (
            SELECT agent_id, json_extract(record_json,'$.intent.source'),
                json_extract(record_json,'$.intent.sourceAuthority'), json_extract(record_json,'$.intent.providerConversationRef')
            FROM agent_runtime_transitions
            UNION ALL
            SELECT agent_id, json_extract(record_json,'$.intent.source'),
                json_extract(record_json,'$.intent.sourceAuthority'), json_extract(record_json,'$.intent.providerConversationRef')
            FROM agent_runtime_closes
            UNION ALL
            SELECT agent_id, json_extract(outcome_json,'$.selection'), json_extract(outcome_json,'$.authority'), NULL
            FROM agent_runtime_transition_requests WHERE json_extract(outcome_json,'$.kind') = 'unchanged'
            UNION ALL
            SELECT agent_id, runtime_selection_json, runtime_authority_json, NULL FROM agent_dispatch_stops
        ), history(agent_id, conversation, account, at_ms) AS (
            SELECT * FROM current_binding
            UNION ALL
            SELECT agent_id, COALESCE(json_extract(authority,'$.authority.binding.providerConversationId'),
                json_extract(authority,'$.binding.providerConversationRef'), conversation),
                json_extract(selection,'$.executionProfile.reference_id'), json_extract(selection,'$.updatedAtMs')
            FROM observed WHERE json_extract(selection,'$.providerId') = ?1
            UNION ALL
            SELECT agent_id, COALESCE(json_extract(record_json,'$.targetAuthority.authority.binding.providerConversationId'),
                json_extract(record_json,'$.targetAuthority.binding.providerConversationRef'),
                CASE WHEN json_extract(record_json,'$.intent.targetProviderId') IS NULL
                    THEN json_extract(record_json,'$.intent.providerConversationRef') END),
                json_extract(record_json,'$.intent.targetExecutionProfile.reference_id'), updated_at_ms
            FROM agent_runtime_transitions WHERE state = 'committed'
              AND COALESCE(json_extract(record_json,'$.intent.targetProviderId'),
                  json_extract(record_json,'$.intent.source.providerId')) = ?1
            UNION ALL
            SELECT json_extract(receipt_json,'$.plan.agentId'),
                COALESCE(json_extract(receipt_json,'$.plan.request.providerConversationRef'),
                         json_extract(receipt_json,'$.plan.request.providerConversationFork.conversationRef')),
                json_extract(receipt_json,'$.plan.request.executionProfile.reference_id'), created_at_ms
            FROM agent_spawn_receipts WHERE state = 'succeeded'
              AND json_extract(receipt_json,'$.plan.request.providerId') = ?1
        )
        SELECT DISTINCT h.agent_id, COALESCE(a.given_name, a.display_name), h.conversation, COALESCE(h.account,'default'), h.at_ms
        FROM history h JOIN agents a ON a.agent_id = h.agent_id
        LEFT JOIN current_binding active ON active.agent_id = h.agent_id
        WHERE h.conversation IS NOT NULL
          -- A /clear on this provider ends the old conversation's association.
          AND (active.agent_id IS NULL OR active.conversation = h.conversation)
          AND h.agent_id NOT IN (
              SELECT agent_id FROM agent_runtime_closes
              WHERE json_extract(removal_json, '$.completedAtMs') IS NOT NULL)
        LIMIT ?2
        "#;
