//! Read-only inventory of durable Agent/Project/Conversation facts for
//! conversation storage measurement and protection (#4898).
//!
//! Reads only structural metadata from Dure's SQLite store — never provider
//! transcript files or message contents.

use std::collections::{BTreeMap, BTreeSet};

use dure_app::{DomainStoreErrorV1, OperationIdV1};
use sqlx::{AssertSqlSafe, Row};

use crate::SqliteDomainStore;
use crate::agent_recovery::UNFINISHED as UNFINISHED_RECOVERY;
use crate::agent_runtime_close::{EFFECTIVE_CLOSE, transition_follows_close_on};
use crate::agent_runtime_transition::ACTIVE_TRANSITION;
use crate::error::map_sqlx;

/// Durable facts from the control-plane store used to attribute provider
/// conversation files to registered projects and protect conversations still
/// needed by living/resting agents, schedules, goals, unread messages,
/// managed children, or unfinished handovers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConversationStorageInventoryV1 {
    /// Dure-created worktree checkout paths per `project_id` (from
    /// `agent_spawn_receipts` only — never arbitrary `workspaces.root_path`
    /// rows that may point above or outside a project).
    pub project_roots: BTreeMap<String, Vec<String>>,
    /// Known `(provider_id, conversation_id) -> project_id` associations across
    /// active and historical managed agents.
    pub conversation_projects: BTreeMap<(String, String), String>,
    /// Latest stop timestamp (`updated_at_ms` of `agent_runtime_closes` with
    /// `state = 'stopped'`) per `(provider_id, conversation_id)`. The 14-day
    /// cutoff starts at the later of the last file change and this stop time.
    pub conversation_ended_at_ms: BTreeMap<(String, String), i64>,
    /// Conversations `(provider_id, conversation_id)` that must never be
    /// counted as old or offered for removal: living agents, resting agents,
    /// agents targeted by schedules, agents with open (active or paused) goals
    /// or unread messages, and agents with unfinished handovers, transitions,
    /// recoveries, or at-rest changes.
    pub protected_conversations: BTreeSet<(String, String)>,
    /// Conversations belonging to ended agents not yet protected by the checks
    /// above, keyed by `agent_id`, so the control plane can apply
    /// `agent_runtime_stake::manages` (active children) before measuring or
    /// removing.
    pub unprotected_agent_conversations: BTreeMap<String, Vec<(String, String)>>,
}

impl SqliteDomainStore {
    pub async fn conversation_storage_inventory(
        &self,
    ) -> Result<ConversationStorageInventoryV1, DomainStoreErrorV1> {
        self.conversation_storage_inventory_filtered(None).await
    }

    /// Scoped mid-removal protection refresh for the exact remaining
    /// `(provider_id, conversation_id)` candidates, skipping unrelated projects
    /// and worktree root queries (#4898).
    pub async fn conversation_storage_protection_for(
        &self,
        conversations: &BTreeSet<(String, String)>,
    ) -> Result<ConversationStorageInventoryV1, DomainStoreErrorV1> {
        self.conversation_storage_inventory_filtered(Some(conversations))
            .await
    }

    async fn conversation_storage_inventory_filtered(
        &self,
        only_conversations: Option<&BTreeSet<(String, String)>>,
    ) -> Result<ConversationStorageInventoryV1, DomainStoreErrorV1> {
        let mut inventory = ConversationStorageInventoryV1::default();

        // 1. Dure-created worktree checkout paths only (never raw
        //    `workspaces.root_path`, which may lie above or outside the project).
        //    Skipped during mid-removal protection refreshes.
        if only_conversations.is_none() {
            let checkout_rows = sqlx::query(
                r#"
                SELECT DISTINCT w.project_id,
                       json_extract(r.receipt_json, '$.checkoutRegistration.instance.canonicalPath')
                FROM agent_spawn_receipts AS r
                JOIN agents AS a ON a.agent_id = json_extract(r.receipt_json, '$.plan.agentId')
                JOIN workspaces AS w ON w.workspace_id = a.workspace_id
                WHERE json_extract(r.receipt_json, '$.checkoutRegistration.instance.canonicalPath') IS NOT NULL
                "#,
            )
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("conversation_storage_project_roots", error))?;
            for row in checkout_rows {
                let project_id: String = row.get(0);
                let root_path: String = row.get(1);
                let roots = inventory.project_roots.entry(project_id).or_default();
                if !roots.contains(&root_path) {
                    roots.push(root_path);
                }
            }
        }

        // 2. Non-superseded active transitions (resting / mid-transition):
        //    reuses `ACTIVE_TRANSITION`, `EFFECTIVE_CLOSE`, and
        //    `transition_follows_close_on` so a stopped/removed-after-rest
        //    agent whose effective stopped close supersedes the transition is
        //    not permanently protected.
        let candidate_transitions_sql = format!(
            r#"
            SELECT t.operation_id,
                   t.agent_id,
                   (
                       SELECT closes.operation_id
                       FROM agent_runtime_selections AS selections
                       JOIN agent_runtime_closes AS closes
                         ON {EFFECTIVE_CLOSE} AND closes.state = 'stopped'
                       WHERE selections.agent_id = t.agent_id
                       LIMIT 1
                   ) AS stopped_close_op_id
            FROM agent_runtime_transitions AS t
            WHERE {ACTIVE_TRANSITION}
              AND t.agent_id NOT IN (
                  SELECT agent_id FROM agent_runtime_closes
                  WHERE json_extract(removal_json, '$.completedAtMs') IS NOT NULL
              )
            "#
        );
        let candidate_transitions = sqlx::query(AssertSqlSafe(candidate_transitions_sql))
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("conversation_storage_active_transitions", error))?;

        let mut active_transition_op_ids: BTreeSet<String> = BTreeSet::new();
        let mut protected_agent_ids: BTreeSet<String> = BTreeSet::new();
        if !candidate_transitions.is_empty() {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("conversation_storage_transition_lineage", error))?;
            for row in candidate_transitions {
                let transition_op_id: String = row.get(0);
                let agent_id: String = row.get(1);
                let stopped_close_op_id: Option<String> = row.get(2);
                let still_active = match stopped_close_op_id {
                    None => true,
                    Some(close_op_id) => match (
                        OperationIdV1::new(transition_op_id.clone()),
                        OperationIdV1::new(close_op_id),
                    ) {
                        (Ok(t_op), Ok(c_op)) => {
                            transition_follows_close_on(&mut connection, &t_op, &c_op).await?
                        }
                        // Fail safe if a stored operation ID is malformed.
                        _ => true,
                    },
                };
                if still_active {
                    active_transition_op_ids.insert(transition_op_id);
                    protected_agent_ids.insert(agent_id);
                }
            }
        }

        // 3. Remaining protected agent IDs: living agents, active handovers,
        //    unfinished recoveries, pending at-rest changes, non-deleted
        //    schedules, and pending schedule occurrences.
        let protected_agents_sql = format!(
            r#"
            -- Living agents: open selection with no effective stopped close
            SELECT selections.agent_id
            FROM agent_runtime_selections AS selections
            WHERE NOT EXISTS (
                SELECT 1 FROM agent_runtime_closes AS closes
                WHERE {EFFECTIVE_CLOSE} AND closes.state = 'stopped'
            )
            AND selections.agent_id NOT IN (
                SELECT agent_id FROM agent_runtime_closes
                WHERE json_extract(removal_json, '$.completedAtMs') IS NOT NULL
            )
            UNION
            -- Unfinished compaction / handover
            SELECT agent_id
            FROM agent_context_actions
            WHERE active = 1
            UNION
            -- Unfinished recovery (canonical predicate: unstopped and not yet admitted/delivered)
            SELECT agent_id
            FROM agent_recoveries
            WHERE {UNFINISHED_RECOVERY}
            UNION
            -- Pending at-rest runtime change
            SELECT agent_id
            FROM agent_runtime_at_rest_changes
            UNION
            -- Non-deleted schedules targeting an existing agent
            SELECT json_extract(run_template_json, '$.agentPrompt.agentId')
            FROM schedules
            WHERE deleted_at_ms IS NULL
              AND json_extract(run_template_json, '$.agentPrompt.agentId') IS NOT NULL
            UNION
            -- Pending schedule occurrences not yet started for an existing agent
            SELECT json_extract(run_template_json, '$.agentPrompt.agentId')
            FROM schedule_occurrences
            WHERE state = 'pending'
              AND json_extract(run_template_json, '$.agentPrompt.agentId') IS NOT NULL
            UNION
            -- Agents with an open goal (active or paused)
            SELECT agent_id
            FROM agent_goals
            WHERE status IN ('active', 'paused')
            "#
        );
        protected_agent_ids.extend(
            sqlx::query_scalar::<_, String>(AssertSqlSafe(protected_agents_sql))
                .fetch_all(&self.pool)
                .await
                .map_err(|error| map_sqlx("conversation_storage_protected_agents", error))?,
        );

        // Latest stop time per agent from `agent_runtime_closes` (`state = 'stopped'`).
        let stop_time_rows = sqlx::query(
            "SELECT agent_id, MAX(updated_at_ms) \
             FROM agent_runtime_closes \
             WHERE state = 'stopped' \
             GROUP BY agent_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("conversation_storage_stop_times", error))?;
        let mut agent_ended_at_ms: BTreeMap<String, i64> = BTreeMap::new();
        for row in stop_time_rows {
            let agent_id: String = row.get(0);
            let ended_at_ms: i64 = row.get(1);
            agent_ended_at_ms.insert(agent_id, ended_at_ms);
        }

        // 3. All `(agent_id, project_id, provider_id, conversation_id)` records
        //    across current bindings, chat sessions, transitions, closes,
        //    spawns, and active context handovers.
        let conversation_rows = sqlx::query(
            r#"
            WITH agent_conversations(agent_id, provider_id, conversation_id) AS (
                SELECT s.agent_id,
                       s.provider_id,
                       CASE s.interaction_profile
                           WHEN 'native_cli' THEN b.provider_conversation_id
                           ELSE i.provider_conversation_ref
                       END
                FROM agent_runtime_selections AS s
                LEFT JOIN session_bindings AS b ON b.agent_id = s.agent_id
                LEFT JOIN agent_interaction_sessions AS i ON i.agent_id = s.agent_id
                UNION ALL
                SELECT b.agent_id, a.provider_id, b.provider_conversation_id
                FROM session_bindings AS b
                JOIN agents AS a ON a.agent_id = b.agent_id
                UNION ALL
                SELECT i.agent_id, i.provider_id, i.provider_conversation_ref
                FROM agent_interaction_sessions AS i
                UNION ALL
                SELECT t.agent_id,
                       json_extract(t.record_json, '$.intent.source.providerId'),
                       COALESCE(
                           json_extract(t.record_json, '$.intent.sourceAuthority.authority.binding.providerConversationId'),
                           json_extract(t.record_json, '$.intent.sourceAuthority.binding.providerConversationRef'),
                           json_extract(t.record_json, '$.intent.providerConversationRef')
                       )
                FROM agent_runtime_transitions AS t
                UNION ALL
                SELECT t.agent_id,
                       COALESCE(
                           json_extract(t.record_json, '$.intent.targetProviderId'),
                           json_extract(t.record_json, '$.intent.source.providerId')
                       ),
                       COALESCE(
                           json_extract(t.record_json, '$.targetAuthority.authority.binding.providerConversationId'),
                           json_extract(t.record_json, '$.targetAuthority.binding.providerConversationRef'),
                           CASE
                               WHEN json_extract(t.record_json, '$.intent.targetProviderId') IS NULL
                               THEN json_extract(t.record_json, '$.intent.providerConversationRef')
                           END
                       )
                FROM agent_runtime_transitions AS t
                UNION ALL
                SELECT c.agent_id,
                       json_extract(c.record_json, '$.intent.source.providerId'),
                       COALESCE(
                           json_extract(c.record_json, '$.intent.sourceAuthority.authority.binding.providerConversationId'),
                           json_extract(c.record_json, '$.intent.sourceAuthority.binding.providerConversationRef'),
                           json_extract(c.record_json, '$.intent.providerConversationRef')
                       )
                FROM agent_runtime_closes AS c
                UNION ALL
                SELECT json_extract(r.receipt_json, '$.plan.agentId'),
                       json_extract(r.receipt_json, '$.plan.request.providerId'),
                       COALESCE(
                           json_extract(r.receipt_json, '$.plan.request.providerConversationRef'),
                           json_extract(r.receipt_json, '$.plan.request.providerConversationFork.conversationRef')
                       )
                FROM agent_spawn_receipts AS r
                UNION ALL
                SELECT ctx.agent_id,
                       COALESCE(s.provider_id, a.provider_id),
                       json_extract(ctx.record_json, '$.conversation')
                FROM agent_context_actions AS ctx
                JOIN agents AS a ON a.agent_id = ctx.agent_id
                LEFT JOIN agent_runtime_selections AS s ON s.agent_id = ctx.agent_id
            )
            SELECT DISTINCT ac.agent_id, w.project_id, ac.provider_id, ac.conversation_id
            FROM agent_conversations AS ac
            JOIN agents AS a ON a.agent_id = ac.agent_id
            JOIN workspaces AS w ON w.workspace_id = a.workspace_id
            WHERE ac.provider_id IS NOT NULL
              AND ac.conversation_id IS NOT NULL
              AND ac.conversation_id != ''
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("conversation_storage_conversations", error))?;

        // Apply the same unread-message check `agent_lifecycle.rs` uses before
        // removal in one set-based query, and pre-filter potential managers so
        // `control-plane` only runs `agent_runtime_stake::manages` on ended
        // agents that have ever managed or spawned a child.
        let unread_agents = self.agents_with_unread_messages().await?;
        protected_agent_ids.extend(unread_agents);
        let potential_managers = self.potential_manager_agents().await?;
        let mut ambiguous_conversations: BTreeSet<(String, String)> = BTreeSet::new();

        for row in conversation_rows {
            let agent_id: String = row.get(0);
            let project_id: String = row.get(1);
            let provider_id: String = row.get(2);
            let conversation_id: String = row.get(3);
            let key = (provider_id, conversation_id);
            if let Some(filter) = only_conversations
                && !filter.contains(&key)
            {
                continue;
            }
            if only_conversations.is_none() && !ambiguous_conversations.contains(&key) {
                match inventory.conversation_projects.entry(key.clone()) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(project_id);
                    }
                    std::collections::btree_map::Entry::Occupied(existing)
                        if existing.get() != &project_id =>
                    {
                        existing.remove();
                        ambiguous_conversations.insert(key.clone());
                    }
                    std::collections::btree_map::Entry::Occupied(_) => {}
                }
            }
            if let Some(&ended_ms) = agent_ended_at_ms.get(&agent_id) {
                inventory
                    .conversation_ended_at_ms
                    .entry(key.clone())
                    .and_modify(|current| *current = (*current).max(ended_ms))
                    .or_insert(ended_ms);
            }
            if protected_agent_ids.contains(&agent_id) {
                inventory.protected_conversations.insert(key);
            } else if potential_managers.contains(&agent_id) {
                let entries = inventory
                    .unprotected_agent_conversations
                    .entry(agent_id)
                    .or_default();
                if !entries.contains(&key) {
                    entries.push(key);
                }
            }
        }

        // Also protect any non-superseded active transition or active handover
        // conversation whose agent row may no longer be joined or whose
        // provider came from the record.
        let extra_protected_sql = format!(
            r#"
            SELECT t.operation_id,
                   json_extract(t.record_json, '$.intent.source.providerId'),
                   COALESCE(
                       json_extract(t.record_json, '$.intent.sourceAuthority.authority.binding.providerConversationId'),
                       json_extract(t.record_json, '$.intent.sourceAuthority.binding.providerConversationRef'),
                       json_extract(t.record_json, '$.intent.providerConversationRef')
                   )
            FROM agent_runtime_transitions AS t
            WHERE {ACTIVE_TRANSITION}
            UNION
            SELECT t.operation_id,
                   COALESCE(
                       json_extract(t.record_json, '$.intent.targetProviderId'),
                       json_extract(t.record_json, '$.intent.source.providerId')
                   ),
                   COALESCE(
                       json_extract(t.record_json, '$.targetAuthority.authority.binding.providerConversationId'),
                       json_extract(t.record_json, '$.targetAuthority.binding.providerConversationRef'),
                       CASE
                           WHEN json_extract(t.record_json, '$.intent.targetProviderId') IS NULL
                           THEN json_extract(t.record_json, '$.intent.providerConversationRef')
                       END
                   )
            FROM agent_runtime_transitions AS t
            WHERE {ACTIVE_TRANSITION}
            UNION
            SELECT NULL,
                   COALESCE(s.provider_id, a.provider_id),
                   json_extract(ctx.record_json, '$.conversation')
            FROM agent_context_actions AS ctx
            JOIN agents AS a ON a.agent_id = ctx.agent_id
            LEFT JOIN agent_runtime_selections AS s ON s.agent_id = ctx.agent_id
            WHERE ctx.active = 1
            "#
        );
        let extra_protected = sqlx::query(AssertSqlSafe(extra_protected_sql))
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("conversation_storage_extra_protected", error))?;
        for row in extra_protected {
            let transition_op_id: Option<String> = row.get(0);
            if let Some(op_id) = transition_op_id
                && !active_transition_op_ids.contains(&op_id)
            {
                continue;
            }
            let provider_id: Option<String> = row.get(1);
            let conversation_id: Option<String> = row.get(2);
            if let (Some(provider_id), Some(conversation_id)) = (provider_id, conversation_id)
                && !conversation_id.is_empty()
            {
                inventory
                    .protected_conversations
                    .insert((provider_id, conversation_id));
            }
        }

        Ok(inventory)
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentExecutionProfileV1, AgentIdV1, AgentInteractionProfileV1, AgentRecordV1,
        AgentRuntimeSelectionV1, AgentRuntimeTransitionStore, DomainStore, ProjectIdV1,
        ProjectRecordV1, ProviderIdV1, ProviderPermissionModeV1, ScheduleAgentPromptV1,
        ScheduleIdV1, SchedulePutRequestV1, ScheduleTargetV1, SessionBindingRecordV1,
        WorkspaceIdV1, WorkspaceRecordV1,
    };

    use crate::SqliteDomainStore;

    async fn setup_store() -> (tempfile::TempDir, SqliteDomainStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("store.sqlite"))
            .await
            .unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new("app").unwrap(),
                root_path: "/work/app".into(),
                display_name: "App".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("ws-1").unwrap(),
                project_id: ProjectIdV1::new("app").unwrap(),
                root_path: "/work/app/.worktrees/wt-1".into(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        (dir, store)
    }

    async fn seed_native_agent(
        store: &SqliteDomainStore,
        agent_id: &str,
        provider: &str,
        conversation_id: &str,
    ) {
        let id = AgentIdV1::new(agent_id).unwrap();
        let provider_id = ProviderIdV1::new(provider).unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: id.clone(),
                workspace_id: WorkspaceIdV1::new("ws-1").unwrap(),
                provider_id: provider_id.clone(),
                display_name: agent_id.into(),
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
        store
            .upsert_session_binding(&SessionBindingRecordV1 {
                agent_id: id.clone(),
                runtime_kind_id: dure_app::RuntimeKindIdV1::new("hmux").unwrap(),
                session_id: format!("session-{agent_id}"),
                provider_conversation_id: Some(conversation_id.into()),
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 10,
            })
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: id,
                provider_id,
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
    }

    async fn mark_stopped(store: &SqliteDomainStore, agent_id: &str, provider: &str, conv: &str) {
        let record_json = serde_json::json!({
            "intent": {
                "source": { "providerId": provider, "revision": 1 },
                "sourceAuthority": { "authority": { "binding": { "providerConversationId": conv } } },
                "providerConversationRef": conv
            }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, ?3, 'stopped', 2, ?4, 20, 20)",
        )
        .bind(format!("close-{agent_id}"))
        .bind(format!("close-key-{agent_id}"))
        .bind(agent_id)
        .bind(record_json)
        .execute(&store.pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn inventory_maps_roots_and_protects_living_resting_scheduled_and_handover_conversations()
    {
        let (_dir, store) = setup_store().await;

        seed_native_agent(&store, "agent-living", "claude", "conv-living").await;
        seed_native_agent(&store, "agent-ended", "codex", "conv-ended").await;
        mark_stopped(&store, "agent-ended", "codex", "conv-ended").await;

        // A truly resting agent has an active `source_stopped` transition and
        // NO effective close superseding it.
        seed_native_agent(&store, "agent-resting", "claude", "conv-resting").await;
        let resting_json = serde_json::json!({
            "intent": {
                "source": { "providerId": "claude", "revision": 1 },
                "sourceAuthority": { "authority": { "binding": { "providerConversationId": "conv-resting" } } },
                "providerConversationRef": "conv-resting"
            },
            "deferredTarget": { "state": "waiting" }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, created_at_ms, updated_at_ms) \
             VALUES ('tr-rest', 'tr-rest-key', 'agent-resting', 'source_stopped', 1, ?1, 30, 30)",
        )
        .bind(resting_json)
        .execute(&store.pool)
        .await
        .unwrap();

        // An agent that rested and was later stopped has BOTH an old
        // `source_stopped` transition AND an effective stopped close that is
        // NOT a predecessor of the transition: it is Closed, not protected.
        seed_native_agent(
            &store,
            "agent-stopped-after-rest",
            "claude",
            "conv-stopped-after-rest",
        )
        .await;
        let old_rest_json = serde_json::json!({
            "intent": {
                "source": { "providerId": "claude", "revision": 1 },
                "sourceAuthority": { "authority": { "binding": { "providerConversationId": "conv-stopped-after-rest" } } },
                "providerConversationRef": "conv-stopped-after-rest"
            },
            "deferredTarget": { "state": "waiting" }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, created_at_ms, updated_at_ms) \
             VALUES ('tr-old-rest', 'tr-old-rest-key', 'agent-stopped-after-rest', 'source_stopped', 1, ?1, 30, 30)",
        )
        .bind(old_rest_json)
        .execute(&store.pool)
        .await
        .unwrap();
        mark_stopped(
            &store,
            "agent-stopped-after-rest",
            "claude",
            "conv-stopped-after-rest",
        )
        .await;

        // An agent resumed AFTER a close has a transition whose
        // `predecessorOperationId` names the effective close: it IS protected.
        seed_native_agent(
            &store,
            "agent-resumed-after-close",
            "claude",
            "conv-resumed",
        )
        .await;
        mark_stopped(
            &store,
            "agent-resumed-after-close",
            "claude",
            "conv-resumed",
        )
        .await;
        let resumed_json = serde_json::json!({
            "predecessorOperationId": "close-agent-resumed-after-close",
            "intent": {
                "source": { "providerId": "claude", "revision": 1 },
                "sourceAuthority": { "authority": { "binding": { "providerConversationId": "conv-resumed" } } },
                "providerConversationRef": "conv-resumed"
            }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, created_at_ms, updated_at_ms) \
             VALUES ('tr-resume', 'tr-resume-key', 'agent-resumed-after-close', 'admitted', 1, ?1, 35, 35)",
        )
        .bind(resumed_json)
        .execute(&store.pool)
        .await
        .unwrap();

        seed_native_agent(&store, "agent-scheduled", "claude", "conv-scheduled").await;
        mark_stopped(&store, "agent-scheduled", "claude", "conv-scheduled").await;
        store
            .put_schedule(
                &SchedulePutRequestV1 {
                    schema_version: 1,
                    idempotency_key: "sched-put-1".into(),
                    schedule_id: ScheduleIdV1::new("sched-1").unwrap(),
                    expected_revision: 0,
                    name: "Check in".into(),
                    enabled: true,
                    paused_by_removal: false,
                    expression: "0 9 * * *".into(),
                    timezone: "UTC".into(),
                    target: ScheduleTargetV1::AgentPrompt(ScheduleAgentPromptV1 {
                        agent_id: AgentIdV1::new("agent-scheduled").unwrap(),
                        prompt: "Status?".into(),
                    }),
                },
                40,
            )
            .await
            .unwrap();

        seed_native_agent(&store, "agent-handover", "claude", "conv-handover-current").await;
        mark_stopped(&store, "agent-handover", "claude", "conv-handover-current").await;
        let ctx_json = serde_json::json!({
            "conversation": "conv-handover-old"
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_context_actions (agent_id, input_id, asked_at_ms, active, record_json) \
             VALUES ('agent-handover', 'in-1', 50, 1, ?1)",
        )
        .bind(ctx_json)
        .execute(&store.pool)
        .await
        .unwrap();

        // An ended agent with a finished (delivered) recovery and a finished
        // ('started') occurrence of a deleted schedule must NOT stay protected.
        seed_native_agent(&store, "agent-finished", "codex", "conv-finished").await;
        mark_stopped(&store, "agent-finished", "codex", "conv-finished").await;
        let finished_recovery = serde_json::json!({
            "continuation": { "state": "delivered" }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_recoveries (attempt_id, agent_id, record_json) \
             VALUES ('rec-done', 'agent-finished', ?1)",
        )
        .bind(finished_recovery)
        .execute(&store.pool)
        .await
        .unwrap();
        let deleted_template = serde_json::json!({
            "agentPrompt": { "agentId": "agent-finished", "prompt": "Old check" }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO schedules (schedule_id, schema_version, revision, name, enabled, expression, timezone, run_template_json, created_at_ms, updated_at_ms, deleted_at_ms) \
             VALUES ('sched-del', 1, 1, 'Deleted', 0, '0 9 * * *', 'UTC', ?1, 10, 20, 25)",
        )
        .bind(&deleted_template)
        .execute(&store.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO schedule_occurrences (idempotency_key, schedule_id, scheduled_for_ms, schema_version, schedule_revision, run_template_json, state, operation_id, created_at_ms, updated_at_ms) \
             VALUES ('occ-done', 'sched-del', 60000, 1, 1, ?1, 'started', 'op-done', 15, 16)",
        )
        .bind(&deleted_template)
        .execute(&store.pool)
        .await
        .unwrap();

        // A pending occurrence protects its agent even if the schedule was deleted.
        seed_native_agent(&store, "agent-pending-occ", "codex", "conv-pending-occ").await;
        mark_stopped(&store, "agent-pending-occ", "codex", "conv-pending-occ").await;
        let pending_template = serde_json::json!({
            "agentPrompt": { "agentId": "agent-pending-occ", "prompt": "Queued" }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO schedule_occurrences (idempotency_key, schedule_id, scheduled_for_ms, schema_version, schedule_revision, run_template_json, state, created_at_ms, updated_at_ms) \
             VALUES ('occ-pending', 'sched-del', 120000, 1, 1, ?1, 'pending', 15, 16)",
        )
        .bind(&pending_template)
        .execute(&store.pool)
        .await
        .unwrap();

        // Record a Dure-created checkout receipt so `project_roots` includes
        // that worktree, while arbitrary `workspaces.root_path` rows do not.
        let checkout_receipt = serde_json::json!({
            "plan": { "agentId": "agent-ended" },
            "checkoutRegistration": {
                "instance": { "canonicalPath": "/work/app/.worktrees/wt-1" }
            }
        })
        .to_string();
        sqlx::query(
            "INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, last_sequence, receipt_json, created_at_ms, updated_at_ms) \
             VALUES ('spawn-wt-1', 'spawn-wt-1-key', 'plan-wt-1', 'succeeded', 1, ?1, 10, 10)",
        )
        .bind(checkout_receipt)
        .execute(&store.pool)
        .await
        .unwrap();

        let inventory = store.conversation_storage_inventory().await.unwrap();
        assert_eq!(
            inventory.project_roots.get("app"),
            Some(&vec!["/work/app/.worktrees/wt-1".to_owned()])
        );
        assert_eq!(
            inventory
                .conversation_ended_at_ms
                .get(&("codex".into(), "conv-ended".into())),
            Some(&20)
        );
        assert_eq!(
            inventory
                .conversation_projects
                .get(&("codex".into(), "conv-ended".into()))
                .map(String::as_str),
            Some("app")
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-living".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-resting".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-scheduled".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-handover-current".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-handover-old".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("codex".into(), "conv-pending-occ".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-resumed".into())),
            "a transition whose predecessorOperationId follows an effective close stays protected"
        );
        assert!(
            !inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-stopped-after-rest".into())),
            "an agent stopped after resting is closed and must not stay protected forever"
        );
        assert!(
            !inventory
                .protected_conversations
                .contains(&("codex".into(), "conv-ended".into())),
            "a stopped agent without rest, schedule, or handover is not protected"
        );
        assert!(
            !inventory
                .protected_conversations
                .contains(&("codex".into(), "conv-finished".into())),
            "a finished recovery and started occurrence of a deleted schedule do not protect an ended agent"
        );
    }

    #[tokio::test]
    async fn inventory_excludes_parent_and_unrelated_workspaces_and_protects_open_goals_and_unread_messages()
     {
        let (_dir, store) = setup_store().await;

        // Point 9: workspaces above the project (`/work`) and elsewhere
        // (`/elsewhere`) must NOT appear in `project_roots`. Only Dure-created
        // checkout registrations appear there.
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("ws-parent").unwrap(),
                project_id: ProjectIdV1::new("app").unwrap(),
                root_path: "/work".into(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("ws-elsewhere").unwrap(),
                project_id: ProjectIdV1::new("app").unwrap(),
                root_path: "/elsewhere".into(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();

        // Decision 1: ended agent with an ACTIVE goal stays protected.
        seed_native_agent(&store, "agent-active-goal", "claude", "conv-active-goal").await;
        mark_stopped(&store, "agent-active-goal", "claude", "conv-active-goal").await;
        sqlx::query(
            "INSERT INTO agent_goals (agent_id, record_json) VALUES ('agent-active-goal', ?1)",
        )
        .bind(r#"{"status":"active"}"#)
        .execute(&store.pool)
        .await
        .unwrap();

        // Decision 1: ended agent with a PAUSED goal stays protected.
        seed_native_agent(&store, "agent-paused-goal", "claude", "conv-paused-goal").await;
        mark_stopped(&store, "agent-paused-goal", "claude", "conv-paused-goal").await;
        sqlx::query(
            "INSERT INTO agent_goals (agent_id, record_json) VALUES ('agent-paused-goal', ?1)",
        )
        .bind(r#"{"status":"paused"}"#)
        .execute(&store.pool)
        .await
        .unwrap();

        // Ended agent with a COMPLETE goal is NOT protected.
        seed_native_agent(
            &store,
            "agent-complete-goal",
            "claude",
            "conv-complete-goal",
        )
        .await;
        mark_stopped(
            &store,
            "agent-complete-goal",
            "claude",
            "conv-complete-goal",
        )
        .await;
        sqlx::query(
            "INSERT INTO agent_goals (agent_id, record_json) VALUES ('agent-complete-goal', ?1)",
        )
        .bind(r#"{"status":"complete"}"#)
        .execute(&store.pool)
        .await
        .unwrap();

        // Decision 1: ended agent with an unread queued chat message stays protected.
        seed_native_agent(&store, "agent-unread", "codex", "conv-unread").await;
        mark_stopped(&store, "agent-unread", "codex", "conv-unread").await;
        sqlx::query(
            "INSERT INTO agent_interaction_sessions (interaction_session_id, schema_version, agent_id, provider_id, execution_profile_json, provider_conversation_ref, runtime_generation, provider_epoch, timeline_epoch, binding_revision, history_complete, created_at_ms, updated_at_ms) \
             VALUES ('chat-unread', 1, 'agent-unread', 'codex', '{\"kind\":\"provider_default\"}', 'conv-unread', 'gen-1', 'ep-1', 'tl-1', 1, 1, 10, 20)",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_queued_turns (interaction_session_id, client_message_id, queued_sequence, record_json) \
             VALUES ('chat-unread', 'msg-1', 1, '{\"state\":\"queued\"}')",
        )
        .execute(&store.pool)
        .await
        .unwrap();

        let inventory = store.conversation_storage_inventory().await.unwrap();
        assert!(
            !inventory.project_roots.contains_key("app"),
            "arbitrary workspaces.root_path rows must never enter project_roots"
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-active-goal".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-paused-goal".into()))
        );
        assert!(
            inventory
                .protected_conversations
                .contains(&("codex".into(), "conv-unread".into()))
        );
        assert!(
            !inventory
                .protected_conversations
                .contains(&("claude".into(), "conv-complete-goal".into()))
        );
        // Agents that never managed or spawned a child are omitted from
        // `unprotected_agent_conversations` so control-plane skips per-agent
        // `manages` queries for them.
        assert!(
            !inventory
                .unprotected_agent_conversations
                .contains_key("agent-complete-goal")
        );

        // Once another agent is placed under `agent-complete-goal`, it enters
        // `unprotected_agent_conversations` for control-plane `manages` checks,
        // and scoped protection refresh inspects only the requested keys.
        sqlx::query(
            "INSERT INTO agent_manager_choices (agent_id, record_json) \
             VALUES ('agent-child', '{\"managerChoice\":{\"agentId\":\"agent-complete-goal\"}}')",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        let with_manager = store.conversation_storage_inventory().await.unwrap();
        assert!(
            with_manager
                .unprotected_agent_conversations
                .contains_key("agent-complete-goal")
        );
        let scoped_keys = std::collections::BTreeSet::from([(
            "claude".to_owned(),
            "conv-complete-goal".to_owned(),
        )]);
        let scoped = store
            .conversation_storage_protection_for(&scoped_keys)
            .await
            .unwrap();
        assert!(scoped.project_roots.is_empty());
        assert!(scoped.conversation_projects.is_empty());
        assert!(
            scoped
                .unprotected_agent_conversations
                .contains_key("agent-complete-goal")
        );
    }

    #[tokio::test]
    async fn conversation_recorded_in_two_projects_is_omitted_as_other_folders() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(&dir.path().join("store.sqlite"))
            .await
            .unwrap();

        for (project, root) in [("alpha", "/work/alpha"), ("beta", "/work/beta")] {
            store
                .upsert_project(&ProjectRecordV1 {
                    project_id: ProjectIdV1::new(project).unwrap(),
                    root_path: root.into(),
                    display_name: project.into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            store
                .upsert_workspace(&WorkspaceRecordV1 {
                    workspace_id: WorkspaceIdV1::new(format!("ws-{project}")).unwrap(),
                    project_id: ProjectIdV1::new(project).unwrap(),
                    root_path: root.into(),
                    base_commit_sha: None,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
        }

        for (agent_id, ws, conv_id) in [
            ("ag-a1", "ws-alpha", "conv-shared"),
            ("ag-b1", "ws-beta", "conv-shared"),
            ("ag-a2", "ws-alpha", "conv-alpha-only"),
            ("ag-a3", "ws-alpha", "conv-alpha-only"),
        ] {
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: AgentIdV1::new(agent_id).unwrap(),
                    workspace_id: WorkspaceIdV1::new(ws).unwrap(),
                    provider_id: ProviderIdV1::new("claude").unwrap(),
                    display_name: agent_id.into(),
                    created_at_ms: 10,
                    updated_at_ms: 10,
                })
                .await
                .unwrap();
            store
                .upsert_session_binding(&SessionBindingRecordV1 {
                    agent_id: AgentIdV1::new(agent_id).unwrap(),
                    runtime_kind_id: dure_app::RuntimeKindIdV1::new("hmux").unwrap(),
                    session_id: format!("sess-{agent_id}"),
                    provider_conversation_id: Some(conv_id.into()),
                    credential_reference_id: None,
                    binding_generation: 1,
                    bound_at_ms: 10,
                })
                .await
                .unwrap();
        }

        let inventory = store.conversation_storage_inventory().await.unwrap();
        assert!(
            !inventory
                .conversation_projects
                .contains_key(&("claude".into(), "conv-shared".into())),
            "a conversation named in two projects must stay unattributed (Other folders)"
        );
        assert_eq!(
            inventory
                .conversation_projects
                .get(&("claude".into(), "conv-alpha-only".into()))
                .map(String::as_str),
            Some("alpha"),
            "multiple records in the same project stay attributed to that project"
        );
    }
}
