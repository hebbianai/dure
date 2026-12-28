use super::conformance_support::*;
use super::*;
use crate::acp_connection_driver::PROMPT_STATUS_METHOD;
use crate::json_rpc_socket_client::JsonRpcSocketClient;
use crate::timeline_bridge_test_support::{told_failure, turn_ends};
use dure_app::*;
use serde_json::json;
use tokio::time::{Duration, timeout};

/// One conversation of the real agy through Dure's own driver, Hmux and Chat:
/// an approval, messages that join the turn, a turn that ends while no backend
/// is there, and a Stop.
#[test]
#[ignore = "requires isolated agy, a stand-in model and actual Hmux conformance fixture"]
fn live_antigravity_keeps_one_conversation_across_joined_messages_stops_and_reconnects() {
    let root = env_path("DURE_QA_AGY_RUNTIME_ROOT");
    let on_a_backend = |reconnect| {
        // Dropping the runtime disconnects this backend from the driver.
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let kind = ManagedProviderKind::Antigravity;
                let agy = env_path("DURE_QA_AGY_BIN");
                let (store, service, manager) = fixture(&root, reconnect, kind, agy).await;
                if reconnect {
                    after_the_reconnect(&root, &store, &service, &manager).await;
                    None
                } else {
                    Some(before_the_reconnect(&root, &store, &service, &manager).await)
                }
            })
    };
    let endpoint = on_a_backend(false).unwrap();
    release(&root, "two");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (driver, _incoming) = JsonRpcSocketClient::connect(&endpoint, Default::default())
                .await
                .unwrap();
            timeout(Duration::from_secs(60), async {
                loop {
                    let prompt = json!({"clientMessageId": "client-two"});
                    let status = driver.request(PROMPT_STATUS_METHOD, prompt).await.unwrap();
                    if status["status"] == "answered" {
                        assert_eq!(status["answer"]["result"]["stopReason"], "end_turn");
                        break;
                    }
                    assert_eq!(status["status"], "pending");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .expect("agy ends the turn without a backend");
        });
    on_a_backend(true);
}

type Service = AgentConversationService<SqliteDomainStore>;

fn agent() -> AgentIdV1 {
    AgentIdV1::new("agent-antigravity-scale-0").unwrap()
}

async fn before_the_reconnect(
    root: &Path,
    store: &SqliteDomainStore,
    service: &Service,
    manager: &Manager,
) -> PathBuf {
    let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
    select_chat(store, ManagedProviderKind::Antigravity, &agent(), &settings).await;
    let request = open_request(&agent(), None, &settings);
    let binding = manager.open_runtime(request).await.unwrap();

    let (binding, _) = run_command(service, manager, &binding, "one").await;
    let joined = join(service, manager, &binding, "one", "one").await;
    assert_eq!(joined.unwrap().state, AgentTurnEffectStateV1::Accepted);
    release(root, "one");
    wait_completed(service, &binding, &turn("one")).await;
    let page = page(service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted"]);
    assert_eq!(
        said(&page),
        [
            "DURE_QA_COMMAND_one_END",
            "DURE_QA_JOINED early-one",
            "DURE_QA_JOINED one",
            "Read the joined message."
        ]
    );

    // This backend leaves while the second turn's command runs, before agy
    // reads the message that joined it.
    run_command(service, manager, &binding, "two").await;
    let joined = join(service, manager, &binding, "two", "two").await;
    assert_eq!(joined.unwrap().state, AgentTurnEffectStateV1::Accepted);
    let slots = manager.slots.lock().await;
    let slot = slots.get(&binding.interaction_session_id).unwrap().clone();
    let slot = slot.lock().await;
    slot.as_ref().unwrap().files.endpoint.clone()
}

async fn after_the_reconnect(
    root: &Path,
    store: &SqliteDomainStore,
    service: &Service,
    manager: &Manager,
) {
    let selected = store.agent_runtime_selection(&agent()).await.unwrap();
    let binding = service.binding_for_agent(&agent()).await.unwrap().unwrap();
    let binding = manager
        .attach_existing_runtime(&selected.unwrap(), &binding)
        .await
        .unwrap();
    wait_completed(service, &binding, &turn("two")).await;
    let ended = page(service, &binding).await;
    println!("agy after a reconnect: {:?}", said(&ended));
    assert_eq!(turn_ends(&ended), ["TurnCompleted", "TurnCompleted"]);
    assert_eq!(
        said(&ended),
        [
            "DURE_QA_COMMAND_one_END",
            "DURE_QA_JOINED early-one",
            "DURE_QA_JOINED one",
            "Read the joined message.",
            "DURE_QA_COMMAND_two_END",
            "DURE_QA_JOINED early-two",
            "DURE_QA_JOINED two",
            "Read the joined message."
        ]
    );

    let (binding, intent) = run_command(service, manager, &binding, "three").await;
    let joined = join(service, manager, &binding, "three", "three").await;
    assert_eq!(joined.unwrap().state, AgentTurnEffectStateV1::Accepted);
    let stop = AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: intent.turn_id.clone(),
        client_message_id: intent.client_message_id.clone(),
        interrupt_request_id: "stop-three".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    let commands = bridge(manager, &binding).await;
    let stopped = commands.interrupt_turn(&binding, &stop).await.unwrap();
    assert_eq!(
        stopped["cancelledClientMessageIds"],
        json!(["client-joined-three"])
    );
    timeout(Duration::from_secs(60), async {
        while turn_ends(&page(service, &binding).await).len() < 3 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the stopped turn ends");
    let page = page(service, &binding).await;
    assert_eq!(turn_ends(&page).last().unwrap(), "TurnCanceled");
    release(root, "three");
    // agy answers this turn as ended and says the failure in its last message.
    let refused = end_turn(manager, service, &binding, "DURE_QA_REFUSED", None).await;
    let end = turn_ends(&refused).pop().unwrap();
    assert_eq!(end, "TurnFailed provider_error");
    assert!(told_failure(&refused).is_some());
    let words = "The fixture model refuses this key.";
    let shown = refused.rows.iter().any(|row| {
        matches!(&row.item.body, AgentTimelineItemBodyV1::Error { message, .. } if message.contains(words))
    });
    assert!(shown, "agy's words: {:?}", refused.rows);
    manager.stop_binding(&binding, false).await.unwrap();
}

fn turn(key: &str) -> AgentTurnIdV1 {
    AgentTurnIdV1::new(format!("turn-{key}")).unwrap()
}

/// Ends the command of the turn `key`.
fn release(root: &Path, key: &str) {
    let workspace = root.join("workspace-0");
    std::fs::write(workspace.join(format!("release-{key}")), "").unwrap();
}

/// Starts the turn `key`, whose command runs until its release, and allows
/// the command: the binding, which the first turn gives its conversation. agy
/// refuses a message while it asks.
async fn run_command(
    service: &Service,
    manager: &Manager,
    binding: &AgentInteractionBindingV1,
    key: &str,
) -> (AgentInteractionBindingV1, AgentStartTurnIntentV1) {
    let commands = bridge(manager, binding).await;
    let prompt = format!("DURE_QA_COMMAND_{key}_END");
    let intent = turn_intent(binding, key, &prompt);
    let started = service.start_turn(commands.as_ref(), &intent, None).await;
    started.unwrap();
    let asked = timeout(Duration::from_secs(60), async {
        loop {
            let page = page(service, binding).await;
            if let Some(pending) = page.pending_requests.first() {
                break pending.request.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("agy asks before it runs the command");
    let binding = service.binding(&binding.interaction_session_id).await;
    let binding = binding.unwrap().unwrap();
    let early = join(service, manager, &binding, key, &format!("early-{key}")).await;
    assert!(matches!(
        early,
        Err(crate::agent_conversation::AgentConversationErrorV1::Provider(_))
    ));
    let answer = AgentPendingAnswerIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        request_id: asked.request_id,
        client_message_id: asked.client_message_id,
        idempotency_key: format!("allow-{key}"),
        answer: json!({"decision": "allow"}),
        requested_at_ms: now_ms().unwrap(),
    };
    let answered = service.answer_pending(commands.as_ref(), &answer).await;
    answered.unwrap();
    // agy takes another message only once nothing waits for an answer.
    timeout(Duration::from_secs(20), async {
        while !page(service, &binding).await.pending_requests.is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the approval closes");
    (binding, intent)
}

/// Sends the message `name` into the running turn `key`.
async fn join(
    service: &Service,
    manager: &Manager,
    binding: &AgentInteractionBindingV1,
    key: &str,
    name: &str,
) -> Result<AgentTurnEffectReceiptV1, crate::agent_conversation::AgentConversationErrorV1> {
    let commands = bridge(manager, binding).await;
    let message = format!("DURE_QA_JOINED {name}");
    let mut intent = turn_intent(binding, &format!("joined-{name}"), &message);
    intent.turn_id = turn(key);
    service.steer_turn(commands.as_ref(), &intent, None).await
}

/// What the person and agy said, in order.
fn said(page: &AgentTimelinePageV1) -> Vec<String> {
    let rows = page.rows.iter();
    rows.filter_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::Message { markdown, .. } => Some(markdown.clone()),
        _ => None,
    })
    .collect()
}
