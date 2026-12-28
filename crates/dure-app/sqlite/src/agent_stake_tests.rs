use dure_app::{
    AgentRecordV1, DomainStore, ProjectIdV1, ProjectRecordV1, ProviderIdV1, WorkspaceIdV1,
    WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

/// A store that knows the Agent `agent-a`, named "lead".
async fn store(root: &TempDir) -> crate::SqliteDomainStore {
    let store = crate::SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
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
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-a").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            display_name: "lead".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
}

/// A session's claim on a checkout belongs to the Agent the session handed it
/// to; a claim nobody handed to an Agent, such as a shell's, to none.
#[tokio::test]
async fn a_session_claim_belongs_to_the_agent_it_was_handed_to() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    for (owner, claim) in [
        ("owner-agent", "claim-agent"),
        ("owner-shell", "claim-shell"),
    ] {
        sqlx::query(
            "INSERT INTO session_checkout_bindings (owner_id, registration_id, binding_json, admission) \
             VALUES (?1, ?2, '{}', 'open')",
        )
        .bind(owner)
        .bind(claim)
        .execute(&store.pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE agents SET checkout_owner_id = 'owner-agent' WHERE agent_id = 'agent-a'")
        .execute(&store.pool)
        .await
        .unwrap();
    let agent_of = async |claim: &str| {
        store
            .agent_of_checkout_claim(&OperationIdV1::new(claim).unwrap())
            .await
            .unwrap()
    };
    assert_eq!(
        agent_of("claim-agent").await,
        Some((AgentIdV1::new("agent-a").unwrap(), "lead".to_string()))
    );
    for claim in ["claim-shell", "claim-unknown"] {
        assert_eq!(agent_of(claim).await, None, "{claim}");
    }
}

#[tokio::test]
async fn a_scheduled_terminal_checks_its_inbox_by_session_and_authority() {
    use sqlx::Row;
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {TERMINAL_INBOX}"
    )))
    .fetch_all(&store.pool)
    .await
    .unwrap()
    .iter()
    .map(|row| row.get::<String, _>("detail"))
    .collect::<Vec<_>>();
    assert!(
        plan[0].starts_with(
            "SEARCH launch USING INDEX workflow_dispatch_launches_active_session_idx (session_id=?"
        ),
        "{plan:?}"
    );
    for table in ["inbox", "delivery", "event"] {
        assert!(
            plan.iter()
                .any(|step| step.starts_with(&format!("SEARCH {table} USING PRIMARY KEY"))),
            "{plan:?}"
        );
    }
}
