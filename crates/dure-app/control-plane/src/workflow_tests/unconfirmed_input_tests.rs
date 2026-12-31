//! The local command provider takes an input before its acknowledgement is lost.
//! An unconfirmed receipt is not permission to deliver those words again.
use super::*;
use crate::phone_hub::personal_route::{Route, Runtimes, pass};
use crate::workflow_tests::team_personal_tests as personal;

#[path = "deleted_message_words_tests.rs"]
mod deleted_message_words;

#[tokio::test]
async fn a_lost_acknowledgement_drain_never_queues_or_replays_the_input() {
    let chat = Chat::working().await;
    assert_eq!(chat.conversation.binding.provider_id.as_str(), "codex");
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("lost-ack").await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider
        .lost_acknowledgement
        .store(true, Ordering::SeqCst);
    let binding = &chat.conversation.binding;
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .is_err()
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(
        chat.queue().await.is_empty(),
        "a lost acknowledgement must not enqueue a replay"
    );
    let effect = chat
        .state
        .store
        .agent_input_effect(
            &binding.interaction_session_id,
            &AgentClientMessageIdV1::new("lost-ack").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Failed);
    assert_eq!(
        effect.provider_receipt.unwrap()["errorCode"],
        "agent_conversation_turn_unconfirmed"
    );
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .unwrap()
            .is_none()
    );
    replace_runtime(&chat.state, binding, chat.provider.clone()).await;
    let recovered = chat.page().await.binding;
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(&recovered)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    // A new send is the person's choice, independent of the uncertain ID.
    chat.provider
        .lost_acknowledgement
        .store(false, Ordering::SeqCst);
    assert_eq!(
        chat.delivered("manual-resend").await,
        went("started", "manual-resend")
    );
    assert_eq!(chat.provider.heard(), [TEXT, TEXT]);
}

#[tokio::test]
async fn work_keeps_the_lost_acknowledgement_visible_even_with_an_old_fallback() {
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.state
        .phone_hub
        .host(std::sync::Weak::new())
        .await
        .unwrap();
    let notes = personal::notes(&chat.state).await;
    let principal = personal::add(&chat.state, binding.agent_id.as_str(), &notes).await;
    let mut post = personal::post(&notes, TEXT, "work-lost-ack");
    if let dure_team::host::Command::Post { mentions, .. } = &mut post {
        mentions.push(principal.clone());
    }
    personal::command(&chat.state, None, &post).await.unwrap();
    let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1);
    let id = AgentClientMessageIdV1::new(&queued[0]).unwrap();
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider
        .lost_acknowledgement
        .store(true, Ordering::SeqCst);
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .is_err()
    );
    for old_fallback in [false, true] {
        if old_fallback {
            // Seed the same extra input that the old backend wrote.
            let effect = chat
                .state
                .store
                .agent_input_effect(&binding.interaction_session_id, &id)
                .await
                .unwrap()
                .unwrap();
            let fallback_id = dure_app::refused_steer_queue_id(id.as_str());
            let fallback = AgentStartTurnIntentV1 {
                client_message_id: AgentClientMessageIdV1::new(&fallback_id).unwrap(),
                turn_id: AgentTurnIdV1::new(&fallback_id).unwrap(),
                ..effect.intent
            };
            chat.state
                .store
                .enqueue_agent_turn(&fallback, None)
                .await
                .unwrap();
        }
        let read = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert_eq!(
            read["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"],
            "delivery.unconfirmed",
            "{read}"
        );
        let progress =
            crate::phone_hub::personal_delivery::read_chat_input(&chat.state, binding, id.as_str())
                .await
                .unwrap();
        assert_eq!(progress.effect.unwrap().intent.client_message_id, id);
        assert!(chat.queue().await.is_empty());
    }
    assert_eq!(chat.provider.heard().len(), 1);
    chat.provider
        .lost_acknowledgement
        .store(false, Ordering::SeqCst);
    let mut resend = personal::post(&notes, TEXT, "work-manual-resend");
    if let dure_team::host::Command::Post { mentions, .. } = &mut resend {
        mentions.push(principal);
    }
    personal::command(&chat.state, None, &resend).await.unwrap();
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    assert_eq!(chat.provider.heard().len(), 2);
}

/// The person's Work message that waited in the queue and whose steer got no
/// answer shows in Work as unconfirmed, by what Work already reads of a
/// message's delivery (#4301), and the conversation says so under it.
#[tokio::test]
async fn work_shows_a_queued_message_whose_steer_got_no_answer_as_unconfirmed() {
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.state
        .phone_hub
        .host(std::sync::Weak::new())
        .await
        .unwrap();
    let notes = personal::notes(&chat.state).await;
    let principal = personal::add(&chat.state, binding.agent_id.as_str(), &notes).await;
    let mut post = personal::post(&notes, TEXT, "work-no-answer");
    if let dure_team::host::Command::Post { mentions, .. } = &mut post {
        mentions.push(principal);
    }
    personal::command(&chat.state, None, &post).await.unwrap();
    let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    assert!(drained.await.is_err());
    let read = personal::query(&chat.state, None, &personal::latest(&notes))
        .await
        .unwrap();
    assert_eq!(
        read["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"], "delivery.unconfirmed",
        "{read}"
    );
    assert_eq!(chat.provider.heard().len(), 1);
    assert!(chat.queue().await.is_empty());
    assert_eq!(said_unconfirmed(&chat).await, queued);
}

/// The person's direct conversation with a Chat agent in Work, and what its
/// row in the list says.
struct Listed {
    chat: Chat,
    dm: dure_team::id::ResourceId,
    opened: crate::team::Opened,
}

impl Listed {
    /// With a turn running that takes nothing in its middle.
    async fn working() -> Self {
        let chat = Chat::working().await;
        chat.provider.lacks_steering.store(true, Ordering::SeqCst);
        chat.state
            .phone_hub
            .host(std::sync::Weak::new())
            .await
            .unwrap();
        let agent = &chat.conversation.binding.agent_id;
        let direct = personal::request(
            &chat.state,
            "team.personal_open",
            json!({ "schemaVersion": 1, "agentId": agent }),
        )
        .await
        .unwrap();
        let dm = serde_json::from_value(direct["conversation"].clone()).unwrap();
        let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
        Self { chat, dm, opened }
    }

    /// The person writes, and the message goes on to the agent.
    async fn write(&self, id: &str) {
        let post = personal::post(&self.dm, TEXT, id);
        personal::command(&self.chat.state, None, &post)
            .await
            .unwrap();
        pass(
            &self.chat.state,
            &self.opened,
            &mut Route::default(),
            &Runtimes,
        )
        .await
        .unwrap();
    }

    async fn timeline(&self) -> Value {
        personal::query(&self.chat.state, None, &personal::latest(&self.dm))
            .await
            .unwrap()["answer"]["with"]
            .clone()
    }

    async fn row(&self) -> Value {
        let list = crate::workflow_tests::kept_notice_tests::recent(&self.chat.state).await;
        list["items"][0].clone()
    }

    /// Whether the row says that a message is unconfirmed, that the agent
    /// has them all, or that the person took them back.
    async fn says(&self) -> [bool; 3] {
        let row = self.row().await;
        [
            "messagesUnconfirmed",
            "messagesReceived",
            "messagesWithdrawn",
        ]
        .map(|fact| row.get(fact).is_some())
    }

    /// The person deletes their message `seq`, and the route passes.
    async fn delete(&self, seq: u64) {
        let delete = dure_team::host::Command::Delete {
            conversation: self.dm.clone(),
            seq,
            signed: None,
        };
        let done = personal::command(&self.chat.state, None, &delete)
            .await
            .unwrap();
        assert_eq!(done["reply"]["reply"], "done", "{done}");
        pass(
            &self.chat.state,
            &self.opened,
            &mut Route::default(),
            &Runtimes,
        )
        .await
        .unwrap();
    }

    /// Their message `seq` goes from the conversation only, as a backend
    /// deleted one before a delete took it out of the agent's queue.
    async fn delete_only(&self, seq: u64) {
        let state = &self.chat.state;
        let (opened, home) = crate::phone_hub::personal_ops::opened(state, None)
            .await
            .unwrap();
        let delete = dure_team::host::Command::Delete {
            conversation: self.dm.clone(),
            seq,
            signed: None,
        };
        let person = crate::team::Who::Person {
            present: Default::default(),
        };
        let done = opened.run(&home, person, delete).await.unwrap();
        assert!(matches!(done, crate::team::Decided::Done(_)));
        pass(state, &self.opened, &mut Route::default(), &Runtimes)
            .await
            .unwrap();
    }

    /// The number of the conversation's newest message.
    async fn newest(&self) -> u64 {
        self.row().await["newest"]["seq"].as_u64().unwrap()
    }
}

#[tokio::test]
async fn work_confirms_each_live_input_without_reading_or_replaying_the_queue() {
    let mut listed = Listed::working().await;
    let chat = &mut listed.chat;
    let before = chat.conversation.message(
        "other",
        AgentTimelineMessageRoleV1::Assistant,
        "Unrelated work",
    );
    chat.conversation.commit(&chat.state, vec![before]).await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    for index in 1..=6 {
        listed.write(&format!("question-{index}")).await;
    }
    listed
        .chat
        .provider
        .lacks_steering
        .store(true, Ordering::SeqCst);
    listed.write("queued").await;
    let page = listed.timeline().await;
    assert_eq!(
        page["messages"][6]["notDelivered"][0]["limit"],
        "agent.step"
    );
    assert_eq!(page["receipts"][6], json!({"seq": 7, "status": "sent"}));
    assert!(page.get("progress").is_none());
    for seq in 1..=6 {
        assert_eq!(
            page["receipts"][seq - 1],
            json!({"seq": seq, "status": "sent", "inSession": true})
        );
    }
    assert_eq!(listed.timeline().await["receipts"], page["receipts"]);
    let chat = &mut listed.chat;
    for step in 0..=crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS {
        let update = chat.conversation.message(
            &format!("update-{step}"),
            AgentTimelineMessageRoleV1::Assistant,
            "Private session note",
        );
        chat.conversation.commit(&chat.state, vec![update]).await;
    }
    let page = listed.timeline().await;
    assert!(page["progress"]["activityAtMs"].is_i64());
    assert!(page["progress"].get("summary").is_none());
    for seq in 1..=6 {
        assert_eq!(
            page["receipts"][seq - 1],
            json!({"seq": seq, "status": "read"})
        );
    }
    assert_eq!(page["receipts"][6], json!({"seq": 7, "status": "sent"}));
    assert_eq!(
        listed
            .opened
            .reply_status(listed.dm.clone())
            .await
            .unwrap()
            .unwrap()
            .read,
        0
    );
    assert_eq!(listed.chat.provider.heard().len(), 6);
    assert_eq!(listed.chat.queue().await.len(), 1);
}

#[tokio::test]
async fn an_unreadable_input_or_retraction_omits_only_its_own_receipt() {
    use crate::phone_hub::personal_route::mention_ids;
    for retract in [false, true] {
        let listed = Listed::working().await;
        let chat = &listed.chat;
        chat.provider.lacks_steering.store(false, Ordering::SeqCst);
        listed.write("first").await;
        if retract {
            listed.delete(1).await;
        }
        listed.write("second").await;
        let delivery = listed
            .opened
            .message_deliveries(listed.dm.clone(), vec![1])
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.retracted() == retract)
            .unwrap();
        let ids = mention_ids(&listed.opened.organization, &delivery.id);
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(chat.state.store.database_path()),
        )
        .await
        .unwrap();
        let changed = sqlx::query(
            "UPDATE agent_turn_effects SET intent_json = '{}'
             WHERE interaction_session_id = ?1 AND client_message_id = ?2",
        )
        .bind(chat.conversation.binding.interaction_session_id.as_str())
        .bind(ids.input_id)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        pool.close().await;
        let page = listed.timeline().await;
        assert_eq!(
            page["receipts"],
            json!([
                {"seq": 2, "status": "sent", "inSession": true}
            ]),
            "{page}"
        );
        if retract {
            assert_eq!(page["agentDeliveries"][0]["retractionTaken"], false);
        }
    }
}

#[tokio::test]
async fn work_drops_live_confirmation_on_edit_cancellation_or_runtime_change() {
    for ending in ["edit", "cancel", "replace"] {
        let mut listed = Listed::working().await;
        listed
            .chat
            .provider
            .lacks_steering
            .store(false, Ordering::SeqCst);
        listed.write("first").await;
        assert_eq!(listed.timeline().await["receipts"][0]["inSession"], true);
        let chat = &mut listed.chat;
        match ending {
            "edit" => {
                let edit = dure_team::host::Command::Edit {
                    conversation: listed.dm.clone(),
                    seq: 1,
                    body: "Changed words".into(),
                    signed: None,
                };
                personal::command(&chat.state, None, &edit).await.unwrap();
            }
            "cancel" => {
                let stop = chat
                    .conversation
                    .lifecycle("stop", AgentTimelineLifecycleStateV1::TurnCanceled);
                chat.conversation.commit(&chat.state, vec![stop]).await;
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
        let page = listed.timeline().await;
        assert_eq!(
            page["receipts"][0],
            json!({"seq": 1, "status": "sent"}),
            "{ending}"
        );
        assert!(page.get("progress").is_none(), "{ending}");
        assert_eq!(listed.chat.provider.heard().len(), 1);
    }
}

/// The Work list's row says so where nobody knows whether the agent has
/// something the person wrote since it last wrote (#4301). It said that
/// their message waits, and Dure gives no such message again by itself. A
/// later message of theirs does not hide it, whether that one waits or the
/// agent has it. What the agent writes ends it, also a turn's own reply
/// that answers neither message. The row says it too of what was being
/// handed over when its provider went away (#3633).
#[tokio::test]
async fn the_work_list_says_that_a_message_since_the_last_answer_is_unconfirmed() {
    use dure_app::AgentQueuedTurnStore as _;
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    listed.write("first").await;
    assert_eq!(chat.queue().await.len(), 1);
    // It waits in the agent's queue: the row says nothing of its delivery.
    assert_eq!(listed.says().await, [false; 3]);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    assert!(drained.await.is_err());
    let unconfirmed = listed.row().await;
    assert_eq!(unconfirmed["messagesUnconfirmed"], true, "{unconfirmed}");
    assert_eq!(listed.says().await, [true, false, false], "{unconfirmed}");

    // A later message that waits in the queue.
    chat.provider.unanswered.store(false, Ordering::SeqCst);
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    listed.write("second").await;
    assert_eq!(chat.queue().await.len(), 1);
    assert_eq!(listed.says().await, [true, false, false]);
    // The agent has that one: the row still doesn't say that it has all.
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();
    assert!(chat.queue().await.is_empty());
    assert_eq!(listed.says().await, [true, false, false]);

    // The agent writes: its turn's own reply, which answers only what that
    // turn took in at its start, so neither message. The row stops saying
    // it, and does not start again when the person writes next.
    let agent = Some(binding.agent_id.as_str());
    let reply = format!("reply-{}-0", "0".repeat(64));
    let answer = personal::post(&listed.dm, "got it", &reply);
    personal::command(&chat.state, agent, &answer)
        .await
        .unwrap();
    assert_eq!(listed.says().await, [false; 3]);
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    listed.write("third").await;
    assert_eq!(chat.queue().await.len(), 1);
    assert_eq!(listed.says().await, [false; 3]);
    // The agent has it: of what they wrote since the last answer it has two.
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();
    assert_eq!(listed.says().await, [false, true, false]);

    // The next one waits, and then its hand-over is being made: it still
    // waits while its provider can answer. Once that provider is gone,
    // nobody knows whether it arrived (#3633), as the conversation says
    // under it.
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    listed.write("fourth").await;
    assert_eq!(chat.queue().await.len(), 1);
    assert_eq!(listed.says().await, [false; 3]);
    let (store, session) = (&chat.state.store, &binding.interaction_session_id);
    store
        .prepare_queued_agent_steer(session, &binding.runtime, now_ms().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(listed.says().await, [false; 3]);
    let runtimes = &chat.state.agent_conversation_runtimes;
    assert!(runtimes.retire(session, &binding.runtime).unwrap());
    assert_eq!(listed.says().await, [true, false, false]);
}

/// What the person deleted says nothing in the list, as the conversation
/// says nothing under it. The row read the delivery of the conversation's
/// newest message whatever had become of that message. It kept saying that
/// nobody knows whether it arrived, on top and counted, or that it waits,
/// of one that was gone (#3633). One thing the row still says of such a
/// message: that it waits, while it is still on its way to the agent. A
/// delete takes it out of the agent's own queue, as "take back" does, so
/// that it is on its way only where a delete left it there.
#[tokio::test]
async fn the_work_list_says_nothing_of_a_message_the_person_deleted() {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    // One whose hand-over got no answer.
    listed.write("first").await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    assert!(drained.await.is_err());
    assert_eq!(listed.says().await, [true, false, false]);
    listed.delete(listed.newest().await).await;
    assert_eq!(listed.says().await, [false, false, true]);

    // One the route had not handed on is given to nobody.
    chat.provider.unanswered.store(false, Ordering::SeqCst);
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    let post = personal::post(&listed.dm, TEXT, "not-handed");
    personal::command(&chat.state, None, &post).await.unwrap();
    assert_eq!(listed.says().await, [false; 3]);
    listed.delete(listed.newest().await).await;
    assert!(chat.queue().await.is_empty());
    assert_eq!(listed.says().await, [false, false, true]);

    // One in the agent's queue leaves it, as when the person takes it back:
    // no later turn starts with it, and the row is quiet at once.
    listed.write("queued").await;
    assert_eq!(chat.queue().await.len(), 1);
    listed.delete(listed.newest().await).await;
    assert!(chat.queue().await.is_empty());
    assert_eq!(listed.says().await, [false, false, true]);

    // One that a delete left in the queue is still on its way there: the
    // row says that it waits, until the agent has it.
    listed.write("left-queued").await;
    listed.delete_only(listed.newest().await).await;
    assert_eq!(chat.queue().await.len(), 1);
    assert_eq!(listed.says().await, [false; 3]);
    // A later one that is given to nobody does not hide it.
    let post = personal::post(&listed.dm, TEXT, "behind-it");
    personal::command(&chat.state, None, &post).await.unwrap();
    listed.delete(listed.newest().await).await;
    assert_eq!(chat.queue().await.len(), 1);
    assert_eq!(listed.says().await, [false; 3]);
    let heard = chat.provider.heard().len();
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();
    // The agent was given that one only, not the one the delete took back.
    assert_eq!(chat.provider.heard().len(), heard + 1);
    assert_eq!(listed.says().await, [false, false, true]);
}

/// What the person wrote before a message they deleted still counts: the
/// row goes on saying that nobody knows whether the earlier one arrived.
#[tokio::test]
async fn the_work_list_reads_on_behind_a_message_the_person_deleted() {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    listed.write("first").await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    assert!(drained.await.is_err());
    chat.provider.unanswered.store(false, Ordering::SeqCst);
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    listed.write("second").await;
    listed.delete_only(listed.newest().await).await;
    assert_eq!(listed.says().await, [true, false, false]);
    // The agent has the deleted one by now: still the earlier one's word.
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();
    assert_eq!(listed.says().await, [true, false, false]);
}

/// A deleted message starts no later turn under another ID either. What
/// waits of it again after a turn that ended without reading it, and what
/// the person sent again as an edit, leave the queue with it, and nothing
/// else of theirs does: not another message, and not the notice of a cut
/// turn that gives several messages again as one input (#3633).
#[tokio::test]
async fn a_deleted_message_leaves_the_queue_under_every_id() {
    use dure_app::AgentQueuedTurnStore as _;
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    listed.write("taken").await;
    let (gone, queue) = (listed.newest().await, chat.queue().await);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();

    let (store, session) = (&chat.state.store, &binding.interaction_session_id);
    let first = AgentClientMessageIdV1::new(&queue[0]).unwrap();
    let taken = store.agent_input_effect(session, &first).await;
    let taken = taken.unwrap().unwrap().intent;
    let edit = format!("{}1", dure_app::edited_input_prefix(first.as_str()));
    let copy = dure_app::refused_steer_queue_id(first.as_str());
    // A copy that a turn took and gave back waits under one more second ID.
    let its_copy = dure_app::refused_steer_queue_id(&copy);
    for again in [copy, its_copy, edit] {
        let again = AgentStartTurnIntentV1 {
            client_message_id: AgentClientMessageIdV1::new(&again).unwrap(),
            turn_id: AgentTurnIdV1::new(&again).unwrap(),
            ..taken.clone()
        };
        store.enqueue_agent_turn(&again, None).await.unwrap();
    }
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    listed.write("another").await;
    assert_eq!(chat.queue().await.len(), 4);

    listed.delete(gone).await;
    let left = chat.queue().await;
    // The deleted message had already been taken by a turn, so its stale retry
    // and edit copies leave the queue while its single retraction notice queues
    // beside the unrelated later message.
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(
        left.iter().all(|id| !id.starts_with(first.as_str())),
        "{left:?}"
    );
    let retraction = store
        .inspect_agent_input(session, &AgentClientMessageIdV1::new(&left[1]).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(
        retraction.intent().input.contains("took message 1 back"),
        "{:?}",
        retraction.intent().input
    );

    let notice = dure_app::refused_steer_queue_id(&left[0]);
    let several = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new(&notice).unwrap(),
        turn_id: AgentTurnIdV1::new(&notice).unwrap(),
        input: dure_app::cut_notice_with_messages(&["another", "one more"]),
        ..taken.clone()
    };
    store.enqueue_agent_turn(&several, None).await.unwrap();
    listed.delete(listed.newest().await).await;
    assert_eq!(chat.queue().await, [left[1].clone(), notice]);
}

/// Nor does one that is deleted while the route hands it on: the route
/// reads the message once more when its agent's queue has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_deleted_while_it_is_handed_on_leaves_the_queue() {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let post = personal::post(&listed.dm, TEXT, "on-its-way");
    personal::command(&chat.state, None, &post).await.unwrap();
    let delete = dure_team::host::Command::Delete {
        conversation: listed.dm.clone(),
        seq: listed.newest().await,
        signed: None,
    };
    let state = Arc::clone(&chat.state);
    *chat.provider.before_steer.lock().unwrap() = Some(Box::new(move || {
        let deleted = personal::command(&state, None, &delete);
        let done =
            tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(deleted));
        assert_eq!(done.unwrap()["reply"]["reply"], "done");
    }));
    pass(
        &chat.state,
        &listed.opened,
        &mut Route::default(),
        &Runtimes,
    )
    .await
    .unwrap();
    assert!(chat.provider.before_steer.lock().unwrap().is_none());
    assert!(chat.queue().await.is_empty());
    assert_eq!(listed.says().await, [false, false, true]);
    let deliveries = listed
        .opened
        .message_deliveries(listed.dm.clone(), vec![1])
        .await
        .unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(
        deliveries[0].state,
        dure_team::conversation::DeliveryState::Cancelled
    );
}

/// A message deleted while a turn holds it cannot be taken back from that
/// turn, and a turn that ends without reading it gave it back: it waited
/// again, deleted (#4937). The delete now leaves it withdrawn under its
/// second ID, where it would wait, so what gives it back queues nothing.
#[tokio::test]
async fn a_message_deleted_while_a_turn_holds_it_does_not_wait_again() {
    use dure_app::AgentQueuedTurnStore as _;
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    listed.write("taken").await;
    let (gone, queue) = (listed.newest().await, chat.queue().await);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();
    assert!(chat.queue().await.is_empty());

    listed.delete(gone).await;

    let (store, session) = (&chat.state.store, &binding.interaction_session_id);
    let first = AgentClientMessageIdV1::new(&queue[0]).unwrap();
    let taken = store.agent_input_effect(session, &first).await;
    let again = dure_app::refused_steer_queue_id(first.as_str());
    let again = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new(&again).unwrap(),
        turn_id: AgentTurnIdV1::new(&again).unwrap(),
        ..taken.unwrap().unwrap().intent
    };
    let conversations = &chat.state.agent_conversations;
    let withdrawn = conversations.input_state(session, &again.client_message_id);
    assert_eq!(
        withdrawn.await.unwrap(),
        crate::agent_conversation_api::InputState::Canceled
    );
    // The turn ends without reading it and gives it back.
    let given_back = store.enqueue_agent_turn(&again, None).await.unwrap();
    assert_eq!(given_back.state, dure_app::AgentQueuedTurnStateV1::Canceled);
    assert!(chat.queue().await.is_empty());
}

/// The row says it too of a message its provider took and ended without
/// reading. The person's Resume queues such a message again under a second
/// ID, as after a cut turn, and it begins the next turn. Where the answer
/// to that is lost, nobody knows whether the message arrived: what the
/// first try proved says nothing of it (#3633). The row said that the
/// agent has it, and the conversation that its delivery is unconfirmed.
#[tokio::test]
async fn the_work_list_says_that_a_message_given_again_is_unconfirmed() {
    use dure_app::AgentQueuedTurnStore as _;
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    listed.write("taken").await;
    let queue = chat.queue().await;
    assert_eq!(queue.len(), 1);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let drained = chat.state.agent_conversations.start_queued_turn(binding);
    drained.await.unwrap().unwrap();
    assert_eq!(listed.says().await, [false, true, false]);

    // It waits again under its second ID, on the runtime that replaced the
    // one of the cut turn.
    let (store, session) = (&chat.state.store, &binding.interaction_session_id);
    let first = AgentClientMessageIdV1::new(&queue[0]).unwrap();
    let taken = store.agent_input_effect(session, &first).await;
    let again = dure_app::refused_steer_queue_id(first.as_str());
    let again = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new(&again).unwrap(),
        turn_id: AgentTurnIdV1::new(&again).unwrap(),
        ..taken.unwrap().unwrap().intent
    };
    store.enqueue_agent_turn(&again, None).await.unwrap();
    replace_runtime(&chat.state, binding, chat.provider.clone()).await;
    assert_eq!(listed.says().await, [false; 3]);

    // It begins the next turn, and the answer to that is lost.
    chat.provider
        .lost_acknowledgement
        .store(true, Ordering::SeqCst);
    let binding = chat.page().await.binding;
    let begun = chat.state.agent_conversations.start_queued_turn(&binding);
    assert!(begun.await.is_err());
    assert_eq!(chat.provider.heard().len(), 2);
    assert_eq!(listed.says().await, [true, false, false]);
    let read = personal::query(&chat.state, None, &personal::latest(&listed.dm))
        .await
        .unwrap();
    assert_eq!(
        read["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"], "delivery.unconfirmed",
        "{read}"
    );
}

/// What the conversation keeps of the steer that carried the input `id`.
async fn steer_error(chat: &Chat, id: &str) -> String {
    let effect = chat
        .state
        .store
        .agent_input_effect(
            &chat.conversation.binding.interaction_session_id,
            &AgentClientMessageIdV1::new(id).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Failed);
    effect.provider_receipt.unwrap()["errorCode"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// A local provider may have taken a steer that left Dure and got no answer
/// (#4301). Whoever sent the message is told that it is unconfirmed, and
/// nothing gives it to the agent again.
#[tokio::test]
async fn a_sent_message_whose_steer_got_no_answer_is_unconfirmed() {
    let chat = Chat::working().await;
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    assert_eq!(
        chat.delivered_twice("no-answer").await,
        went("unconfirmed", "no-answer")
    );
    assert_eq!(
        steer_error(&chat, "no-answer").await,
        "agent_conversation_turn_unconfirmed"
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(chat.queue().await.is_empty());
    let binding = &chat.conversation.binding;
    let next = chat.state.agent_conversations.start_queued_turn(binding);
    assert!(next.await.unwrap().is_none());
    assert_eq!(chat.provider.heard(), [TEXT]);
}

/// Nobody would send Dure's own input again, so the same steer stays a
/// refusal there: the input waits in the queue for the next turn.
#[tokio::test]
async fn dures_own_input_whose_steer_got_no_answer_is_queued_again() {
    let chat = Chat::working().await;
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    let intent = chat.intent("own-input", TEXT);
    let conversations = &chat.state.agent_conversations;
    for _ in 0..2 {
        conversations.deliver_input(&intent, None).await.unwrap();
        assert_eq!(chat.provider.heard(), [TEXT]);
        assert_eq!(
            chat.queue().await,
            [dure_app::refused_steer_queue_id("own-input")]
        );
    }
    assert_eq!(steer_error(&chat, "own-input").await, "steer_unanswered");
}

/// The messages under which the conversation says that their delivery
/// could not be confirmed.
async fn said_unconfirmed(chat: &Chat) -> Vec<String> {
    let rows = chat.page().await.rows.into_iter();
    rows.filter(|row| {
        matches!(&row.item.body, dure_app::AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    })
    .map(|row| row.item.client_message_id.unwrap().to_string())
    .collect()
}

/// A message that waited in the queue joins the running turn after its
/// sender was answered. Nobody waits for that steer, and a local provider
/// may have taken it (#4301): it is unconfirmed, nothing gives it to the
/// agent again, and the conversation says so under the message. So it is
/// for the person's own message and for one a client sent, such as another
/// agent's `dure send`.
#[tokio::test]
async fn a_queued_message_whose_steer_got_no_answer_is_unconfirmed() {
    for origin in [Some(AgentInputOriginV1::Person), None] {
        let chat = Chat::working().await;
        chat.provider.lacks_steering.store(true, Ordering::SeqCst);
        chat.expect_queued("waited", TEXT, origin).await;
        chat.provider.lacks_steering.store(false, Ordering::SeqCst);
        chat.provider.unanswered.store(true, Ordering::SeqCst);
        let binding = &chat.conversation.binding;
        let drained = chat.state.agent_conversations.start_queued_turn(binding);
        assert!(drained.await.is_err());
        assert_eq!(
            steer_error(&chat, "waited").await,
            "agent_conversation_turn_unconfirmed",
            "{origin:?}"
        );
        assert_eq!(chat.provider.heard(), [TEXT]);
        assert!(chat.queue().await.is_empty(), "{origin:?}");
        assert_eq!(said_unconfirmed(&chat).await, ["waited"], "{origin:?}");
        let next = chat.state.agent_conversations.start_queued_turn(binding);
        assert!(next.await.unwrap().is_none());
        assert_eq!(chat.provider.heard(), [TEXT]);
    }
}

/// Dure's own input that waited in the queue stays a refusal there too:
/// nobody would send it again, so it waits again for the next turn.
#[tokio::test]
async fn dures_own_queued_input_whose_steer_got_no_answer_is_queued_again() {
    let chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    let intent = chat.intent("own-waited", TEXT);
    let conversations = &chat.state.agent_conversations;
    conversations.deliver_input(&intent, None).await.unwrap();
    assert_eq!(chat.queue().await, ["own-waited"]);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider.unanswered.store(true, Ordering::SeqCst);
    let binding = &chat.conversation.binding;
    assert!(conversations.start_queued_turn(binding).await.is_err());
    assert_eq!(steer_error(&chat, "own-waited").await, "steer_unanswered");
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert_eq!(
        chat.queue().await,
        [dure_app::refused_steer_queue_id("own-waited")]
    );
    assert!(said_unconfirmed(&chat).await.is_empty());
}

/// A provider that says itself that it could not confirm Dure's own queued
/// input leaves it as it was: unconfirmed, nothing queued, and no line in
/// the conversation, which has no sender to tell.
#[tokio::test]
async fn dures_own_queued_input_its_provider_left_unconfirmed_says_nothing() {
    let chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    let intent = chat.intent("own-lost", TEXT);
    let conversations = &chat.state.agent_conversations;
    conversations.deliver_input(&intent, None).await.unwrap();
    assert_eq!(chat.queue().await, ["own-lost"]);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider
        .lost_acknowledgement
        .store(true, Ordering::SeqCst);
    let binding = &chat.conversation.binding;
    assert!(conversations.start_queued_turn(binding).await.is_err());
    assert_eq!(
        steer_error(&chat, "own-lost").await,
        "agent_conversation_turn_unconfirmed"
    );
    assert!(chat.queue().await.is_empty());
    assert!(said_unconfirmed(&chat).await.is_empty());
}

#[tokio::test]
async fn an_unanswered_local_queue_dispatch_reads_as_unconfirmed_after_replacement() {
    use dure_app::AgentQueuedTurnStore as _;
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("interrupted").await;
    chat.state
        .store
        .prepare_queued_agent_steer(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    replace_runtime(&chat.state, binding, chat.provider.clone()).await;
    assert_eq!(
        chat.delivered_twice("interrupted").await,
        went("unconfirmed", "interrupted")
    );
    assert!(chat.provider.heard().is_empty());
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn team_retraction_waits_for_chat_to_take_the_queued_message() {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    listed.write("queued").await;
    let waiting = chat.queue().await;
    listed.delete_only(listed.newest().await).await;
    assert_eq!(chat.queue().await, waiting);
    assert_eq!(listed.says().await, [false; 3]);
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.state
        .agent_conversations
        .start_queued_turn(&chat.conversation.binding)
        .await
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        pass(
            &chat.state,
            &listed.opened,
            &mut Route::default(),
            &Runtimes,
        )
        .await
        .unwrap();
    }
    let heard = chat.provider.heard();
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[0].contains(TEXT));
    assert!(heard[1].contains("took message 1 back"));
}

#[tokio::test]
async fn team_edits_replace_queued_chat_input_even_after_a_refused_steer() {
    use dure_app::AgentQueuedTurnStore as _;
    for refused in [false, true] {
        let listed = Listed::working().await;
        let chat = &listed.chat;
        if refused {
            chat.provider.lacks_steering.store(false, Ordering::SeqCst);
            *chat.provider.refusal.lock().unwrap() = Some("steer_unsupported");
        }
        listed.write("original").await;
        let [original] = &chat.queue().await[..] else {
            panic!("one queued")
        };
        assert_eq!(original.ends_with("-queued"), refused);
        for body in ["intermediate", "newest"] {
            let edit = dure_team::host::Command::Edit {
                conversation: listed.dm.clone(),
                seq: 1,
                body: body.into(),
                signed: None,
            };
            personal::command(&chat.state, None, &edit).await.unwrap();
            pass(
                &chat.state,
                &listed.opened,
                &mut Route::default(),
                &Runtimes,
            )
            .await
            .unwrap();
            let page = chat
                .state
                .store
                .read_queued_agent_turns(&chat.conversation.binding.interaction_session_id, 0)
                .await
                .unwrap();
            assert_eq!(page.inputs.len(), 1);
            let kept = chat
                .state
                .store
                .inspect_agent_input(
                    &chat.conversation.binding.interaction_session_id,
                    &page.inputs[0].client_message_id,
                )
                .await
                .unwrap()
                .unwrap();
            assert!(kept.intent().input.contains(body));
            assert!(!kept.intent().input.contains("changed message"));
        }
    }
}

#[tokio::test]
async fn team_chat_receives_one_correction_after_a_concurrent_handoff_then_one_retraction() {
    use dure_team::host::Command;
    let listed = Listed::working().await;
    let chat = &listed.chat;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let confirms = Arc::new(Semaphore::new(0));
    *chat.provider.confirms.lock().unwrap() = Some(confirms.clone());
    let edit = Command::Edit {
        conversation: listed.dm.clone(),
        seq: 1,
        body: "Run the tests instead".into(),
        signed: None,
    };
    let change = async {
        while chat.provider.heard().is_empty() {
            tokio::task::yield_now().await;
        }
        let changing = personal::command(&chat.state, None, &edit);
        let finish = async {
            tokio::task::yield_now().await;
            confirms.add_permits(3);
        };
        let (changed, _) = tokio::join!(changing, finish);
        changed.unwrap();
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::join!(listed.write("original"), change);
    })
    .await
    .expect("the provider and the edit make progress");
    let deliver = || async {
        pass(
            &chat.state,
            &listed.opened,
            &mut Route::default(),
            &Runtimes,
        )
        .await
        .unwrap();
    };
    deliver().await;
    let delete = Command::Delete {
        conversation: listed.dm.clone(),
        seq: 1,
        signed: None,
    };
    personal::command(&chat.state, None, &delete).await.unwrap();
    deliver().await;
    deliver().await;
    let heard = chat.provider.heard();
    assert_eq!(heard.len(), 3, "{heard:?}");
    assert!(heard[0].contains(TEXT));
    assert!(heard[1].contains("changed message 1") && heard[1].contains("Run the tests instead"));
    assert!(heard[2].contains("took message 1 back"));
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn a_withdrawn_intermediate_edit_still_retracts_the_taken_original() {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    listed.write("first").await;
    assert_eq!(chat.provider.heard().len(), 1);
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    personal::command(
        &chat.state,
        None,
        &dure_team::host::Command::Edit {
            conversation: listed.dm.clone(),
            seq: 1,
            body: "Other words".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    let route = || async {
        pass(
            &chat.state,
            &listed.opened,
            &mut Route::default(),
            &Runtimes,
        )
        .await
        .unwrap();
    };
    route().await;
    let [edit] = &chat.queue().await[..] else {
        panic!("one waiting edit")
    };
    listed.delete_only(1).await;
    chat.state
        .agent_conversations
        .cancel_queued(&AgentCancelQueuedTurnV1 {
            schema_version: 1,
            interaction_session_id: chat.conversation.binding.interaction_session_id.clone(),
            client_message_id: AgentClientMessageIdV1::new(edit.as_str()).unwrap(),
            notice_revision: None,
        })
        .await
        .unwrap();
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        route().await;
    }
    let heard = chat.provider.heard();
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[1].contains("took message 1 back"));
}

#[tokio::test]
async fn a_retraction_stays_queued_for_a_working_chat_agent_and_is_given_once() {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    listed.write("taken").await;
    assert_eq!(chat.provider.heard().len(), 1);

    // While the agent works and cannot be steered, deleting the read message
    // queues the retraction once and later route passes leave it there.
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    listed.delete(1).await;
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1, "{queued:?}");
    for _ in 0..2 {
        pass(
            &chat.state,
            &listed.opened,
            &mut Route::default(),
            &Runtimes,
        )
        .await
        .unwrap();
    }
    assert_eq!(chat.queue().await, queued);

    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.state
        .agent_conversations
        .start_queued_turn(binding)
        .await
        .unwrap()
        .unwrap();
    pass(
        &chat.state,
        &listed.opened,
        &mut Route::default(),
        &Runtimes,
    )
    .await
    .unwrap();
    let heard = chat.provider.heard();
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[1].contains("took message 1 back"), "{heard:?}");
    assert!(chat.queue().await.is_empty());
}

#[tokio::test]
async fn an_edited_then_deleted_message_leaves_no_old_words_under_any_id() {
    use dure_app::AgentQueuedTurnStore as _;
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    listed.write("original").await;
    let [first] = &chat.queue().await[..] else {
        panic!("one queued original");
    };
    let first = AgentClientMessageIdV1::new(first).unwrap();
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.state
        .agent_conversations
        .start_queued_turn(binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chat.provider.heard().len(), 1);

    // A retry copy of the earlier version waits under a second ID, and an edit
    // waits in the queue too. Deleting removes every old version and leaves
    // only the retraction.
    let (store, session) = (&chat.state.store, &binding.interaction_session_id);
    let taken = store
        .agent_input_effect(session, &first)
        .await
        .unwrap()
        .unwrap()
        .intent;
    let retry_id = dure_app::refused_steer_queue_id(first.as_str());
    let retry = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new(&retry_id).unwrap(),
        turn_id: AgentTurnIdV1::new(&retry_id).unwrap(),
        ..taken
    };
    store.enqueue_agent_turn(&retry, None).await.unwrap();

    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    personal::command(
        &chat.state,
        None,
        &dure_team::host::Command::Edit {
            conversation: listed.dm.clone(),
            seq: 1,
            body: "Updated words that must not arrive".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    pass(
        &chat.state,
        &listed.opened,
        &mut Route::default(),
        &Runtimes,
    )
    .await
    .unwrap();
    assert_eq!(chat.queue().await.len(), 2);

    listed.delete(1).await;
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1, "{queued:?}");
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.state
        .agent_conversations
        .start_queued_turn(binding)
        .await
        .unwrap()
        .unwrap();
    let heard = chat.provider.heard();
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[1].contains("took message 1 back"), "{heard:?}");
    assert!(
        !heard[1].contains("Updated words") && !heard[1].contains(TEXT),
        "{heard:?}"
    );
    assert!(chat.queue().await.is_empty());
}
