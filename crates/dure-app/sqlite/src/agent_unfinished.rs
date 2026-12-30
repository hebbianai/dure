//! Durable dismissals ("It's fine as it is") of unfinished-agent notices (#4859).

use dure_app::{
    AgentIdV1, AgentInteractionSessionIdV1, AgentRuntimeTransitionRecordV1,
    AgentUnfinishedDismissalV1, DomainStoreErrorV1, OperationIdV1,
};
use serde_json::Value;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::error::{corrupt_identifier, map_sqlx};

pub(crate) const CREATE_UNFINISHED_DISMISSALS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_unfinished_dismissals (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    episode TEXT NOT NULL CHECK (length(episode) > 0),
    dismissed_at_ms INTEGER NOT NULL CHECK (dismissed_at_ms >= 0)
)
"#;

/// Turn history facts across every timeline epoch of a Chat conversation, used
/// so moves/re-epochs never reset unfinished-agent episodes or falsely claim
/// zero completed turns (#4859).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AgentChatTurnSummaryV1 {
    /// `item_id` of the newest turn lifecycle row (`turn_completed`,
    /// `turn_failed`, `turn_canceled`, or `turn_started`) across all epochs.
    pub latest_turn_item_id: Option<String>,
    /// True if any `turn_completed` row exists in any epoch of the session.
    pub has_completed_turn: bool,
    /// True if any user message or turn lifecycle row exists in any epoch.
    pub has_user_input: bool,
}

impl SqliteDomainStore {
    pub async fn agent_unfinished_dismissal(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<Option<AgentUnfinishedDismissalV1>, DomainStoreErrorV1> {
        Ok(self
            .agent_unfinished_dismissals_of(std::slice::from_ref(agent_id))
            .await?
            .pop())
    }

    pub async fn agent_unfinished_dismissals_of(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentUnfinishedDismissalV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agent_id, episode, dismissed_at_ms FROM agent_unfinished_dismissals \
             WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(") ORDER BY agent_id");
        query
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_unfinished_dismissals", error))?
            .iter()
            .map(parse_row)
            .collect()
    }

    /// Records the person's dismissal of `dismissal.episode`. Returns whether
    /// the stored episode changed. Refuses an unknown or removed Agent.
    pub async fn dismiss_agent_unfinished(
        &self,
        dismissal: &AgentUnfinishedDismissalV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        const OP: &str = "dismiss_agent_unfinished";
        dismissal.validate()?;
        let mut tx = self.begin_immediate_with_retry(OP).await?;
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(dismissal.agent_id.as_str())
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| map_sqlx(OP, error))?;
        if !present {
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: dismissal.agent_id.as_str().to_owned(),
            });
        }
        let changed = sqlx::query(
            "INSERT INTO agent_unfinished_dismissals (agent_id, episode, dismissed_at_ms) \
             VALUES (?1, ?2, ?3) \
             ON CONFLICT(agent_id) DO UPDATE SET \
                 episode = excluded.episode, \
                 dismissed_at_ms = excluded.dismissed_at_ms \
             WHERE agent_unfinished_dismissals.episode <> excluded.episode",
        )
        .bind(dismissal.agent_id.as_str())
        .bind(&dismissal.episode)
        .bind(dismissal.dismissed_at_ms)
        .execute(&mut *tx)
        .await
        .map_err(|error| map_sqlx(OP, error))?
        .rows_affected()
            > 0;
        tx.commit().await.map_err(|error| map_sqlx(OP, error))?;
        Ok(changed)
    }

    /// Reads cross-epoch turn facts for a Chat conversation (#4859).
    pub async fn agent_chat_turn_summary(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<AgentChatTurnSummaryV1, DomainStoreErrorV1> {
        let sid = interaction_session_id.as_str();
        let latest_turn_item_id: Option<String> = sqlx::query_scalar(
            "SELECT item_id FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 \
               AND body_type = 'lifecycle' \
               AND lifecycle_state IN ('turn_completed', 'turn_failed', 'turn_canceled', 'turn_started') \
             ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
        )
        .bind(sid)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("agent_chat_turn_summary_latest", error))?;

        let has_completed_turn: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 \
               AND body_type = 'lifecycle' \
               AND lifecycle_state = 'turn_completed')",
        )
        .bind(sid)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("agent_chat_turn_summary_completed", error))?;

        let has_user_input = latest_turn_item_id.is_some()
            || sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
                 WHERE interaction_session_id = ?1 \
                   AND ((body_type = 'message' AND json_extract(body_json, '$.role') = 'user') \
                        OR body_type = 'notice'))",
            )
            .bind(sid)
            .fetch_one(&self.pool)
            .await
            .map_err(|error| map_sqlx("agent_chat_turn_summary_user", error))?;

        Ok(AgentChatTurnSummaryV1 {
            latest_turn_item_id,
            has_completed_turn,
            has_user_input,
        })
    }

    async fn committed_moves(
        &self,
        agent_id: &AgentIdV1,
        operation: &'static str,
    ) -> Result<Vec<String>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT record_json FROM agent_runtime_transitions \
             WHERE agent_id = ?1 AND state = 'committed' \
             ORDER BY updated_at_ms DESC, rowid DESC LIMIT 32",
        )
        .bind(agent_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx(operation, error))
    }

    /// The agent's last 32 moves that took effect, newest first, back to one
    /// that can't be read. A terminal that was started again is no move.
    pub async fn committed_agent_moves(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<Vec<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
        let records = self
            .committed_moves(agent_id, "committed_agent_moves")
            .await?;
        Ok(records
            .iter()
            .map_while(|record| serde_json::from_str(record).ok())
            .collect())
    }

    /// Walks committed runtime transitions backwards from `current_epoch` to
    /// find the originating native `terminal_epoch` across account moves or
    /// resumes where no new turn has run on `current_epoch` (#4859).
    pub async fn terminal_origin_epoch(
        &self,
        agent_id: &AgentIdV1,
        current_epoch: &str,
    ) -> Result<Option<String>, DomainStoreErrorV1> {
        let records = self
            .committed_moves(agent_id, "terminal_origin_epoch")
            .await?;
        let mut cur = current_epoch.to_owned();
        let mut origin: Option<String> = None;
        for raw in records {
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let target_epoch = value
                .pointer("/targetAuthority/authority/terminalEpoch")
                .and_then(Value::as_str);
            let source_epoch = value
                .pointer("/intent/sourceAuthority/authority/terminalEpoch")
                .and_then(Value::as_str);
            if target_epoch == Some(cur.as_str())
                && let Some(source) = source_epoch
                && !source.is_empty()
                && source != cur
            {
                cur = source.to_owned();
                origin = Some(cur.clone());
            }
        }
        Ok(origin)
    }

    /// Whether a terminal parent's inbox already received a child-result
    /// Message for `operation_id` reporting a finished turn, error, first-prompt
    /// loss, or ending (excluding open/cleared input/approval/dialog/held-prompt
    /// waits). Survives backend restarts (#4859).
    pub async fn terminal_child_result_already_sent(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let run_tag = format!("Run `{}`", operation_id.as_str());
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT interaction_id, json_extract(record_json, '$.common.descriptionMarkdown') \
             FROM workflow_interactions \
             WHERE ((interaction_id >= 'message.child-result.' AND interaction_id < 'message.child-result/') \
                 OR (interaction_id >= 'message.child-results.' AND interaction_id < 'message.child-results/')) \
               AND instr(COALESCE(json_extract(record_json, '$.common.descriptionMarkdown'), ''), ?1) > 0",
        )
        .bind(&run_tag)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("terminal_child_result_already_sent", error))?;
        Ok(rows.into_iter().any(|(id, body)| {
            body.as_deref()
                .is_some_and(|markdown| is_reported_terminal_child_result(&id, markdown))
        }))
    }

    /// Whether a terminal parent's inbox already received any
    /// `message.child-unfinished.*` notice for `operation_id`.
    pub async fn terminal_child_unfinished_already_sent(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let run_tag = format!("Run `{}`", operation_id.as_str());
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM workflow_interactions \
             WHERE interaction_id >= 'message.child-unfinished.' \
               AND interaction_id < 'message.child-unfinished/' \
               AND instr(COALESCE(json_extract(record_json, '$.common.descriptionMarkdown'), ''), ?1) > 0)",
        )
        .bind(&run_tag)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("terminal_child_unfinished_already_sent", error))
    }

    /// Whether a Chat parent's conversation already received or queued any
    /// unfinished notice with `prefix` (`child-unfinished-<run_hash>-`).
    pub async fn chat_child_unfinished_already_sent(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        prefix: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let upper = format!("{prefix}{}", char::MAX);
        sqlx::query_scalar(
            "SELECT EXISTS( \
                SELECT 1 FROM agent_turn_effects \
                WHERE interaction_session_id = ?1 \
                  AND client_message_id >= ?2 AND client_message_id < ?3 \
             ) OR EXISTS( \
                SELECT 1 FROM agent_queued_turns \
                WHERE interaction_session_id = ?1 \
                  AND client_message_id >= ?2 AND client_message_id < ?3 \
             )",
        )
        .bind(interaction_session_id.as_str())
        .bind(prefix)
        .bind(&upper)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("chat_child_unfinished_already_sent", error))
    }
}

fn is_reported_terminal_child_result(interaction_id: &str, body: &str) -> bool {
    if interaction_id.starts_with("message.child-results.") {
        return true;
    }
    !body.contains("outcome `input_required`")
        && !body.contains("outcome `approval_required`")
        && !body.contains("outcome `dialog_open`")
        && !body.contains("outcome `held_prompts`")
        && !body.contains("is no longer pending")
}

fn parse_row(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<AgentUnfinishedDismissalV1, DomainStoreErrorV1> {
    let record = AgentUnfinishedDismissalV1 {
        agent_id: AgentIdV1::new(row.get::<String, _>("agent_id"))
            .map_err(|error| corrupt_identifier("unfinished dismissal agent", error))?,
        episode: row.get("episode"),
        dismissed_at_ms: row.get("dismissed_at_ms"),
    };
    record.validate()?;
    Ok(record)
}

pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_unfinished_dismissals WHERE agent_id = \
         (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
        AgentInteractionProfileV1, AgentProviderConversationPlanV1, AgentRecordV1,
        AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1, AgentRuntimeSourceStopPolicyV1,
        AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
        AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionStore as _,
        AgentUnfinishedDismissalV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, DomainStoreErrorV1,
        OperationIdV1, ProjectIdV1, ProjectRecordV1, ProviderIdV1, ProviderPermissionModeV1,
        RuntimeKindIdV1, SessionBindingRecordV1, WorkspaceIdV1, WorkspaceRecordV1,
        agent_runtime_native_launch_identity_v1,
    };

    use crate::SqliteDomainStore;

    async fn seeded_store() -> (tempfile::TempDir, SqliteDomainStore, AgentIdV1) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("state.sqlite3"))
            .await
            .unwrap();
        assert_eq!(
            store.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let project = ProjectIdV1::new("project-1").unwrap();
        let workspace = WorkspaceIdV1::new("workspace-1").unwrap();
        let agent = AgentIdV1::new("agent-1").unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project.clone(),
                root_path: "/tmp/project-1".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace.clone(),
                project_id: project,
                root_path: "/tmp/project-1/.worktrees/agent-1".into(),
                base_commit_sha: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent.clone(),
                workspace_id: workspace,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: "Agent".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        (dir, store, agent)
    }

    #[tokio::test]
    async fn dismissal_persists_deduplicates_same_episode_and_advances_on_new_episode() {
        let (_dir, store, agent) = seeded_store().await;
        assert_eq!(
            store.agent_unfinished_dismissal(&agent).await.unwrap(),
            None
        );

        let first = AgentUnfinishedDismissalV1 {
            agent_id: agent.clone(),
            episode: "stopped:op-1".into(),
            dismissed_at_ms: 100,
        };
        assert!(store.dismiss_agent_unfinished(&first).await.unwrap());
        assert_eq!(
            store.agent_unfinished_dismissal(&agent).await.unwrap(),
            Some(first.clone())
        );
        assert!(!store.dismiss_agent_unfinished(&first).await.unwrap());

        let next = AgentUnfinishedDismissalV1 {
            agent_id: agent.clone(),
            episode: "rest:op-2:5000".into(),
            dismissed_at_ms: 200,
        };
        assert!(store.dismiss_agent_unfinished(&next).await.unwrap());
        assert_eq!(
            store
                .agent_unfinished_dismissals_of(std::slice::from_ref(&agent))
                .await
                .unwrap(),
            vec![next]
        );

        let missing = AgentUnfinishedDismissalV1 {
            agent_id: AgentIdV1::new("agent-missing").unwrap(),
            episode: "stopped:op-1".into(),
            dismissed_at_ms: 100,
        };
        assert!(matches!(
            store.dismiss_agent_unfinished(&missing).await,
            Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn terminal_origin_epoch_walks_committed_native_transitions() {
        let (_dir, store, agent) = seeded_store().await;
        let selection = AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        };
        let source_auth = AgentCheckpointBindingAuthorityV1 {
            schema_version: 1,
            binding: SessionBindingRecordV1 {
                agent_id: agent.clone(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "session-1".into(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 10,
            },
            runtime_workspace_id: "rw-1".into(),
            runner_principal: "runner-1".into(),
            runner_instance: "inst-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "epoch-1".into(),
            updated_at_ms: 10,
        };
        store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&source_auth)
            .await
            .unwrap();

        let op = OperationIdV1::new("move-native-1").unwrap();
        let target_id = agent_runtime_native_launch_identity_v1(&op);
        let mut target_auth = source_auth.clone();
        target_auth.binding.session_id = target_id.session_id;
        target_auth.binding.credential_reference_id = Some("acct-b".into());
        target_auth.binding.binding_generation = 2;
        target_auth.terminal_epoch = "epoch-2".into();
        target_auth.updated_at_ms = 20;

        store
            .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id: op.clone(),
                idempotency_key: "move-native-1-key".into(),
                source: selection,
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: source_auth,
                },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: AgentProviderConversationPlanV1::fresh(),
                target_interaction_profile: AgentInteractionProfileV1::NativeCli,
                target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                    reference_id: "acct-b".into(),
                    credential_generation: Some("gen-b".into()),
                },
                target_launch_selection: None,
                workspace_move: None,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
                requested_at_ms: 15,
            })
            .await
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&target_auth)
            .await
            .unwrap();
        for (rev, advance) in [
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target_auth,
                }),
                launch_idempotency_key: Some(target_id.launch_idempotency_key),
                workspace: None,
            },
            AgentRuntimeTransitionAdvanceV1::Committed,
        ]
        .into_iter()
        .enumerate()
        {
            store
                .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: op.clone(),
                    expected_journal_revision: i64::try_from(rev).unwrap() + 1,
                    advance,
                    advanced_at_ms: 20,
                })
                .await
                .unwrap();
        }

        assert_eq!(
            store
                .terminal_origin_epoch(&agent, "epoch-2")
                .await
                .unwrap()
                .as_deref(),
            Some("epoch-1")
        );
        assert_eq!(
            store
                .terminal_origin_epoch(&agent, "epoch-1")
                .await
                .unwrap(),
            None
        );
    }

    #[test]
    fn terminal_child_result_classifier_distinguishes_results_from_open_waits() {
        use super::is_reported_terminal_child_result;

        assert!(!is_reported_terminal_child_result(
            "message.child-result.1111",
            "Agent `agent-1` · Run `run-1` · outcome `approval_required`.\n",
        ));
        assert!(!is_reported_terminal_child_result(
            "message.child-result.2222",
            "Agent `agent-1` · Run `run-1` · outcome `input_required`.\n",
        ));
        assert!(!is_reported_terminal_child_result(
            "message.child-result.3333",
            "The request from your child Run **w** is no longer pending.\n\nAgent `agent-1` · Run `run-1`.\n",
        ));
        assert!(is_reported_terminal_child_result(
            "message.child-result.4444",
            "Agent `agent-1` · Run `run-1` · outcome `turn_completed`.\n",
        ));
        assert!(is_reported_terminal_child_result(
            "message.child-result.5555",
            "Its first prompt was not sent.\n\nAgent `agent-1` · Run `run-1`.\n",
        ));
        assert!(is_reported_terminal_child_result(
            "message.child-results.6666",
            "2 children exited.\n\nAgent `agent-1` · Run `run-1` · outcome `exited`.\n",
        ));
    }
}
