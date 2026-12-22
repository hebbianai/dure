use super::*;
use dure_app::{
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineMutationV1,
};

const OPERATION: &str = "agent_conversation.search";
const CAPABILITY: &str = "agent_conversation.search.v1";

#[tokio::test]
async fn search_finds_older_reply_in_ended_conversation_without_starting_any_runtime() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let agent_id = AgentIdV1::new("agent-ended-search").unwrap();
    let session_id = AgentInteractionSessionIdV1::new("session-ended-search").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "Ended investigator".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let runtime = AgentProviderRuntimeFenceV1 {
        runtime_generation: "gen-ended".into(),
        provider_epoch: "epoch-1".into(),
    };
    state
        .store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session_id.clone(),
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conv-ended".into()),
            runtime: runtime.clone(),
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();

    for (seq, created_at_ms, body) in [
        (
            1,
            1_000,
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown: "Investigate yesterday's deadlock".into(),
            },
        ),
        (
            2,
            2_000,
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "Root cause: SQLITE_BUSY during checkpoint".into(),
            },
        ),
        (
            3,
            3_000,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some("done".into()),
            },
        ),
    ] {
        state
            .store
            .apply_agent_provider_event(&AgentProviderEventCommitV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: session_id.clone(),
                event: AgentProviderEventIdentityV1 {
                    runtime: runtime.clone(),
                    sequence: seq,
                },
                source_fingerprint: format!("ended-{seq}"),
                mutations: vec![AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new(format!("ended-item-{seq}")).unwrap(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: None,
                        body,
                        created_at_ms,
                    },
                }],
                recorded_at_ms: created_at_ms,
            })
            .await
            .unwrap();
    }

    // No provider runtime is attached; search still reads retained SQLite history.
    let response = request_over_test_connection(
        Arc::clone(&state),
        OPERATION,
        CAPABILITY,
        json!({
            "schemaVersion": 1,
            "query": "sqlite_busy",
            "targets": [
                {
                    "interactionSessionId": session_id.as_str(),
                    "agentId": agent_id.as_str()
                }
            ],
            "limit": 20
        }),
    )
    .await;

    assert_eq!(response["kind"], "dure.backend.response", "response={response}");
    let hits = response["result"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["agentId"], agent_id.as_str());
    assert_eq!(hits[0]["sequence"], 2);
    assert_eq!(hits[0]["role"], "assistant");
    assert_eq!(hits[0]["exactPhrase"], true);
    assert!(
        hits[0]["excerpt"]
            .as_str()
            .unwrap()
            .contains("SQLITE_BUSY during checkpoint")
    );
}
