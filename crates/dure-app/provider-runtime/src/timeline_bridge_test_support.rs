//! A provider's conversation in a disposable store, for the tests of the
//! bridges that project it, and what readers of its timeline are told.

use std::sync::Arc;

use dure_app::*;
use dure_backend_client::local_stream::{LocalReadHalf, LocalStream};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::{broadcast, watch};

mod receipts;
use receipts::trim_receipts;

use crate::agent_conversation::AgentConversationService;
use crate::agent_conversation_outcome::ConversationOutcome;
use crate::claude_sdk_host_client::{
    self, ClaudeDch1Client, ClaudeDch1Error, ClaudeDch1EventFrame,
};
pub use crate::codex_timeline_bridge::CodexTimelineBridge;
pub use crate::json_rpc_socket_client::{HandedOverIncoming, JsonRpcSocketClient};
use crate::{SqliteDomainStore, now_ms};

pub type ConversationService = AgentConversationService<SqliteDomainStore>;

/// Supply the replacement thread's history before the first incoming message.
pub async fn reconcile_before_attach(
    bridge: &CodexTimelineBridge<SqliteDomainStore>,
    response: Value,
) {
    bridge.reconcile_history(response, 0).await.unwrap();
}

/// Attach a bridge to one end of a fixture stream, leaving the test in
/// control of what the host reads and answers on the other end.
pub fn host_client(
    stream: LocalStream,
    generation: &str,
) -> (
    ClaudeDch1Client,
    broadcast::Receiver<ClaudeDch1EventFrame>,
    watch::Receiver<Option<ClaudeDch1Error>>,
) {
    ClaudeDch1Client::from_stream(stream, generation)
}

pub async fn read_frame(reader: &mut LocalReadHalf) -> Result<Value, ClaudeDch1Error> {
    claude_sdk_host_client::read_frame(reader).await
}

pub fn encode_frame(value: Value) -> Result<Vec<u8>, ClaudeDch1Error> {
    claude_sdk_host_client::encode_frame(value)
}

pub fn turn_intent(
    binding: &AgentInteractionBindingV1,
    key: &str,
    input: &str,
) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{key}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("client-{key}")).unwrap(),
        input: input.into(),
        requested_at_ms: now_ms().unwrap(),
    }
}

/// Run the fixture half of a new-process test when the parent supplied a store.
pub async fn leave_inputs() -> bool {
    let Ok(path) = std::env::var("DURE_EFFECT_TEST_DATABASE") else {
        return false;
    };
    let store = SqliteDomainStore::open(path).await.unwrap();
    let binding =
        serde_json::from_str(&std::env::var("DURE_EFFECT_TEST_BINDING").unwrap()).unwrap();
    let count = std::env::var("DURE_EFFECT_TEST_QUEUED_START")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    if count > 0 {
        for i in 1..=count {
            let input = turn_intent(&binding, &format!("delivery-{i}"), "Prompt 1");
            let route = if count > 1 && i == 1 {
                AgentQueuedInputRouteV1::Sent
            } else {
                AgentQueuedInputRouteV1::Backend(None)
            };
            store.queue_agent_input(&input, None, route).await.unwrap();
        }
        let prepared = store
            .prepare_queued_agent_turn(
                &binding.interaction_session_id,
                &binding.runtime,
                now_ms().unwrap(),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            prepared.intent.input.contains("queued messages arrived"),
            count > 1
        );
        return true;
    }
    let start = turn_intent(&binding, "start", "Start");
    store.record_agent_turn_intent(&start, None).await.unwrap();
    let steer = |name| {
        let mut msg = turn_intent(&binding, name, name);
        msg.turn_id = start.turn_id.clone();
        msg
    };
    store
        .record_agent_background_steer_intent_from(&steer("background"), None)
        .await
        .unwrap();
    store
        .record_agent_steer_intent(&steer("sender"), None)
        .await
        .unwrap();
    store
        .record_agent_steer_intent(&steer("person"), Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    let queued = turn_intent(&binding, "queued", "person");
    store
        .queue_agent_input(
            &queued,
            Some(AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    store
        .prepare_queued_agent_steer(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    true
}

/// Leave prepared inputs in the database from a different backend process.
pub async fn abandon_inputs(path: &std::path::Path, binding: &AgentInteractionBindingV1) {
    leave_effects(path, binding, 0).await;
}

pub async fn abandon_queued_start(
    path: &std::path::Path,
    binding: &AgentInteractionBindingV1,
    count: usize,
) {
    leave_effects(path, binding, count).await;
}

async fn leave_effects(path: &std::path::Path, binding: &AgentInteractionBindingV1, count: usize) {
    // Let the parent finish releasing its SQLite connections while the
    // other process opens the same database.
    let child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .arg(if cfg!(test) {
            "claude_cloud_reattach_recovers_an_abandoned_background_steer"
        } else {
            "leaves_inputs_for_the_process_that_asked"
        })
        .env("DURE_EFFECT_TEST_DATABASE", path)
        .env("DURE_EFFECT_TEST_QUEUED_START", count.to_string())
        .env(
            "DURE_EFFECT_TEST_BINDING",
            serde_json::to_string(binding).unwrap(),
        )
        .output()
        .await
        .unwrap();
    let output = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && output.contains("1 passed"),
        "{output:?}"
    );
}

pub async fn assert_background_recovered(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
) {
    let page = newest_page(service, binding).await;
    let queued = page
        .queued_inputs
        .inputs
        .iter()
        .map(|input| input.client_message_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(queued, ["client-background-queued"]);
}

pub async fn assert_cloud_steer_unconfirmed(
    service: &Arc<ConversationService>,
    binding: &AgentInteractionBindingV1,
) {
    use crate::agent_conversation_api::{AgentConversationApi, InputState};
    let id = AgentClientMessageIdV1::new("client-background").unwrap();
    let api = AgentConversationApi::new(service.clone(), Default::default());
    let session = &binding.interaction_session_id;
    let Some(AgentInputReceiptV1::Turn { receipt }) = api.kept(session, &id).await.unwrap() else {
        panic!("missing background steer")
    };
    assert_eq!(receipt.state, AgentTurnEffectStateV1::Uncertain);
    assert!(agent_input_is_unconfirmed(
        receipt.provider_receipt.as_ref()
    ));
    assert!(
        newest_page(service, binding)
            .await
            .queued_inputs
            .inputs
            .is_empty()
    );
    // The child-result and inbox readers must stop waiting for this receipt.
    assert_eq!(
        api.input_state(session, &id).await.unwrap(),
        InputState::Taken
    );
    let held = api.deliver_input(&receipt.intent, None).await.unwrap();
    assert_eq!(held.state, InputState::Taken);
    assert_eq!(held.client_message_id, id);
}

/// A Terminal Agent's conversation `conversation_ref` with `provider_id` that
/// moved into Chat, before its bridge read any of it.
pub async fn conversation_fixture(
    provider_id: &str,
    conversation_ref: &str,
) -> (TempDir, Arc<ConversationService>, AgentInteractionBindingV1) {
    conversation_with_reference(provider_id, Some(conversation_ref)).await
}

pub async fn conversation_with_reference(
    provider_id: &str,
    conversation_ref: Option<&str>,
) -> (TempDir, Arc<ConversationService>, AgentInteractionBindingV1) {
    let temporary = crate::fixture_files::private_root();
    let store = Arc::new(
        SqliteDomainStore::open(temporary.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let project_id = ProjectIdV1::new("project-history").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-history").unwrap();
    let agent_id = AgentIdV1::new("agent-history").unwrap();
    let provider_id = ProviderIdV1::new(provider_id).unwrap();
    let root = temporary.path().to_string_lossy().into_owned();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: root.clone(),
            display_name: "History".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: root,
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: provider_id.clone(),
            display_name: "History".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-history").unwrap(),
        agent_id,
        provider_id,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: conversation_ref.map(str::to_owned),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-history".into(),
            provider_epoch: "provider-history".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-history").unwrap(),
        binding_revision: 1,
        history_complete: conversation_ref.is_none(),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let service = Arc::new(AgentConversationService::new(store));
    service.create(&binding).await.unwrap();
    (temporary, service, binding)
}

/// The newest page of the conversation's timeline.
pub async fn newest_page(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
) -> AgentTimelinePageV1 {
    let read = service
        .read(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
        })
        .await
        .unwrap();
    let AgentTimelineReadV1::Page { page } = read else {
        panic!("history timeline reset unexpectedly");
    };
    *page
}

/// The turn boundaries of the conversation's newest page, oldest first: each
/// as its state, with a failure's reason after it.
pub fn turn_boundaries(page: &AgentTimelinePageV1) -> Vec<String> {
    page.rows
        .iter()
        .filter(|row| row.item.turn_id.is_some())
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle { state, detail } => Some(match detail {
                Some(detail) => format!("{state:?} {detail}"),
                None => format!("{state:?}"),
            }),
            _ => None,
        })
        .collect()
}

/// How the turns of the conversation's newest page ended, oldest first. A
/// turn Chat sent starts twice, as Chat admits it and as its provider runs it,
/// and readers fold the two.
pub fn turn_ends(page: &AgentTimelinePageV1) -> Vec<String> {
    let mut ends = turn_boundaries(page);
    ends.retain(|boundary| boundary != "TurnStarted");
    ends
}

/// The failure an alert, a parent or the desktop is told of: the attention
/// the conversation's outcome asks for, and the failed turn's row it names.
pub fn told_failure(page: &AgentTimelinePageV1) -> Option<&AgentTimelineRowV1> {
    let outcome = ConversationOutcome::from_page(page);
    if outcome.activity.attention.as_str() != "error" {
        return None;
    }
    let failure = outcome
        .latest_failure
        .expect("an error names its failed turn");
    page.rows.iter().find(|row| row.item.item_id == failure)
}

/// What `dure ls` and `dure wait` are told the conversation is doing: its
/// activity and the attention it asks for.
pub fn told_activity(page: &AgentTimelinePageV1) -> serde_json::Value {
    ConversationOutcome::from_page(page).activity.observation()
}

/// How many times a provider session became ready in the conversation's
/// newest page.
pub fn session_starts(page: &AgentTimelinePageV1) -> usize {
    page.rows
        .iter()
        .filter(|row| {
            row.item.body
                == AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionReady,
                    detail: None,
                }
        })
        .count()
}

/// Leaves a turn Chat sent running: `{name}-lost-turn`, of the message
/// `{name}-lost-message`.
pub async fn leave_a_turn_running(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    name: &str,
) {
    let cursor = service
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .unwrap();
    let row = |key: &str, body| AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(format!("{name}-lost-{key}")).unwrap(),
        turn_id: Some(AgentTurnIdV1::new(format!("{name}-lost-turn")).unwrap()),
        client_message_id: Some(
            AgentClientMessageIdV1::new(format!("{name}-lost-message")).unwrap(),
        ),
        provider_message_id: None,
        body,
        created_at_ms: binding.updated_at_ms,
    };
    service
        .commit_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: cursor.committed_through_sequence + 1,
            },
            source_fingerprint: format!("{name}-lost-turn"),
            mutations: vec![
                AgentTimelineMutationV1::Append {
                    item: row(
                        "prompt",
                        AgentTimelineItemBodyV1::Message {
                            role: AgentTimelineMessageRoleV1::User,
                            markdown: "Prompt the session ended inside".into(),
                        },
                    ),
                },
                AgentTimelineMutationV1::Append {
                    item: row(
                        "started",
                        AgentTimelineItemBodyV1::Lifecycle {
                            state: AgentTimelineLifecycleStateV1::TurnStarted,
                            detail: None,
                        },
                    ),
                },
            ],
            recorded_at_ms: binding.updated_at_ms,
        })
        .await
        .unwrap();
}

/// Leaves a turn Chat sent running, then replaces the conversation's runtime
/// with `generation`, as `dure runs resume` does after a session ended inside
/// a turn: the store closes that turn as `runtime_replaced`. Returns the
/// replacement's binding, which the relaunched provider attaches with.
pub async fn replace_runtime_during_a_turn(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    generation: &str,
) -> AgentInteractionBindingV1 {
    leave_a_turn_running(service, binding, generation).await;
    replace_runtime(service, binding, generation).await
}

pub async fn replace_runtime(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    generation: &str,
) -> AgentInteractionBindingV1 {
    service
        .replace_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            expected_binding_revision: binding.binding_revision,
            source: binding.runtime.clone(),
            source_execution_profile: binding.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: generation.into(),
                provider_epoch: format!("{generation}-epoch"),
            },
            target_execution_profile: binding.execution_profile.clone(),
            provider_conversation_ref: binding.provider_conversation_ref.clone(),
            replaced_at_ms: binding.updated_at_ms + 1,
            target_provider_id: None,
        })
        .await
        .unwrap()
}

/// Goes on with the conversation until its first event has outlived its
/// receipt, removes the receipts nothing asks for, and returns that event. The
/// newest event is `KEPT_SOURCE_RECEIPTS + 1` or later.
pub async fn outlive_the_first_receipt(
    temporary: &TempDir,
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
) -> AgentProviderEventCommitV1 {
    let event = |sequence| AgentProviderEventCommitV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: binding.interaction_session_id.clone(),
        event: AgentProviderEventIdentityV1 {
            runtime: binding.runtime.clone(),
            sequence,
        },
        source_fingerprint: format!("source-{sequence}"),
        mutations: Vec::new(),
        recorded_at_ms: binding.updated_at_ms,
    };
    for sequence in 1..=dure_app_sqlite::KEPT_SOURCE_RECEIPTS + 1 {
        service
            .commit_provider_event(&event(sequence))
            .await
            .unwrap();
    }
    trim_receipts(&temporary.path().join("domain.sqlite")).await;
    event(1)
}
