use super::*;
use dure_app::{
    AgentRuntimeNativeRehostCommitV1, AgentRuntimeNativeRehostSourceV1, AgentSpawnParentV1,
};

fn session(session_id: &str) -> AgentSpawnParentV1 {
    AgentSpawnParentV1 {
        session_id: session_id.into(),
        workspace_id: "workspace-1".into(),
    }
}

fn native(authority: &AgentRuntimeBindingAuthorityV1) -> &AgentCheckpointBindingAuthorityV1 {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = authority else {
        panic!("expected a native authority")
    };
    authority
}

/// The Agent's authority on a new Session of the same runtime workspace.
fn moved(
    source: &AgentCheckpointBindingAuthorityV1,
    session_id: &str,
    at_ms: i64,
) -> AgentCheckpointBindingAuthorityV1 {
    let mut target = source.clone();
    target.binding.session_id = session_id.into();
    target.binding.binding_generation += 1;
    target.binding.bound_at_ms = at_ms;
    target.host_instance_id = format!("host-{session_id}");
    target.terminal_epoch = format!("terminal-{session_id}");
    target.updated_at_ms = at_ms;
    target
}

/// Switches the Agent's account on the native interface: a committed
/// runtime transition from its current Session to a new one.
async fn switch_account(
    store: &SqliteDomainStore,
    source: &AgentRuntimeSelectionV1,
    source_authority: &AgentCheckpointBindingAuthorityV1,
) -> (AgentRuntimeSelectionV1, AgentCheckpointBindingAuthorityV1) {
    let mut plan = intent("switch-account", "switch-account-key");
    plan.source = source.clone();
    plan.source_authority = AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: source_authority.clone(),
    };
    plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-home".into(),
        credential_generation: Some("credential-v1".into()),
    };
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let identity = dure_app::agent_runtime_native_launch_identity_v1(&plan.operation_id);
    let mut target = moved(source_authority, &identity.session_id, 130);
    target.binding.credential_reference_id = Some("account-home".into());
    store
        .upsert_agent_checkpoint_binding_authority(&target)
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            2,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target.clone(),
                }),
                launch_idempotency_key: Some(identity.launch_idempotency_key),
            },
            130,
        ))
        .await
        .unwrap();
    let committed = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            3,
            AgentRuntimeTransitionAdvanceV1::Committed,
            140,
        ))
        .await
        .unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
    (plan.target_selection_at(140).unwrap(), target)
}

/// Restarts the Agent's provider in a new Session: a native rehost.
pub(super) async fn rehost(
    store: &SqliteDomainStore,
    operation: &str,
    source: &AgentRuntimeSelectionV1,
    source_authority: &AgentCheckpointBindingAuthorityV1,
    at_ms: i64,
) -> (AgentRuntimeSelectionV1, AgentCheckpointBindingAuthorityV1) {
    let target = moved(source_authority, operation, at_ms);
    let committed = store
        .commit_agent_runtime_native_rehost(&AgentRuntimeNativeRehostCommitV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new(operation).unwrap(),
            request_source: AgentRuntimeNativeRehostSourceV1::from_authority(source_authority),
            source_selection: source.clone(),
            source_authority: source_authority.clone(),
            repair_transition: None,
            target_authority: target.clone(),
            target_execution_profile: source.execution_profile.clone(),
            target_permission_mode: source.permission_mode.clone(),
            target_launch_idempotency_key: OperationIdV1::new(format!("{operation}-launch"))
                .unwrap(),
            target_provider_launch_reference: None,
            committed_at_ms: at_ms,
        })
        .await
        .unwrap();
    (committed.selection, target)
}

async fn recorded(store: &SqliteDomainStore, sessions: &[&str]) -> Vec<(String, String)> {
    let sessions: Vec<_> = sessions.iter().map(|id| session(id)).collect();
    store
        .recorded_session_agents(&sessions)
        .await
        .unwrap()
        .into_iter()
        .map(|(session, agent)| (session.session_id, agent.as_str().to_owned()))
        .collect()
}

/// Issue #1054: a lead's Session is replaced by two restarts in a row, an
/// account switch and another restart. Each Session it ran in still names
/// the same Agent. The latest rehost receipt keeps only the last restart's
/// two ends; the Session history keeps the rest.
#[tokio::test]
async fn every_session_a_lead_was_moved_through_still_names_it() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let first = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let first_authority = native(&native_authority()).clone();
    assert_eq!(
        recorded(&store, &["session-1"]).await,
        [("session-1".into(), "agent-1".into())]
    );

    let (restarted, restarted_authority) =
        rehost(&store, "rehost-1", &first, &first_authority, 102).await;
    let (restarted, restarted_authority) =
        rehost(&store, "rehost-2", &restarted, &restarted_authority, 105).await;
    let receipt = store
        .agent_runtime_native_rehost_receipt(&first.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.source.session_id, "rehost-1");
    let (switched, switched_authority) =
        switch_account(&store, &restarted, &restarted_authority).await;
    rehost(&store, "rehost-3", &switched, &switched_authority, 160).await;

    let switched_session = switched_authority.binding.session_id.clone();
    let sessions = [
        "session-1",
        "rehost-1",
        "rehost-2",
        switched_session.as_str(),
        "rehost-3",
    ];
    let mut expected: Vec<(String, String)> = sessions
        .iter()
        .map(|session| ((*session).to_owned(), "agent-1".to_owned()))
        .collect();
    expected.sort();
    assert_eq!(recorded(&store, &sessions).await, expected);

    // A Session is exact within its runtime workspace, and an unknown one
    // names nobody.
    assert!(recorded(&store, &["unknown-session"]).await.is_empty());
    assert!(
        store
            .recorded_session_agents(&[AgentSpawnParentV1 {
                session_id: "session-1".into(),
                workspace_id: "workspace-2".into(),
            }])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(recorded(&store, &[]).await.is_empty());
}

/// Review of #1062: a lead that already moved before the upgrade to schema
/// 59 sits on a Session nothing but the old journals name. After two more
/// restarts the rehost receipt no longer names its earlier Sessions, so the
/// migration must have seeded them into the history.
#[tokio::test]
async fn sessions_named_before_the_upgrade_still_name_their_lead_after_two_restarts() {
    let root = TempDir::new().unwrap();
    let path = database_path(&root);
    let store = initialized_store(&path).await;
    let first = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let first_authority = native(&native_authority()).clone();
    let (switched, switched_authority) = switch_account(&store, &first, &first_authority).await;
    let (restarted, restarted_authority) =
        rehost(&store, "rehost-1", &switched, &switched_authority, 150).await;
    // The store as schema 57 left it: the same journals, and no history.
    for statement in [
        "DROP TABLE agent_runtime_session_history",
        "UPDATE store_metadata SET schema_version = 57",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let (restarted, restarted_authority) =
        rehost(&store, "rehost-2", &restarted, &restarted_authority, 160).await;
    rehost(&store, "rehost-3", &restarted, &restarted_authority, 170).await;
    let receipt = store
        .agent_runtime_native_rehost_receipt(&first.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.source.session_id, "rehost-2");

    let switched_session = switched_authority.binding.session_id.clone();
    let sessions = [
        "session-1",
        switched_session.as_str(),
        "rehost-1",
        "rehost-2",
        "rehost-3",
    ];
    let mut expected: Vec<(String, String)> = sessions
        .iter()
        .map(|session| ((*session).to_owned(), "agent-1".to_owned()))
        .collect();
    expected.sort();
    assert_eq!(recorded(&store, &sessions).await, expected);
}

#[tokio::test]
async fn usage_keeps_the_observed_selection_through_restarts_and_an_account_move() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let first = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    store
        .record_agent_runtime_unchanged_request(
            "check-work",
            "fingerprint",
            &first,
            &native_authority(),
            None,
        )
        .await
        .unwrap();
    let (second, authority) =
        rehost(&store, "restart", &first, native(&native_authority()), 105).await;
    let (third, target) = switch_account(&store, &second, &authority).await;
    rehost(&store, "restart-again", &third, &target, 200).await;
    let points = store.usage_bindings(&first.provider_id, 100).await.unwrap();
    let at = |time| {
        points
            .iter()
            .filter(|b| b.conversation == "conversation-1" && b.at <= time)
            .max_by_key(|b| b.at)
            .map(|b| b.account.as_str())
    };
    assert_eq!(at(101), Some("account-work"));
    assert_eq!(at(139), Some("account-work"));
    assert_eq!(at(140), Some("account-home"));
    assert_eq!(at(199), Some("account-home"));
}

#[tokio::test]
async fn usage_does_not_recognize_an_agent_after_its_removal_finishes() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let selection = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let provider = &selection.provider_id;
    sqlx::query("INSERT INTO agent_runtime_closes (operation_id,idempotency_key,agent_id,state,journal_revision,record_json,removal_json,created_at_ms,updated_at_ms)
        VALUES ('remove','remove','agent-1','stopped',2,'{}','{}',101,101)").execute(&store.pool).await.unwrap();
    assert_eq!(store.usage_bindings(provider, 10).await.unwrap().len(), 1);
    store
        .finish_agent_runtime_removal(&OperationIdV1::new("remove").unwrap(), 110)
        .await
        .unwrap();
    assert!(store.usage_bindings(provider, 10).await.unwrap().is_empty());
    assert!(store.login_agent_names(provider).await.unwrap().is_empty());
}

#[tokio::test]
async fn usage_does_not_restore_the_old_conversation_from_a_receipt_after_clear() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let selection = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    store
        .record_agent_runtime_unchanged_request(
            "check",
            "fingerprint",
            &selection,
            &native_authority(),
            None,
        )
        .await
        .unwrap();
    sqlx::query("UPDATE session_bindings SET provider_conversation_id='new-conversation' WHERE agent_id='agent-1'")
        .execute(&store.pool).await.unwrap();
    let bindings = store
        .usage_bindings(&selection.provider_id, 10)
        .await
        .unwrap();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].conversation, "new-conversation");
}

#[tokio::test]
async fn usage_queries_do_not_scan_completed_removals_for_each_row() {
    use crate::conversation_account::{HISTORY, login_agent_query};
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let provider = &native_selection().provider_id;
    sqlx::raw_sql(r#"
        WITH RECURSIVE seq(n) AS (VALUES(2) UNION ALL SELECT n+1 FROM seq WHERE n<2000)
        INSERT INTO agents(agent_id,workspace_id,provider_id,display_name,created_at_ms,updated_at_ms)
        SELECT 'agent-'||n, 'workspace-1', 'claude', 'Worker', 30, 30 FROM seq;
        INSERT INTO session_bindings(agent_id,runtime_kind_id,session_id,provider_conversation_id,binding_generation,bound_at_ms)
        SELECT agent_id, 'cli', agent_id, agent_id, 1, 50 FROM agents WHERE agent_id!='agent-1';
        INSERT INTO agent_runtime_selections(agent_id,schema_version,provider_id,interaction_profile,revision,selection_json,updated_at_ms)
        SELECT agent_id,1,'claude','native_cli',1,'{"executionProfile":{"kind":"credential_reference","reference_id":"work"}}',50 FROM agents;
        WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<4000)
        INSERT INTO agent_runtime_transitions(operation_id,idempotency_key,agent_id,state,journal_revision,record_json,created_at_ms,updated_at_ms)
        SELECT 't'||n,'t'||n,'agent-'||((n-1)%2000+1),'committed',2,
            json_object('intent',json_object('source',json_object('providerId','claude','updatedAtMs',n),
                'providerConversationRef','agent-'||((n-1)%2000+1))),n,n FROM seq;
        WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<3000)
        INSERT INTO agent_runtime_closes(operation_id,idempotency_key,agent_id,state,journal_revision,record_json,removal_json,created_at_ms,updated_at_ms)
        SELECT 'c'||n,'c'||n,'agent-'||((n-1)%2000+1),'stopped',2,
            json_object('intent',json_object('source',json_object('revision',n+1))),
            CASE WHEN n=2 THEN '{"completedAtMs":100}' END,n,n FROM seq;
    "#).execute(&store.pool).await.unwrap();
    let start = std::time::Instant::now();
    let logins = store.login_agent_names(provider).await.unwrap();
    eprintln!("login_agent_names {:?}", start.elapsed());
    let start = std::time::Instant::now();
    let bindings = store.usage_bindings(provider, 32769).await.unwrap();
    eprintln!("usage_bindings {:?}", start.elapsed());
    assert_eq!(logins.len(), 1999);
    assert!(bindings.len() > 5000);
    assert!(bindings.iter().all(|b| b.agent_id != "agent-2"));

    let mut repeated = Vec::new();
    for (name, sql) in [
        ("login_agent_names", login_agent_query()),
        ("usage_bindings", HISTORY.to_owned()),
    ] {
        let plan: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .fetch_all(&store.pool)
                .await
                .unwrap();
        // Indexed lookups for the effective close and current selection are fine.
        // No scan can be nested under a correlated subquery.
        let mut correlated = std::collections::HashSet::new();
        for (id, parent, _, detail) in plan {
            if detail.contains("CORRELATED") || correlated.contains(&parent) {
                correlated.insert(id);
                if detail.starts_with("SCAN ") {
                    repeated.push((name, detail));
                }
            }
        }
    }
    assert!(repeated.is_empty(), "{repeated:?}");
}
