//! Finding Runs reads their own records, however many starts the store kept
//! (#4217).
use dure_app::{AgentSpawnParentAgentV1, AgentSpawnParentV1, DomainStore as _};
use sqlx::Row;

use super::*;
use crate::agent_spawn_lookup::{ALL, CHILDREN_OF_AGENT, CHILDREN_OF_SESSION, page_on};

fn session(id: &str) -> AgentSpawnParentV1 {
    AgentSpawnParentV1 {
        session_id: id.into(),
        workspace_id: "lead-workspace".into(),
    }
}

/// A Run that recorded who started it.
fn child(id: &str, parent: Option<&str>, parent_agent: Option<&str>) -> AgentSpawnPlanV1 {
    let mut draft = spawn_draft(
        id,
        id,
        false,
        &format!("agent-{id}"),
        AgentSpawnWorktreePolicyV1::ProjectRoot,
    );
    draft.request.parent = parent.map(session);
    draft.request.parent_agent = parent_agent.map(|agent| AgentSpawnParentAgentV1 {
        agent_id: AgentIdV1::new(agent).unwrap(),
    });
    create_agent_spawn_plan_v1(draft).unwrap()
}

/// A store with 5,000 other Runs, each with an Agent, a name and a parent of
/// its own kind, and the Runs of `agent-lead`.
async fn full_store(root: &TempDir) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(database_path(root)).await.unwrap();
    for plan in [
        spawn_plan("run-template", "run-template", false),
        child("run-by-agent", None, Some("agent-lead")),
        child("run-by-own-session", Some("lead-session"), None),
        child("run-by-shared-session", Some("shared-session"), None),
        child("run-of-another", Some("lead-session"), Some("agent-other")),
        // The lead's own Run, which names the Session it runs in itself.
        child("lead", Some("lead-session"), None),
    ] {
        for event in successful_events(&plan) {
            store.append_agent_spawn_event(&event).await.unwrap();
        }
    }
    sqlx::query(
        "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 5000) \
         INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, \
             last_sequence, receipt_json, created_at_ms, updated_at_ms) \
         SELECT 'filler-' || n, 'filler-' || n, plan_token, state, last_sequence, \
             json_set(receipt_json, '$.plan.agentId', 'agent-filler-' || n, \
                 '$.plan.request.agentName', 'filler-' || n, \
                 CASE n % 2 WHEN 0 THEN '$.plan.request.parentAgent' ELSE '$.plan.request.parent' END, \
                 CASE n % 2 WHEN 0 THEN json_object('agentId', 'agent-lead-' || (n % 50)) \
                     ELSE json_object('sessionId', 'session-' || (n % 50), 'workspaceId', 'lead-workspace') END), \
             created_at_ms, updated_at_ms \
         FROM numbers JOIN agent_spawn_receipts ON operation_id = 'run-template'",
    )
    .execute(&store.pool)
    .await
    .unwrap();

    store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            display_name: "Project".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    for (agent, sessions) in [
        ("agent-lead", &["lead-session", "shared-session"][..]),
        // Two Agents ran in the shared one, so it names neither.
        ("agent-other", &["shared-session"][..]),
        // A Run's own Agent in its parent's Session is no other parent.
        ("agent-run-by-own-session", &["lead-session"][..]),
    ] {
        store
            .upsert_agent(&dure_app::AgentRecordV1 {
                agent_id: AgentIdV1::new(agent).unwrap(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: ProviderIdV1::new("provider.codex").unwrap(),
                display_name: agent.into(),
                created_at_ms: 30,
                updated_at_ms: 30,
            })
            .await
            .unwrap();
        for session in sessions {
            sqlx::query(
                "INSERT INTO agent_runtime_session_history \
                 (session_id, runtime_workspace_id, agent_id, first_bound_at_ms) \
                 VALUES (?1, 'lead-workspace', ?2, 1)",
            )
            .bind(session)
            .bind(agent)
            .execute(&store.pool)
            .await
            .unwrap();
        }
    }
    store
}

#[tokio::test]
async fn a_run_and_an_agents_children_are_found_among_5000_other_starts() {
    let root = tempfile::tempdir().unwrap();
    let store = full_store(&root).await;
    let found = async |listing| {
        store
            .list_agent_spawn_receipts(None, listing)
            .await
            .unwrap()
            .into_iter()
            .map(|receipt| receipt.operation_id.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    for selector in ["run-by-agent", "agent-run-by-agent"] {
        assert_eq!(
            found(AgentSpawnListing::Selected(selector)).await,
            ["run-by-agent"],
            "{selector}"
        );
    }
    assert!(
        found(AgentSpawnListing::Selected("nobody"))
            .await
            .is_empty()
    );
    let lead = AgentIdV1::new("agent-lead").unwrap();
    assert_eq!(
        found(AgentSpawnListing::ChildrenOfAgent(&lead)).await,
        ["run-by-agent", "run-by-own-session"]
    );
    let lead_session = session("lead-session");
    assert_eq!(
        found(AgentSpawnListing::ChildrenOfSession(&lead_session)).await,
        ["lead", "run-by-own-session", "run-of-another"]
    );
}

#[tokio::test]
async fn children_past_one_page_follow_after_its_last() {
    let root = tempfile::tempdir().unwrap();
    let store = full_store(&root).await;
    let agent = AgentIdV1::new("agent-lead-0").unwrap();
    let parent = session("session-1");
    let mut connection = store.pool.acquire().await.unwrap();
    for listing in [
        AgentSpawnListing::ChildrenOfAgent(&agent),
        AgentSpawnListing::ChildrenOfSession(&parent),
    ] {
        let mut found = page_on(&mut connection, None, listing).await.unwrap();
        assert_eq!(found.len(), 65, "{listing:?}");
        let last = OperationIdV1::new(found[64].clone()).unwrap();
        let rest = page_on(&mut connection, Some(&last), listing)
            .await
            .unwrap();
        assert_eq!(rest.len(), 35, "{listing:?}");
        found.extend(rest);
        assert!(found.is_sorted_by(|one, next| one < next), "{found:?}");
    }
}

#[tokio::test]
async fn every_listing_reads_its_own_records_by_index() {
    let root = tempfile::tempdir().unwrap();
    let store = full_store(&root).await;
    // The plans hold with and without statistics about the tables.
    for analyzed in [false, true] {
        if analyzed {
            sqlx::query("ANALYZE").execute(&store.pool).await.unwrap();
        }
        for (query, indexes) in [
            (ALL, &["(operation_id>?)"][..]),
            (
                CHILDREN_OF_SESSION,
                &["agent_spawn_receipts_by_parent_session (<expr>=? AND <expr>=?"][..],
            ),
            (
                CHILDREN_OF_AGENT,
                &[
                    "agent_spawn_receipts_by_parent_agent (<expr>=?",
                    "agent_runtime_session_history_by_agent (agent_id=?",
                    "agent_spawn_receipts_by_parent_session (<expr>=? AND <expr>=?",
                ][..],
            ),
        ] {
            let plan: Vec<String> =
                sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {query}")))
                    .bind("")
                    .bind("agent-lead")
                    .bind("agent-lead")
                    .bind("[]")
                    .fetch_all(&store.pool)
                    .await
                    .unwrap()
                    .iter()
                    .map(|row| row.get("detail"))
                    .collect();
            for index in indexes {
                assert!(
                    plan.iter().any(|step| step.contains(index)),
                    "{index} in {plan:#?}"
                );
            }
            assert!(
                !plan.iter().any(|step| {
                    ["agent_spawn_receipts", "mine", "other"]
                        .iter()
                        .any(|table| step.starts_with(&format!("SCAN {table}")))
                }),
                "{plan:#?}"
            );
        }
    }
}
