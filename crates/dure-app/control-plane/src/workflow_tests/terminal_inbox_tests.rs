//! A Message to an agent whose terminal Session no Dispatch binds, so it has
//! no inbox (#1925), and a schedule's prompt for a terminal agent (#3508).

use super::child_result_delivery_tests::{report_child, spawn_linked_child};
use super::runtime_transition_deferred_tests::hibernated_native;
use super::runtime_transition_hmux_tests::native_account_recovery_tests::record_full_window_for;
use super::team_personal_files_tests::direct_with;
use super::team_personal_tests::{command, latest, post, query, watch};
use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::phone_hub::personal_ops::opened_at_home;
use crate::phone_hub::personal_route::{Route, Runtimes, pass};
use dure_app::{AgentRecoveryStore, ProviderRecoveryStore};
use dure_team::conversation::DeliveryState;
use dure_team::host::Command;

/// What the fixture Host reports of the agent's Session, with the provider's
/// conversation, which the Host knows once the provider reported it.
pub(super) fn report(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    activity: &str,
    attention: (&str, Option<&str>),
) {
    report_child(state, authority, "ready", activity, attention, "1");
    let shown = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", authority.binding.session_id));
    let mut session: Value = serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
    session["providerConversationIdentity"] = json!({
        "session_id": authority.binding.session_id,
        "workspace_id": authority.runtime_workspace_id,
        "runner_principal": authority.runner_principal,
        "runner_instance": authority.runner_instance,
        "channel_epoch": authority.channel_epoch,
        "host_instance_id": authority.host_instance_id,
        "terminal_epoch": authority.terminal_epoch,
        "provider_id": "codex",
        "conversation_id": "conversation-typed",
    });
    fs::write(&shown, session.to_string()).unwrap();
}

/// Saves a schedule that is on and due every minute, with a prompt for
/// `agent`.
pub(super) async fn check_in(state: &ServiceState, agent: &AgentIdV1) {
    let body = json!({
        "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 0,
        "idempotencyKey": "check-in-create", "name": "Check-in", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "agentPrompt": { "agentId": agent, "prompt": "How is it going?" },
    });
    schedule_runtime::invoke(state, knows(), "schedule.put", &body)
        .await
        .unwrap();
}

/// A client that reads a schedule with a prompt for an agent.
fn knows() -> schedule_runtime::ScheduleForm {
    schedule_runtime::ScheduleForm::of(&["schedule.agent_target_v1".to_owned()])
}

/// Why the one occurrence's prompt waits, as such a client reads it.
async fn waits_on(state: &ServiceState) -> Value {
    let all = json!({ "schemaVersion": 1, "maxItems": 10, "includeRuntime": true });
    let read = schedule_runtime::invoke(state, knows(), "schedule.occurrences", &all)
        .await
        .unwrap();
    assert_eq!(read["occurrences"].as_array().unwrap().len(), 1, "{read}");
    let mut runtime = read["occurrences"][0]["runtime"].clone();
    runtime
        .as_object_mut()
        .unwrap_or_else(|| panic!("a prompt that waits says how its agent stands: {read}"))
        .remove("observedAtMs");
    runtime
}

/// The one occurrence the schedule has had.
async fn occurrence(state: &ServiceState) -> dure_app::ScheduleOccurrenceRecordV2 {
    let all = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    all.into_iter().next().unwrap()
}

/// An agent whose terminal has no inbox, as an Antigravity Session whose
/// plugin was not installed, is given a Message as the text it would read
/// there, typed as a wake is, without what could steer a terminal. The Host's
/// refusal while the person's unsent text is open leaves it to the sender's
/// next try; once typed, it is never typed again, however often it is handed
/// on.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_terminal_without_an_inbox_is_given_the_message_as_typed_text_once() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report(&state, &authority, "waiting", ("none", None));
    let recipient = ChildParent::Agent {
        agent_id: child.plan.agent_id.clone(),
        session: None,
    };
    let give = async || {
        let inbox = AgentInbox::of(&state, &recipient).await.unwrap().unwrap();
        assert!(
            matches!(inbox, AgentInbox::Terminal(_)),
            "no Dispatch binds the Session"
        );
        let message = InboxMessage {
            ids: InboxMessageIds {
                interaction_id: "message.typed-1".into(),
                input_id: "typed-1".into(),
            },
            title: "The user wrote to you in a direct conversation".into(),
            markdown: "To answer the user, run `dure notify -- <text>`.\n\n> Are\u{1b}[201~\tyou \
                       there?\r"
                .into(),
            from: None,
            hearing: Hearing::PersonsTurn,
            chat_notice: None,
        };
        inbox.deliver(&state, message).await
    };

    assert_eq!(
        give().await.unwrap_err().code,
        "hmux_input_draft_pending",
        "the sender tries again"
    );
    give().await.unwrap();
    give().await.unwrap();

    let requests = prompt_deliverer.requests();
    assert_eq!(
        requests.len(),
        2,
        "typed once after the refusal, and never again"
    );
    let typed = &requests[1];
    assert_eq!(typed.delivery_idempotency_key, "typed:typed-1");
    assert_eq!(typed.session.session_id, authority.binding.session_id);
    assert_eq!(
        typed.handoff,
        "The user wrote to you in a direct conversation\n\nTo answer the user, run `dure notify \
         -- <text>`.\n\n> Are[201~ you there?"
    );
    assert!(matches!(
        &typed.intent,
        WorkflowPromptDeliveryIntentV1::AgentMessage { provider_conversation_id, .. }
            if provider_conversation_id == "conversation-typed"
    ));
}

/// The Host sees the requests but holds back the first few receipts.
struct HeldReceipt {
    prompts: FakePromptDeliverer,
    held: usize,
    release: Arc<Notify>,
}

impl WorkflowPromptDeliverer for HeldReceipt {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let receipt = self.prompts.deliver(request);
        let held = self.prompts.requests().len() <= self.held;
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            if held {
                release.notified().await;
            }
            receipt.await
        })
    }
}

pub(super) async fn terminal(
    outcomes: Vec<DeliveryOutcome>,
    held: usize,
) -> (
    TempDir,
    TempDir,
    Arc<ServiceState>,
    AgentIdV1,
    FakePromptDeliverer,
    Arc<Notify>,
) {
    use std::sync::Weak;

    let (root, mut state, _, prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], outcomes).await;
    let (child, repository) = spawn_linked_child(&state).await;
    make_fixture_mutation_authority(&mut state);
    let agent = &child.plan.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    report(&state, &authority, "waiting", ("none", None));
    let release = Arc::new(Notify::new());
    state.workflow_prompt_deliverer = Arc::new(HeldReceipt {
        prompts: prompts.clone(),
        held,
        release: Arc::clone(&release),
    });
    let state = Arc::new(state);
    let hub = &state.phone_hub;
    hub.host(Weak::new()).await.unwrap();
    (root, repository, state, agent.clone(), prompts, release)
}

pub(super) async fn pass_once(state: &ServiceState) {
    let opened = opened_at_home(state).await;
    pass(state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
}

async fn check_views(
    state: &Arc<ServiceState>,
    dm: &dure_team::id::ResourceId,
    cursor: &Value,
    expected: Value,
    on_events: Value,
) {
    use dure_hub_protocol::personal::{PersonalOutcome, PersonalQuery, PersonalRange};
    use dure_phone_hub::personal::answer_query;

    let page = query(state, None, &latest(dm)).await.unwrap();
    let message = &page["answer"]["with"]["messages"][0];
    assert_eq!(message["notDelivered"][0]["limit"], expected, "{page}");
    let feed = watch(state, Some(cursor)).await;
    for kind in ["posted", "edited"] {
        let event = feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == kind && event["id"] == message["id"])
            .unwrap();
        assert_eq!(event["notDelivered"][0]["limit"], on_events, "{feed}");
    }
    let phones = crate::phone_hub::test_support::personal_phones(state).await;
    let query = PersonalQuery::Timeline {
        conversation: dm.as_str().to_owned(),
        range: PersonalRange::Latest,
        limit: 10,
        reads: Vec::new(),
    };
    let phone = tokio::task::spawn_blocking(move || answer_query(Ok(&phones), Ok(query)))
        .await
        .unwrap();
    let PersonalOutcome::Result(read) = phone.outcome else {
        panic!("no phone answer")
    };
    assert_eq!(read["answer"]["with"]["messages"][0], *message);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test(flavor = "multi_thread")]
async fn typing_and_retrying_a_refusal_never_read_as_uncertain() {
    use crate::phone_hub::personal_delivery::annotate;

    let outcomes = vec![
        DeliveryOutcome::Fail("hmux_input_draft_pending", false),
        DeliveryOutcome::Succeed,
    ];
    let (_root, _repository, state, agent, prompts, release) = terminal(outcomes, 2).await;
    let dm = direct_with(&state, agent.as_str()).await;
    let cursor = watch(&state, None).await["cursor"].clone();
    let send = post(&dm, "first", "first");
    command(&state, None, &send).await.unwrap();
    for attempt in 1..=2 {
        let mut passing = std::pin::pin!(pass_once(&state));
        tokio::select! {
            _ = &mut passing => panic!("expected a pending receipt"),
            result = eventually(async || prompts.requests().len() == attempt) => result.unwrap(),
        }
        if attempt == 1 {
            edit(&state, &dm).await;
        }
        // A page says that it waits, as before the attempt.
        check_views(&state, &dm, &cursor, json!("delivery.waiting"), Value::Null).await;
        let repeated = command(&state, None, &send).await.unwrap();
        assert_eq!(repeated["reply"]["reply"], "posted", "{repeated}");
        assert!(
            repeated["reply"].get("notDelivered").is_none(),
            "{repeated}"
        );
        let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
            .await
            .unwrap();
        // A query can read the attempt just before its receipt arrives.
        let from = serde_json::from_value(cursor.clone()).unwrap();
        let crate::team::Decided::Done(mut snapshot) = opened
            .watch(&home, Some(from), 50, Duration::ZERO, 0)
            .await
            .unwrap()
        else {
            panic!("watch refused")
        };
        release.notify_one();
        passing.await;
        annotate(&state, &opened, &mut snapshot, Duration::from_secs(1)).await;
        for event in json!(snapshot)["with"]["events"].as_array().unwrap() {
            assert!(event.get("notDelivered").is_none(), "{event}");
        }
    }
    assert_eq!(prompts.requests().len(), 2);
    check_views(&state, &dm, &cursor, Value::Null, Value::Null).await;
}

async fn edit(state: &ServiceState, dm: &dure_team::id::ResourceId) {
    let edit = Command::Edit {
        conversation: dm.clone(),
        seq: 1,
        body: "edited".into(),
        signed: None,
    };
    let result = command(state, None, &edit).await.unwrap();
    assert_eq!(result["reply"]["reply"], "done", "{result}");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_clears_uncertainty_on_pages_events_and_phones() {
    let outcomes = vec![DeliveryOutcome::Fail("hmux_prompt_timeout", true)];
    let (_root, _repository, state, agent, _, release) = terminal(outcomes, 1).await;
    let dm = direct_with(&state, agent.as_str()).await;
    let cursor = watch(&state, None).await["cursor"].clone();
    command(&state, None, &post(&dm, "first", "first"))
        .await
        .unwrap();
    edit(&state, &dm).await;
    release.notify_one();
    pass_once(&state).await;
    let unconfirmed = json!("delivery.unconfirmed");
    check_views(&state, &dm, &cursor, unconfirmed.clone(), unconfirmed).await;
    // The list's row says so too, until the agent answers (#4301).
    let listed = async || {
        let recent = super::kept_notice_tests::recent(&state).await;
        recent["items"][0]["messagesUnconfirmed"].clone()
    };
    assert_eq!(listed().await, true);
    let reply = command(&state, Some(agent.as_str()), &post(&dm, "got it", "reply"))
        .await
        .unwrap();
    assert_eq!(reply["reply"]["reply"], "posted", "{reply}");
    check_views(&state, &dm, &cursor, Value::Null, Value::Null).await;
    assert_eq!(listed().await, Value::Null);
    // A search hit doesn't tell the stored attempt either.
    let search = dure_team::host::Query::Search {
        text: "edited".into(),
        kinds: vec![dure_team::conversation::ConversationKind::Dm],
        conversation: None,
        before: None,
        limit: 10,
    };
    let found = query(&state, None, &search).await.unwrap();
    let hits = found["answer"]["with"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{found}");
    assert_eq!(hits[0]["body"], "edited");
    assert!(hits[0].get("notDelivered").is_none(), "{found}");
}

/// A later message in a turn can hold up settlement. The Host's answer
/// for the first one already distinguishes a lost receipt from acceptance.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_completed_attempt_can_be_uncertain_before_the_release_settles() {
    use crate::phone_hub::personal_route::hand_only;
    use dure_team::id::HomeId;

    let outcomes = vec![DeliveryOutcome::Fail("hmux_prompt_timeout", true)];
    let (_root, _repository, state, agent, _, release) = terminal(outcomes, 1).await;
    let dm = direct_with(&state, agent.as_str()).await;
    command(&state, None, &post(&dm, "first", "first"))
        .await
        .unwrap();
    let home = HomeId::new(state.scope_id.as_str()).unwrap();
    let opened = opened_at_home(&state).await;
    let pending = opened
        .pending(&home, None, 1, Default::default())
        .await
        .unwrap();
    let (id, agent) = &pending[0];
    let planned = opened
        .plan_delivery(&home, id.clone(), [agent.clone()].into())
        .await
        .unwrap();
    release.notify_one();
    hand_only(&state, &opened, &planned).await;
    let page = query(&state, None, &latest(&dm)).await.unwrap();
    assert_eq!(
        page["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"],
        "delivery.unconfirmed"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn deleting_while_typing_keeps_the_confirmation_without_a_notice() {
    let (_root, _repository, state, agent, prompts, release) =
        terminal(vec![DeliveryOutcome::Succeed], 1).await;
    let dm = direct_with(&state, agent.as_str()).await;
    let cursor = watch(&state, None).await["cursor"].clone();
    command(&state, None, &post(&dm, "first", "first"))
        .await
        .unwrap();
    let mut passing = std::pin::pin!(pass_once(&state));
    tokio::select! {
        _ = &mut passing => panic!("expected a pending receipt"),
        result = eventually(async || !prompts.requests().is_empty()) => result.unwrap(),
    }
    let delete = Command::Delete {
        conversation: dm.clone(),
        seq: 1,
        signed: None,
    };
    let result = command(&state, None, &delete).await.unwrap();
    assert_eq!(result["reply"]["reply"], "done", "{result}");
    release.notify_one();
    passing.await;
    let opened = opened_at_home(&state).await;
    let deliveries = opened
        .message_deliveries(dm.clone(), vec![1])
        .await
        .unwrap();
    assert_eq!(deliveries.len(), 1);
    assert!(deliveries[0].retracted(), "{deliveries:?}");
    assert_eq!(deliveries[0].state, DeliveryState::Pending);
    let previous = deliveries[0]
        .update
        .as_ref()
        .and_then(|update| update.previous.clone())
        .expect("retraction points to the typed original");
    let original = opened.delivery_by_id(previous).await.unwrap().unwrap();
    assert_eq!(original.state, DeliveryState::Taken);
    let page = query(&state, None, &latest(&dm)).await.unwrap();
    let message = &page["answer"]["with"]["messages"][0];
    assert!(message["deletedAtMs"].is_number(), "{page}");
    assert!(message.get("notDelivered").is_none(), "{page}");
    let feed = watch(&state, Some(&cursor)).await;
    for kind in ["posted", "deleted"] {
        let event = feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == kind)
            .unwrap();
        assert!(event.get("notDelivered").is_none(), "{feed}");
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_sending_agent_can_read_the_uncertain_recipient_of_its_post() {
    use super::team_personal_tests::{add, notes};

    let outcomes = vec![DeliveryOutcome::Fail("hmux_prompt_timeout", true)];
    let (_root, _repository, state, agent, prompts, release) = terminal(outcomes, 1).await;
    let channel = notes(&state).await;
    known_agent(&state, "sender", "project-one").await;
    add(&state, "sender", &channel).await;
    let recipient = add(&state, agent.as_str(), &channel).await;
    let mut send = post(&channel, "hello", "first");
    let Command::Post { mentions, .. } = &mut send else {
        unreachable!()
    };
    mentions.push(recipient.clone());
    let posted = command(&state, Some("sender"), &send).await.unwrap();
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    release.notify_one();
    pass_once(&state).await;
    let page = query(&state, Some("sender"), &latest(&channel))
        .await
        .unwrap();
    let notice = &page["answer"]["with"]["messages"][0]["notDelivered"][0];
    assert_eq!(notice["agent"], json!(recipient), "{page}");
    assert_eq!(notice["limit"], "delivery.unconfirmed");
    let repeated = command(&state, Some("sender"), &send).await.unwrap();
    assert_eq!(repeated["reply"]["notDelivered"][0], *notice);
    assert_eq!(prompts.requests().len(), 1);
}

/// A message a crash interrupted is not typed again, so it starts no turn
/// the next request would wait for.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn an_interrupted_message_holds_up_nobody_elses() {
    use super::team_personal_tests::{add, notes};
    use dure_team::home::Turn;
    use dure_team::id::AgentRef;
    use std::sync::Weak;

    let outcomes = vec![DeliveryOutcome::Succeed; 2];
    let (_root, _repository, state, agent, prompts, _release) = terminal(outcomes, 1).await;
    let channel = notes(&state).await;
    let recipient = add(&state, agent.as_str(), &channel).await;
    for sender in ["one", "other"] {
        known_agent(&state, sender, "project-one").await;
        add(&state, sender, &channel).await;
    }
    let mention = |id: &str| {
        let mut send = post(&channel, id, id);
        let Command::Post { mentions, .. } = &mut send else {
            unreachable!()
        };
        mentions.push(recipient.clone());
        send
    };
    command(&state, Some("one"), &mention("first"))
        .await
        .unwrap();
    {
        let opened = opened_at_home(&state).await;
        let mut route = Route::default();
        tokio::select! {
            result = pass(&state, &opened, &mut route, &Runtimes) =>
                panic!("delivery ended without the receipt: {result:?}"),
            result = eventually(async || !prompts.requests().is_empty()) => result.unwrap(),
        }
    }
    state.phone_hub.shutdown().await;
    state.store.close().await;
    let (mut next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    next.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let state = Arc::new(next);
    state.phone_hub.host(Weak::new()).await.unwrap();
    let opened = opened_at_home(&state).await;
    // One route throughout: a new one could take the count for a turn that ran.
    let mut route = Route::default();
    pass(&state, &opened, &mut route, &Runtimes).await.unwrap();
    assert_eq!(prompts.requests().len(), 1, "the interrupted one stays");
    // Both senders belong to the same person, so the second message could
    // join a stale claim. Check that the next turn is free before it arrives.
    let recipient = AgentRef::new(agent.as_str()).unwrap();
    let turn = opened.recorded_turn(&recipient).await;
    assert!(matches!(turn, Turn::Idle { .. }), "{turn:?}");
    command(&state, Some("other"), &mention("second"))
        .await
        .unwrap();
    pass(&state, &opened, &mut route, &Runtimes).await.unwrap();
    let requests = prompts.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].handoff.contains("> second"));
    state.phone_hub.shutdown().await;
}

enum Handover {
    FirstDelivery,
    TurnEnd,
    LaterRefusal,
    HeldForStart,
    LateReceipt,
    Replacement,
    Crash,
    NoConfirmation,
    Refused,
}

async fn handover_while_typing(when: Handover) {
    use dure_team::id::HomeId;
    use std::sync::Weak;

    let mut outcomes = vec![DeliveryOutcome::Succeed; 3];
    let refused = matches!(when, Handover::Refused);
    if refused {
        outcomes[0] = DeliveryOutcome::Fail("hmux_input_draft_pending", false);
    } else if matches!(when, Handover::LaterRefusal) {
        outcomes[1] = DeliveryOutcome::Fail("hmux_input_draft_pending", false);
    } else if matches!(when, Handover::HeldForStart) {
        outcomes[0] = DeliveryOutcome::Fail("workflow_prompt_held_for_start", true);
    } else if matches!(when, Handover::NoConfirmation) {
        outcomes[0] = DeliveryOutcome::Fail("hmux_prompt_timeout", true);
    }
    let (_root, _repository, state, agent, prompts, release) = terminal(outcomes, 1).await;
    let hub = &state.phone_hub;
    // Both messages must be on the same page when the route starts.
    let dm = direct_with(&state, agent.as_str()).await;
    for id in ["first", "second"] {
        command(&state, None, &post(&dm, id, id)).await.unwrap();
    }
    let home = HomeId::new(state.scope_id.as_str()).unwrap();
    let waiting = opened_at_home(&state)
        .await
        .pending(&home, None, 3, Default::default())
        .await
        .unwrap();
    let [(first, recipient), (second, _)] = waiting.as_slice() else {
        panic!("expected two pending messages")
    };
    let later_refused = matches!(when, Handover::LaterRefusal);
    let together = matches!(when, Handover::TurnEnd) || later_refused;
    if together {
        use crate::team::Planned;
        use dure_team::home::{Held, HomeChange, Origin, Turn};
        use dure_team::host::{Deliver, Settlement};
        use dure_team::id::TurnId;

        // An older backend held both messages behind the running turn (#2973).
        // The route will see the terminal waiting and release both at once.
        let opened = opened_at_home(&state).await;
        let mut changes = vec![HomeChange::SetTurn {
            agent: recipient.clone(),
            turn: Turn::Running {
                origin: Origin::Direct,
                turn: TurnId::new("working").unwrap(),
            },
        }];
        let mut settled = Vec::new();
        for (id, agent) in &waiting {
            let held = Held::Team(Deliver {
                organization: opened.organization.clone(),
                delivery: opened.delivery(id).await.unwrap(),
            });
            changes.push(HomeChange::Seen(held.id()));
            changes.push(HomeChange::Hold {
                agent: agent.clone(),
                held,
            });
            settled.push((id.clone(), Settlement::Held));
        }
        opened
            .keep(&home, Planned::of(changes, settled))
            .await
            .unwrap();
        for id in [first, second] {
            assert_eq!(
                opened.delivery(id).await.unwrap().state,
                DeliveryState::Held
            );
        }
    }
    let crash = matches!(when, Handover::Crash);
    let outlasts_grace = matches!(when, Handover::LateReceipt | Handover::Replacement);
    if crash {
        // Drop the route with the Host request outstanding, before any drain.
        let opened = opened_at_home(&state).await;
        let mut route = Route::default();
        tokio::select! {
            result = pass(&state, &opened, &mut route, &Runtimes) =>
                panic!("delivery ended without the receipt: {result:?}"),
            result = eventually(async || !prompts.requests().is_empty()) => result.unwrap(),
        }
    } else {
        hub.shutdown().await;
        hub.host(Arc::downgrade(&state)).await.unwrap();
        eventually(async || !prompts.requests().is_empty())
            .await
            .expect("route did not type");
        assert_eq!(Arc::strong_count(&state), 2);
    }
    if crash {
        hub.shutdown().await;
    } else if outlasts_grace {
        tokio::time::timeout(Duration::from_secs(3), hub.shutdown())
            .await
            .expect("shutdown waited for the Host");
        assert!(crate::phone_hub::test_support::host_lock_held(&state.home));
        release.notify_one();
        eventually(async || Arc::strong_count(&state) == 1)
            .await
            .unwrap();
    } else if together {
        // Stop new decisions during the first prompt. Let the route finish
        // before polling shutdown again so the second Host query, a separate
        // process, does not race the grace timer.
        let opened = opened_at_home(&state).await;
        let mut shutdown = std::pin::pin!(hub.shutdown());
        assert!(futures_util::poll!(&mut shutdown).is_pending());
        assert!(matches!(
            opened.begin_work(),
            Err(crate::team::PersonalError::Closed)
        ));
        release.notify_one();
        eventually(async || !state.agent_runtime_changes.followed())
            .await
            .expect("the route did not finish the turn");
        shutdown.await;
    } else {
        let mut shutdown = std::pin::pin!(hub.shutdown());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut shutdown)
                .await
                .is_err()
        );
        release.notify_one();
        shutdown.await;
    }

    // Only a re-host in the same process retains TypedMessages. The Host
    // (and its record of actual requests) survives either kind of handover.
    let state = if matches!(when, Handover::LateReceipt) {
        state
    } else {
        state.store.close().await;
        let (mut next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
        next.workflow_prompt_deliverer = Arc::new(prompts.clone());
        Arc::new(next)
    };
    let hub = &state.phone_hub;
    // Run the next host's first pass explicitly, including any replay.
    hub.host(Weak::new()).await.unwrap();
    let opened = opened_at_home(&state).await;
    if later_refused {
        // The next turn is the first message's, though the second waits.
        let turn = opened.recorded_turn(recipient).await;
        assert!(
            matches!(&turn, dure_team::home::Turn::Claimed { origin: dure_team::home::Origin::Team(origin), .. }
                if origin.delivery == *first),
            "{turn:?}"
        );
    }
    if refused {
        assert_eq!(
            opened.delivery(first).await.unwrap().state,
            DeliveryState::Pending
        );
    } else if !outlasts_grace && !crash {
        assert_eq!(
            opened.delivery(first).await.unwrap().state,
            DeliveryState::Taken
        );
    }
    assert_eq!(
        opened.delivery(second).await.unwrap().state,
        if later_refused {
            DeliveryState::Held
        } else if together {
            DeliveryState::Taken
        } else {
            DeliveryState::Pending
        }
    );
    assert_eq!(
        prompts.requests().len(),
        if together { 2 } else { 1 },
        "the old route must finish exactly one decision"
    );
    pass(&state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    for id in [first, second] {
        assert_eq!(
            opened.delivery(id).await.unwrap().state,
            DeliveryState::Taken
        );
    }
    let requests = prompts.requests();
    let requests = if later_refused {
        assert_eq!(requests.len(), 3, "retry only the second message");
        assert_eq!(requests[1].handoff, requests[2].handoff);
        &requests[..2]
    } else if refused {
        assert_eq!(requests.len(), 3, "retry the definite refusal");
        assert_eq!(requests[0].handoff, requests[1].handoff);
        &requests[1..]
    } else {
        &requests[..]
    };
    assert_eq!(requests.len(), 2);
    assert_ne!(
        requests[0].delivery_idempotency_key,
        requests[1].delivery_idempotency_key
    );
    assert!(requests[0].handoff.contains("> first"));
    assert!(requests[1].handoff.contains("> second"));
    let read = query(&state, None, &latest(&dm)).await.unwrap();
    let messages = &read["answer"]["with"]["messages"];
    // Re-hosting in the same process retains the late acceptance. Only a
    // replacement loses that proof when the workspace closed before it arrived.
    let uncertain = crash || matches!(when, Handover::Replacement | Handover::NoConfirmation);
    assert_eq!(
        messages[0]["notDelivered"][0]["limit"] == "delivery.unconfirmed",
        uncertain,
        "{read}"
    );
    assert_eq!(messages[1]["body"], "second");
    assert!(messages[1].get("notDelivered").is_none(), "{read}");
    if !uncertain {
        assert!(messages[0].get("notDelivered").is_none(), "{read}");
    }
    if uncertain || matches!(when, Handover::LateReceipt) {
        command(&state, None, &post(&dm, "first", "resend"))
            .await
            .unwrap();
        pass(&state, &opened, &mut Route::default(), &Runtimes)
            .await
            .unwrap();
        let resent = prompts.requests();
        assert_eq!(resent.len(), 3);
        assert!(resent[2].handoff.contains("> first"));
        assert_ne!(
            resent[0].delivery_idempotency_key,
            resent[2].delivery_idempotency_key
        );
    }
    hub.shutdown().await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn handover_records_a_terminal_delivery_that_finishes_within_the_grace() {
    handover_while_typing(Handover::FirstDelivery).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn handover_records_both_messages_released_when_a_turn_ends() {
    handover_while_typing(Handover::TurnEnd).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_later_refusal_keeps_the_first_confirmed_release_across_replacement() {
    handover_while_typing(Handover::LaterRefusal).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_prompt_kept_by_the_host_for_start_is_accepted() {
    handover_while_typing(Handover::HeldForStart).await;
}

/// The same process hosts again, retaining its `TypedMessages`.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn handover_preserves_the_typing_claim_when_the_host_outlasts_the_grace() {
    handover_while_typing(Handover::LateReceipt).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_replacement_skips_the_late_prompt_and_types_the_waiting_message_once() {
    handover_while_typing(Handover::Replacement).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_crash_during_typing_leaves_only_the_in_flight_message_unconfirmed() {
    handover_while_typing(Handover::Crash).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_replacement_retries_a_prompt_the_host_refused_before_writing() {
    handover_while_typing(Handover::Refused).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_prompt_the_host_may_have_written_can_be_sent_again_by_the_person() {
    handover_while_typing(Handover::NoConfirmation).await;
}

/// A schedule's prompt takes a turn of its own: a terminal agent that works,
/// or waits on its person, is not given it. Its occurrence waits, and the
/// prompt is typed once the agent is at rest.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_schedules_prompt_is_typed_only_while_the_terminal_agent_is_at_rest() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = &child.plan.agent_id;
    let authority = state.store.agent_checkpoint_binding_authority(agent).await;
    let authority = authority.unwrap().unwrap();
    report(&state, &authority, "working", ("none", None));
    check_in(&state, agent).await;

    schedule_runtime::tick(&state, 120_000).await.unwrap();
    report(
        &state,
        &authority,
        "waiting",
        ("input_required", Some("ask-1")),
    );
    schedule_runtime::tick(&state, 120_001).await.unwrap();
    assert!(prompt_deliverer.requests().is_empty());
    let waiting = occurrence(&state).await;
    assert_eq!(
        waiting.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending
    );

    report(&state, &authority, "waiting", ("none", None));
    schedule_runtime::tick(&state, 120_002).await.unwrap();
    schedule_runtime::tick(&state, 120_003).await.unwrap();
    let requests = prompt_deliverer.requests();
    assert_eq!(requests.len(), 1, "typed once");
    assert_eq!(
        requests[0].handoff,
        "Scheduled: Check-in\n\nHow is it going?"
    );
    let sent = occurrence(&state).await;
    assert_eq!(sent.launch_state, dure_app::ScheduleLaunchStateV1::Started);
    assert_eq!(sent.agent_id.as_ref(), Some(agent));
    assert!(sent.operation_id.unwrap().starts_with("schedule-prompt-"));
}

/// A terminal agent that hibernated has no inbox to take a prompt, and no
/// queue whose input wakes it. Its schedule's prompt wakes it and starts it,
/// once for that sleep however often it is handed on, and waits for it to
/// run. The fixture's start breaks off after its launch, as one may: runtime
/// recovery finishes it, and the schedule asks for no second one. A backend
/// that is being replaced wakes nothing, and an agent another operation holds
/// is left to it until a later tick.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_schedules_prompt_wakes_an_agent_that_hibernated_in_its_terminal() {
    let (_root, mut state, launcher, asleep, _worktree) =
        hibernated_native("check-in-asleep", "codex").await;
    make_fixture_mutation_authority(&mut state);
    let agent = &asleep.intent.source.agent_id;
    check_in(&state, agent).await;
    let journal = async || {
        let journal = state
            .store
            .agent_runtime_transition(&asleep.intent.operation_id);
        journal.await.unwrap().unwrap()
    };

    let mut replacement = state.descriptor.clone();
    replacement.generation = random_generation().unwrap();
    write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(journal().await, asleep, "this backend is being replaced");
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();

    let held = state.agent_operations.acquire(agent).await;
    let tick = schedule_runtime::tick(&state, 120_001);
    let tick = tokio::time::timeout(std::time::Duration::from_secs(30), tick);
    tick.await
        .expect("a tick waits for no operation on the agent")
        .unwrap();
    assert_eq!(journal().await, asleep, "another operation holds the agent");
    drop(held);
    assert!(launcher.requests().is_empty(), "nothing wakes it yet");

    schedule_runtime::tick(&state, 120_002).await.unwrap();
    let woken = journal().await;
    assert!(
        matches!(
            woken.deferred_target,
            Some(dure_app::AgentRuntimeDeferredTargetV1::Requested { .. })
        ),
        "{woken:?}"
    );
    assert_eq!(launcher.requests().len(), 1, "the schedule starts it");
    let recovers = state.store.agent_runtime_incomplete_recovery_candidates();
    assert!(recovers.await.unwrap().contains(agent));

    schedule_runtime::tick(&state, 120_003).await.unwrap();
    assert_eq!(journal().await, woken, "one wake for the sleep");
    crate::agent_runtime_transition_apply::deferred::wake_for_kept_message(
        &state,
        agent,
        AgentStartCauseV1::Schedule,
    )
    .await
    .expect("an agent already waking is asked for no wake its journal would refuse");
    assert_eq!(launcher.requests().len(), 1, "and one start of its own");
    assert_eq!(
        occurrence(&state).await.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending,
        "the prompt waits for the agent to run"
    );
}

/// An agent whose program doesn't say before its first turn that it rests at
/// its prompt could be started for nothing: it sleeps on, and the prompt waits
/// for the person who wakes it.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_schedules_prompt_leaves_asleep_an_agent_it_could_not_prompt_at_once() {
    let (_root, mut state, _launcher, asleep, _worktree) =
        hibernated_native("check-in-cursor", "cursor").await;
    make_fixture_mutation_authority(&mut state);
    check_in(&state, &asleep.intent.source.agent_id).await;

    schedule_runtime::tick(&state, 120_000).await.unwrap();
    schedule_runtime::tick(&state, 120_001).await.unwrap();
    let journal = state
        .store
        .agent_runtime_transition(&asleep.intent.operation_id);
    assert_eq!(journal.await.unwrap().unwrap(), asleep);
    assert_eq!(
        occurrence(&state).await.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending
    );
}

/// An agent asleep in its terminal whose login is at its usage limit sleeps
/// on (#4000): started now, its turn would only stop at that limit. The
/// occurrence says when the limit resets, beside the code a client that
/// predates it reads as asleep, and the first tick after the reset wakes the
/// agent.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_schedules_prompt_wakes_a_sleeping_agent_only_once_its_logins_limit_resets() {
    let (_root, mut state, launcher, asleep, _worktree) =
        hibernated_native("check-in-at-limit", "codex").await;
    make_fixture_mutation_authority(&mut state);
    check_in(&state, &asleep.intent.source.agent_id).await;
    let journal = async || {
        let journal = state
            .store
            .agent_runtime_transition(&asleep.intent.operation_id);
        journal.await.unwrap().unwrap()
    };
    let sleeping = json!({"state": "unavailable", "errorCode": "schedule_runtime_sleeping"});
    let resets_at_ms = (now_ms().unwrap() / 1000 + 60 * 60) * 1000;
    record_full_window_for(&state, None, resets_at_ms);
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    schedule_runtime::tick(&state, 120_001).await.unwrap();
    assert_eq!(journal().await, asleep, "it sleeps on at its limit");
    assert!(launcher.requests().is_empty(), "nothing starts it");
    assert_eq!(
        occurrence(&state).await.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending
    );
    let mut at_its_limit = sleeping.clone();
    at_its_limit["limitResetsAtMs"] = json!(resets_at_ms);
    assert_eq!(waits_on(&state).await, at_its_limit);

    // The window reset since: the same reading keeps nothing waiting.
    record_full_window_for(&state, None, (now_ms().unwrap() / 1000 - 60) * 1000);
    assert_eq!(waits_on(&state).await, sleeping);
    schedule_runtime::tick(&state, 120_002).await.unwrap();
    assert_ne!(journal().await, asleep, "the prompt wakes it");
    assert_eq!(launcher.requests().len(), 1, "the schedule starts it");
}

/// Where account recovery would move the agent to another login at that
/// limit, its schedule's prompt wakes it all the same (#4000): recovery takes
/// it from the limit its turn stops at. Recovery that only continues after a
/// reset moves nothing, and none moves an agent a person kept on its account:
/// both sleep on until the reset.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_schedules_prompt_wakes_an_agent_at_its_limit_that_recovery_may_move() {
    let (_root, mut state, launcher, asleep, _worktree) =
        hibernated_native("check-in-recovers", "codex").await;
    make_fixture_mutation_authority(&mut state);
    let agent = &asleep.intent.source.agent_id;
    check_in(&state, agent).await;
    let journal = async || {
        let journal = state
            .store
            .agent_runtime_transition(&asleep.intent.operation_id);
        journal.await.unwrap().unwrap()
    };
    let codex = ProviderIdV1::new("codex").unwrap();
    let other_account = dure_app::ProviderRecoveryAccountV1 {
        profile: dure_app::ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: codex.clone(),
            reference_id: "account-b".into(),
            credential_generation: "account-b-generation".into(),
        },
        name: "account-b".into(),
    };
    // The provider's recovery, on for an hour: it switches accounts, or only
    // continues after a reset.
    let recovery = async |expected_revision: u64, switches: bool| {
        let policy = dure_app::ProviderRecoveryPolicyPutV1 {
            schema_version: 1,
            provider_id: codex.clone(),
            expected_revision,
            idempotency_key: format!("check-in-recovers-{expected_revision}"),
            enabled: switches,
            accounts: Vec::from_iter(switches.then(|| other_account.clone())),
            continue_after_reset: !switches,
            groups: Vec::new(),
            go_on_with: None,
            terminals_go_on_with: None,
        };
        let since = now_ms().unwrap() - 60 * 60 * 1000;
        let put = state.store.put_provider_recovery_policy(&policy, since);
        put.await.unwrap();
    };
    let resets_at_ms = (now_ms().unwrap() / 1000 + 60 * 60) * 1000;
    record_full_window_for(&state, None, resets_at_ms);
    let limit = json!(resets_at_ms);

    recovery(0, false).await;
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(journal().await, asleep, "no account is switched");
    assert_eq!(waits_on(&state).await["limitResetsAtMs"], limit);

    recovery(1, true).await;
    let kept = state
        .store
        .put_agent_recovery_pin(agent, true, now_ms().unwrap());
    kept.await.unwrap();
    schedule_runtime::tick(&state, 120_001).await.unwrap();
    assert_eq!(journal().await, asleep, "a person kept it on its account");
    assert_eq!(waits_on(&state).await["limitResetsAtMs"], limit);
    assert!(launcher.requests().is_empty(), "nothing starts it");

    let freed = state
        .store
        .put_agent_recovery_pin(agent, false, now_ms().unwrap());
    freed.await.unwrap();
    assert_eq!(waits_on(&state).await.get("limitResetsAtMs"), None);
    schedule_runtime::tick(&state, 120_002).await.unwrap();
    assert_ne!(journal().await, asleep, "recovery may move it: it wakes");
    assert_eq!(launcher.requests().len(), 1, "the schedule starts it");
}

/// A start that fails for a reason someone must fix is kept in the agent's
/// journal, and the occurrence reads there why its prompt waits (#4001). The
/// schedule asked for that one start: later ticks ask for no other, and
/// recovery retries none, until the agent is repaired. A start that failed on
/// the agent's own login reads as a sign-in.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_prompt_for_an_agent_that_could_not_be_started_says_so_and_starts_it_once() {
    let (_root, mut state, launcher, asleep, _worktree) =
        hibernated_native("check-in-refused", "codex").await;
    make_fixture_mutation_authority(&mut state);
    let agent = &asleep.intent.source.agent_id;
    check_in(&state, agent).await;
    *launcher.outcomes.lock().unwrap() = [LaunchOutcome::Reject("fixture_start_failed")].into();
    let journal = async || {
        let journal = state
            .store
            .agent_runtime_transition(&asleep.intent.operation_id);
        journal.await.unwrap().unwrap()
    };

    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let parked = journal().await;
    assert_eq!(
        parked.state,
        AgentRuntimeTransitionStateV1::RepairRequired,
        "{parked:?}"
    );
    // A second launch would find the fixture's launcher out of answers.
    for at_ms in 120_001..120_004 {
        schedule_runtime::tick(&state, at_ms).await.unwrap();
    }
    assert_eq!(journal().await, parked, "no tick starts it again");
    assert_eq!(launcher.requests().len(), 1, "one start for the sleep");
    let recovers = state.store.agent_runtime_incomplete_recovery_candidates();
    assert!(
        !recovers.await.unwrap().contains(agent),
        "recovery retries no start that waits for repair"
    );
    assert_eq!(
        occurrence(&state).await.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending
    );
    let could_not_start = json!({
        "state": "unavailable",
        "errorCode": "schedule_runtime_repair_required",
    });
    assert_eq!(waits_on(&state).await, could_not_start);

    let mut on_its_login = parked;
    on_its_login.target_failure = Some(
        AgentRuntimeTargetFailureV1::new(
            AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
            "provider_credential_profile_unavailable",
        )
        .unwrap(),
    );
    let mut signed_out = could_not_start;
    signed_out["signedOut"] = json!(true);
    assert_eq!(
        schedule_runtime::observation::waits_for_repair(&on_its_login),
        signed_out
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_scheduled_prompt_says_why_first_setup_keeps_its_agent_asleep() {
    let (_root, mut state, launcher, asleep, _) =
        hibernated_native("check-in-setup", "antigravity").await;
    make_fixture_mutation_authority(&mut state);
    check_in(&state, &asleep.intent.source.agent_id).await;
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(
        occurrence(&state).await.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending
    );
    assert!(launcher.requests().is_empty());
    assert_eq!(
        waits_on(&state).await,
        json!({"state":"unavailable","errorCode":"antigravity_first_setup_open"})
    );
}

pub(super) async fn failed_checks(
    state: &ServiceState,
    agent: &AgentIdV1,
    run: &str,
) -> [dure_app::PullRequestEventV1; 2] {
    use dure_app::{
        PullRequestCheckStateV1, PullRequestChecksV1, PullRequestEventKindV1,
        PullRequestEventSubjectV1, PullRequestEventV1, PullRequestRefV1,
    };
    let pr = PullRequestRefV1 {
        repository: "example/app".into(),
        number: 12,
        url: "https://github.com/example/app/pull/12".into(),
        head_branch: "agent/untrusted".into(),
    };
    let subject = PullRequestEventSubjectV1 {
        agent_id: agent.clone(),
        run: OperationIdV1::new(run).unwrap(),
    };
    let events = [
        PullRequestEventV1::observed(
            PullRequestEventKindV1::Opened,
            pr.clone(),
            subject.clone(),
            1,
            1,
        ),
        PullRequestEventV1::observed_checks(
            pr.clone(),
            subject,
            PullRequestChecksV1 {
                state: PullRequestCheckStateV1::Failed,
                head_commit: "a".repeat(40),
            },
            2,
        ),
    ];
    state
        .store
        .record_pull_request_events(&events)
        .await
        .unwrap();
    state.pull_requests.observations().failures.observe(
        "/work",
        &[pr.head_branch],
        &events,
        &[],
        0,
    );
    events
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_terminal_retries_a_known_refusal_and_never_retypes_an_uncertain_message() {
    let outcomes = vec![
        DeliveryOutcome::Fail("hmux_input_draft_pending", false),
        DeliveryOutcome::Succeed,
    ];
    let (_root, _repo, state, agent, prompts, release) = terminal(outcomes, 1).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let url = "https://github.com/example/app/pull/12";
    let head = "a".repeat(40);
    let failures = &state.pull_requests.observations().failures;
    let attempt = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            state
                .pull_requests
                .observations()
                .failures
                .pass(&state)
                .await
                .unwrap();
        }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while prompts.requests().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let status = async || {
        state
            .store
            .check_delivery(url, &head)
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(status().await, "uncertain");
    assert!(failures.pending(&state.store).await.unwrap().is_empty());
    release.notify_one();
    attempt.await.unwrap();
    assert_eq!(status().await, "retry");
    failures.pass(&state).await.unwrap();
    failures.pass(&state).await.unwrap();
    assert_eq!(status().await, "told");
    let requests = prompts.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].delivery_idempotency_key,
        requests[1].delivery_idempotency_key
    );
    assert!(!requests[1].handoff.contains("untrusted"));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_durable_inbox_recognizes_the_same_message_before_the_sender_records_it() {
    let (_root, mut state, _, prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let (context, _) = prepare_exact_session_run(&state).await;
    let agent = child_result_delivery_tests::manage_coordinator(&state).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let failures = &state.pull_requests.observations().failures;
    let message = failures.pending(&state.store).await.unwrap()[0].message();
    let id = message.ids.interaction_id.clone();
    let recipient = ChildParent::Agent {
        agent_id: agent,
        session: None,
    };
    let inbox = AgentInbox::waking(&state, &recipient)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(inbox, AgentInbox::Session(_)));
    inbox.deliver(&state, message).await.unwrap();
    failures.pass(&state).await.unwrap();
    assert!(failures.pending(&state.store).await.unwrap().is_empty());
    assert_eq!(
        child_result_delivery_tests::parent_message(&state, &context, &id).await["common"]["title"],
        "Pull request checks failed"
    );
    assert_eq!(prompts.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_busy_terminal_never_reserves_a_typing_attempt() {
    let (_root, _repo, state, agent, prompts, _) = terminal(vec![], 0).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    report(&state, &authority, "working", ("none", None));
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TABLE typing_attempts (url TEXT)")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER no_typing BEFORE UPDATE ON pull_request_deliveries
        WHEN NEW.state='uncertain' BEGIN INSERT INTO typing_attempts VALUES (NEW.url); END",
    )
    .execute(&db)
    .await
    .unwrap();
    let failures = &state.pull_requests.observations().failures;
    failures.pass(&state).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM typing_attempts")
            .fetch_one(&db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        state
            .store
            .check_delivery("https://github.com/example/app/pull/12", &"a".repeat(40))
            .await
            .unwrap()
            .as_deref(),
        Some("waiting")
    );
    assert!(prompts.requests().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_sleeping_at_a_limit_waits_for_the_agent() {
    let (_root, mut state, launcher, asleep, _worktree) =
        hibernated_native("checks-at-limit", "codex").await;
    make_fixture_mutation_authority(&mut state);
    let agent = &asleep.intent.source.agent_id;
    state.store.follow_checks(agent, true).await.unwrap();
    failed_checks(&state, agent, "run").await;
    record_full_window_for(&state, None, now_ms().unwrap() + 3_600_000);
    state
        .pull_requests
        .observations()
        .failures
        .pass(&state)
        .await
        .unwrap();
    assert!(launcher.requests().is_empty());
    assert_eq!(
        state
            .store
            .check_delivery("https://github.com/example/app/pull/12", &"a".repeat(40))
            .await
            .unwrap()
            .as_deref(),
        Some("waiting_agent")
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_a_held_first_prompt_is_uncertain_until_written() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    let (_root, _repo, state, agent, _, _) = terminal(
        vec![DeliveryOutcome::Fail(
            "workflow_prompt_held_for_start",
            true,
        )],
        0,
    )
    .await;
    super::first_prompt_tests::host_says(&state, &agent, json!({"state":"held"})).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let failures = &state.pull_requests.observations().failures;
    let status = async || {
        state
            .store
            .check_delivery("https://github.com/example/app/pull/12", &"a".repeat(40))
            .await
            .unwrap()
            .unwrap()
    };
    failures.pass(&state).await.unwrap();
    assert_eq!(status().await, "uncertain");
    assert_eq!(settle_all(&state, FirstPrompt::Written).await, 1);
    assert_eq!(status().await, "told");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_chat_cannot_follow_a_project_root_run() {
    let (_root, _repo, state, agent, _, _) = terminal(vec![], 0).await;
    let mut wire =
        orchestration_backend_request(&state, "agent_runtime.follow_checks.set", "", Value::Null);
    wire.operation = "agent_runtime.follow_checks.set".into();
    wire.expected.required_capabilities = vec!["agent_runtime.follow_checks.v1".into()];
    wire.body = json!({"schemaVersion":1,"agentId":agent,"followChecks":true});
    let error = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(error.code, "agent_follow_checks_no_branch");
    assert_eq!(error.message, "This agent has no branch to follow.");
    assert!(!state.store.follows_checks(&agent).await.unwrap());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_busy_terminal_host_lookup_backs_off_until_runtime_change() {
    let (_root, _repo, state, agent, prompts, _) =
        terminal(vec![DeliveryOutcome::Succeed], 0).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "exited", "waiting", ("none", None), "1");
    let failures = &state.pull_requests.observations().failures;
    failures.pass(&state).await.unwrap();
    report(&state, &authority, "waiting", ("none", None));
    failures.pass(&state).await.unwrap();
    assert!(
        prompts.requests().is_empty(),
        "too early to ask the Host again"
    );
    crate::agent_runtime_changes::announce(&state, &agent).await;
    failures.pass(&state).await.unwrap();
    assert_eq!(prompts.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_same_answers_and_refusals_keep_the_growing_pause() {
    let (_root, _repo, state, agent, _, _) = terminal(vec![], 0).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    let events = failed_checks(&state, &agent, "run").await;
    let branches = [events[0].pull_request.head_branch.clone()];
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "exited", "waiting", ("none", None), "1");
    let failures = &state.pull_requests.observations().failures;
    for seconds in [15, 30, 60, 120, 240, 480, 960, 1800, 1800] {
        failures.pass(&state).await.unwrap();
        assert_eq!(failures.expire_pause(&agent), seconds);
        failures.observe("/work", &branches, &events, &[], 0);
        if seconds > 15 {
            failures.refused("/work", &branches, false);
            failures.observe("/work", &branches, &events, &[], 0);
        }
    }
    let mut changed = events;
    changed[1].checks.as_mut().unwrap().head_commit = "b".repeat(40);
    failures.observe("/work", &branches, &changed, &[], 0);
    failures.pass(&state).await.unwrap();
    assert_eq!(failures.expire_pause(&agent), 15);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_failed_start_requires_repair_and_backs_off() {
    let (_root, mut state, launcher, asleep, _worktree) =
        hibernated_native("check-repair", "codex").await;
    make_fixture_mutation_authority(&mut state);
    let agent = &asleep.intent.source.agent_id;
    state.store.follow_checks(agent, true).await.unwrap();
    failed_checks(&state, agent, "run").await;
    *launcher.outcomes.lock().unwrap() = [LaunchOutcome::Reject("fixture_start_failed")].into();
    let failures = &state.pull_requests.observations().failures;
    for _ in 0..2 {
        failures.pass(&state).await.unwrap();
    }
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(
        state
            .store
            .check_delivery("https://github.com/example/app/pull/12", &"a".repeat(40))
            .await
            .unwrap()
            .as_deref(),
        Some("unavailable")
    );
    assert_eq!(failures.expire_pause(agent), 15);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_review_is_told_once_even_after_an_edit_and_restart() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (_root, _repo, state, agent, prompts, _) =
        terminal(vec![DeliveryOutcome::Succeed], 0).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let mut feedback = review(1, "COMMENTED");
    observe_reviews(&state, json!([feedback]), "OPEN").await;
    let failures = &state.pull_requests.observations().failures;
    failures.pass(&state).await.unwrap();
    failures.pass(&state).await.unwrap();
    assert_eq!(prompts.requests().len(), 1);
    assert!(
        prompts.requests()[0]
            .handoff
            .contains("#pullrequestreview-1")
    );
    state.store.close().await;
    let (mut next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    make_fixture_mutation_authority(&mut next);
    feedback["body"] = json!("edited");
    feedback["comments"]["totalCount"] = json!(2);
    observe_reviews(&next, json!([feedback, review(2, "COMMENTED")]), "OPEN").await;
    let due = next
        .pull_requests
        .observations()
        .failures
        .pending(&next.store)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].message().markdown.contains("#pullrequestreview-2"));
    assert!(!due[0].message().markdown.contains("#pullrequestreview-1"));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_reviews_in_an_uncertain_terminal_batch_are_never_typed_again() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (_root, _repo, state, agent, prompts, _) =
        terminal(vec![DeliveryOutcome::Fail("hmux_timeout", true)], 0).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    failed_checks(&state, &agent, "run").await;
    let feedback: Vec<_> = (1..=7).map(|n| review(n, "COMMENTED")).collect();
    observe_reviews(&state, json!(feedback), "OPEN").await;
    let failures = &state.pull_requests.observations().failures;
    failures.pass(&state).await.unwrap();
    assert_eq!(prompts.requests().len(), 1);
    observe_reviews(&state, json!([feedback[6], feedback[5]]), "OPEN").await;
    failures.pass(&state).await.unwrap();
    assert_eq!(prompts.requests().len(), 1);
    assert!(failures.pending(&state.store).await.unwrap().is_empty());
}

async fn restart_after_lost_review_receipt() -> (TempDir, ServiceState, String, String) {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (root, mut state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    prepare_exact_session_run(&state).await;
    let agent = child_result_delivery_tests::manage_coordinator(&state).await;
    state.store.follow_checks(&agent, true).await.unwrap();
    let url = failed_checks(&state, &agent, "run").await[0]
        .pull_request
        .url
        .clone();
    let first = review(1, "COMMENTED");
    observe_reviews(&state, json!([first]), "OPEN").await;
    let failures = &state.pull_requests.observations().failures;
    let due = failures.pending(&state.store).await.unwrap();
    let id = due[0].message().ids.interaction_id;
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER lose_receipt BEFORE UPDATE ON pull_request_deliveries WHEN NEW.state='told' BEGIN SELECT RAISE(ABORT,'lost receipt'); END").execute(&db).await.unwrap();
    failures.pass(&state).await.unwrap();
    assert_eq!(
        state
            .store
            .check_delivery(&url, "reviews:1")
            .await
            .unwrap()
            .as_deref(),
        Some("waiting")
    );
    assert_eq!(
        state
            .store
            .orchestration_message_progress(&id)
            .await
            .unwrap()
            .len(),
        1
    );
    sqlx::query("DROP TRIGGER lose_receipt")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    state.store.close().await;
    let (mut next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    make_fixture_mutation_authority(&mut next);
    (root, next, url, id)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_session_inbox_recovers_a_dismissed_review_without_new_feedback() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (_root, next, url, id) = restart_after_lost_review_receipt().await;
    observe_reviews(&next, json!([review(1, "DISMISSED")]), "OPEN").await;
    let failures = &next.pull_requests.observations().failures;
    failures.pass(&next).await.unwrap();
    assert!(failures.pending(&next.store).await.unwrap().is_empty());
    assert_eq!(
        next.store
            .check_delivery(&url, "reviews:1")
            .await
            .unwrap()
            .as_deref(),
        Some("told")
    );
    assert_eq!(
        next.store
            .orchestration_message_progress(&id)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pull_request_session_inbox_survives_a_crash_before_regrouping_with_a_new_review() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (_root, next, url, id) = restart_after_lost_review_receipt().await;
    let first = review(1, "COMMENTED");
    observe_reviews(&next, json!([first, review(2, "COMMENTED")]), "OPEN").await;
    let failures = &next.pull_requests.observations().failures;
    let due = failures.pending(&next.store).await.unwrap();
    assert_eq!(due.len(), 1);
    let message = due[0].message();
    assert!(!message.markdown.contains("#pullrequestreview-1"));
    assert!(message.markdown.contains("#pullrequestreview-2"));
    failures.pass(&next).await.unwrap();
    assert!(failures.pending(&next.store).await.unwrap().is_empty());
    for (key, id) in [("reviews:1", id), ("reviews:2", message.ids.interaction_id)] {
        assert_eq!(
            next.store
                .check_delivery(&url, key)
                .await
                .unwrap()
                .as_deref(),
            Some("told")
        );
        assert_eq!(
            next.store
                .orchestration_message_progress(&id)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}
