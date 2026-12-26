//! An attach to a running provider that takes longer to answer than a
//! request usually may leaves the provider running and gets its answer on
//! the same connection (#2512). A deadline that passed doesn't say the
//! provider is gone: it may be in the middle of a turn, and that connection
//! has already taken the words of it that the driver kept.

use super::left_login_tests::{FailedLogin, Fixture, HANDSHAKE, fixture, provider_fixture};
use super::*;
use crate::managed_structured_runtime::conformance_support::{
    bridge, page, turn_intent, wait_completed,
};
use crate::timeline_bridge_test_support::advance_seconds;
use dure_app::AgentTurnEffectStateV1;

/// Longer than a request usually waits for its answer.
const PAST_A_REQUEST: Duration = Duration::from_secs(31);

/// A Codex Chat on a working login, its provider running a turn since an
/// earlier backend.
async fn busy_chat() -> Fixture {
    fixture(None::<FailedLogin>, "inProgress").await
}

/// Attaches while Codex holds its answer to `method` for `time`, and then
/// gives it when it `answers`. The clock moves only once Codex was asked, so
/// nothing else of the attach runs against it, and pre-request setup time
/// under load does not consume the post-advance completion budget.
async fn attach_held(
    fixture: &Fixture,
    method: &'static str,
    time: Duration,
    answers: bool,
) -> Result<AgentInteractionBindingV1, Error> {
    const PHASE_TIMEOUT: Duration = Duration::from_secs(60);

    fixture.held.send_replace(Some(method));
    let attach = fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding);
    tokio::pin!(attach);

    let early = timeout(PHASE_TIMEOUT, async {
        tokio::select! {
            result = &mut attach => Some(result),
            () = fixture.wait_asked(method) => None,
        }
    })
    .await
    .expect("the attach asks Codex");
    if let Some(result) = early {
        panic!(
            "attach ended before asking {method}: {result:?}; hmux: {}; asked: {:?}",
            fixture.hmux_calls(),
            fixture.asked_methods(),
        );
    }

    tokio::time::pause();
    let during_advance = tokio::select! {
        result = &mut attach => Some(result),
        () = tokio::time::advance(time) => None,
    };
    tokio::time::resume();
    if answers {
        fixture.held.send_replace(None);
    }

    match during_advance {
        Some(result) => result,
        None => timeout(PHASE_TIMEOUT, attach)
            .await
            .expect("the attach ends"),
    }
}

/// Whether the Chat's runtime is attached and its connection open.
async fn connected(fixture: &Fixture) -> bool {
    let slot = fixture.manager.slot(&fixture.binding).await;
    let active = slot.lock().await;
    active
        .as_ref()
        .is_some_and(|runtime| runtime.bridge.is_connected())
}

/// Codex answers `method` late: the Chat goes on with the same runtime.
async fn assert_a_late_answer_is_taken(method: &'static str) {
    let fixture = busy_chat().await;

    let attached = attach_held(&fixture, method, PAST_A_REQUEST, true).await;

    assert!(!fixture.stopped(), "{attached:?}; {}", fixture.hmux_calls());
    let attached = attached.unwrap();
    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(connected(&fixture).await);
    assert_eq!(
        fixture.asked("initialize"),
        1,
        "one connection, which has the words the driver kept"
    );
}

#[tokio::test]
async fn a_running_provider_that_resumes_late_is_attached_and_runs_on() {
    assert_a_late_answer_is_taken("thread/resume").await;
}

#[tokio::test]
async fn a_running_provider_that_takes_the_connection_late_is_attached_and_runs_on() {
    assert_a_late_answer_is_taken(HANDSHAKE).await;
}

#[tokio::test]
async fn a_running_provider_that_lists_its_turns_late_is_attached_and_runs_on() {
    assert_a_late_answer_is_taken("thread/turns/list").await;
}

/// The models Codex offers are extra: an attach that never gets them keeps
/// its connection, and with it the provider.
#[tokio::test]
async fn a_provider_that_leaves_its_models_unanswered_stays_connected() {
    let fixture = busy_chat().await;

    let attached = attach_held(&fixture, "model/list", PAST_A_REQUEST, false)
        .await
        .unwrap();

    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(connected(&fixture).await, "{}", fixture.hmux_calls());
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// A provider that never answers `method` doesn't keep its Chat from going on:
/// it is stopped and its runtime replaced.
async fn assert_no_answer_replaces(method: &'static str) {
    let fixture = busy_chat().await;

    let _ = attach_held(&fixture, method, Duration::from_secs(91), false).await;

    assert!(fixture.stopped(), "{}", fixture.hmux_calls());
    let replaced = fixture
        .manager
        .conversation_service
        .binding(&fixture.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(!replaced.same_runtime_authority(&fixture.binding));
}

#[tokio::test]
async fn a_running_provider_that_never_answers_is_replaced() {
    assert_no_answer_replaces("thread/resume").await;
}

#[tokio::test]
async fn a_running_provider_that_never_takes_the_connection_is_replaced() {
    assert_no_answer_replaces(HANDSHAKE).await;
}

#[tokio::test]
async fn a_running_provider_that_never_lists_its_turns_is_replaced() {
    assert_no_answer_replaces("thread/turns/list").await;
}

async fn attached(fixture: &Fixture) -> AgentInteractionBindingV1 {
    let binding = fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding)
        .await
        .unwrap();
    assert!(connected(fixture).await);
    advance_seconds(120).await;
    binding
}

async fn late_prompt(fixture: &Fixture, read_clock: Option<&tokio::sync::Barrier>) {
    let binding = attached(fixture).await;
    let manager = &fixture.manager;
    let service = &manager.conversation_service;
    let original = bridge(manager, &binding).await;
    let commands = manager.runtime_registry.resolve(&binding).unwrap();
    let intent = turn_intent(&binding, "dure", "Prompt");
    let start = service.start_turn(commands.as_ref(), &intent, None);
    tokio::pin!(start);
    if binding.provider_id.as_str() == CODEX_PROVIDER_ID {
        fixture.held.send_replace(Some("turn/start"));
        tokio::select! {
            result = &mut start => panic!("start ended early: {result:?}"),
            () = fixture.wait_asked("turn/start") => advance_seconds(31).await,
        }
    }
    let receipt = start.await;
    assert!(original.is_connected(), "lost connection: {receipt:?}");
    assert_eq!(receipt.unwrap().state, AgentTurnEffectStateV1::Uncertain);
    assert_eq!(
        service
            .start_turn(commands.as_ref(), &intent, None)
            .await
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Uncertain
    );
    // Only release the provider's reply and the lookup after replaying
    // the uncertain effect. The lookup can confirm it immediately.
    if let Some(clock) = read_clock {
        timeout(Duration::from_secs(5), clock.wait()).await.unwrap();
    } else {
        fixture.held.send_replace(None);
    }
    wait_completed(service, &binding, &intent.turn_id).await;
    timeout(Duration::from_secs(5), async {
        let mut updates = service.subscribe();
        loop {
            let effect = service
                .start_turn(commands.as_ref(), &intent, None)
                .await
                .unwrap();
            if effect.state == AgentTurnEffectStateV1::Accepted {
                break;
            }
            assert_eq!(effect.state, AgentTurnEffectStateV1::Uncertain);
            updates.recv().await.unwrap();
        }
    })
    .await
    .expect("the provider confirmed the prompt");
    let page = page(service, &binding).await;
    assert!(page.active_turn.is_none());
    assert!(!page.rows.iter().any(|row| matches!(
        row.item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            ..
        }
    )));
    assert!(Arc::ptr_eq(&original, &bridge(manager, &binding).await));
    assert!(original.is_connected());
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

#[tokio::test]
async fn codex_late_prompt_keeps_the_attached_turn() {
    let fixture = fixture(None, "completed").await;
    late_prompt(&fixture, None).await;
    assert_eq!(fixture.asked("turn/start"), 1);
    assert_eq!(fixture.asked("initialize"), 1);
}

#[tokio::test]
async fn pi_late_prompt_and_event_read_keep_the_attached_turn() {
    use crate::pi_timeline_bridge::tests::{SESSION, slow_pi};
    let fixture = provider_fixture(ManagedProviderKind::Pi, SESSION, None, "idle").await;
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let pi = slow_pi(&files.endpoint, &fixture.base().join("workspace-0"));
    late_prompt(&fixture, Some(&pi.read_clock)).await;
}

#[tokio::test]
async fn opencode_late_prompt_and_event_read_keep_the_attached_turn() {
    use crate::opencode_timeline_bridge::tests::{SESSION, slow_opencode};
    let fixture = provider_fixture(ManagedProviderKind::OpenCode, SESSION, None, "idle").await;
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let server = slow_opencode(&files.endpoint, &fixture.base().join("workspace-0")).await;
    late_prompt(&fixture, Some(&server.read_clock)).await;
}

#[tokio::test]
async fn stop_restart_and_shutdown_do_not_wait_for_a_prompt_reply() {
    for action in ["stop", "restart", "shutdown"] {
        let fixture = fixture(None, "completed").await;
        let binding = attached(&fixture).await;
        let manager = &fixture.manager;
        let commands = manager.runtime_registry.resolve(&binding).unwrap();
        let intent = turn_intent(&binding, "waiting", "Prompt");
        fixture.held.send_replace(Some("turn/start"));
        let start = commands.start_turn(&binding, &intent);
        tokio::pin!(start);
        tokio::select! {
            result = &mut start => panic!("start ended early: {result:?}"),
            () = fixture.wait_asked("turn/start") => {}
        }
        timeout(Duration::from_secs(5), async {
            match action {
                "stop" => {
                    manager.stop_current(&binding).await.unwrap();
                }
                "restart" => {
                    manager
                        .stop_binding_preserving_files(&binding, false, None)
                        .await
                        .unwrap();
                    let next = manager.rotate_failed_binding(&binding).await.unwrap();
                    assert_ne!(next.runtime, binding.runtime);
                    assert!(!connected(&fixture).await);
                    let _host = fixture.serve_successor(&next);
                    let attached = manager
                        .attach_existing_runtime(&fixture.selection, &next)
                        .await
                        .unwrap();
                    assert!(manager.runtime_registry.resolve(&attached).is_ok());
                    assert_eq!(fixture.asked("initialize"), 2);
                }
                _ => {
                    manager.begin_ending();
                    manager
                        .detach_for_shutdown(tokio::time::Instant::now() + Duration::from_secs(1))
                        .await;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(fixture.stopped(), action != "shutdown");
        assert_eq!(connected(&fixture).await, action == "restart");
    }
}

#[tokio::test]
async fn a_late_steer_does_not_prevent_stop_or_replay_the_input() {
    let fixture = busy_chat().await;
    let binding = attached(&fixture).await;
    let service = &fixture.manager.conversation_service;
    let commands = fixture.manager.runtime_registry.resolve(&binding).unwrap();
    let active = page(service, &binding).await.active_turn.unwrap();
    let mut steer = turn_intent(&binding, "steer", "Steer");
    steer.turn_id = active.turn_id.clone();
    let stop = dure_app::AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: active.turn_id,
        client_message_id: active.client_message_id,
        interrupt_request_id: "stop".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    fixture.held.send_replace(Some("turn/interrupt"));
    let (steered, stopped, ()) = tokio::join!(
        service.steer_turn(commands.as_ref(), &steer, None),
        async {
            fixture.wait_asked("turn/steer").await;
            service.interrupt_turn(commands.as_ref(), &stop).await
        },
        async {
            fixture.wait_asked("turn/interrupt").await;
            advance_seconds(31).await;
        }
    );
    assert_eq!(steered.unwrap().state, AgentTurnEffectStateV1::Uncertain);
    assert!(
        stopped.is_err(),
        "an unanswered Stop cannot confirm interruption"
    );
    assert_eq!(
        service
            .steer_turn(commands.as_ref(), &steer, None)
            .await
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Uncertain
    );
    assert_eq!(fixture.asked("turn/steer"), 1);
    assert_stopped(&fixture).await;
}

async fn assert_stopped(fixture: &Fixture) {
    timeout(Duration::from_secs(5), async {
        while !fixture.stopped() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the manager stops the provider");
    assert!(!connected(fixture).await);
}

#[tokio::test]
async fn codex_stop_during_an_unanswered_start_lookup_ends_the_provider() {
    let fixture = fixture(None, "completed").await;
    stop_during_lookup(&fixture).await;
}

#[tokio::test]
async fn pi_stop_during_an_unanswered_start_lookup_ends_the_provider() {
    use crate::pi_timeline_bridge::tests::{SESSION, slow_pi};
    let fixture = provider_fixture(ManagedProviderKind::Pi, SESSION, None, "idle").await;
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let pi = slow_pi(&files.endpoint, &fixture.base().join("workspace-0"));
    pi.hold_lookup();
    stop_during_lookup(&fixture).await;
}

#[tokio::test]
async fn opencode_stop_during_an_unanswered_start_lookup_ends_the_provider() {
    use crate::opencode_timeline_bridge::tests::{SESSION, slow_opencode};
    let fixture = provider_fixture(ManagedProviderKind::OpenCode, SESSION, None, "idle").await;
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let server = slow_opencode(&files.endpoint, &fixture.base().join("workspace-0")).await;
    server.hold_lookup();
    stop_during_lookup(&fixture).await;
}

async fn stop_during_lookup(fixture: &Fixture) {
    let binding = attached(fixture).await;
    let service = &fixture.manager.conversation_service;
    let commands = fixture.manager.runtime_registry.resolve(&binding).unwrap();
    let intent = turn_intent(&binding, "waiting", "Prompt");
    let start = service.start_turn(commands.as_ref(), &intent, None);
    tokio::pin!(start);
    if binding.provider_id.as_str() == CODEX_PROVIDER_ID {
        fixture.held.send_replace(Some("turn/start"));
        tokio::select! {
            result = &mut start => panic!("start ended early: {result:?}"),
            () = fixture.wait_asked("turn/start") => advance_seconds(31).await,
        }
    }
    assert_eq!(
        start.await.unwrap().state,
        AgentTurnEffectStateV1::Uncertain
    );
    assert!(connected(fixture).await);
    let stop = dure_app::AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: intent.turn_id.clone(),
        client_message_id: intent.client_message_id.clone(),
        interrupt_request_id: "stop".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    assert!(
        service
            .interrupt_turn(commands.as_ref(), &stop)
            .await
            .is_err()
    );
    assert_stopped(fixture).await;
}

async fn refused_late(fixture: &Fixture) {
    let binding = attached(fixture).await;
    let service = &fixture.manager.conversation_service;
    let commands = fixture.manager.runtime_registry.resolve(&binding).unwrap();
    let intent = turn_intent(&binding, "dure", "Prompt");
    let start = service.start_turn(commands.as_ref(), &intent, None);
    tokio::pin!(start);
    if binding.provider_id.as_str() == CODEX_PROVIDER_ID {
        fixture.refused.send_replace(Some("turn/start"));
        fixture.held.send_replace(Some("turn/start"));
        tokio::select! {
            result = &mut start => panic!("start ended early: {result:?}"),
            () = fixture.wait_asked("turn/start") => advance_seconds(31).await,
        }
    }
    assert_eq!(
        start.await.unwrap().state,
        AgentTurnEffectStateV1::Uncertain
    );
    fixture.held.send_replace(None);
    let page = crate::timeline_bridge_test_support::wait_for_turn_end(service, &binding).await;
    assert!(
        page.rows
            .iter()
            .any(|row| row.item.turn_id.as_ref() == Some(&intent.turn_id)
                && matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnFailed,
                        ..
                    }
                ))
    );
    let receipt = service
        .start_turn(commands.as_ref(), &intent, None)
        .await
        .unwrap();
    assert_eq!(receipt.state, AgentTurnEffectStateV1::Failed);
    assert!(!dure_app::agent_input_is_unconfirmed(
        receipt.provider_receipt.as_ref()
    ));
    fixture.refused.send_replace(None);
    let next = turn_intent(&binding, "next", "Next");
    let next = service
        .start_turn(commands.as_ref(), &next, None)
        .await
        .unwrap();
    assert_eq!(next.state, AgentTurnEffectStateV1::Accepted);
    assert!(connected(fixture).await);
    assert!(!fixture.stopped());
}

#[tokio::test]
async fn codex_a_late_refusal_releases_the_turn_without_an_event() {
    let fixture = fixture(None, "completed").await;
    refused_late(&fixture).await;
    assert_eq!(fixture.asked("turn/start"), 2);
}

#[tokio::test]
async fn pi_a_late_refusal_releases_the_turn_without_an_event() {
    use crate::pi_timeline_bridge::tests::{SESSION, slow_pi};
    let fixture = provider_fixture(ManagedProviderKind::Pi, SESSION, None, "idle").await;
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let pi = slow_pi(&files.endpoint, &fixture.base().join("workspace-0"));
    pi.refuse_late();
    refused_late(&fixture).await;
}

#[tokio::test]
async fn opencode_a_missing_message_releases_the_turn_without_an_event() {
    use crate::opencode_timeline_bridge::tests::{SESSION, slow_opencode};
    let fixture = provider_fixture(ManagedProviderKind::OpenCode, SESSION, None, "idle").await;
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let server = slow_opencode(&files.endpoint, &fixture.base().join("workspace-0")).await;
    server.refuse_late();
    refused_late(&fixture).await;
}
