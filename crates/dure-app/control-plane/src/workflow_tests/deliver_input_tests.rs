//! `agent_conversation.deliver_input` on the real store: where one input goes,
//! and that the agent hears it once (#2133).
use super::child_result_delivery_tests::{ChatConversation, chat_coordinator};
use super::*;
use crate::agent_conversation::{
    AgentProviderCommandErrorV1, AgentProviderCommandFuture, AgentProviderCommands,
};
use dure_app::{
    AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentInputOriginV1,
    AgentInterruptTurnRequestV1, AgentPendingAnswerIntentV1, AgentPendingRequestKindV1,
    AgentPendingRequestV1, AgentQueuedTurnStore as _, AgentRuntimeReplacementV1,
    AgentStartTurnIntentV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTurnIdV1,
};
use tokio::sync::Semaphore;

#[path = "agent_inbox_steer_tests.rs"]
mod agent_inbox_steer;

#[path = "agent_conversation_input_wait.rs"]
mod agent_conversation_input_wait;

#[path = "work_delivery_recovery_tests.rs"]
mod work_delivery_recovery;

#[path = "unconfirmed_input_tests.rs"]
mod unconfirmed_input;

#[path = "schedule_prompt_tests.rs"]
mod schedule_prompt;

const DELIVER: &str = "agent_conversation.deliver_input";
const CAPABILITY: &str = "agent_conversation.deliver_input.v1";
const TEXT: &str = "Then run lint";

/// A provider that keeps each input it takes, in order.
#[derive(Default)]
struct Provider {
    heard: StdMutex<Vec<String>>,
    lacks_steering: AtomicBool,
    /// The code it refuses every input with.
    refusal: StdMutex<Option<&'static str>>,
    /// It takes the words, but the caller loses the acknowledgement.
    lost_acknowledgement: AtomicBool,
    /// It takes the words, and the steer that carried them gets no answer,
    /// as the bridge of a local provider names it.
    unanswered: AtomicBool,
    /// It confirms an input it took only once it may.
    confirms: StdMutex<Option<Arc<Semaphore>>>,
    /// Runs when a steer first asks whether it can take one.
    before_steer: StdMutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Provider {
    fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    fn take(&self, intent: &AgentStartTurnIntentV1) -> AgentProviderCommandFuture<'static> {
        if let Some(code) = *self.refusal.lock().unwrap() {
            let error = AgentProviderCommandErrorV1::new(code, "the provider did not take it");
            return Box::pin(async move { Err(error) });
        }
        self.heard.lock().unwrap().push(intent.input.clone());
        if self.lost_acknowledgement.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(AgentProviderCommandErrorV1::new(
                    "agent_conversation_turn_unconfirmed",
                    "the acknowledgement was lost after delivery",
                ))
            });
        }
        if self.unanswered.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(crate::agent_conversation::steer_unanswered("The provider"))
            });
        }
        let confirms = self.confirms.lock().unwrap().clone();
        Box::pin(async move {
            if let Some(confirms) = confirms {
                confirms.acquire().await.unwrap().forget();
            }
            Ok(json!({ "accepted": true }))
        })
    }
}

impl AgentProviderCommands for Provider {
    fn start_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.take(intent)
    }

    fn steers(&self) -> bool {
        let before = self.before_steer.lock().unwrap().take();
        if let Some(before) = before {
            before();
        }
        !self.lacks_steering.load(Ordering::SeqCst)
    }

    fn steer_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.take(intent)
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentPendingAnswerIntentV1,
        _: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("an input answers no request") })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("an input interrupts no turn") })
    }
}

struct Chat {
    _root: TempDir,
    state: Arc<ServiceState>,
    conversation: ChatConversation,
    provider: Arc<Provider>,
}

impl Chat {
    async fn idle() -> Self {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        let (conversation, _) = chat_coordinator(&state).await;
        let provider = Arc::new(Provider::default());
        state
            .agent_conversation_runtimes
            .register(conversation.binding.clone(), provider.clone())
            .unwrap();
        Self {
            _root: root,
            state: Arc::new(state),
            conversation,
            provider,
        }
    }

    /// With a turn running that another message started.
    async fn working() -> Self {
        let mut chat = Self::idle().await;
        let rows = vec![
            chat.conversation
                .message("user-1", AgentTimelineMessageRoleV1::User, "Fix the build"),
            chat.conversation
                .lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
        ];
        chat.conversation.commit(&chat.state, rows).await;
        chat
    }

    fn body(&self, id: &str, text: &str) -> Value {
        json!({
            "schemaVersion": 1,
            "interactionSessionId": self.conversation.binding.interaction_session_id,
            "turnId": format!("turn-{id}"),
            "clientMessageId": id,
            "input": text,
            "requestedAtMs": now_ms().unwrap(),
        })
    }

    fn intent(&self, id: &str, text: &str) -> AgentStartTurnIntentV1 {
        let mut intent = self.body(id, text);
        intent["runtime"] = json!(self.conversation.binding.runtime);
        serde_json::from_value(intent).unwrap()
    }

    /// The backend's whole answer.
    async fn asked(&self, id: &str, text: &str) -> Value {
        let body = self.body(id, text);
        request_over_test_connection(Arc::clone(&self.state), DELIVER, CAPABILITY, body).await
    }

    /// Where the input went, and the ID the conversation keeps it under.
    async fn delivered(&self, id: &str) -> (String, String) {
        let answer = self.asked(id, TEXT).await;
        let result = &answer["result"];
        let text = |value: &Value| {
            value
                .as_str()
                .unwrap_or_else(|| panic!("{answer}"))
                .to_owned()
        };
        (
            text(&result["delivery"]),
            text(&result["input"]["receipt"]["intent"]["clientMessageId"]),
        )
    }

    /// Sends the input twice: both answers are the same.
    async fn delivered_twice(&self, id: &str) -> (String, String) {
        let first = self.delivered(id).await;
        assert_eq!(self.delivered(id).await, first);
        first
    }

    async fn refused(&self, id: &str, text: &str) -> String {
        let answer = self.asked(id, text).await;
        answer["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"))
            .to_owned()
    }

    async fn queue(&self) -> Vec<String> {
        let session = &self.conversation.binding.interaction_session_id;
        let page = self.state.store.read_queued_agent_turns(session, 0).await;
        let inputs = page.unwrap().inputs.into_iter();
        inputs
            .map(|input| input.client_message_id.to_string())
            .collect()
    }

    async fn person(&self, id: &str) {
        self.expect_queued(id, TEXT, Some(AgentInputOriginV1::Person))
            .await;
    }

    async fn expect_queued(&self, id: &str, text: &str, origin: Option<AgentInputOriginV1>) {
        let answer = self
            .state
            .agent_conversations
            .dispatch_as(
                DELIVER,
                &self.body(id, text),
                crate::agent_conversation_api::ReadForm::V7,
                origin,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(answer["delivery"], "queued", "{answer}");
    }

    async fn page(&self) -> dure_app::AgentTimelinePageV1 {
        let read = self
            .state
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: self.conversation.binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 100,
            })
            .await
            .unwrap();
        let AgentTimelineReadV1::Page { page } = read else {
            panic!("the conversation was reset")
        };
        *page
    }

    /// The requests that wait for an answer.
    async fn waiting(&self) -> Vec<String> {
        let read = self
            .state
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: self.conversation.binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await
            .unwrap();
        let AgentTimelineReadV1::Page { page } = read else {
            panic!("the conversation was reset")
        };
        let requests = page.pending_requests.into_iter();
        requests
            .map(|pending| pending.request.request_id.to_string())
            .collect()
    }
}

/// Runs the conversation on a runtime of its own, as the next backend does.
async fn replace_runtime(
    state: &ServiceState,
    source: &AgentInteractionBindingV1,
    provider: Arc<Provider>,
) {
    let mut target = source.runtime.clone();
    target.runtime_generation = "after-the-restart".into();
    target.provider_epoch = "after-the-restart".into();
    let binding = state
        .agent_conversations
        .service()
        .replace_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target,
            target_execution_profile: source.execution_profile.clone(),
            provider_conversation_ref: source.provider_conversation_ref.clone(),
            replaced_at_ms: source.updated_at_ms + 1,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let runtimes = &state.agent_conversation_runtimes;
    runtimes
        .retire(&source.interaction_session_id, &source.runtime)
        .unwrap();
    runtimes.register(binding, provider).unwrap();
}

fn went(delivery: &str, id: &str) -> (String, String) {
    (delivery.to_owned(), id.to_owned())
}

/// Reserve the waiting input as a cloud start. A definite refusal leaves
/// the queue receipt available for withdrawal. Otherwise the backend has
/// stopped waiting and cancellation itself makes the attempt uncertain.
pub(super) async fn reserve_for_withdrawal(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    refused: bool,
) -> dure_app::AgentCompleteTurnEffectV1 {
    let attempt = state
        .store
        .prepare_queued_agent_turn_with_admission(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
            true,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    let answer = dure_app::AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        client_message_id: attempt.intent.client_message_id,
        state: dure_app::AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({"errorCode": "provider_refused"})),
        updated_at_ms: now_ms().unwrap(),
    };
    if refused {
        state
            .store
            .complete_agent_turn_effect(&answer)
            .await
            .unwrap();
    }
    answer
}

/// Neither late answer can replace a completed uncertain effect.
pub(super) async fn late_answers(
    state: &ServiceState,
    mut answer: dure_app::AgentCompleteTurnEffectV1,
) {
    for accepted in [false, true] {
        if accepted {
            answer.state = dure_app::AgentTurnEffectStateV1::Accepted;
            answer.provider_receipt = Some(json!({"accepted": true}));
        }
        assert!(matches!(
            state.store.complete_agent_turn_effect(&answer).await,
            Err(dure_app::DomainStoreErrorV1::IdempotencyConflict { .. })
        ));
    }
}

#[tokio::test]
async fn an_input_starts_a_turn_while_none_runs_and_once_however_often_it_is_sent() {
    let chat = Chat::idle().await;
    assert_eq!(chat.delivered_twice("m-1").await, went("started", "m-1"));
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn an_input_joins_the_running_turn_once() {
    let chat = Chat::working().await;
    assert_eq!(chat.delivered_twice("m-1").await, went("steered", "m-1"));
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(chat.queue().await.is_empty());
}

/// A provider without a mid-turn channel: the steer is refused before it is
/// recorded, so the input keeps its ID.
#[tokio::test]
async fn an_input_a_running_turn_cannot_take_waits_in_the_queue_under_its_own_id() {
    let chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    assert_eq!(chat.delivered_twice("m-1").await, went("queued", "m-1"));
    assert_eq!(chat.queue().await, ["m-1"]);
    assert!(chat.provider.heard().is_empty());
}

/// The conversation keeps a steer its provider refused, whatever the reason:
/// the turn just ended, or the account's usage limit. The queue takes no ID
/// that has a turn effect, so the input waits under a second one.
#[tokio::test]
async fn an_input_whose_steer_was_refused_waits_in_the_queue_under_its_second_id() {
    for reason in ["turn_not_running", "steer_unsupported", "usage_limit"] {
        let chat = Chat::working().await;
        *chat.provider.refusal.lock().unwrap() = Some(reason);
        let queued = went("queued", "m-1-queued");
        assert_eq!(chat.delivered_twice("m-1").await, queued, "{reason}");
        assert_eq!(chat.queue().await, ["m-1-queued"], "{reason}");
        // Its ID still belongs to its text.
        let other = chat.refused("m-1", "Something else").await;
        assert_eq!(other, "agent_conversation_conflict", "{reason}");
        assert_eq!(chat.queue().await, ["m-1-queued"], "{reason}");
    }
}

/// An attempt that stopped after its steer was refused and before it queued
/// the input, as one cut short by a backend that stopped: the next attempt
/// queues it, once.
#[tokio::test]
async fn an_attempt_cut_short_after_its_refused_steer_is_finished_by_the_next() {
    let chat = Chat::working().await;
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    let mut steer = serde_json::to_value(chat.intent("m-1", TEXT)).unwrap();
    steer["turnId"] = json!("child-turn");
    let conversations = &chat.state.agent_conversations;
    let refused = conversations.dispatch("agent_conversation.steer_turn", &steer);
    assert!(refused.await.expect("an operation").is_err());
    assert!(chat.queue().await.is_empty());
    *chat.provider.refusal.lock().unwrap() = None;

    let queued = went("queued", "m-1-queued");
    assert_eq!(chat.delivered_twice("m-1").await, queued);
    assert_eq!(chat.queue().await, ["m-1-queued"]);
    assert!(chat.provider.heard().is_empty());
}

/// The backend moved the conversation to a new runtime while the input was on
/// its way, which every step on the old one refuses: it goes to the new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_input_goes_to_the_runtime_that_replaced_the_one_it_was_sent_on() {
    let chat = Chat::working().await;
    let state = Arc::clone(&chat.state);
    let (source, provider) = (chat.conversation.binding.clone(), chat.provider.clone());
    *chat.provider.before_steer.lock().unwrap() = Some(Box::new(move || {
        let replaced = replace_runtime(&state, &source, provider);
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(replaced));
    }));
    let answer = chat.asked("m-1", TEXT).await;
    let kept = &answer["result"]["input"]["receipt"]["intent"];
    assert_eq!(
        kept["runtime"]["runtimeGeneration"], "after-the-restart",
        "{answer}"
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    let (delivery, _) = chat.delivered_twice("m-1").await;
    assert_eq!(answer["result"]["delivery"], delivery.as_str());
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn later_sends_wait_for_queued_input_after_runtime_replacement() {
    for origin in [None, Some(AgentInputOriginV1::Person)] {
        let chat = Chat::working().await;
        chat.provider.lacks_steering.store(true, Ordering::SeqCst);
        chat.expect_queued("first", "one", origin).await;
        replace_runtime(
            &chat.state,
            &chat.conversation.binding,
            chat.provider.clone(),
        )
        .await;
        chat.provider.lacks_steering.store(false, Ordering::SeqCst);
        let binding = chat.page().await.binding;
        let conversations = &chat.state.agent_conversations;

        // A new send and its retry arrive before the runtime drains the queue.
        for _ in 0..2 {
            chat.expect_queued("second", "two", origin).await;
        }
        assert_eq!(chat.queue().await, ["first", "second"]);
        assert!(chat.provider.heard().is_empty());
        conversations
            .start_queued_turn(&binding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(chat.provider.heard(), ["one"]);

        // Once the first starts, a steer must still wait for the second.
        chat.expect_queued("third", "three", origin).await;
        assert_eq!(chat.queue().await, ["second", "third"]);
        for _ in 0..2 {
            conversations
                .start_queued_turn(&binding)
                .await
                .unwrap()
                .unwrap();
        }
        assert_eq!(chat.provider.heard(), ["one", "two", "three"]);
        assert!(chat.queue().await.is_empty());
    }
}

/// A turn the provider refused to start is over: it is not queued behind the
/// person's back, and the answer carries the provider's reason.
#[tokio::test]
async fn a_turn_the_provider_refused_is_not_queued_and_says_why() {
    let chat = Chat::idle().await;
    *chat.provider.refusal.lock().unwrap() = Some("usage_limit");
    assert_eq!(chat.delivered_twice("m-1").await, went("refused", "m-1"));
    let answer = chat.asked("m-1", TEXT).await;
    let receipt = &answer["result"]["input"]["receipt"]["providerReceipt"];
    assert_eq!(receipt["errorCode"], "usage_limit", "{answer}");
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn an_input_for_a_provider_that_exited_waits_for_its_relaunch() {
    let chat = Chat::idle().await;
    let binding = &chat.conversation.binding;
    let runtimes = &chat.state.agent_conversation_runtimes;
    assert!(
        runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );
    assert_eq!(
        chat.delivered_twice("m-1").await,
        went("relaunching", "m-1")
    );
    assert_eq!(chat.queue().await, ["m-1"]);
}

#[tokio::test]
async fn an_id_that_belongs_to_other_text_delivers_nothing() {
    let chat = Chat::idle().await;
    chat.delivered("m-1").await;
    let refused = chat.refused("m-1", "Something else").await;
    assert_eq!(refused, "agent_conversation_conflict");
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(chat.queue().await.is_empty());
}

/// A message the person took back from the queue stays back, though a turn
/// could take it now.
#[tokio::test]
async fn a_withdrawn_input_sent_again_stays_withdrawn() {
    let chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.delivered("m-1").await;
    let withdrawal = AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: chat.conversation.binding.interaction_session_id.clone(),
        client_message_id: AgentClientMessageIdV1::new("m-1").unwrap(),
        notice_revision: None,
    };
    let conversations = &chat.state.agent_conversations;
    conversations.cancel_queued(&withdrawal).await.unwrap();
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);

    assert_eq!(chat.delivered_twice("m-1").await, went("withdrawn", "m-1"));
    assert!(chat.provider.heard().is_empty());
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn withdrawal_delivery_uses_the_existing_receipts_for_an_older_client() {
    use crate::agent_conversation_api::{CANCEL_QUEUED_TURN_OPERATION, ReadForm};
    let chat = Chat::idle().await;
    let intent = chat.intent("m-1", TEXT);
    chat.state
        .store
        .enqueue_agent_turn(&intent, None)
        .await
        .unwrap();
    reserve_for_withdrawal(&chat.state, &chat.conversation.binding, false).await;
    let api = &chat.state.agent_conversations;
    let body = json!({"schemaVersion": 1, "interactionSessionId": intent.interaction_session_id,
        "clientMessageId": intent.client_message_id});
    let canceled = api
        .dispatch_as(CANCEL_QUEUED_TURN_OPERATION, &body, ReadForm::V7, None)
        .await
        .unwrap()
        .unwrap();
    let receipt: dure_app::AgentQueuedTurnRecordV1 =
        serde_json::from_value(canceled["receipt"].clone()).unwrap();
    assert_eq!(receipt.state, dure_app::AgentQueuedTurnStateV1::Canceled);
    let answer = api
        .dispatch_as(DELIVER, &chat.body("m-1", TEXT), ReadForm::V7, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer["schemaVersion"], 1);
    assert_eq!(answer["delivery"], "unconfirmed");
    assert!(
        matches!(serde_json::from_value(answer["input"].clone()).unwrap(),
        dure_app::AgentInputReceiptV1::Turn { receipt }
            if receipt.state == dure_app::AgentTurnEffectStateV1::Uncertain)
    );
    assert!(chat.provider.heard().is_empty());
}

/// The provider took the input and has not confirmed it: the same input sent
/// meanwhile is looked up, and is heard as delivered once it is confirmed.
#[tokio::test]
async fn an_input_sent_again_before_its_provider_confirmed_it_is_looked_up() {
    for working in [false, true] {
        let chat = match working {
            false => Chat::idle().await,
            true => Chat::working().await,
        };
        let confirms = Arc::new(Semaphore::new(0));
        *chat.provider.confirms.lock().unwrap() = Some(Arc::clone(&confirms));
        // It holds no request slot of the test connection.
        let body = chat.body("m-1", TEXT);
        let state = Arc::clone(&chat.state);
        let first =
            tokio::spawn(async move { state.agent_conversations.dispatch(DELIVER, &body).await });
        while chat.provider.heard().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            chat.delivered_twice("m-1").await,
            went("unconfirmed", "m-1")
        );
        confirms.add_permits(1);
        let first = first.await.unwrap().expect("an operation").unwrap();
        let delivery = if working { "steered" } else { "started" };
        assert_eq!(first["delivery"], delivery, "{first}");
        assert_eq!(chat.delivered_twice("m-1").await, went(delivery, "m-1"));
        assert_eq!(chat.provider.heard(), [TEXT]);
        assert!(chat.queue().await.is_empty());
    }
}

/// Many attempts at once, as a phone that lost its connection sends the same
/// press again: however they interleave, the agent has the input once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_input_sent_many_times_at_once_is_delivered_once() {
    // A refused start reaches nobody; anything else reaches the agent once.
    for (working, refusal, held) in [
        (false, None, 1),
        (false, Some("usage_limit"), 0),
        (true, None, 1),
        (true, Some("turn_not_running"), 1),
    ] {
        for _ in 0..10 {
            let chat = match working {
                false => Chat::idle().await,
                true => Chat::working().await,
            };
            *chat.provider.refusal.lock().unwrap() = refusal;
            let attempts = (0..8).map(|attempt| {
                let mut body = chat.body("m-1", TEXT);
                body["requestedAtMs"] = json!(now_ms().unwrap() + attempt);
                let state = Arc::clone(&chat.state);
                tokio::spawn(
                    async move { state.agent_conversations.dispatch(DELIVER, &body).await },
                )
            });
            let mut answers = Vec::new();
            for attempt in attempts.collect::<Vec<_>>() {
                let answer = attempt.await.unwrap().expect("an operation").unwrap();
                answers.push(answer["delivery"].as_str().unwrap().to_owned());
            }
            let case = format!("working {working}, refusal {refusal:?}");
            let reached = chat.provider.heard().len() + chat.queue().await.len();
            assert_eq!(reached, held, "{case}");
            // Each attempt says where it went, or that the provider had not
            // confirmed it yet.
            let (went, _) = chat.delivered("m-1").await;
            for answer in answers {
                assert!(
                    answer == went || answer == "unconfirmed",
                    "{case}: {answer}, then {went}"
                );
            }
        }
    }
}

/// The backend stopped after it recorded the input and before its provider
/// confirmed it. The next backend doesn't know whether the agent has it, so it
/// says so and sends nothing.
#[tokio::test]
async fn an_input_the_last_backend_left_unconfirmed_is_not_sent_again() {
    for working in [false, true] {
        let chat = match working {
            false => Chat::idle().await,
            true => Chat::working().await,
        };
        let mut intent = chat.intent("m-1", TEXT);
        if working {
            intent.turn_id = AgentTurnIdV1::new("child-turn").unwrap();
            chat.state
                .store
                .record_agent_steer_intent(&intent, None)
                .await
                .unwrap();
        } else {
            chat.state
                .store
                .record_agent_turn_intent(&intent, None)
                .await
                .unwrap();
        }
        // The next backend runs the conversation on a runtime of its own.
        replace_runtime(
            &chat.state,
            &chat.conversation.binding,
            chat.provider.clone(),
        )
        .await;

        assert_eq!(
            chat.delivered_twice("m-1").await,
            went("unconfirmed", "m-1")
        );
        assert!(chat.provider.heard().is_empty());
        assert!(chat.queue().await.is_empty());
        // A new input goes to the new runtime, which no client has to name.
        let (delivery, _) = chat.delivered("m-2").await;
        assert_ne!(delivery, "unconfirmed");
        assert_eq!(chat.provider.heard(), [TEXT]);
    }
}

/// Ordinary words steer while a request is open. They neither answer nor
/// close it: only the request's own answer may do that.
#[tokio::test]
async fn input_steers_without_answering_or_closing_a_question_or_approval() {
    for kind in [
        AgentPendingRequestKindV1::Permission,
        AgentPendingRequestKindV1::Question,
    ] {
        let mut chat = Chat::working().await;
        let ask = chat.conversation.ask("request-1", kind);
        chat.conversation.commit(&chat.state, vec![ask]).await;
        for _ in 0..2 {
            let answer = chat.asked("m-1", "yes").await;
            assert_eq!(answer["result"]["delivery"], "steered", "{answer}");
            assert_eq!(chat.waiting().await, ["request-1"]);
            assert_eq!(chat.provider.heard(), ["yes"]);
            assert!(chat.queue().await.is_empty());
        }
    }
}

#[tokio::test]
async fn queued_person_input_joins_the_same_turn_once_when_it_can_be_taken() {
    for kind in [
        AgentPendingRequestKindV1::Permission,
        AgentPendingRequestKindV1::Question,
    ] {
        let mut chat = Chat::working().await;
        let ask = chat.conversation.ask("request-1", kind);
        chat.conversation.commit(&chat.state, vec![ask]).await;
        chat.provider.lacks_steering.store(true, Ordering::SeqCst);
        chat.person("team-mention-held").await;
        let before = chat.page().await.active_turn.unwrap();
        assert!(
            chat.state
                .agent_conversations
                .start_queued_turn(&chat.conversation.binding)
                .await
                .unwrap()
                .is_none()
        );
        assert!(chat.provider.heard().is_empty());

        let answer = chat.conversation.answer("request-1");
        chat.conversation.commit(&chat.state, vec![answer]).await;
        chat.provider.lacks_steering.store(false, Ordering::SeqCst);
        let receipt = chat
            .state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            receipt.intent.client_message_id.as_str(),
            "team-mention-held"
        );
        assert_eq!(receipt.intent.turn_id, before.turn_id);
        assert_eq!(receipt.state, dure_app::AgentTurnEffectStateV1::Accepted);
        let stored = crate::phone_hub::personal_delivery::read_chat_input(
            &chat.state,
            &chat.conversation.binding,
            "team-mention-held",
        )
        .await
        .unwrap();
        let taken = stored.effect.unwrap();
        assert_eq!(taken.intent.turn_id, before.turn_id);
        assert_eq!(
            taken.intent.client_message_id,
            receipt.intent.client_message_id
        );
        assert_eq!(taken.state, dure_app::AgentTurnEffectStateV1::Accepted);
        assert!(
            chat.state
                .agent_conversations
                .start_queued_turn(&chat.conversation.binding)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(chat.provider.heard(), [TEXT]);
        let page = chat.page().await;
        assert!(page.queued_inputs.inputs.is_empty());
        assert_eq!(page.active_turn.unwrap().turn_id, before.turn_id);
        let rows: Vec<_> = page
            .rows
            .iter()
            .filter(|row| {
                row.item
                    .client_message_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == "team-mention-held")
            })
            .collect();
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(
                    row.item.body,
                    dure_app::AgentTimelineItemBodyV1::Message { .. }
                ))
                .count(),
            1
        );
        assert!(!rows.iter().any(|row| matches!(
            row.item.body,
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            }
        )));
        let finished = chat
            .conversation
            .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
        chat.conversation.commit(&chat.state, vec![finished]).await;
        let outcome =
            crate::agent_conversation_outcome::ConversationActivity::from_page(&chat.page().await);
        assert!(!outcome.working);
        assert!(outcome.quiescent);
    }
}

#[tokio::test]
async fn queued_input_survives_cancel_interruption_or_runtime_replacement() {
    for ending in ["cancel", "interrupt", "replace"] {
        let mut chat = Chat::working().await;
        let ask = chat
            .conversation
            .ask("request-1", AgentPendingRequestKindV1::Question);
        chat.conversation.commit(&chat.state, vec![ask]).await;
        chat.provider.lacks_steering.store(true, Ordering::SeqCst);
        chat.person("team-mention-held").await;
        match ending {
            "cancel" => {
                chat.conversation
                    .commit(
                        &chat.state,
                        vec![dure_app::AgentTimelineMutationV1::CancelPending {
                            request_id: dure_app::AgentInteractionRequestIdV1::new("request-1")
                                .unwrap(),
                            reason: "provider_cleared".into(),
                            canceled_at_ms: now_ms().unwrap(),
                        }],
                    )
                    .await;
            }
            "interrupt" => {
                let stopped = chat
                    .conversation
                    .lifecycle("interrupted", AgentTimelineLifecycleStateV1::TurnCanceled);
                // The provider clears its question when interruption settles.
                let cleared = dure_app::AgentTimelineMutationV1::CancelPending {
                    request_id: dure_app::AgentInteractionRequestIdV1::new("request-1").unwrap(),
                    reason: "provider_cleared".into(),
                    canceled_at_ms: now_ms().unwrap(),
                };
                chat.conversation
                    .commit(&chat.state, vec![cleared, stopped])
                    .await;
            }
            _ => {
                replace_runtime(
                    &chat.state,
                    &chat.conversation.binding,
                    chat.provider.clone(),
                )
                .await
            }
        }
        chat.provider.lacks_steering.store(false, Ordering::SeqCst);
        let binding = chat.page().await.binding;
        assert!(chat.waiting().await.is_empty(), "{ending}");
        let receipt = chat
            .state
            .agent_conversations
            .start_queued_turn(&binding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            receipt.intent.client_message_id.as_str(),
            "team-mention-held",
            "{ending}"
        );
        assert!(
            chat.state
                .agent_conversations
                .start_queued_turn(&binding)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(chat.provider.heard(), [TEXT], "{ending}");
        assert!(chat.queue().await.is_empty());
    }
}

#[tokio::test]
async fn a_refused_drain_keeps_person_input_without_retrying_the_same_steer() {
    let mut chat = Chat::working().await;
    let ask = chat
        .conversation
        .ask("request-1", AgentPendingRequestKindV1::Permission);
    chat.conversation.commit(&chat.state, vec![ask]).await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("team-mention-held").await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let answer = chat.conversation.answer("request-1");
    chat.conversation.commit(&chat.state, vec![answer]).await;
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .is_err()
    );
    assert_eq!(chat.queue().await, ["team-mention-held-queued"]);
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .unwrap()
            .is_none()
    );
    assert!(chat.provider.heard().is_empty());
    *chat.provider.refusal.lock().unwrap() = None;
    let finished = chat
        .conversation
        .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![finished]).await;
    let receipt = chat
        .state
        .agent_conversations
        .start_queued_turn(&chat.conversation.binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.intent.client_message_id.as_str(),
        "team-mention-held-queued"
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn refused_drain_starts_the_first_turn_after_runtime_recovery() {
    let chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("team-mention-recovery").await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .is_err()
    );
    let binding = &chat.conversation.binding;
    chat.state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .is_err()
    );
    assert_eq!(chat.queue().await, ["team-mention-recovery-queued"]);
    replace_runtime(&chat.state, binding, chat.provider.clone()).await;
    *chat.provider.refusal.lock().unwrap() = None;
    let binding = chat.page().await.binding;
    let receipt = chat
        .state
        .agent_conversations
        .start_queued_turn(&binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.intent.client_message_id.as_str(),
        "team-mention-recovery-queued"
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn work_reads_the_actual_message_hold_and_clears_it_after_delivery() {
    use super::team_personal_tests as personal;
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    for (question, lacks_steering, reason) in [
        (None, false, None),
        (None, true, Some("agent.step")),
        (Some(AgentPendingRequestKindV1::Permission), false, None),
        (
            Some(AgentPendingRequestKindV1::Permission),
            true,
            Some("agent.approval"),
        ),
        (Some(AgentPendingRequestKindV1::Question), false, None),
        (
            Some(AgentPendingRequestKindV1::Question),
            true,
            Some("agent.question"),
        ),
    ] {
        let mut chat = Chat::working().await;
        chat.provider
            .lacks_steering
            .store(lacks_steering, Ordering::SeqCst);
        let has_question = question.is_some();
        if let Some(kind) = question {
            let ask = chat.conversation.ask("request-1", kind);
            chat.conversation.commit(&chat.state, vec![ask]).await;
        }
        chat.state
            .phone_hub
            .host(std::sync::Weak::new())
            .await
            .unwrap();
        personal::switch(&chat.state, true).await;
        let notes = personal::notes(&chat.state).await;
        let principal = personal::add(
            &chat.state,
            chat.conversation.binding.agent_id.as_str(),
            &notes,
        )
        .await;
        let mut post = personal::post(&notes, TEXT, "work-message");
        if let dure_team::host::Command::Post { mentions, .. } = &mut post {
            mentions.push(principal);
        }
        personal::command(&chat.state, None, &post).await.unwrap();
        let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
        pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
            .await
            .unwrap();
        let read = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        let shown = &read["answer"]["with"]["messages"][0]["notDelivered"];
        match reason {
            None => {
                assert!(shown.is_null(), "{read}");
                assert!(chat.queue().await.is_empty());
                assert_eq!(chat.provider.heard().len(), 1);
                continue;
            }
            Some(reason) => assert_eq!(shown[0]["limit"], reason, "{read}"),
        }
        assert!(chat.provider.heard().is_empty());
        let mut updates = chat.state.phone_hub.personal_progress.changes();
        let mut changed = Box::pin(crate::phone_hub::personal_delivery::changed(
            &chat.state,
            &mut updates,
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), changed.as_mut())
                .await
                .is_err()
        );
        if has_question {
            let answer = chat.conversation.answer("request-1");
            chat.conversation.commit(&chat.state, vec![answer]).await;
        } else {
            let end = chat
                .conversation
                .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
            chat.conversation.commit(&chat.state, vec![end]).await;
        }
        chat.provider.lacks_steering.store(false, Ordering::SeqCst);
        chat.state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), changed)
            .await
            .unwrap()
            .unwrap();
        let quiet = crate::phone_hub::personal_delivery::changed(&chat.state, &mut updates);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), quiet)
                .await
                .is_err()
        );
        let read = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert!(
            read["answer"]["with"]["messages"][0]["notDelivered"].is_null(),
            "{read}"
        );
        assert_eq!(chat.provider.heard().len(), 1);
        assert!(chat.queue().await.is_empty());
    }
}

/// A phone keeps its watch while there is no queue. Work's delivery wake
/// re-arms the conversation subscription when a later message is queued.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_watch_started_without_queued_input_sees_a_later_wait_and_delivery() {
    use super::team_personal_tests as personal;
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    use dure_hub_protocol::watch::{Change, Changes as _};
    use dure_phone_hub::permission::Asks;
    use dure_phone_hub::personal::PersonalBackend;

    let chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.state
        .phone_hub
        // Drive the route below so posting and delivery are separate steps.
        // The phone test adapter still has the real backend for its watch.
        .host(std::sync::Weak::new())
        .await
        .unwrap();
    personal::switch(&chat.state, true).await;
    let notes = personal::notes(&chat.state).await;
    let principal = personal::add(
        &chat.state,
        chat.conversation.binding.agent_id.as_str(),
        &notes,
    )
    .await;
    let phones = Arc::new(crate::phone_hub::test_support::personal_phones(&chat.state).await);
    let watching = Arc::clone(&phones);
    let watched = tokio::task::spawn_blocking(move || watching.changes(Duration::from_secs(3)))
        .await
        .unwrap()
        .unwrap();
    let mut changes = Some(watched);
    let mut next = async |wait| {
        let watched = changes.take().unwrap();
        let (change, watched) = tokio::task::spawn_blocking(move || (watched.next(wait), watched))
            .await
            .unwrap();
        changes = Some(watched);
        change
    };
    assert!(chat.queue().await.is_empty());
    assert_eq!(next(Duration::from_millis(100)).await, Change::Silent);
    let mut post = personal::post(&notes, TEXT, "work-later");
    if let dure_team::host::Command::Post { mentions, .. } = &mut post {
        mentions.push(principal);
    }
    personal::command(&chat.state, None, &post).await.unwrap();
    assert_eq!(next(Duration::from_secs(3)).await, Change::Changed);
    assert_eq!(next(Duration::from_millis(100)).await, Change::Silent);
    // The first page may precede routing, while the watch has no queue yet.
    let before = personal::query(&chat.state, None, &personal::latest(&notes))
        .await
        .unwrap();
    assert!(before["answer"]["with"]["messages"][0]["notDelivered"].is_null());
    let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    assert_eq!(next(Duration::from_secs(3)).await, Change::Changed);
    let query = json!({ "schemaVersion": 1, "query": personal::latest(&notes) });
    let reading = Arc::clone(&phones);
    let body = query.clone();
    let page = tokio::task::spawn_blocking(move || {
        reading.request(
            "team.personal_query",
            body,
            Duration::from_secs(3),
            Asks::Reads,
        )
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        page["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"], "agent.step",
        "{page}"
    );
    // That same watch is now subscribed to the conversation that has input.
    assert_eq!(next(Duration::from_millis(100)).await, Change::Silent);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.state
        .agent_conversations
        .start_queued_turn(&chat.conversation.binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(Duration::from_secs(3)).await, Change::Changed);
    let page = tokio::task::spawn_blocking(move || {
        phones.request(
            "team.personal_query",
            query,
            Duration::from_secs(3),
            Asks::Reads,
        )
    })
    .await
    .unwrap()
    .unwrap();
    assert!(
        page["answer"]["with"]["messages"][0]["notDelivered"].is_null(),
        "{page}"
    );
    assert!(chat.queue().await.is_empty());
    chat.state.phone_hub.shutdown().await;
}

/// `dure diagnostics` counts it (#2891). One the conversation holds already
/// was not stopped, whatever a later try is told.
#[tokio::test]
async fn only_a_refused_input_that_never_got_through_is_written_down() {
    let chat = Chat::idle().await;
    let refused = async |id: &str| {
        let mut body = chat.body(id, "Secret words");
        body["interactionSessionId"] = json!("no-such-conversation");
        let state = Arc::clone(&chat.state);
        let answer = request_over_test_connection(state, DELIVER, CAPABILITY, body).await;
        assert_eq!(answer["error"]["code"], "agent_conversation_not_found");
    };
    chat.delivered("m-1").await;
    let conflict = chat.refused("m-1", "Something else").await;
    assert_eq!(conflict, "agent_conversation_conflict");
    refused("m-2").await;
    refused("m-2").await;
    let lines = super::refused_start_tests::written(&chat.state, 2).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    for line in &lines {
        assert_eq!(line["operation"], "send");
        assert_eq!(line["stage"], "delivery");
        assert_eq!(line["reason"], "agent_conversation_not_found");
    }
    assert_eq!(lines[0]["link"], lines[1]["link"]);
    let text = format!("{lines:?}");
    assert!(!text.contains("Secret") && !text.contains("m-2"), "{text}");
}

#[tokio::test]
async fn an_input_without_a_conversation_or_with_an_unusable_id_is_refused() {
    let chat = Chat::idle().await;
    let mut body = chat.body("m-1", TEXT);
    body["interactionSessionId"] = json!("no-such-conversation");
    let state = Arc::clone(&chat.state);
    let answer = request_over_test_connection(state, DELIVER, CAPABILITY, body).await;
    assert_eq!(answer["error"]["code"], "agent_conversation_not_found");
    // Its second ID would be too long, which is said before anything is sent.
    let long = "m".repeat(156);
    let refused = chat.refused(&long, TEXT).await;
    assert_eq!(refused, "agent_conversation_request_invalid");
    assert!(chat.provider.heard().is_empty());
}
