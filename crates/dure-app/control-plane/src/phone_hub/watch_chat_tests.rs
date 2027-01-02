//! The watch over this backend's chat agents, from their committed
//! conversations to the push service.

use super::*;
use crate::agent_conversation_activity::ActivityLifecycle;
use crate::phone_hub::alerts::ListedChats;
use dure_app::{
    AgentClientMessageIdV1, AgentCompleteTurnEffectV1, AgentExecutionProfileV1, AgentInputOriginV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionRequestIdV1,
    AgentInteractionSessionIdV1, AgentPendingRequestDraftV1, AgentPendingRequestKindV1,
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentProviderRuntimeFenceV1,
    AgentRecordV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionStore as _,
    AgentStartTurnIntentV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineMutationV1, AgentTimelineStore as _,
    AgentTurnEffectStateV1, AgentTurnIdV1, ProviderPermissionModeV1, WorkspaceIdV1,
};
use std::collections::BTreeSet;
use std::future::Future;

const MINUTE: Duration = Duration::from_secs(60);

/// A chat agent of this backend, and its conversation as its provider's
/// bridge commits it.
struct Chat {
    binding: AgentInteractionBindingV1,
    sequence: i64,
    clock: Arc<AtomicU64>,
}

/// What a turn of a conversation did.
enum Did {
    Asks(&'static str),
    Edits(&'static str),
    Wonders(&'static str),
    Answered(&'static str),
    Started(&'static str),
    Says(&'static str),
    Finished(&'static str),
    Failed(&'static str),
    Limited(&'static str),
    Lost(&'static str),
}

impl Chat {
    /// The agent `name` joins this backend on chat.
    async fn join(watched: &Watched, name: &str) -> Self {
        Self::join_on(watched, name, OTHER).await
    }

    /// [`Self::join`], of the provider `provider`.
    async fn join_on(watched: &Watched, name: &str, provider: &str) -> Self {
        let agent_id = AgentIdV1::new(name).unwrap();
        let provider_id = ProviderIdV1::new(provider).unwrap();
        let store = &watched.hosts.state.store;
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: provider_id.clone(),
                display_name: name.into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                provider_id: provider_id.clone(),
                interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let binding = AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new(format!("{name}-chat"))
                .unwrap(),
            agent_id,
            provider_id,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some(format!("{name}-ref")),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: format!("{name}-run"),
                provider_epoch: format!("{name}-epoch"),
            },
            timeline_epoch: AgentTimelineEpochV1::new(format!("{name}-timeline")).unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.create_agent_interaction(&binding).await.unwrap();
        Self {
            binding,
            sequence: 0,
            clock: Arc::clone(&watched.clock),
        }
    }

    /// The conversation gained `did`, all now.
    async fn does(&mut self, watched: &Watched, did: &[Did]) {
        let now = self.clock.load(Ordering::SeqCst);
        self.did_at(watched, did, now).await;
    }

    /// The conversation gained `did` now, as its provider dates it.
    async fn did_at(&mut self, watched: &Watched, did: &[Did], at_ms: u64) {
        self.sequence += 1;
        let at = i64::try_from(at_ms).unwrap();
        let turn = || Some(AgentTurnIdV1::new("turn").unwrap());
        let message = || AgentClientMessageIdV1::new("message").unwrap();
        let ends = |id: &str, state, detail: Option<&str>| {
            let detail = detail.map(str::to_owned);
            AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                    turn_id: turn(),
                    client_message_id: Some(message()),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle { state, detail },
                    created_at_ms: at,
                },
            }
        };
        let asks = |id: &str, kind, payload| AgentTimelineMutationV1::PutPending {
            request: AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new(id).unwrap(),
                kind,
                turn_id: turn(),
                client_message_id: message(),
                payload,
                // As every provider but Codex leaves it.
                created_at_ms: 0,
            },
        };
        let mutations = did
            .iter()
            .map(|did| match did {
                Did::Asks(id) => asks(id, AgentPendingRequestKindV1::Permission, json!({})),
                Did::Edits(id) => asks(
                    id,
                    AgentPendingRequestKindV1::Permission,
                    json!({"providerRequest":{"method":"item/fileChange/requestApproval"}}),
                ),
                Did::Wonders(id) => asks(id, AgentPendingRequestKindV1::Question, json!({})),
                Did::Answered(id) => AgentTimelineMutationV1::ResolvePending {
                    request_id: AgentInteractionRequestIdV1::new(*id).unwrap(),
                    outcome: json!({ "allowed": true }),
                    resolved_at_ms: at,
                },
                Did::Started(id) => ends(id, AgentTimelineLifecycleStateV1::TurnStarted, None),
                Did::Says(words) => AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new("answer").unwrap(),
                        turn_id: turn(),
                        client_message_id: Some(message()),
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::Message {
                            role: AgentTimelineMessageRoleV1::Assistant,
                            markdown: (*words).into(),
                        },
                        created_at_ms: at,
                    },
                },
                Did::Finished(id) => ends(id, AgentTimelineLifecycleStateV1::TurnCompleted, None),
                Did::Failed(id) => ends(
                    id,
                    AgentTimelineLifecycleStateV1::TurnFailed,
                    Some("provider_error"),
                ),
                Did::Limited(id) => ends(
                    id,
                    AgentTimelineLifecycleStateV1::TurnFailed,
                    Some("usage_limit"),
                ),
                Did::Lost(id) => {
                    let lost = dure_app::CodexCloudContactLostV1::followed("It is offline.");
                    let lost = serde_json::to_string(&lost).unwrap();
                    ends(
                        id,
                        AgentTimelineLifecycleStateV1::SessionExited,
                        Some(&lost),
                    )
                }
            })
            .collect();
        let event = AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: self.binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: self.binding.runtime.clone(),
                sequence: self.sequence,
            },
            source_fingerprint: format!("event-{}", self.sequence),
            recorded_at_ms: at.max(1),
            mutations,
        };
        let conversations = watched.hosts.state.agent_conversations.service();
        conversations.commit_provider_event(&event).await.unwrap();
    }

    /// The agent's turn starts with an input from `origin`, which its
    /// provider takes.
    async fn takes(&self, watched: &Watched, origin: Option<AgentInputOriginV1>) {
        let now = i64::try_from(self.clock.load(Ordering::SeqCst)).unwrap();
        let message = AgentClientMessageIdV1::new("message").unwrap();
        let store = &watched.hosts.state.store;
        store
            .record_agent_turn_intent(
                &AgentStartTurnIntentV1 {
                    schema_version: 1,
                    interaction_session_id: self.binding.interaction_session_id.clone(),
                    runtime: self.binding.runtime.clone(),
                    turn_id: AgentTurnIdV1::new("turn").unwrap(),
                    client_message_id: message.clone(),
                    input: "Fix the build".into(),
                    requested_at_ms: now,
                },
                origin,
            )
            .await
            .unwrap();
        store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                runtime: self.binding.runtime.clone(),
                client_message_id: message,
                state: AgentTurnEffectStateV1::Accepted,
                provider_receipt: Some(json!({ "turn": "turn" })),
                updated_at_ms: now,
            })
            .await
            .unwrap();
    }

    fn agent(&self) -> &AgentIdV1 {
        &self.binding.agent_id
    }

    /// The row of the newest finished turn.
    async fn turn(&self, watched: &Watched) -> String {
        let store = &watched.hosts.state.store;
        let newest = store
            .latest_agent_turn_completed(&self.binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        format!("turn:{}", newest.sequence)
    }

    /// The event id of `episode`.
    fn event_id(&self, episode: &str) -> String {
        format!(
            "hmux:{}:{}:{}:{episode}",
            self.agent().as_str(),
            self.binding.interaction_session_id.as_str(),
            self.binding.timeline_epoch.as_str()
        )
    }

    /// The alert of `kind` to the phone `aa` about `episode`.
    fn alert(&self, kind: &str, episode: &str) -> (String, String, String) {
        ("aa".to_owned(), kind.to_owned(), self.event_id(episode))
    }
}

/// Once `came` gives something: the feed answers in its own time.
async fn once<T, F: Future<Output = Option<T>>>(what: &str, came: impl Fn() -> F) -> T {
    for _ in 0..6_000 {
        if let Some(came) = came().await {
            return came;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} never came");
}

impl Watched {
    /// What the phone was sent, once it was sent something.
    async fn told(&self) -> Vec<(String, String, String)> {
        once("an alert", || async {
            let sent = self.pushes.take();
            (!sent.is_empty()).then_some(sent)
        })
        .await
    }

    /// Once the watch heard the wait `id` of `chat`.
    async fn heard_wait(&self, chat: &Chat, id: &str) {
        let owner = self.alerting().owner;
        once("the wait", || async {
            owner
                .heard(Runtime::Chat, chat.agent().as_str())
                .filter(|heard| heard.waits.iter().any(|wait| wait == id))
        })
        .await;
    }

    /// Once the watch heard the newest finished turn of `chat`.
    async fn heard_turn(&self, chat: &Chat) {
        let turn = chat.turn(self).await;
        let owner = self.alerting().owner;
        once("the turn", || async {
            owner
                .heard(Runtime::Chat, chat.agent().as_str())
                .filter(|heard| format!("turn:{}", heard.turns) == turn)
        })
        .await;
    }

    /// Once the watch went through every chat agent there was.
    async fn went_through_the_chats(&self) {
        let owner = self.alerting().owner;
        once("the list", || async {
            owner.went_through_the_chats().then_some(())
        })
        .await;
    }

    /// Past the first look at the chat agents too: one that joins now is new.
    async fn with_chats() -> Self {
        let watched = Self::new().await;
        watched.went_through_the_chats().await;
        watched
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_chat_permission_names_an_answer_on_the_alert() {
    let watched = Watched::with_chats().await;
    let mut chat = Chat::join(&watched, "c").await;
    chat.does(&watched, &[Did::Asks("p")]).await;
    let alert = || async {
        once("a push", || async { watched.pushes.take_events().pop() })
            .await
            .1
    };
    let permission = alert().await;
    assert_eq!(
        permission["chatApproval"],
        json!({"interactionSessionId":"c-chat","requestId":"p"})
    );
    assert!(permission.get("approval").is_none());
    chat.does(&watched, &[Did::Answered("p"), Did::Wonders("q")])
        .await;
    assert!(alert().await.get("chatApproval").is_none());
    chat.does(&watched, &[Did::Answered("q"), Did::Edits("edit")])
        .await;
    let edit = alert().await;
    assert_eq!(edit["kind"], "approval");
    assert_eq!(
        edit["chatApproval"],
        json!({"interactionSessionId":"c-chat","requestId":"edit"})
    );
}

/// A permission request, a question and a failed turn each reach the phone
/// once, and two requests of one turn are two. A finished turn alerts
/// nothing by itself (#3124): it is heard.
#[tokio::test(flavor = "multi_thread")]
async fn each_episode_of_a_chat_agent_is_told_once() {
    let mut watched = Watched::with_chats().await;
    let mut chat = Chat::join(&watched, "c").await;
    chat.does(&watched, &[Did::Started("s-1"), Did::Asks("permission-1")])
        .await;
    assert_eq!(
        watched.told().await,
        [chat.alert("approval", "attention:permission-1")]
    );
    let next = [Did::Answered("permission-1"), Did::Asks("permission-2")];
    chat.does(&watched, &next).await;
    assert_eq!(
        watched.told().await,
        [chat.alert("approval", "attention:permission-2")]
    );
    let next = [Did::Answered("permission-2"), Did::Wonders("question-3")];
    chat.does(&watched, &next).await;
    assert_eq!(
        watched.told().await,
        [chat.alert("input", "attention:question-3")]
    );
    let next = [Did::Answered("question-3"), Did::Finished("f-1")];
    chat.does(&watched, &next).await;
    watched.heard_turn(&chat).await;
    assert_eq!(watched.pushes.take(), []);
    chat.does(&watched, &[Did::Started("s-2"), Did::Failed("f-2")])
        .await;
    assert_eq!(
        watched.told().await,
        [chat.alert("failure", "attention:f-2")]
    );
    watched.later(MINUTE);
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.pass().await, []);
}

/// A chat agent's request is its lead's for a minute from when the
/// conversation got it, also where the watch learns of it later. The lead may
/// be in Chat or in a terminal (#4149).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_workers_request_waits_a_minute_for_its_lead() {
    let mut watched = Watched::with_chats().await;
    let mut lead = Chat::join(&watched, "lead").await;
    let mut worker = Chat::join(&watched, "worker").await;
    started_by(&watched, "worker", "lead").await;
    let begun = watched.clock.load(Ordering::SeqCst);
    watched.later(Duration::from_secs(40));
    worker
        .did_at(&watched, &[Did::Asks("permission-1")], begun)
        .await;
    let owner = watched.alerting().owner;
    // Another agent's news after it: the watch looked at the worker by then.
    let mut plain = Chat::join(&watched, "plain").await;
    plain.does(&watched, &[Did::Asks("permission-9")]).await;
    assert_eq!(
        watched.told().await,
        [plain.alert("approval", "attention:permission-9")]
    );
    assert_eq!(watched.pass().await, []);
    watched.later(Duration::from_secs(19));
    assert_eq!(watched.pass().await, []);
    // The phone's row says so too.
    let waits =
        crate::phone_hub::lead_wait::wait_for_leads(&watched.hosts.state, Duration::from_secs(10));
    assert_eq!(waits.await, ["worker".to_owned()].into());
    assert!(!owner.was_sent(&worker.event_id("attention:permission-1")));
    watched.later(Duration::from_secs(1));
    assert_eq!(
        watched.pass().await,
        [worker.alert("approval", "attention:permission-1")]
    );

    // A lead that failed answers nothing.
    lead.does(&watched, &[Did::Started("s-1"), Did::Failed("f-1")])
        .await;
    assert_eq!(
        watched.told().await,
        [lead.alert("failure", "attention:f-1")]
    );
    let next = [Did::Answered("permission-1"), Did::Wonders("question-2")];
    worker.does(&watched, &next).await;
    assert_eq!(
        watched.told().await,
        [worker.alert("input", "attention:question-2")]
    );
}

/// The first start with a record the terminal agents alone are in, as the
/// build before this one left it: what chat agents wait on and finished then
/// was told before, by the app. The terminal agents are compared as ever.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_start_that_reads_chats_tells_nothing_old() {
    let mut watched = Watched::with_chats().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", state("e1", 1, Some(("input_required", "attention-1"))));
    assert_eq!(
        watched.pass().await,
        [alert("input", "a", "e1:attention:attention-1")]
    );
    watched.hosts.state.phone_hub.shutdown().await;
    let mut chat = Chat::join(&watched, "c").await;
    chat.does(&watched, &[Did::Finished("f-1"), Did::Asks("permission-1")])
        .await;
    let mut record: Value =
        serde_json::from_slice(&std::fs::read(watched.record()).unwrap()).unwrap();
    assert_eq!(record["seeded"], true);
    for of_chats in ["chats", "chats_seeded", "chats_current"] {
        record.as_object_mut().unwrap().remove(of_chats);
    }
    std::fs::write(watched.record(), record.to_string()).unwrap();
    watched
        .hosts
        .state
        .phone_hub
        .host(Weak::new())
        .await
        .unwrap();

    watched
        .hosts
        .show("a", state("e1", 2, Some(("input_required", "attention-2"))));
    assert_eq!(
        watched.pass().await,
        [alert("input", "a", "e1:attention:attention-2")]
    );
    watched.went_through_the_chats().await;
    watched.heard_wait(&chat, "permission-1").await;
    assert_eq!(watched.pushes.take(), []);
    let next = [Did::Answered("permission-1"), Did::Asks("permission-2")];
    chat.does(&watched, &next).await;
    assert_eq!(
        watched.told().await,
        [chat.alert("approval", "attention:permission-2")]
    );
}

/// A backend replaced by another tells what happened between the two once,
/// and nothing told before. A turn that finished between is heard, not told
/// (#3124).
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_tells_what_chats_did_between_once() {
    let mut watched = Watched::with_chats().await;
    let mut waits = Chat::join(&watched, "waits").await;
    let mut works = Chat::join(&watched, "works").await;
    waits.does(&watched, &[Did::Asks("permission-1")]).await;
    assert_eq!(
        watched.told().await,
        [waits.alert("approval", "attention:permission-1")]
    );
    works.does(&watched, &[Did::Started("s-1")]).await;
    assert_eq!(watched.pass().await, []);
    watched.hosts.state.phone_hub.shutdown().await;
    works.does(&watched, &[Did::Finished("f-1")]).await;
    let between = [Did::Answered("permission-1"), Did::Asks("permission-2")];
    waits.does(&watched, &between).await;
    watched
        .hosts
        .state
        .phone_hub
        .host(Weak::new())
        .await
        .unwrap();
    watched.read().await;
    watched.went_through_the_chats().await;
    watched.heard_turn(&works).await;
    assert_eq!(
        watched.pushes.take(),
        [waits.alert("approval", "attention:permission-2")]
    );
}

/// After a crash a wait that still stands is told, however late, and a turn
/// that finished meanwhile is no news.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_a_standing_chat_wait_is_told_and_old_turns_are_not() {
    let mut watched = Watched::with_chats().await;
    let mut waits = Chat::join(&watched, "waits").await;
    let mut works = Chat::join(&watched, "works").await;
    waits.does(&watched, &[Did::Asks("permission-1")]).await;
    assert_eq!(watched.told().await.len(), 1);
    works.does(&watched, &[Did::Finished("f-1")]).await;
    watched.heard_turn(&works).await;
    assert_eq!(watched.pushes.take(), []);
    assert_eq!(watched.pass().await, []);
    let written = std::fs::read(watched.record()).unwrap();
    watched.hosts.state.phone_hub.shutdown().await;
    std::fs::write(watched.record(), written).unwrap();
    let between = [Did::Answered("permission-1"), Did::Asks("permission-2")];
    waits.does(&watched, &between).await;
    works.does(&watched, &[Did::Finished("f-2")]).await;
    watched
        .hosts
        .state
        .phone_hub
        .host(Weak::new())
        .await
        .unwrap();
    watched.read().await;
    watched.went_through_the_chats().await;
    watched.heard_turn(&works).await;
    assert_eq!(
        watched.pushes.take(),
        [waits.alert("approval", "attention:permission-2")]
    );
}

/// A resumed conversation gains the rows of turns that ended long ago, in a
/// timeline of its own. None of them is news, and what comes after is.
#[tokio::test(flavor = "multi_thread")]
async fn history_a_conversation_gains_is_not_announced() {
    let watched = Watched::with_chats().await;
    watched.later(60 * MINUTE);
    let mut chat = Chat::join(&watched, "resumed").await;
    let long_ago = watched.clock.load(Ordering::SeqCst) - 30 * 60_000;
    let history = [Did::Finished("h-1"), Did::Finished("h-2")];
    chat.did_at(&watched, &history, long_ago).await;
    watched.heard_turn(&chat).await;
    chat.did_at(&watched, &[Did::Finished("h-3")], long_ago)
        .await;
    watched.heard_turn(&chat).await;
    assert_eq!(watched.pushes.take(), []);
    // Nor is a turn that finished now: a finished turn alerts nothing by
    // itself (#3124).
    chat.does(&watched, &[Did::Finished("f-1")]).await;
    watched.heard_turn(&chat).await;
    assert_eq!(watched.pushes.take(), []);

    // One whose last turn failed long ago shows that failure still.
    let mut failed = Chat::join(&watched, "failed").await;
    failed
        .did_at(&watched, &[Did::Failed("h-1")], long_ago)
        .await;
    watched.heard_wait(&failed, "h-1").await;
    assert_eq!(watched.pushes.take(), []);
    failed
        .does(&watched, &[Did::Started("s-2"), Did::Failed("f-2")])
        .await;
    assert_eq!(
        watched.told().await,
        [failed.alert("failure", "attention:f-2")]
    );
}

/// A chat agent seen while it starts is no known conversation yet: it may
/// still gain the history of one, whose last turn failed long ago. What it
/// fails at once it runs is told.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_failure_of_an_agent_seen_starting_is_not_announced() {
    let mut watched = Watched::hosting().await;
    watched.phone("aa", PushPreference::All);
    // Its own watch reads nothing here: the test shows the states itself.
    watched.watch.on = false;
    watched.read().await;
    watched.later(60 * MINUTE);
    let now = watched.clock.load(Ordering::SeqCst);
    let mut chat = Chat::join(&watched, "c").await;
    let clock = Arc::new({
        let clock = Arc::clone(&watched.clock);
        move || clock.load(Ordering::SeqCst)
    });
    let mut watch = Watch::new(&watched.hosts.state, clock, Arc::default());
    watch.begin(Some(watched.alerting()));
    watched
        .alerting()
        .owner
        .end_chats(ListedChats {
            agents: BTreeSet::new(),
            complete: true,
        })
        .await;
    let shows = |lifecycle, failure: Option<&str>| AgentActivityV1 {
        agent_id: chat.binding.agent_id.clone(),
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        lifecycle,
        activity: "waiting",
        attention: failure.map_or("none", |_| "error"),
        attention_id: failure.map(str::to_owned),
        attention_since_ms: None,
        compacting_since_ms: None,
        quiet_since_ms: None,
        held_until_ms: None,
        turn_failure: None,
        timeline_epoch: chat.binding.timeline_epoch.clone(),
        turn_completed_sequence: "0".to_owned(),
        background_work: None,
        reason_code: None,
        reason_check: None,
        wait_kind: None,
        cloud_turn_unconfirmed: false,
        at_limit: false,
    };
    let starting = shows(ActivityLifecycle::Starting, None);
    let old = shows(ActivityLifecycle::Running, Some("h-1"));
    let new = shows(ActivityLifecycle::Running, Some("f-2"));
    chat.did_at(&watched, &[Did::Failed("h-1")], now - 30 * 60_000)
        .await;
    watch.look_at_chat(starting).await;
    watch.look_at_chat(old).await;
    assert_eq!(watched.pushes.take(), []);
    chat.does(&watched, &[Did::Started("s-2"), Did::Failed("f-2")])
        .await;
    watch.look_at_chat(new).await;
    assert_eq!(
        watched.pushes.take(),
        [chat.alert("failure", "attention:f-2")]
    );
}

/// The screen and the watch name an episode alike, so whichever is first, the
/// phone is told it once.
#[tokio::test(flavor = "multi_thread")]
async fn the_screen_and_the_watch_tell_a_chat_episode_once() {
    let watched = Watched::with_chats().await;
    let mut chat = Chat::join(&watched, "c").await;
    let hub = &watched.hosts.state.phone_hub;
    let first = chat.event_id("attention:permission-1");
    operation(hub, ALERT, screen_alert_as("input", "c", &first)).await;
    assert_eq!(
        watched.pushes.take(),
        [chat.alert("input", "attention:permission-1")]
    );
    chat.does(&watched, &[Did::Asks("permission-1")]).await;
    watched.heard_wait(&chat, "permission-1").await;
    assert_eq!(watched.pushes.take(), []);

    let next = [Did::Answered("permission-1"), Did::Asks("permission-2")];
    chat.does(&watched, &next).await;
    assert_eq!(
        watched.told().await,
        [chat.alert("approval", "attention:permission-2")]
    );
    let second = chat.event_id("attention:permission-2");
    operation(hub, ALERT, screen_alert_as("input", "c", &second)).await;
    assert_eq!(watched.pushes.take(), []);
}

/// What the person's rules hold back of a terminal agent they hold back of a
/// chat agent too. It is heard: unmuting does not tell it later.
#[tokio::test(flavor = "multi_thread")]
async fn the_persons_rules_hold_for_chat_agents() {
    let mut watched = Watched::with_chats().await;
    let mut muted = Chat::join(&watched, "muted").await;
    let mut plain = Chat::join(&watched, "plain").await;
    let sidebar = |silent: bool| SidebarLayout {
        placements: [(
            "muted".to_owned(),
            SessionPlacement {
                desktop: "Workspace".into(),
                project: "dure".into(),
                title: "Muted".into(),
                order: 0,
                branch: None,
                presentation: Some(SessionPresentation {
                    agent_id: Some("muted".into()),
                    notifications_muted: Some(silent),
                    ..SessionPresentation::default()
                }),
            },
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    };
    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    kept.publish(sidebar(true));
    kept.screen_left();

    muted.does(&watched, &[Did::Asks("permission-1")]).await;
    watched.heard_wait(&muted, "permission-1").await;
    plain.does(&watched, &[Did::Finished("f-1")]).await;
    watched.heard_turn(&plain).await;
    assert_eq!(watched.pushes.take(), []);
    kept.publish(sidebar(false));
    assert_eq!(watched.pass().await, []);
    plain.does(&watched, &[Did::Wonders("question-2")]).await;
    assert_eq!(
        watched.told().await,
        [plain.alert("input", "attention:question-2")]
    );
}

/// The feed says a state once. What did not reach the phone is told by a
/// later pass, and once it is, never again.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_alert_that_failed_is_told_by_a_later_pass() {
    let mut watched = Watched::with_chats().await;
    let mut chat = Chat::join(&watched, "c").await;
    watched.pushes.status.store(503, Ordering::SeqCst);
    chat.does(&watched, &[Did::Asks("permission-1")]).await;
    let wait = chat.alert("approval", "attention:permission-1");
    assert_eq!(watched.told().await, std::slice::from_ref(&wait));
    watched.pushes.status.store(202, Ordering::SeqCst);
    assert_eq!(watched.pass().await, [], "too soon to try again");
    // The owner's first wait, by its own clock.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    assert_eq!(watched.pass().await, [wait]);
    watched.later(MINUTE);
    assert_eq!(watched.pass().await, []);
}

/// While an alert is on its way, what the other agents do meanwhile waits as
/// their newest state alone.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_newest_state_waits_behind_a_slow_push_service() {
    let watched = Watched::with_chats().await;
    let mut slow = Chat::join(&watched, "a-slow").await;
    let mut busy = Chat::join(&watched, "busy").await;
    let (open, mut held) = watched.pushes.hold();
    slow.does(&watched, &[Did::Asks("permission-1")]).await;
    tokio::time::timeout(MINUTE, held.recv())
        .await
        .expect("the alert reached the service");
    for (asks, answers) in [
        ("permission-1", None),
        ("permission-2", Some("permission-1")),
    ] {
        let mut next: Vec<Did> = answers.map(Did::Answered).into_iter().collect();
        next.push(Did::Asks(asks));
        busy.does(&watched, &next).await;
    }
    // Its reader has the newest one: a change after it is read later still.
    let store = &watched.hosts.state.store;
    let read = || async {
        let page = crate::agent_conversation_outcome::read_tail(store, &busy.binding, 1).await;
        page.unwrap()
            .filter(|page| page.pending_requests.len() == 1)
    };
    once("the second request", read).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    for _ in 0..2 {
        open.send(()).unwrap();
    }
    watched.heard_wait(&busy, "permission-2").await;
    *watched.pushes.gate.lock().unwrap() = None;
    assert_eq!(
        watched.pushes.take(),
        [
            slow.alert("approval", "attention:permission-1"),
            busy.alert("approval", "attention:permission-2"),
        ]
    );
}

/// The feed is open only while a phone takes alerts, and one that ended is
/// opened again by the next pass.
#[tokio::test(flavor = "multi_thread")]
async fn the_chats_are_read_only_while_a_phone_takes_alerts() {
    let mut watched = Watched::hosting().await;
    let mut chat = Chat::join(&watched, "c").await;
    chat.does(&watched, &[Did::Asks("permission-1")]).await;
    watched.read().await;
    let readers = || watched.hosts.state.agent_conversations.service().readers();
    assert_eq!(readers(), 0);
    watched.phone("aa", PushPreference::All);
    watched.read().await;
    watched.went_through_the_chats().await;
    let readers = || watched.hosts.state.agent_conversations.service().readers();
    assert_eq!(readers(), 1);
    assert_eq!(watched.pushes.take(), [], "it waited before");

    let registry = watched.alerting().registry;
    let phone = registry.load().unwrap().remove(0);
    registry.set_push(&phone.token, None).unwrap();
    watched.read().await;
    let readers = || watched.hosts.state.agent_conversations.service().readers();
    once("the feed's end", || async {
        (readers() == 0).then_some(())
    })
    .await;
}

/// The screen alerts before the push service took the phone, as just after an
/// update: nothing goes out, and the watch does not run yet. Its first look
/// takes what it finds as told before, but not what the screen could not tell.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_screen_could_not_tell_is_told_by_the_first_look() {
    let mut watched = Watched::hosting().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.add("b", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.hosts.show("b", approval("e1", 0, "attention-1"));
    let mut old = Chat::join(&watched, "old").await;
    let mut new = Chat::join(&watched, "new").await;
    old.does(&watched, &[Did::Asks("permission-1")]).await;
    new.does(&watched, &[Did::Asks("permission-1")]).await;
    let phone = watched.phone("aa", PushPreference::All);
    let registry = watched.alerting().registry;
    let wish = registry.load().unwrap().remove(0).push.unwrap();
    registry.note_registration(&phone, &wish, false).unwrap();
    let chat_wait = new.event_id("attention:permission-1");
    let host_wait = "hmux:a-session:e1:attention:attention-1".to_owned();
    for (key, event_id) in [("new", &chat_wait), ("a-session", &host_wait)] {
        let hub = &watched.hosts.state.phone_hub;
        let alert = screen_alert(key, event_id);
        assert!(hub.dispatch(ALERT, &alert).await.is_err());
    }
    assert_eq!(watched.pushes.take(), []);

    registry.note_registration(&phone, &wish, true).unwrap();
    // The owner's first wait since the screen tried, by its own clock.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    watched.read().await;
    watched.went_through_the_chats().await;
    let mut told = watched.pushes.take();
    told.sort();
    assert_eq!(
        told,
        [
            ("aa".to_owned(), "approval".to_owned(), host_wait),
            ("aa".to_owned(), "approval".to_owned(), chat_wait),
        ]
    );
    watched.heard_wait(&old, "permission-1").await;
    assert_eq!(watched.pass().await, []);
}

/// The two sources keep to their own agents: a pass over the terminals drops
/// nothing heard of a chat agent, and a list of chat agents drops nothing
/// heard of a terminal agent.
#[tokio::test(flavor = "multi_thread")]
async fn neither_source_drops_what_the_other_heard() {
    let mut watched = Watched::with_chats().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    let mut chat = Chat::join(&watched, "c").await;
    chat.does(&watched, &[Did::Asks("permission-1")]).await;
    assert_eq!(watched.told().await.len(), 1);
    assert_eq!(watched.pass().await.len(), 1);
    assert_eq!(watched.pass().await, []);
    let owner = watched.alerting().owner;
    let chats = |agents: &[&str], complete: bool| ListedChats {
        agents: agents
            .iter()
            .map(|agent| AgentIdV1::new(*agent).unwrap())
            .collect::<BTreeSet<_>>(),
        complete,
    };
    owner.end_chats(chats(&[], false)).await;
    assert!(owner.heard(Runtime::Chat, "c").is_some());
    owner.end_chats(chats(&["c"], true)).await;
    assert!(owner.heard(Runtime::Chat, "c").is_some());
    owner.end_chats(chats(&[], true)).await;
    assert_eq!(owner.heard(Runtime::Chat, "c"), None);
    assert!(owner.heard(Runtime::Terminal, "a-session").is_some());
}

/// A name too long to send is heard, and does not come back with each pass.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::disallowed_methods)] // A fixture takes fixed texts only.
async fn an_episode_with_too_long_a_name_is_let_go() {
    let mut watched = Watched::with_chats().await;
    let name = "n".repeat(150);
    let mut chat = Chat::join(&watched, &name).await;
    let request: &'static str = Box::leak("r".repeat(150).into_boxed_str());
    chat.does(&watched, &[Did::Asks(request)]).await;
    watched.heard_wait(&chat, request).await;
    assert_eq!(watched.pass().await, []);
}

/// This box's chat agents, as the backend would list them.
struct ChatList(Vec<String>);

impl dure_phone_hub::host::ChatAgents for ChatList {
    fn list(
        &self,
        _: &dure_phone_hub::layout::SidebarLayout,
        _: Duration,
    ) -> dure_phone_hub::host::ListedChats {
        dure_phone_hub::host::ListedChats {
            agents: self
                .0
                .iter()
                .map(|agent_id| dure_phone_hub::layout::ChatAgent {
                    runs_on: None,
                    agent_id: agent_id.clone(),
                    backend_profile_id: "local".into(),
                    provider_id: OTHER.into(),
                    name: None,
                    rest: None,
                    ended: false,
                })
                .collect(),
            unread: None,
        }
    }

    fn find(
        &self,
        _: &str,
        _: Duration,
    ) -> Result<Option<dure_phone_hub::layout::ChatAgent>, String> {
        Ok(None)
    }
}

impl Watched {
    /// The chat agent `name`'s row as a phone lists it.
    async fn chat_row(&self, name: &str) -> Option<SessionPresentation> {
        self.chat_row_marked(name, false).await
    }

    /// The chat agent `name`'s row as a phone lists it, said beside its
    /// state with the backend's read marks where `marked`, read as the hub
    /// reads them (`reads::marks_of`): this hub hosts no backend of its own.
    async fn chat_row_marked(&self, name: &str, marked: bool) -> Option<SessionPresentation> {
        let sessions = {
            let hosting = self.hosts.state.phone_hub.hosting.lock().await;
            let hosting = hosting.as_ref().expect("the hub hosts");
            let reads = marked.then(|| {
                Arc::new(StoreMarks {
                    store: crate::SqliteDomainStore::clone(&self.hosts.state.store),
                    runtime: tokio::runtime::Handle::current(),
                }) as Arc<dyn dure_phone_hub::agent_read::AgentReads>
            });
            dure_phone_hub::server::LocalSessions {
                reads,
                ..hosting.local_sessions(
                    Arc::new(Census(Vec::new())),
                    Arc::new(ChatList(vec![name.to_owned()])),
                    Arc::new(NoUnplacedAgents),
                    Arc::new(NoAgentRecovery),
                )
            }
        };
        let catalog: HubCatalog = tokio::task::spawn_blocking(move || sessions.catalog())
            .await
            .unwrap();
        catalog
            .chat_sessions
            .into_iter()
            .find(|row| row.agent_id == name)
            .and_then(|row| row.presentation)
    }

    /// The chat agent `name`'s row once it shows `state`: its state and
    /// activity time.
    async fn chat_row_reads(&self, name: &str, state: &str) -> (String, Option<u64>) {
        once("the chat row", || async {
            self.chat_row(name)
                .await
                .filter(|row| row.display_state.as_deref() == Some(state))
                .map(|row| (state.to_owned(), row.activity_at))
        })
        .await
    }
}

/// The hub's list says of an agent in a cloud, and of no other, that nobody
/// knows how its last turn ended, until the answer is there (#4607).
#[tokio::test(flavor = "multi_thread")]
async fn the_list_says_whose_last_cloud_turn_is_unconfirmed_until_it_is_settled() {
    let watched = Watched::with_chats().await;
    for name in ["cloud", "settled"] {
        let cloud = AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: None,
        };
        let chat = AgentSpawnLaunchPlanV1::StructuredProtocol;
        started_in(&watched, name, "lead", "codex", cloud, chat).await;
    }
    let mut cloud = Chat::join_on(&watched, "cloud", "codex").await;
    let mut settled = Chat::join_on(&watched, "settled", "codex").await;
    let mut local = Chat::join_on(&watched, "local", "codex").await;
    // Whether the row says so, once it shows `state`.
    let says = async |name: &str, state: &str| {
        once("the chat row", || async {
            watched
                .chat_row(name)
                .await
                .filter(|row| row.display_state.as_deref() == Some(state))
        })
        .await
        .cloud_turn_unconfirmed
    };

    for chat in [&mut cloud, &mut settled, &mut local] {
        chat.does(&watched, &[Did::Started("s-1")]).await;
    }
    assert_eq!(says("cloud", "working").await, Some(true));
    assert_eq!(says("settled", "working").await, Some(true));
    assert_eq!(says("local", "working").await, None);

    cloud.does(&watched, &[Did::Lost("l-1")]).await;
    settled.does(&watched, &[Did::Finished("f-1")]).await;
    local.does(&watched, &[Did::Finished("f-1")]).await;
    assert_eq!(says("settled", "waiting").await, None);
    assert_eq!(says("local", "waiting").await, None);
    assert_eq!(says("cloud", "waiting").await, Some(true));

    cloud
        .does(&watched, &[Did::Started("s-2"), Did::Finished("f-2")])
        .await;
    once("the settled turn", || async {
        let row = watched.chat_row("cloud").await?;
        row.cloud_turn_unconfirmed.is_none().then_some(())
    })
    .await;
}

/// A chat agent's row shows its state with the app closed, from the feed the
/// alert watch reads, dated by its timeline's newest committed row: a turn
/// that finished has the time of its last row, as the desktop dates it, not
/// the time the hub read it (S4 PR 5). While the watch writes the rows, the
/// rows' reader opens no feed of its own: one feed. And the store dates a
/// row from the newest rows only, newest first, as many as asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_agents_row_shows_what_the_watchs_feed_tells() {
    let mut watched = Watched::with_chats().await;
    let rows = Arc::clone(&watched.alerting().rows);
    once("the watch's feed", || async {
        rows.chats_written_by(Writer::Alerts).then_some(())
    })
    .await;
    let mut live = crate::phone_hub::LiveStates::new();
    assert_eq!(watched.chat_row("c").await, None);
    watched
        .pass
        .read(
            &watched.hosts.state,
            &mut [&mut watched.watch as &mut dyn HostReader, &mut live],
        )
        .await
        .unwrap();

    let mut chat = Chat::join(&watched, "c").await;
    chat.did_at(&watched, &[Did::Started("s-1")], 1_000_100)
        .await;
    assert_eq!(
        watched.chat_row_reads("c", "working").await,
        ("working".to_owned(), Some(1_000_100))
    );
    chat.did_at(&watched, &[Did::Finished("f-1")], 1_000_200)
        .await;
    watched.heard_turn(&chat).await;
    watched.later(MINUTE);
    assert_eq!(
        watched.chat_row_reads("c", "waiting").await,
        ("waiting".to_owned(), Some(1_000_200)),
        "the finished turn's last row, however late it is read"
    );
    assert!(!rows.chats_written_by(Writer::Rows), "a second feed");

    // Rows newer by their sequence but older by their time: the newest five
    // are read, never the one older than them.
    for id in ["s-2", "s-3", "s-4", "s-5", "s-6"] {
        chat.did_at(&watched, &[Did::Started(id)], 900_000).await;
    }
    let marks = watched
        .hosts
        .state
        .store
        .agent_timeline_tail_marks(
            &chat.binding.interaction_session_id,
            &chat.binding.timeline_epoch,
            5,
        )
        .await
        .unwrap();
    assert_eq!(
        marks
            .iter()
            .map(|mark| mark.created_at_ms)
            .collect::<Vec<_>>(),
        [900_000; 5]
    );
}

/// A backend's read marks, from its store.
struct StoreMarks {
    store: crate::SqliteDomainStore,
    runtime: tokio::runtime::Handle,
}

impl dure_phone_hub::agent_read::AgentReads for StoreMarks {
    fn mark(
        &self,
        _: &str,
        _: &str,
        _: u64,
        _: Duration,
        _: &dure_phone_hub::permission::PhonePermission,
    ) -> dure_hub_protocol::agent_read::HubAgentReadResult {
        unreachable!("a row's catalog raises no mark")
    }

    fn marks(
        &self,
        agent_ids: &[String],
        _: Duration,
    ) -> Option<dure_phone_hub::agent_read::Marks> {
        self.runtime
            .block_on(crate::phone_hub::reads::marks_of(&self.store, agent_ids))
    }
}

/// Issue #2056: with the app closed, a chat agent's row says how far it was
/// read by its backend's mark in the count its feed tells, so a result read
/// on any screen stays read on the phone. A row with no mark in that count
/// says so, and the phone goes by what it saw itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_agents_row_says_how_far_it_was_read_with_the_app_closed() {
    let mut watched = Watched::with_chats().await;
    let rows = Arc::clone(&watched.alerting().rows);
    once("the watch's feed", || async {
        rows.chats_written_by(Writer::Alerts).then_some(())
    })
    .await;
    let mut live = crate::phone_hub::LiveStates::new();
    watched
        .pass
        .read(
            &watched.hosts.state,
            &mut [&mut watched.watch as &mut dyn HostReader, &mut live],
        )
        .await
        .unwrap();
    let mut chat = Chat::join(&watched, "c").await;
    chat.did_at(&watched, &[Did::Started("s-1")], 1_000_100)
        .await;
    chat.did_at(&watched, &[Did::Finished("f-1")], 1_000_200)
        .await;
    watched.chat_row_reads("c", "waiting").await;
    let count = dure_phone_hub::row_state::chat_count(
        chat.binding.interaction_session_id.as_str(),
        chat.binding.timeline_epoch.as_str(),
    );
    let turns = watched
        .hosts
        .state
        .store
        .latest_agent_turn_completed(&chat.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap()
        .sequence;
    let turns = u64::try_from(turns).unwrap();
    let unread = dure_hub_protocol::catalog::SessionRead {
        terminal_epoch: count.clone(),
        turns,
        read_through: None,
    };
    let row = watched.chat_row_marked("c", true).await.unwrap();
    assert_eq!(row.read, Some(unread.clone()));
    assert_eq!(
        watched.chat_row("c").await.unwrap().read,
        None,
        "a host that keeps no marks says nothing of them"
    );

    // Read on the desktop: the same row reads as read.
    crate::agent_read::raise(
        &watched.hosts.state,
        &dure_app::AgentReadMarkV1 {
            agent_id: chat.agent().clone(),
            terminal_epoch: count.clone(),
            read_through: turns,
        },
    )
    .await
    .unwrap();
    let row = watched.chat_row_marked("c", true).await.unwrap();
    assert_eq!(
        row.read,
        Some(dure_hub_protocol::catalog::SessionRead {
            read_through: Some(turns),
            ..unread
        })
    );
}

/// With no phone taking alerts, the rows' reader reads the chat agents
/// itself, for a phone that asked for the catalog, and lets the alert
/// watch's feed take over once that runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_takes_no_alerts_reads_its_chat_agents_rows() {
    let mut watched = Watched::hosting().await;
    watched
        .alerting()
        .registry
        .register("phone".into())
        .unwrap();
    let mut chat = Chat::join(&watched, "c").await;
    let mut live = crate::phone_hub::LiveStates::new();
    assert_eq!(watched.chat_row("c").await, None, "nobody asked yet");
    watched
        .pass
        .read(
            &watched.hosts.state,
            &mut [&mut live as &mut dyn HostReader],
        )
        .await
        .unwrap();
    let rows = Arc::clone(&watched.alerting().rows);
    once("the rows' own feed", || async {
        rows.chats_written_by(Writer::Rows).then_some(())
    })
    .await;
    chat.did_at(&watched, &[Did::Started("s-1")], 1_000_100)
        .await;
    assert_eq!(
        watched.chat_row_reads("c", "working").await,
        ("working".to_owned(), Some(1_000_100))
    );
    drop(live);
    once("the feed's end", || async {
        (!rows.chats_written_by(Writer::Rows)).then_some(())
    })
    .await;
    assert_eq!(watched.chat_row("c").await, None, "no feed tells it");
}

#[tokio::test(flavor = "multi_thread")]
async fn grouped_limit_on_chat_replaces_the_individual_phone_approvals() {
    let mut watched = Watched::hosting().await;
    let phone = watched.phone("aa", PushPreference::All);
    watched.hosts.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);
    let mut chat = Chat::join(&watched, "one").await;
    chat.does(&watched, &[Did::Started("s"), Did::Limited("f")])
        .await;
    let mut peer = Chat::join(&watched, "two").await;
    peer.does(&watched, &[Did::Started("s"), Did::Limited("f")])
        .await;
    let alerting = watched.alerting();
    alerting
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    let state = Arc::new(watched.hosts.state);
    let (_, mut events) = state.phone_hub.notices.join().unwrap();
    let now = 1_000_000;
    assert!(owns_limit(&state, chat.agent(), &chat.event_id("attention:f"), now).await);
    assert!(!owns_limit(&state, peer.agent(), &chat.event_id("attention:f"), now).await);

    let mut watch = Watch::new(&state, Arc::new(|| 1_000_000), Arc::default());
    watch.backend = Arc::downgrade(&state);
    watch.begin(Some(alerting.clone()));
    alerting
        .owner
        .end_chats(ListedChats {
            agents: BTreeSet::new(),
            complete: true,
        })
        .await;
    watch.include_opening_chats().await;
    assert_eq!(watched.pushes.take(), []);
    watch.limits.announce(&state, now).await;
    let event = events.try_recv().unwrap();
    assert!(
        event.id.starts_with("w."),
        "group tap would open the representative session"
    );
    assert_eq!(
        event.text,
        "2 agents stopped. This account is at its usage limit."
    );
    assert!(events.try_recv().is_err());
    let sent = once("the phone message", || async {
        let sent = watched.pushes.take();
        (!sent.is_empty()).then_some(sent)
    })
    .await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "message");
    assert_eq!(sent[0].2, format!("notify:{}", event.id));
    let read = |to: &str| {
        state
            .phone_hub
            .notices
            .store
            .answer(&event.id, to, std::time::Instant::now())
    };
    assert_eq!(read(&phone).limit_count, Some(2));
    assert_eq!(read("other").limit_count, None);
    // The phone gets what the text says, for its own words.
    assert_eq!(
        serde_json::to_value(read(&phone).limit_facts).unwrap(),
        serde_json::json!({ "window": "usage" })
    );
    assert_eq!(read("other").limit_facts, None);
}

/// A server's limit notice carries its facts to the phone, for one agent and
/// a group. Facts this build can't read, or that don't fit the words, leave
/// the text: they never cost the alert.
#[tokio::test(flavor = "multi_thread")]
async fn a_relayed_limits_facts_reach_the_phone_or_leave_its_text() {
    use crate::phone_hub::notices;
    let mut watched = Watched::hosting().await;
    let phone = watched.phone("aa", PushPreference::All);
    watched
        .alerting()
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    let one = "It stopped. Studio is at its weekly limit for Fable. It resets in 4 days. It waits until you give it work.";
    let group = "2 agents stopped. Studio is at its weekly limit for Fable. It resets in 4 days. They go on when it resets.";
    let facts = |waiting: u16| {
        serde_json::json!({
            "account": "Studio", "window": "weekly", "scope": { "name": "Fable" },
            "resets_at_ms": 1_800_000_000_000_i64, "waiting": waiting,
        })
    };
    let mut unknown = facts(0);
    unknown["window"] = "monthly".into();
    for (at, (text, count, sent, kept)) in [
        (one, None::<u16>, facts(0), true),
        (group, Some(2), facts(2), true),
        (one, None, unknown, false),
        (one, None, serde_json::json!("weekly"), false),
        (one, None, facts(2), false),
        (group, None, facts(1), false),
    ]
    .into_iter()
    .enumerate()
    {
        // Each case has the whole pace of a computer's notices.
        watched.hosts.state.phone_hub.notices = notices::Notices::new(watched.home.path(), true);
        let state = &watched.hosts.state;
        let mut origin = serde_json::json!({
            "server": format!("Build box {at}"), "notice": format!("n.{at}"),
            "key": "agent-there", "limitFacts": sent,
        });
        if let Some(count) = count {
            origin["limitCount"] = serde_json::json!(count);
        }
        let request = serde_json::json!({ "schemaVersion": 1, "text": text, "origin": origin });
        let answer = notices::dispatch(state, notices::NOTIFY, &request)
            .await
            .unwrap();
        let id = answer["notice"].as_str().unwrap();
        let private = state
            .phone_hub
            .notices
            .store
            .answer(id, &phone, std::time::Instant::now());
        assert_eq!(
            serde_json::to_value(&private.limit_facts).unwrap(),
            if kept { sent } else { serde_json::Value::Null },
            "{at}"
        );
        assert_eq!(private.limit_count, count);
        assert!(
            matches!(private.status, dure_hub_protocol::notice::NoticeStatus::Found { text: said, .. } if said == text)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relayed_group_keeps_its_count_on_the_private_read_only() {
    use crate::phone_hub::notices;
    let mut watched = Watched::hosting().await;
    let phone = watched.phone("aa", PushPreference::All);
    watched.hosts.state.phone_hub.notices = notices::Notices::new(watched.home.path(), true);
    watched
        .alerting()
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    let state = &watched.hosts.state;
    let mut request = serde_json::json!({
        "schemaVersion": 1, "text": "2 agents stopped. Studio is at its usage limit.",
        "origin": {"server":"Build box","notice":"n.1","key":"agent-there","limitCount":2}
    });
    for count in [0, 1, 3, 65536] {
        request["origin"]["limitCount"] = count.into();
        assert!(
            notices::dispatch(state, notices::NOTIFY, &request)
                .await
                .is_err()
        );
    }
    request["origin"]["limitCount"] = 2.into();
    let answer = notices::dispatch(state, notices::NOTIFY, &request)
        .await
        .unwrap();
    let id = answer["notice"].as_str().unwrap();
    assert!(id.starts_with("w."), "{answer}");
    let private = state
        .phone_hub
        .notices
        .store
        .answer(id, &phone, std::time::Instant::now());
    assert_eq!(private.limit_count, Some(2));
    assert!(
        matches!(private.status, dure_hub_protocol::notice::NoticeStatus::Found {
        server: Some(server), key: Some(key), ..
    } if server == "Build box" && key == "agent-there")
    );
    assert_eq!(
        notices::dispatch(state, notices::NOTIFY, &request)
            .await
            .unwrap()["notice"],
        id
    );
    let sent = once("relayed group", || async {
        let sent = watched.pushes.take_events();
        (!sent.is_empty()).then_some(sent)
    })
    .await;
    assert_eq!(
        sent,
        [(
            "aa".to_owned(),
            serde_json::json!({
                "kind": "message", "sessionId": "agent-there", "notice": id, "eventId": format!("notify:{id}")
            })
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grouped_limit_on_chat_survives_an_unavailable_lookup_without_a_new_turn() {
    let mut watched = Watched::hosting().await;
    watched.hosts.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);
    let mut chat = Chat::join(&watched, "one").await;
    chat.does(&watched, &[Did::Started("s"), Did::Limited("f")])
        .await;
    let state = Arc::new(watched.hosts.state);
    let (_, mut events) = state.phone_hub.notices.join().unwrap();
    let mut watch = Watch::new(&state, Arc::new(|| 1_000_000), Arc::default());
    watch.backend = Arc::downgrade(&state);
    watch.begin(None);

    // The feed delivers the committed failure once while its lookup fails.
    let mut unavailable = FakeHosts::new().await.state;
    unavailable.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);
    unavailable.store.close().await;
    let unavailable = Arc::new(unavailable);
    watch.backend = Arc::downgrade(&unavailable);
    watch.include_opening_chats().await;
    assert!(watch.untold.contains_key(chat.agent()));
    assert!(events.try_recv().is_err());

    watch.backend = Arc::downgrade(&state);
    watch.tell_chats_again().await;
    watch.limits.announce(&state, 1_000_000).await;
    assert_eq!(
        events.try_recv().unwrap().text,
        "It stopped. This account is at its usage limit."
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_chat_input_alerts_the_desktop_and_the_phone_once() {
    use crate::phone_hub::notices::{self, Notices};
    for (looks_at_it, listens) in [(false, true), (true, true), (false, false)] {
        let mut watched = Watched::hosting().await;
        let phone = watched.phone("aa", PushPreference::All);
        watched.hosts.state.phone_hub.notices = Notices::new(watched.home.path(), true);
        watched
            .hosts
            .state
            .phone_hub
            .notices
            .hold_phones_for(Duration::ZERO);
        let mut person = Chat::join(&watched, "person").await;
        let mut other = Chat::join(&watched, "other").await;
        let mut muted = Chat::join(&watched, "muted").await;
        let mute = dure_app::AgentMuteV1 {
            agent_id: muted.agent().clone(),
            muted: true,
        };
        let state = &watched.hosts.state;
        state.agent_mutes.set(mute, false).await.unwrap();
        assert_eq!(
            state.phone_hub.notices.record.answers_since(999_000).await,
            999_000
        );
        let typed = Some(AgentInputOriginV1::Person);
        for (chat, origin) in [
            (&mut person, typed),
            (&mut other, None),
            (&mut muted, typed),
        ] {
            chat.takes(&watched, origin).await;
            let answered = [
                Did::Started("s"),
                Did::Says("The build is fixed.\nThe cause was a path."),
                Did::Finished("f"),
            ];
            chat.does(&watched, &answered).await;
        }
        let state = Arc::new(watched.hosts.state);
        state.phone_hub.shutdown().await;
        state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
        let alerting = state.phone_hub.alerting().unwrap();
        let rules = dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        };
        alerting.owner.follow_rules(rules);
        let mut apps = listens.then(|| state.phone_hub.notices.join().unwrap());

        let mut watch = Watch::new(&state, Arc::new(|| 1_000_000), Arc::default());
        watch.backend = Arc::downgrade(&state);
        watch.begin(Some(alerting.clone()));
        watch.include_opening_chats().await;
        let mut ids = Vec::new();
        if let Some((subscriber, events)) = &mut apps {
            for _ in 0..2 {
                let told = tokio::time::timeout(Duration::from_secs(10), events.recv());
                let event = told.await.expect("the desktop is told").unwrap();
                assert_eq!(event.text, "The build is fixed.");
                let from = event.sender.unwrap().agent_id;
                assert_ne!(&from, other.agent());
                let visible = looks_at_it && &from == person.agent();
                let desktop = if visible {
                    json!({ "status": "not_sent", "reason": "visible" })
                } else {
                    json!({ "status": "shown" })
                };
                let receipt = json!({
                    "schemaVersion": 1,
                    "notice": event.id,
                    "subscriber": subscriber,
                    "desktop": desktop,
                });
                notices::dispatch(&state, notices::RECEIPT, &receipt)
                    .await
                    .unwrap();
                ids.push((from, event.id));
            }
        }
        let mut sent = Vec::new();
        if !looks_at_it {
            sent = once("the push", || async {
                let sent = watched.pushes.take_events();
                (!sent.is_empty()).then_some(sent)
            })
            .await;
        }
        watch.end(true).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        sent.extend(watched.pushes.take_events());
        assert_eq!(sent.len(), usize::from(!looks_at_it), "{sent:?}");
        if let Some((_, events)) = &mut apps {
            assert!(events.try_recv().is_err());
        }
        let Some((_, push)) = sent.first() else {
            continue;
        };
        assert_eq!(push["kind"], "message");
        assert!(!push.to_string().contains("build"), "{push}");
        let id = push["eventId"]
            .as_str()
            .unwrap()
            .strip_prefix("notify:")
            .unwrap();
        if listens {
            assert!(ids.contains(&(person.agent().clone(), id.to_owned())));
        }
        let read = state
            .phone_hub
            .notices
            .store
            .answer(id, &phone, std::time::Instant::now());
        let read = serde_json::to_value(read).unwrap();
        assert_eq!(read["text"], "The build is fixed.");
        assert_eq!(
            read["reply"],
            json!({"interactionSessionId":person.binding.interaction_session_id})
        );
        assert!(push.get("reply").is_none() && !push.to_string().contains("person-chat"));
    }
}

/// Phone-side suppression and override rules for answer alerts (#3242):
/// 1. The asking phone reads the answer after the turn finishes -> quiet.
/// 2. It left the chat before the turn finished -> rings.
/// 3. A second phone that did not read the answer -> still rings.
/// 4. A prompt from a phone with the pane visible on the desktop -> rings.
/// 5. A prompt from the desktop with the pane visible on the desktop -> quiet.
#[tokio::test(flavor = "multi_thread")]
async fn phone_reading_and_prompt_origin_control_answer_pushes() {
    use crate::phone_hub::notices::{self, Notices};

    #[derive(Clone, Copy)]
    struct Case {
        name: &'static str,
        from_phone: bool,
        desktop_visible: bool,
        /// Phone `aa` read timestamp relative to turn finish (`Some(0)` = after finish, `Some(-1)` = before finish).
        phone_a_read_delta: Option<i64>,
        phone_a_terminal_open: bool,
        pair_second_phone: bool,
        expected_tokens: &'static [&'static str],
    }

    for case in [
        Case {
            name: "asking phone reads answer (quiet)",
            from_phone: true,
            desktop_visible: false,
            phone_a_read_delta: Some(0),
            phone_a_terminal_open: false,
            pair_second_phone: false,
            expected_tokens: &[],
        },
        Case {
            name: "asking phone left chat before end (rings)",
            from_phone: true,
            desktop_visible: false,
            phone_a_read_delta: Some(-1),
            phone_a_terminal_open: false,
            pair_second_phone: false,
            expected_tokens: &["aa"],
        },
        Case {
            name: "asking phone reads answer while second phone rings",
            from_phone: true,
            desktop_visible: false,
            phone_a_read_delta: Some(0),
            phone_a_terminal_open: false,
            pair_second_phone: true,
            expected_tokens: &["bb"],
        },
        Case {
            name: "phone with open terminal is quiet while second phone rings",
            from_phone: false,
            desktop_visible: false,
            phone_a_read_delta: None,
            phone_a_terminal_open: true,
            pair_second_phone: true,
            expected_tokens: &["bb"],
        },
        Case {
            name: "prompt from phone with desktop pane visible still rings phone",
            from_phone: true,
            desktop_visible: true,
            phone_a_read_delta: Some(-500),
            phone_a_terminal_open: false,
            pair_second_phone: false,
            expected_tokens: &["aa"],
        },
        Case {
            name: "prompt from desktop with desktop pane visible silences phone",
            from_phone: false,
            desktop_visible: true,
            phone_a_read_delta: None,
            phone_a_terminal_open: false,
            pair_second_phone: false,
            expected_tokens: &[],
        },
    ] {
        let mut watched = Watched::hosting().await;
        let phone_a = watched.phone("aa", PushPreference::All);
        let _phone_b = case
            .pair_second_phone
            .then(|| watched.phone("bb", PushPreference::All));
        watched.hosts.state.phone_hub.notices = Notices::new(watched.home.path(), true);
        watched
            .hosts
            .state
            .phone_hub
            .notices
            .hold_phones_for(Duration::ZERO);
        let mut person = Chat::join(&watched, "person").await;
        let state = &watched.hosts.state;
        assert_eq!(
            state.phone_hub.notices.record.answers_since(999_000).await,
            999_000
        );
        let started_at = watched.clock.load(Ordering::SeqCst) as i64;
        if case.from_phone {
            state
                .phone_hub
                .notices
                .store
                .activity()
                .record_prompt_at(person.agent().as_str(), started_at);
        }
        person
            .takes(&watched, Some(AgentInputOriginV1::Person))
            .await;
        person
            .does(
                &watched,
                &[
                    Did::Started("s"),
                    Did::Says("The build is fixed.\nDetails."),
                    Did::Finished("f"),
                ],
            )
            .await;
        let finished_at = watched.clock.load(Ordering::SeqCst) as i64;
        if let Some(delta) = case.phone_a_read_delta {
            state.phone_hub.notices.store.activity().record_read_at(
                &phone_a,
                person.agent().as_str(),
                finished_at + delta,
            );
        }
        let terminal_handle = case.phone_a_terminal_open.then(|| {
            state
                .phone_hub
                .notices
                .store
                .activity()
                .open_terminal(&phone_a, person.agent().as_str())
        });

        let state = Arc::new(watched.hosts.state);
        state.phone_hub.shutdown().await;
        state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
        let alerting = state.phone_hub.alerting().unwrap();
        alerting
            .owner
            .follow_rules(dure_phone_hub::alerts::AlertRules {
                agent_messages: true,
            });
        let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();

        let mut watch = Watch::new(&state, Arc::new(|| 1_000_000), Arc::default());
        watch.backend = Arc::downgrade(&state);
        watch.begin(Some(alerting));
        watch.include_opening_chats().await;

        let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("the desktop is told")
            .unwrap();
        let desktop = if case.desktop_visible {
            json!({ "status": "not_sent", "reason": "visible" })
        } else {
            json!({ "status": "shown" })
        };
        let receipt = json!({
            "schemaVersion": 1,
            "notice": event.id,
            "subscriber": subscriber,
            "desktop": desktop,
        });
        notices::dispatch(&state, notices::RECEIPT, &receipt)
            .await
            .unwrap();

        let mut sent = Vec::new();
        if !case.expected_tokens.is_empty() {
            sent = once("the expected phone push", || async {
                let batch = watched.pushes.take_events();
                (!batch.is_empty()).then_some(batch)
            })
            .await;
        }
        watch.end(true).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        sent.extend(watched.pushes.take_events());
        if let Some(handle) = terminal_handle {
            state
                .phone_hub
                .notices
                .store
                .activity()
                .close_terminal(handle);
        }

        let mut got_tokens: Vec<&str> = sent.iter().map(|(token, _)| token.as_str()).collect();
        got_tokens.sort_unstable();
        assert_eq!(got_tokens, case.expected_tokens, "{}", case.name);
    }
}

/// A Chat answer alert carries the exact read-mark count
/// (`<interaction session>:<timeline epoch>`, `turn_completed_sequence`) on the
/// desktop feed, and omits it from the push payload (#5689).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_answer_alert_carries_the_chat_read_mark_count_and_omits_it_from_push() {
    use crate::phone_hub::notices::{self, Notices};
    use dure_hub_protocol::notice::NoticeTurn;

    let mut watched = Watched::hosting().await;
    let phone = watched.phone("aa", PushPreference::All);
    watched.hosts.state.phone_hub.notices = Notices::new(watched.home.path(), true);
    watched
        .hosts
        .state
        .phone_hub
        .notices
        .hold_phones_for(Duration::ZERO);
    let mut chat = Chat::join(&watched, "person").await;
    assert_eq!(
        watched
            .hosts
            .state
            .phone_hub
            .notices
            .record
            .answers_since(999_000)
            .await,
        999_000
    );
    chat.takes(&watched, Some(AgentInputOriginV1::Person)).await;
    chat.does(
        &watched,
        &[
            Did::Started("s-1"),
            Did::Says("The build is fixed.\nDetails."),
            Did::Finished("f-1"),
        ],
    )
    .await;
    let expected_turns = u64::try_from(
        watched
            .hosts
            .state
            .store
            .latest_agent_turn_completed(&chat.binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap()
            .sequence,
    )
    .unwrap();
    let expected_epoch = dure_phone_hub::row_state::chat_count(
        chat.binding.interaction_session_id.as_str(),
        chat.binding.timeline_epoch.as_str(),
    );

    let state = Arc::new(watched.hosts.state);
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    let alerting = state.phone_hub.alerting().unwrap();
    alerting
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();

    let mut watch = Watch::new(&state, Arc::new(|| 1_000_000), Arc::default());
    watch.backend = Arc::downgrade(&state);
    watch.begin(Some(alerting));
    watch.include_opening_chats().await;

    let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("the desktop is told")
        .unwrap();
    assert_eq!(event.text, "The build is fixed.");
    assert_eq!(
        event.turn,
        Some(NoticeTurn {
            terminal_epoch: expected_epoch.clone(),
            turns: expected_turns,
        })
    );

    // Raising the Chat agent's read mark with the exact count carried by the
    // alert succeeds without clamping.
    let stored = crate::agent_read::raise(
        &state,
        &dure_app::AgentReadMarkV1 {
            agent_id: chat.agent().clone(),
            terminal_epoch: expected_epoch.clone(),
            read_through: expected_turns,
        },
    )
    .await
    .unwrap();
    assert_eq!(stored.mark.terminal_epoch, expected_epoch);
    assert_eq!(stored.mark.read_through, expected_turns);

    let receipt = json!({
        "schemaVersion": 1,
        "notice": event.id,
        "subscriber": subscriber,
        "desktop": { "status": "shown" },
    });
    notices::dispatch(&state, notices::RECEIPT, &receipt)
        .await
        .unwrap();
    let sent = once("the push", || async {
        let sent = watched.pushes.take_events();
        (!sent.is_empty()).then_some(sent)
    })
    .await;
    watch.end(true).await;

    let (_, push) = sent.first().unwrap();
    assert!(push.get("turn").is_none(), "{push}");
    assert!(
        !push.to_string().contains("person-timeline"),
        "push payload must not include chat timeline epoch: {push}"
    );
    let read = state
        .phone_hub
        .notices
        .store
        .answer(&event.id, &phone, std::time::Instant::now());
    let read = serde_json::to_value(read).unwrap();
    assert_eq!(
        read["turn"],
        json!({"terminalEpoch": expected_epoch, "turns": expected_turns})
    );
}
