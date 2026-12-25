//! A Message to an agent whose terminal Session no Dispatch binds, so it has
//! no inbox (#1925), and a schedule's prompt for a terminal agent (#3508).

use super::child_result_delivery_tests::{report_child, spawn_linked_child};
use super::runtime_transition_deferred_tests::hibernated_native;
use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;

/// What the fixture Host reports of the agent's Session, with the provider's
/// conversation, which the Host knows once the provider reported it.
fn report(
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
    let knows = schedule_runtime::ScheduleForm::of(&["schedule.agent_target_v1".to_owned()]);
    schedule_runtime::invoke(state, knows, "schedule.put", &body)
        .await
        .unwrap();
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

/// A schedule's prompt takes a turn of its own: a terminal agent that works,
/// or waits on its person, is not given it. Its occurrence waits, and the
/// prompt is typed once the agent is at rest.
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
    crate::agent_runtime_transition_apply::deferred::wake_for_scheduled_prompt(&state, agent)
        .await
        .expect("an agent already waking is asked for no wake its journal would refuse");
    assert_eq!(launcher.requests().len(), 1, "and one start of its own");
    assert_eq!(
        occurrence(&state).await.launch_state,
        dure_app::ScheduleLaunchStateV1::Pending,
        "the prompt waits for the agent to run"
    );
}

/// A provider that takes no typed prompt before its first turn would be
/// started for nothing: its agent sleeps on, and the prompt waits for the
/// person who wakes it.
#[tokio::test]
async fn a_schedules_prompt_leaves_asleep_an_agent_it_could_not_prompt_at_once() {
    let (_root, mut state, _launcher, asleep, _worktree) =
        hibernated_native("check-in-antigravity", "antigravity").await;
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
