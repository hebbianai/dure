use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentIdV1, AgentInteractionSessionIdV1,
    AgentTimelineEpochV1, AgentTimelineItemBodyV1, AgentTimelineItemIdV1,
    AgentTimelineMessageRoleV1, AgentTimelineSearchHitV1, AgentTimelineSearchRequestV1,
    AgentTimelineSearchResultV1, DomainStoreErrorV1, ProviderIdV1, match_timeline_message,
};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection, SqlitePool};

use crate::error::{corrupt_identifier, corrupt_row, map_sqlx};

/// Upper bound on message rows inspected per search call so a very large store
/// stays bounded in latency and memory.
const MAX_SCANNED_MESSAGE_ROWS: usize = 50_000;
/// Number of targets resolved per SQL `IN (...)` batch, well inside SQLite's
/// bound-parameter ceiling.
const TARGET_BATCH_SIZE: usize = 200;

struct VerifiedSession {
    interaction_session_id: AgentInteractionSessionIdV1,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
    timeline_epoch: AgentTimelineEpochV1,
    history_complete: bool,
}

/// Searches retained user prompts and assistant replies across the caller's
/// authorized Chat conversations, newest first, strictly read-only.
pub(crate) async fn search(
    pool: &SqlitePool,
    request: &AgentTimelineSearchRequestV1,
) -> Result<AgentTimelineSearchResultV1, DomainStoreErrorV1> {
    request.validate()?;
    if request.targets.is_empty() {
        return Ok(AgentTimelineSearchResultV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            hits: Vec::new(),
            truncated: false,
            incomplete_session_ids: Vec::new(),
            unsearched_session_ids: Vec::new(),
        });
    }
    // Deferred read-only transaction: never starts or mutates any runtime.
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| map_sqlx("search_agent_timelines", error))?;
    let result = search_on(&mut transaction, request).await?;
    transaction
        .commit()
        .await
        .map_err(|error| map_sqlx("search_agent_timelines", error))?;
    Ok(result)
}

async fn search_on(
    connection: &mut SqliteConnection,
    request: &AgentTimelineSearchRequestV1,
) -> Result<AgentTimelineSearchResultV1, DomainStoreErrorV1> {
    let mut expected_by_session: BTreeMap<AgentInteractionSessionIdV1, AgentIdV1> = BTreeMap::new();
    let mut conflicting_sessions: BTreeSet<AgentInteractionSessionIdV1> = BTreeSet::new();
    for target in &request.targets {
        match expected_by_session.get(&target.interaction_session_id) {
            Some(existing) if existing != &target.agent_id => {
                conflicting_sessions.insert(target.interaction_session_id.clone());
            }
            Some(_) => {}
            None => {
                expected_by_session.insert(
                    target.interaction_session_id.clone(),
                    target.agent_id.clone(),
                );
            }
        }
    }
    for session_id in &conflicting_sessions {
        expected_by_session.remove(session_id);
    }

    let requested_ids: Vec<AgentInteractionSessionIdV1> =
        expected_by_session.keys().cloned().collect();
    let mut verified: BTreeMap<AgentInteractionSessionIdV1, VerifiedSession> = BTreeMap::new();
    for chunk in requested_ids.chunks(TARGET_BATCH_SIZE) {
        let mut builder = QueryBuilder::<Sqlite>::new(
            "SELECT interaction_session_id, agent_id, provider_id, timeline_epoch, history_complete \
             FROM agent_interaction_sessions WHERE interaction_session_id IN (",
        );
        let mut separated = builder.separated(", ");
        for session_id in chunk {
            separated.push_bind(session_id.as_str());
        }
        separated.push_unseparated(")");
        let rows = builder
            .build()
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("search_agent_timelines_sessions", error))?;
        for row in rows {
            let session_id = parse_id(
                "agent_interaction_sessions.interaction_session_id",
                row.try_get::<String, _>("interaction_session_id")
                    .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
                AgentInteractionSessionIdV1::new,
            )?;
            let agent_id = parse_id(
                "agent_interaction_sessions.agent_id",
                row.try_get::<String, _>("agent_id")
                    .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
                AgentIdV1::new,
            )?;
            if expected_by_session.get(&session_id) != Some(&agent_id) {
                continue;
            }
            let provider_id = parse_id(
                "agent_interaction_sessions.provider_id",
                row.try_get::<String, _>("provider_id")
                    .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
                ProviderIdV1::new,
            )?;
            let timeline_epoch = parse_id(
                "agent_interaction_sessions.timeline_epoch",
                row.try_get::<String, _>("timeline_epoch")
                    .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
                AgentTimelineEpochV1::new,
            )?;
            let history_complete: bool = row
                .try_get("history_complete")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?;
            verified.insert(
                session_id.clone(),
                VerifiedSession {
                    interaction_session_id: session_id,
                    agent_id,
                    provider_id,
                    timeline_epoch,
                    history_complete,
                },
            );
        }
    }

    let mut unsearched_session_ids: Vec<AgentInteractionSessionIdV1> =
        conflicting_sessions.into_iter().collect();
    for session_id in expected_by_session.keys() {
        if !verified.contains_key(session_id) {
            unsearched_session_ids.push(session_id.clone());
        }
    }
    unsearched_session_ids.sort();
    unsearched_session_ids.dedup();

    let incomplete_session_ids: Vec<AgentInteractionSessionIdV1> = verified
        .values()
        .filter(|session| !session.history_complete)
        .map(|session| session.interaction_session_id.clone())
        .collect();

    if verified.is_empty() {
        return Ok(AgentTimelineSearchResultV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            hits: Vec::new(),
            truncated: false,
            incomplete_session_ids,
            unsearched_session_ids,
        });
    }

    let query_text = request.trimmed_query();
    let ascii_tokens: Option<Vec<String>> = query_text.is_ascii().then(|| {
        query_text
            .split_whitespace()
            .map(|token| token.to_ascii_lowercase())
            .collect()
    });

    // Collect hits across batches of verified sessions; merge and sort newest
    // first afterward so a large target set stays under SQLite's bind limit.
    let mut hits: Vec<AgentTimelineSearchHitV1> = Vec::new();
    let mut truncated = false;
    let mut remaining_scan = MAX_SCANNED_MESSAGE_ROWS;
    let verified_list: Vec<&VerifiedSession> = verified.values().collect();
    for chunk in verified_list.chunks(TARGET_BATCH_SIZE) {
        if remaining_scan == 0 {
            truncated = true;
            break;
        }
        let mut builder = QueryBuilder::<Sqlite>::new(
            "SELECT rows.interaction_session_id, rows.timeline_epoch, rows.sequence, \
                    rows.item_id, rows.body_json, rows.created_at_ms \
             FROM agent_timeline_rows AS rows \
             JOIN agent_interaction_sessions AS sessions \
               ON sessions.interaction_session_id = rows.interaction_session_id \
              AND sessions.timeline_epoch = rows.timeline_epoch \
             WHERE rows.body_type = 'message' \
               AND json_extract(rows.body_json, '$.role') IN ('user', 'assistant') \
               AND rows.interaction_session_id IN (",
        );
        {
            let mut separated = builder.separated(", ");
            for session in chunk {
                separated.push_bind(session.interaction_session_id.as_str());
            }
            separated.push_unseparated(")");
        }
        if let Some(tokens) = &ascii_tokens {
            for token in tokens {
                builder.push(" AND instr(lower(json_extract(rows.body_json, '$.markdown')), ");
                builder.push_bind(token.as_str());
                builder.push(") > 0");
            }
        }
        builder.push(
            " ORDER BY rows.created_at_ms DESC, rows.interaction_session_id ASC, rows.sequence DESC \
              LIMIT ",
        );
        let row_limit = i64::try_from(remaining_scan.saturating_add(1)).unwrap_or(i64::MAX);
        builder.push_bind(row_limit);

        let rows = builder
            .build()
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("search_agent_timelines_rows", error))?;
        let hit_scan_cap = rows.len() > remaining_scan;
        let to_inspect = rows.len().min(remaining_scan);
        remaining_scan = remaining_scan.saturating_sub(to_inspect);
        if hit_scan_cap {
            truncated = true;
        }

        for row in rows.into_iter().take(to_inspect) {
            let session_id_raw: String = row
                .try_get("interaction_session_id")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?;
            let Ok(session_id) = AgentInteractionSessionIdV1::new(session_id_raw) else {
                continue;
            };
            // Re-verify every row against the authorized session set.
            let Some(session) = verified.get(&session_id) else {
                continue;
            };
            let epoch_raw: String = row
                .try_get("timeline_epoch")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?;
            if epoch_raw != session.timeline_epoch.as_str() {
                continue;
            }
            let body_json: String = row
                .try_get("body_json")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?;
            let Ok(AgentTimelineItemBodyV1::Message { role, markdown }) =
                serde_json::from_str::<AgentTimelineItemBodyV1>(&body_json)
            else {
                continue;
            };
            if !matches!(
                role,
                AgentTimelineMessageRoleV1::User | AgentTimelineMessageRoleV1::Assistant
            ) {
                continue;
            }
            let Some(matched) = match_timeline_message(&markdown, query_text) else {
                continue;
            };
            let sequence: i64 = row
                .try_get("sequence")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?;
            let created_at_ms: i64 = row
                .try_get("created_at_ms")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?;
            let item_id = parse_id(
                "agent_timeline_rows.item_id",
                row.try_get::<String, _>("item_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentTimelineItemIdV1::new,
            )?;
            hits.push(AgentTimelineSearchHitV1 {
                interaction_session_id: session.interaction_session_id.clone(),
                agent_id: session.agent_id.clone(),
                provider_id: session.provider_id.clone(),
                timeline_epoch: session.timeline_epoch.clone(),
                sequence,
                item_id,
                role,
                excerpt: matched.excerpt,
                exact_phrase: matched.exact_phrase,
                created_at_ms,
            });
            if verified_list.len() <= TARGET_BATCH_SIZE && hits.len() > request.limit {
                truncated = true;
                break;
            }
        }
    }

    hits.sort_by(|left, right| {
        right
            .created_at_ms
            .cmp(&left.created_at_ms)
            .then_with(|| left.interaction_session_id.cmp(&right.interaction_session_id))
            .then_with(|| right.sequence.cmp(&left.sequence))
    });
    if hits.len() > request.limit {
        truncated = true;
        hits.truncate(request.limit);
    }

    Ok(AgentTimelineSearchResultV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        hits,
        truncated,
        incomplete_session_ids,
        unsearched_session_ids,
    })
}

fn parse_id<T, E: std::fmt::Display>(
    field: &'static str,
    raw: String,
    parse: impl FnOnce(String) -> Result<T, E>,
) -> Result<T, DomainStoreErrorV1> {
    parse(raw).map_err(|error| corrupt_identifier(field, error))
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1,
        AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderEventCommitV1,
        AgentProviderEventIdentityV1, AgentProviderRuntimeFenceV1, AgentRecordV1,
        AgentTimelineEpochV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
        AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
        AgentTimelineMutationV1, AgentTimelineSearchRequestV1, AgentTimelineSearchTargetV1,
        AgentTimelineStore, DomainStore, ProjectIdV1, ProjectRecordV1, ProviderIdV1,
        WorkspaceIdV1, WorkspaceRecordV1,
    };
    use tempfile::TempDir;

    use crate::SqliteDomainStore;

    struct SeedAgent<'a> {
        project_id: &'a str,
        workspace_id: &'a str,
        agent_id: &'a str,
        session_id: &'a str,
        history_complete: bool,
        messages: &'a [(i64, AgentTimelineMessageRoleV1, &'a str)],
        ended: bool,
    }

    async fn seed_agent_with_messages(
        store: &SqliteDomainStore,
        seed: SeedAgent<'_>,
    ) -> AgentTimelineSearchTargetV1 {
        let SeedAgent {
            project_id,
            workspace_id,
            agent_id,
            session_id,
            history_complete,
            messages,
            ended,
        } = seed;
        let project = ProjectRecordV1 {
            project_id: ProjectIdV1::new(project_id).unwrap(),
            root_path: format!("/repos/{project_id}"),
            display_name: project_id.into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.upsert_project(&project).await.unwrap();
        let workspace = WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new(workspace_id).unwrap(),
            project_id: project.project_id.clone(),
            root_path: format!("/repos/{project_id}/{workspace_id}"),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.upsert_workspace(&workspace).await.unwrap();
        let agent = AgentRecordV1 {
            agent_id: AgentIdV1::new(agent_id).unwrap(),
            workspace_id: workspace.workspace_id,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: format!("Agent {agent_id}"),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.upsert_agent(&agent).await.unwrap();
        let runtime = AgentProviderRuntimeFenceV1 {
            runtime_generation: format!("gen-{agent_id}"),
            provider_epoch: "epoch-1".into(),
        };
        let binding = AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new(session_id).unwrap(),
            agent_id: agent.agent_id.clone(),
            provider_id: agent.provider_id.clone(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some(format!("conv-{agent_id}")),
            runtime: runtime.clone(),
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.create_agent_interaction(&binding).await.unwrap();

        let mut provider_sequence = 1i64;
        for (idx, (created_at_ms, role, markdown)) in messages.iter().enumerate() {
            store
                .apply_agent_provider_event(&AgentProviderEventCommitV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    event: AgentProviderEventIdentityV1 {
                        runtime: runtime.clone(),
                        sequence: provider_sequence,
                    },
                    source_fingerprint: format!("{agent_id}-ev-{provider_sequence}"),
                    mutations: vec![AgentTimelineMutationV1::Append {
                        item: AgentTimelineItemDraftV1 {
                            item_id: AgentTimelineItemIdV1::new(format!("{agent_id}-msg-{idx}"))
                                .unwrap(),
                            turn_id: None,
                            client_message_id: None,
                            provider_message_id: None,
                            body: AgentTimelineItemBodyV1::Message {
                                role: role.clone(),
                                markdown: (*markdown).to_owned(),
                            },
                            created_at_ms: *created_at_ms,
                        },
                    }],
                    recorded_at_ms: *created_at_ms,
                })
                .await
                .unwrap();
            provider_sequence += 1;
        }
        // Also append a tool row containing the same phrase to prove only
        // prompts and replies are searched.
        store
            .apply_agent_provider_event(&AgentProviderEventCommitV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                event: AgentProviderEventIdentityV1 {
                    runtime: runtime.clone(),
                    sequence: provider_sequence,
                },
                source_fingerprint: format!("{agent_id}-ev-{provider_sequence}"),
                mutations: vec![AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new(format!("{agent_id}-tool")).unwrap(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::Tool {
                            tool_call_id: "call-1".into(),
                            name: "bash".into(),
                            state: dure_app::AgentTimelineToolStateV1::Completed,
                            input: Some(serde_json::json!({"cmd": "ECONNREFUSED"})),
                            output: Some(serde_json::json!({"out": "ECONNREFUSED"})),
                        },
                        created_at_ms: 9_999,
                    },
                }],
                recorded_at_ms: 9_999,
            })
            .await
            .unwrap();
        provider_sequence += 1;
        if ended {
            store
                .apply_agent_provider_event(&AgentProviderEventCommitV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    event: AgentProviderEventIdentityV1 {
                        runtime,
                        sequence: provider_sequence,
                    },
                    source_fingerprint: format!("{agent_id}-ev-{provider_sequence}"),
                    mutations: vec![AgentTimelineMutationV1::Append {
                        item: AgentTimelineItemDraftV1 {
                            item_id: AgentTimelineItemIdV1::new(format!("{agent_id}-exit"))
                                .unwrap(),
                            turn_id: None,
                            client_message_id: None,
                            provider_message_id: None,
                            body: AgentTimelineItemBodyV1::Lifecycle {
                                state: AgentTimelineLifecycleStateV1::SessionExited,
                                detail: Some("done".into()),
                            },
                            created_at_ms: 10_000,
                        },
                    }],
                    recorded_at_ms: 10_000,
                })
                .await
                .unwrap();
        }
        AgentTimelineSearchTargetV1 {
            interaction_session_id: binding.interaction_session_id,
            agent_id: binding.agent_id,
        }
    }

    #[tokio::test]
    async fn finds_older_reply_even_after_other_agents_answered_and_respects_access_scope() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&root.path().join("search.sqlite"))
            .await
            .unwrap();
        let older_ended = seed_agent_with_messages(
            &store,
            SeedAgent {
                project_id: "proj-a",
                workspace_id: "ws-a",
                agent_id: "agent-old",
                session_id: "session-old",
                history_complete: true,
                messages: &[
                    (
                        1_000,
                        AgentTimelineMessageRoleV1::User,
                        "check the postgres crash",
                    ),
                    (
                        1_500,
                        AgentTimelineMessageRoleV1::Assistant,
                        "Investigated ECONNREFUSED on port 5432 in the replica pool.",
                    ),
                    (2_000, AgentTimelineMessageRoleV1::Assistant, "All green now."),
                ],
                ended: true,
            },
        )
        .await;
        let newer_live = seed_agent_with_messages(
            &store,
            SeedAgent {
                project_id: "proj-b",
                workspace_id: "ws-b",
                agent_id: "agent-new",
                session_id: "session-new",
                history_complete: false,
                messages: &[
                    (5_000, AgentTimelineMessageRoleV1::User, "deploy the site"),
                    (
                        5_500,
                        AgentTimelineMessageRoleV1::Assistant,
                        "Deployed cleanly.",
                    ),
                ],
                ended: false,
            },
        )
        .await;
        let secret_other = seed_agent_with_messages(
            &store,
            SeedAgent {
                project_id: "proj-c",
                workspace_id: "ws-c",
                agent_id: "agent-secret",
                session_id: "session-secret",
                history_complete: true,
                messages: &[(
                    6_000,
                    AgentTimelineMessageRoleV1::Assistant,
                    "Secret ECONNREFUSED on port 5432 from another account.",
                )],
                ended: false,
            },
        )
        .await;

        let wrong_agent_target = AgentTimelineSearchTargetV1 {
            interaction_session_id: secret_other.interaction_session_id.clone(),
            agent_id: AgentIdV1::new("agent-old").unwrap(),
        };

        let result = store
            .search_agent_timelines(&AgentTimelineSearchRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                query: "econnrefused".into(),
                targets: vec![older_ended.clone(), newer_live.clone(), wrong_agent_target],
                limit: 20,
            })
            .await
            .unwrap();

        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].agent_id.as_str(), "agent-old");
        assert_eq!(result.hits[0].interaction_session_id.as_str(), "session-old");
        assert_eq!(result.hits[0].sequence, 2);
        assert_eq!(result.hits[0].item_id.as_str(), "agent-old-msg-1");
        assert_eq!(result.hits[0].role, AgentTimelineMessageRoleV1::Assistant);
        assert_eq!(result.hits[0].created_at_ms, 1_500);
        assert!(result.hits[0].exact_phrase);
        assert!(!result.truncated);
        assert_eq!(
            result.incomplete_session_ids,
            vec![newer_live.interaction_session_id]
        );
        assert_eq!(
            result.unsearched_session_ids,
            vec![secret_other.interaction_session_id]
        );
    }

    #[tokio::test]
    async fn unicode_search_matches_prompts_and_replies_newest_first() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&root.path().join("unicode.sqlite"))
            .await
            .unwrap();
        let target = seed_agent_with_messages(
            &store,
            SeedAgent {
                project_id: "proj-u",
                workspace_id: "ws-u",
                agent_id: "agent-u",
                session_id: "session-u",
                history_complete: true,
                messages: &[
                    (1_000, AgentTimelineMessageRoleV1::User, "어제 배포 오류 확인해줘"),
                    (
                        2_000,
                        AgentTimelineMessageRoleV1::Assistant,
                        "배포 오류 원인을 찾았습니다",
                    ),
                ],
                ended: false,
            },
        )
        .await;

        let result = store
            .search_agent_timelines(&AgentTimelineSearchRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                query: "배포 오류".into(),
                targets: vec![target],
                limit: 10,
            })
            .await
            .unwrap();

        assert_eq!(result.hits.len(), 2);
        assert_eq!(result.hits[0].sequence, 2);
        assert_eq!(result.hits[0].role, AgentTimelineMessageRoleV1::Assistant);
        assert_eq!(result.hits[1].sequence, 1);
        assert_eq!(result.hits[1].role, AgentTimelineMessageRoleV1::User);
    }
}
