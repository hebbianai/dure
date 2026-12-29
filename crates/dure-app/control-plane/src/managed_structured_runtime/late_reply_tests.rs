//! An attached Chat whose first prompt gets no event, even after its reply.
use super::left_login_tests::{Fixture, chat_fixture};
use super::*;
use crate::agent_conversation_api::{
    AgentConversationApi, DELIVER_INPUT_OPERATION, INTERRUPT_TURN_OPERATION,
};
use dure_app::{AgentInterruptTurnRequestV1, AgentTurnEffectStateV1 as State};
use serde_json::json;

async fn pass(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
    tokio::task::yield_now().await;
}

struct Chat {
    f: Fixture,
    api: Arc<AgentConversationApi<SqliteDomainStore>>,
    start: &'static str,
    interrupt: &'static str,
    intent: AgentStartTurnIntentV1,
}

impl Chat {
    async fn attached(kind: ManagedProviderKind) -> Self {
        let f = chat_fixture(kind, None, None).await;
        let binding = f
            .manager
            .attach_existing_runtime(&f.selection, &f.binding)
            .await
            .unwrap();
        assert!(binding.provider_conversation_ref.is_none());
        let api = Arc::new(AgentConversationApi::new(
            f.manager.conversation_service.clone(),
            f.manager.runtime_registry.clone(),
        ));
        let (start, interrupt) = if kind == ManagedProviderKind::Codex {
            ("turn/start", "turn/interrupt")
        } else {
            ("prompt", "abort")
        };
        pass(120).await;
        Self {
            f,
            api,
            start,
            interrupt,
            intent: conformance_support::turn_intent(&binding, "one", "first"),
        }
    }

    async fn waiting(
        &self,
        method: &'static str,
    ) -> tokio::task::JoinHandle<
        Result<
            dure_app::AgentTurnEffectReceiptV1,
            crate::agent_conversation_api::AgentConversationApiErrorV1,
        >,
    > {
        self.f.held.send_replace(Some(method));
        let api = self.api.clone();
        let first = self.intent.clone();
        let task = tokio::spawn(async move { api.start_turn_intent(&first, None).await });
        timeout(PROCESS_WAIT, self.f.wait_asked(method))
            .await
            .unwrap();
        task
    }

    async fn uncertain(&self) {
        let task = self.waiting(self.start).await;
        pass(31).await;
        let receipt = timeout(PROCESS_WAIT, task).await.unwrap().unwrap().unwrap();
        assert_eq!(receipt.state, State::Uncertain);
        assert!(self.connected().await);
        assert!(!self.f.stopped());
        assert_eq!(self.f.asked(self.start), 1);
        assert_eq!(self.f.asked("prompt_status"), 0);
        assert_eq!(self.f.asked("thread/read"), 0);
    }

    async fn connected(&self) -> bool {
        let slot = self.f.manager.slot(&self.f.binding).await;
        slot.lock()
            .await
            .as_ref()
            .is_some_and(|r| r.bridge.is_connected())
    }

    async fn answer(&self, expected: State) {
        if expected == State::Failed {
            self.f.refused.send_replace(Some(self.start));
        }
        self.f.held.send_replace(None);
        timeout(PROCESS_WAIT, async {
            loop {
                let replay = self
                    .api
                    .start_turn_intent(&self.intent, None)
                    .await
                    .unwrap();
                if replay.state != State::Uncertain {
                    assert_eq!(replay.state, expected);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let page =
            conformance_support::page(&self.f.manager.conversation_service, &self.f.binding).await;
        assert_eq!(page.active_turn.is_some(), expected == State::Accepted);
        if self.start == "turn/start" {
            assert_eq!(
                page.binding.provider_conversation_ref.as_deref(),
                (expected == State::Accepted).then_some("thread-left")
            );
        }
        assert_eq!(self.f.asked(self.start), 1);
        assert!(self.connected().await);
        assert!(!self.f.stopped());
    }

    fn stop(&self) -> tokio::task::JoinHandle<bool> {
        let api = self.api.clone();
        let intent = &self.intent;
        let stop = json!(AgentInterruptTurnRequestV1 {
            schema_version: 1,
            interaction_session_id: intent.interaction_session_id.clone(),
            runtime: intent.runtime.clone(),
            turn_id: intent.turn_id.clone(),
            client_message_id: intent.client_message_id.clone(),
            interrupt_request_id: "stop".into(),
            requested_at_ms: now_ms().unwrap(),
        });
        tokio::spawn(async move {
            api.dispatch(INTERRUPT_TURN_OPERATION, &stop)
                .await
                .unwrap()
                .is_ok()
        })
    }

    async fn stopped(&self) {
        timeout(PROCESS_WAIT, async {
            while !self.f.stopped() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Stop did not end the provider after {}", self.start));
        assert_eq!(self.f.asked(self.start), 1);
    }
}

use ManagedProviderKind::{Codex, Pi};

#[tokio::test]
async fn codex_takes_the_first_message_late() {
    let chat = Chat::attached(Codex).await;
    chat.uncertain().await;
    chat.answer(State::Accepted).await;
    assert!(chat.stop().await.unwrap());
    assert_eq!(chat.f.asked(chat.interrupt), 1);
}

#[tokio::test]
async fn pi_takes_the_first_message_late() {
    let chat = Chat::attached(Pi).await;
    chat.uncertain().await;
    chat.answer(State::Accepted).await;
}

#[tokio::test]
async fn codex_refuses_the_first_message_late() {
    let chat = Chat::attached(Codex).await;
    chat.uncertain().await;
    chat.answer(State::Failed).await;
}

#[tokio::test]
async fn pi_refuses_the_first_message_late() {
    let chat = Chat::attached(Pi).await;
    chat.uncertain().await;
    chat.answer(State::Failed).await;
}

#[tokio::test]
async fn stop_ends_an_unanswered_start() {
    for kind in [Codex, Pi] {
        let chat = Chat::attached(kind).await;
        chat.uncertain().await;
        let _ = chat.stop().await.unwrap();
        chat.stopped().await;
    }
}

#[tokio::test]
async fn stop_during_a_healthy_start_waits_then_interrupts_only_the_turn() {
    for kind in [Codex, Pi] {
        let chat = Chat::attached(kind).await;
        let start = chat.waiting(chat.start).await;
        let stop = chat.stop();
        assert!(
            timeout(Duration::from_millis(50), async {
                while !stop.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_err()
        );
        assert_eq!(chat.f.asked(chat.interrupt), 0);
        chat.f.held.send_replace(None);
        assert_eq!(start.await.unwrap().unwrap().state, State::Accepted);
        assert!(stop.await.unwrap());
        assert_eq!(chat.f.asked(chat.interrupt), 1);
        assert!(chat.connected().await);
        assert!(!chat.f.stopped());
    }
}

#[tokio::test]
async fn a_phone_stop_outlives_its_caller() {
    for kind in [Codex, Pi] {
        let chat = Chat::attached(kind).await;
        chat.api
            .start_turn_intent(&chat.intent, None)
            .await
            .unwrap();
        chat.f.held.send_replace(Some(chat.interrupt));
        let stop = chat.stop();
        timeout(PROCESS_WAIT, chat.f.wait_asked(chat.interrupt))
            .await
            .unwrap();
        pass(16).await;
        stop.abort();
        assert!(stop.await.unwrap_err().is_cancelled());
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert!(chat.connected().await);
        pass(15).await;
        chat.stopped().await;
        assert_eq!(chat.f.asked(chat.interrupt), 1);
    }
}

#[tokio::test]
async fn the_second_message_waits_once_while_the_first_is_uncertain() {
    for kind in [Codex, Pi] {
        let chat = Chat::attached(kind).await;
        chat.uncertain().await;
        let mut second = json!(conformance_support::turn_intent(
            &chat.f.binding,
            "two",
            "second"
        ));
        second.as_object_mut().unwrap().remove("runtime");
        for _ in 0..2 {
            let delivered = chat
                .api
                .dispatch(DELIVER_INPUT_OPERATION, &second)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(delivered["delivery"], "queued");
        }
        let drain = || chat.api.start_queued_turn(&chat.f.binding);
        assert!(drain().await.unwrap().is_none());
        assert_eq!(chat.f.asked("turn/steer"), 0);
        chat.answer(State::Accepted).await;
        assert_eq!(chat.f.queued().await, 1);
        let steers = kind == Codex;
        assert_eq!(drain().await.unwrap().is_some(), steers);
        assert!(drain().await.unwrap().is_none());
        assert_eq!(chat.f.asked("turn/steer"), usize::from(steers));
        assert_eq!(chat.f.asked(chat.start), 1);
        assert_eq!(chat.f.queued().await, usize::from(!steers));
    }
}

#[tokio::test]
async fn a_late_codex_steer_settles_without_another_event_or_send() {
    let chat = Chat::attached(Codex).await;
    chat.api
        .start_turn_intent(&chat.intent, None)
        .await
        .unwrap();
    chat.f.held.send_replace(Some("turn/steer"));
    let mut second = conformance_support::turn_intent(&chat.f.binding, "two", "second");
    second.turn_id = chat.intent.turn_id.clone();
    let body = json!(second);
    let api = chat.api.clone();
    let steer = move || {
        let api = api.clone();
        let body = body.clone();
        async move {
            api.dispatch("agent_conversation.steer_turn", &body)
                .await
                .unwrap()
                .unwrap()
        }
    };
    let task = tokio::spawn(steer());
    timeout(PROCESS_WAIT, chat.f.wait_asked("turn/steer"))
        .await
        .unwrap();
    pass(31).await;
    assert_eq!(
        task.await.unwrap()["receipt"]["state"],
        json!(State::Uncertain)
    );
    chat.f.held.send_replace(None);
    timeout(PROCESS_WAIT, async {
        while steer().await["receipt"]["state"] != json!(State::Accepted) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(chat.f.asked("turn/steer"), 1);
    assert_eq!(chat.f.queued().await, 0);
}

#[tokio::test]
async fn a_break_and_backend_shutdown_release_waiters_but_only_a_break_stops_the_provider() {
    for (shutdown, peer) in [
        (false, Peer::BreaksOnCue),
        (true, Peer::BreaksOnCue),
        (true, Peer::LetsGo),
    ] {
        let f = detach_fixture(&[peer]).await;
        let (slot, bridge, _) = &f.runtimes[0];
        let binding = slot.lock().await.as_ref().unwrap().binding.clone();
        let service = f.conversation_service.clone();
        let commands = bridge.clone();
        let intent = conformance_support::turn_intent(&binding, "one", "first");
        let mut changes = service.subscribe();
        let task =
            tokio::spawn(async move { service.start_turn(commands.as_ref(), &intent, None).await });
        changes.recv().await.unwrap();
        // The start is on the socket before its deadline passes.
        timeout(PROCESS_WAIT, async {
            while !bridge.activity().await.working {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        pass(31).await;
        assert_eq!(task.await.unwrap().unwrap().state, State::Uncertain);
        assert!(bridge.is_connected());
        if shutdown {
            f.manager.begin_ending();
        }
        if matches!(peer, Peer::LetsGo) {
            f.manager
                .detach_for_shutdown(tokio::time::Instant::now() + PROCESS_WAIT)
                .await;
            assert!(bridge.detached());
        } else {
            f.cue.send_replace(true);
        }
        assert!(released(slot).await);
        assert_eq!(f.executable.with_extension("calls").exists(), !shutdown);
        assert!(!bridge.is_connected());
    }
}

#[tokio::test]
async fn the_spawn_caller_returns_uncertain_and_the_chat_gets_the_original_reply() {
    use crate::agent_spawn_apply::{StructuredAgentPromptRequest, StructuredAgentSessionLauncher};
    for kind in [Codex, Pi] {
        let chat = Chat::attached(kind).await;
        chat.f.held.send_replace(Some(chat.start));
        let launcher = crate::agent_spawn_structured::RegisteredStructuredAgentSessionLauncher::new(
            chat.f.manager.clone(),
            chat.api.clone(),
        );
        let request = StructuredAgentPromptRequest {
            binding: chat.f.binding.clone(),
            turn_id: chat.intent.turn_id.clone(),
            client_message_id: chat.intent.client_message_id.clone(),
            input: chat.intent.input.clone(),
            requested_at_ms: chat.intent.requested_at_ms,
        };
        let task = tokio::spawn(async move { launcher.start_turn(request).await });
        timeout(PROCESS_WAIT, chat.f.wait_asked(chat.start))
            .await
            .unwrap();
        pass(31).await;
        let receipt = timeout(Duration::from_secs(2), task)
            .await
            .expect("the spawn must release the agent lock")
            .unwrap()
            .unwrap();
        assert_eq!(receipt.state, State::Uncertain);
        chat.answer(State::Accepted).await;
        assert_eq!(chat.f.asked(chat.start), 1);
    }
}

#[tokio::test]
async fn a_written_codex_start_lost_with_its_socket_is_unconfirmed() {
    let chat = Chat::attached(Codex).await;
    let task = chat.waiting(chat.start).await;
    chat.f.refused.send_replace(Some("disconnect"));
    chat.f.held.send_replace(None);
    assert!(task.await.unwrap().is_err());
    let effect = chat
        .f
        .manager
        .store
        .agent_input_effect(
            &chat.intent.interaction_session_id,
            &chat.intent.client_message_id,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref()),
        "{effect:?}"
    );
    chat.stopped().await;
}

#[tokio::test]
async fn a_silent_idle_pi_releases_the_queue_for_a_replacement() {
    let chat = Chat::attached(Pi).await;
    for number in ["first", "second"] {
        let intent = conformance_support::turn_intent(&chat.f.binding, number, number);
        chat.api
            .queue_input(&intent, dure_app::AgentQueuedInputRouteV1::Sent, None)
            .await
            .unwrap();
    }
    let before = chat.f.asked("get_state");
    chat.f.held.send_replace(Some("get_state"));
    let drain = chat.api.clone();
    let binding = chat.f.binding.clone();
    let task = tokio::spawn(async move { drain.start_queued_turn(&binding).await });
    timeout(PROCESS_WAIT, async {
        while chat.f.asked("get_state") == before {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pass(31).await;
    let _ = task.await.unwrap();
    assert!(
        !chat.connected().await,
        "an idle provider that cannot admit a prompt must be replaced"
    );
    assert_eq!(chat.f.asked("prompt"), 0);
    assert_eq!(chat.f.queued().await, 2);
    timeout(PROCESS_WAIT, async {
        while !chat.f.stopped() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn attach_recovers_abandoned_effects_only() {
    use dure_app::AgentTimelineStore;
    let f = chat_fixture(Codex, None, None).await;
    crate::timeline_bridge_test_support::abandon_inputs(
        f.manager.store.database_path(),
        &f.binding,
    )
    .await;
    let intent = |name| conformance_support::turn_intent(&f.binding, name, name);
    let mut live = intent("live");
    live.turn_id = intent("start").turn_id;
    f.manager
        .store
        .record_agent_steer_intent(&live, None)
        .await
        .unwrap();
    for _ in 0..2 {
        f.manager
            .attach_existing_runtime(&f.selection, &f.binding)
            .await
            .unwrap();
        for (name, expected) in [
            ("live", State::Prepared),
            ("background", State::Failed),
            ("start", State::Uncertain),
            ("person", State::Uncertain),
            ("queued", State::Uncertain),
            ("sender", State::Uncertain),
        ] {
            let effect = f
                .manager
                .store
                .agent_input_effect(
                    &f.binding.interaction_session_id,
                    &intent(name).client_message_id,
                )
                .await
                .unwrap()
                .unwrap();
            assert_eq!(effect.state, expected, "{name}");
        }
        assert_eq!(f.queued().await, 1);
        let page = conformance_support::page(&f.manager.conversation_service, &f.binding).await;
        assert_eq!(unconfirmed_lines(&page), ["client-queued"]);
        assert_eq!(f.asked("turn/steer"), 0);
    }
}

#[tokio::test]
async fn late_direct_steer_refusal_is_visible_without_resending() {
    let chat = Chat::attached(Codex).await;
    chat.api
        .start_turn_intent(&chat.intent, None)
        .await
        .unwrap();
    chat.f.held.send_replace(Some("turn/steer"));
    let second = conformance_support::turn_intent(&chat.f.binding, "two", "second");
    let mut body = json!(second);
    body.as_object_mut().unwrap().remove("runtime");
    let api = chat.api.clone();
    let task = tokio::spawn(async move {
        api.dispatch(DELIVER_INPUT_OPERATION, &body)
            .await
            .unwrap()
            .unwrap()
    });
    timeout(PROCESS_WAIT, chat.f.wait_asked("turn/steer"))
        .await
        .unwrap();
    pass(31).await;
    assert_eq!(task.await.unwrap()["delivery"], "unconfirmed");
    chat.f.refused.send_replace(Some("turn/steer"));
    chat.f.held.send_replace(None);
    timeout(PROCESS_WAIT, async {
        while chat
            .f
            .manager
            .store
            .agent_input_effect(&second.interaction_session_id, &second.client_message_id)
            .await
            .unwrap()
            .unwrap()
            .state
            != State::Failed
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(chat.f.queued().await, 0);
    assert_eq!(chat.f.asked("turn/steer"), 1);
    let page =
        conformance_support::page(&chat.f.manager.conversation_service, &chat.f.binding).await;
    assert_eq!(page.active_turn.unwrap().turn_id, chat.intent.turn_id);
    assert!(page.rows.iter().any(|row|row.item.client_message_id.as_ref()==Some(&second.client_message_id) &&
        matches!(&row.item.body,dure_app::AgentTimelineItemBodyV1::Error{message,..} if message.contains("refused"))));
}

fn unconfirmed_lines(page: &dure_app::AgentTimelinePageV1) -> Vec<&str> {
    page.rows
        .iter()
        .filter_map(|row| match &row.item.body {
            dure_app::AgentTimelineItemBodyV1::Error { code, message }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                assert_eq!(message, dure_app::AGENT_INPUT_UNCONFIRMED_WORDS);
                Some(row.item.client_message_id.as_ref().unwrap().as_str())
            }
            _ => None,
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
enum SteerAnswer {
    Taken,
    Refused,
    Disconnected,
}

async fn queued_steer_after_deadline(person: bool, answer: SteerAnswer) {
    use dure_app::{AgentInputOriginV1, AgentQueuedInputRouteV1};
    let chat = Chat::attached(Codex).await;
    chat.api
        .start_turn_intent(&chat.intent, None)
        .await
        .unwrap();
    let binding = &chat.f.binding;
    let input = conformance_support::turn_intent(binding, "two", "second");
    chat.api
        .queue_input(
            &input,
            AgentQueuedInputRouteV1::Backend(None),
            person.then_some(AgentInputOriginV1::Person),
        )
        .await
        .unwrap();
    chat.f.held.send_replace(Some("turn/steer"));
    let api = chat.api.clone();
    let target = binding.clone();
    let task = tokio::spawn(async move { api.start_queued_turn(&target).await });
    timeout(PROCESS_WAIT, chat.f.wait_asked("turn/steer"))
        .await
        .unwrap();
    pass(31).await;
    let effect = || {
        chat.f
            .manager
            .store
            .agent_input_effect(&binding.interaction_session_id, &input.client_message_id)
    };
    let page = || conformance_support::page(&chat.f.manager.conversation_service, binding);
    let result = timeout(PROCESS_WAIT, task).await.unwrap().unwrap();
    assert_eq!(effect().await.unwrap().unwrap().state, State::Prepared);
    assert_eq!(result.unwrap().unwrap().state, State::Uncertain);
    assert!(unconfirmed_lines(&page().await).is_empty());
    assert_eq!(chat.f.queued().await, 0);
    assert!(chat.api.start_queued_turn(binding).await.unwrap().is_none());

    let refusal = match answer {
        SteerAnswer::Taken => None,
        SteerAnswer::Refused => Some("turn/steer"),
        SteerAnswer::Disconnected => Some("disconnect"),
    };
    chat.f.refused.send_replace(refusal);
    chat.f.held.send_replace(None);
    let settled = timeout(PROCESS_WAIT, async {
        loop {
            let kept = effect().await.unwrap().unwrap();
            if kept.state != State::Prepared {
                break kept;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let unconfirmed = person && matches!(answer, SteerAnswer::Disconnected);
    assert_eq!(
        settled.state,
        if refusal.is_none() {
            State::Accepted
        } else {
            State::Failed
        }
    );
    assert_eq!(
        dure_app::agent_input_is_unconfirmed(settled.provider_receipt.as_ref()),
        unconfirmed
    );
    let page = page().await;
    assert_eq!(
        unconfirmed_lines(&page),
        if unconfirmed {
            vec!["client-two"]
        } else {
            vec![]
        }
    );
    let copies = page
        .queued_inputs
        .inputs
        .iter()
        .map(|i| i.client_message_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        copies,
        if refusal.is_some() && !unconfirmed {
            vec!["client-two-queued"]
        } else {
            vec![]
        }
    );
    assert_eq!(chat.f.asked("turn/steer"), 1);
}

#[tokio::test]
async fn queued_person_steer_after_deadline_taken() {
    queued_steer_after_deadline(true, SteerAnswer::Taken).await;
}

#[tokio::test]
async fn queued_person_steer_after_deadline_refused() {
    queued_steer_after_deadline(true, SteerAnswer::Refused).await;
}

#[tokio::test]
async fn queued_person_steer_after_deadline_disconnected() {
    queued_steer_after_deadline(true, SteerAnswer::Disconnected).await;
}

#[tokio::test]
async fn queued_backend_steer_after_deadline_taken() {
    queued_steer_after_deadline(false, SteerAnswer::Taken).await;
}

#[tokio::test]
async fn queued_backend_steer_after_deadline_refused() {
    queued_steer_after_deadline(false, SteerAnswer::Refused).await;
}

#[tokio::test]
async fn queued_backend_steer_after_deadline_disconnected() {
    queued_steer_after_deadline(false, SteerAnswer::Disconnected).await;
}

#[tokio::test]
async fn codex_reattach_recovers_abandoned_queued_starts_only_when_idle() {
    for count in [1, 4] {
        for busy in [false, true] {
            let f = chat_fixture(Codex, None, busy.then_some("inProgress")).await;
            crate::timeline_bridge_test_support::abandon_queued_start(
                f.manager.store.database_path(),
                &f.binding,
                count,
            )
            .await;
            f.manager
                .attach_existing_runtime(&f.selection, &f.binding)
                .await
                .unwrap();
            let page = conformance_support::page(&f.manager.conversation_service, &f.binding).await;
            assert_eq!(page.active_turn.is_some(), busy);
            assert_eq!(
                page.queued_inputs.inputs.len(),
                if busy {
                    0
                } else if count == 1 {
                    1
                } else {
                    3
                }
            );
            if !busy {
                assert!(unconfirmed_lines(&page).contains(&"client-delivery-1"));
            }
            assert_eq!(f.asked("turn/start"), 0);
            assert_eq!(f.asked("turn/steer"), 0);
        }
    }
}

#[tokio::test]
async fn idle_pi_reattach_releases_a_queued_start_the_driver_never_received() {
    let f = chat_fixture(Pi, None, None).await;
    crate::timeline_bridge_test_support::abandon_queued_start(
        f.manager.store.database_path(),
        &f.binding,
        1,
    )
    .await;
    let binding = f
        .manager
        .attach_existing_runtime(&f.selection, &f.binding)
        .await
        .unwrap();
    assert_eq!(f.queued().await, 1);
    assert_eq!(f.asked("prompt"), 0);
    let api = AgentConversationApi::new(
        f.manager.conversation_service.clone(),
        f.manager.runtime_registry.clone(),
    );
    let retry = api.start_queued_turn(&binding).await.unwrap().unwrap();
    assert!(
        retry
            .intent
            .input
            .starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
    );
    assert_eq!(f.asked("prompt"), 1);
}
