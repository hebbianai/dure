//! Automatic replies use real personal stores; completed provider turns
//! are fixtures here. Provider execution is covered by the runtime smoke.
use super::*;
use crate::agent_final_response::turn::{Completed, Input};
use crate::phone_hub::personal_replies::answer;
use dure_app::{
    AgentClientMessageIdV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineMutationV1, AgentTurnIdV1,
};
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::Range;
use dure_team::host::Query;

async fn direct(mentioned: &Mentioned) -> ResourceId {
    let reply = command(
        &mentioned.state,
        None,
        &Command::OpenDm {
            with: mentioned.agent.clone(),
            via: None,
        },
    )
    .await
    .unwrap();
    serde_json::from_value(reply["reply"]["id"].clone()).unwrap()
}

async fn post(
    mentioned: &Mentioned,
    conversation: &ResourceId,
    agent: Option<&str>,
    id: &str,
    body: &str,
) -> u64 {
    command(
        &mentioned.state,
        agent,
        &Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: body.to_owned(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: client(id),
            ask: None,
            answers: None,
            signed: None,
        },
    )
    .await
    .unwrap()["reply"]["seq"]
        .as_u64()
        .unwrap()
}

async fn completed(
    mentioned: &Mentioned,
    conversation: &ResourceId,
    seqs: Vec<u64>,
    key: &str,
) -> Completed {
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), seqs)
        .await
        .unwrap();
    let inputs = deliveries
        .into_iter()
        .map(|delivery| Input {
            taken: true,
            client_message_id: Some(mention_ids(&opened.organization, &delivery.id).input_id),
            origin: InputOrigin::Unattributed,
        })
        .collect();
    Completed {
        key: key.into(),
        started_at_ms: Some(0),
        finished_at_ms: None,
        inputs,
        inputs_complete: true,
        response: Some("The final answer".into()),
        chat_turn_id: Some(dure_app::AgentTurnIdV1::new(key).unwrap()),
        initial_prompt_digest: None,
    }
}

async fn reply(mentioned: &Mentioned, turn: &Completed) -> bool {
    answer(
        &mentioned.state,
        &mentioned.opened().await,
        &mentioned.home(),
        &AgentIdV1::new(AGENT).unwrap(),
        turn,
    )
    .await
    .unwrap()
}

async fn messages(mentioned: &Mentioned, conversation: &ResourceId) -> Value {
    super::super::team_personal_tests::query(
        &mentioned.state,
        None,
        &Query::Messages {
            conversation: conversation.clone(),
            range: Range::Latest,
            limit: 200,
        },
    )
    .await
    .unwrap()["answer"]["with"]["messages"]
        .clone()
}

async fn read_marks(mentioned: &Mentioned, conversation: &ResourceId) -> (u64, u64) {
    let mut marks = Vec::new();
    for agent in [Some(AGENT), None] {
        let read = super::super::team_personal_tests::query(
            &mentioned.state,
            agent,
            &Query::Recent {
                kinds: vec![dure_team::conversation::ConversationKind::Dm],
                after: None,
                limit: 50,
            },
        )
        .await
        .unwrap();
        let item = read["answer"]["with"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["conversation"] == conversation.as_str())
            .unwrap();
        marks.push(item["lastReadSeq"].as_u64().unwrap());
    }
    (marks[0], marks[1])
}

#[tokio::test]
async fn a_restarted_turn_answers_its_received_stretch_once_and_leaves_a_late_message() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "first", "One thought").await;
    let second = post(&mentioned, &conversation, None, "second", "Its second line").await;
    let turn = completed(
        &mentioned,
        &conversation,
        vec![first, second],
        "provider-turn-1",
    )
    .await;
    let late = post(&mentioned, &conversation, None, "late", "A later thought").await;
    // Hosting is restarted while the same provider turn is still in flight.
    mentioned.restart().await;
    assert!(reply(&mentioned, &turn).await);
    mentioned.restart().await;
    assert!(!reply(&mentioned, &turn).await);
    let kept = messages(&mentioned, &conversation).await;
    let kept = kept.as_array().expect("a message page");
    assert_eq!(kept.len(), 4);
    assert_eq!(kept[3]["body"], "The final answer");
    assert!(
        kept[3]["clientId"]
            .as_str()
            .unwrap()
            .ends_with(&format!("-{second}"))
    );
    let waiting = mentioned
        .opened()
        .await
        .reply_candidates(mentioned.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap();
    assert_eq!(
        waiting
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        [late]
    );
    let opened = mentioned.opened().await;
    assert!(
        opened
            .person_message(conversation.clone(), first)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        opened
            .person_message(conversation.clone(), late)
            .await
            .unwrap()
            .is_some()
    );
    let page = super::super::team_personal_tests::query(
        &mentioned.state,
        None,
        &Query::Messages {
            conversation,
            range: Range::Latest,
            limit: 200,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page["answer"]["with"]["receipts"],
        json!([
            { "seq": first, "status": "answered" },
            { "seq": second, "status": "answered" },
            { "seq": late, "status": "sent" },
        ])
    );
}

#[tokio::test]
async fn an_agents_own_word_during_the_turn_suppresses_its_automatic_reply() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "first", "A question").await;
    let mut turn = completed(&mentioned, &conversation, vec![first], "provider-turn-1").await;
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "said",
        "I have answered",
    )
    .await;
    let later = post(&mentioned, &conversation, None, "later", "One more part").await;
    let later_turn = completed(&mentioned, &conversation, vec![later], "provider-turn-1").await;
    turn.inputs.extend(later_turn.inputs);
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn an_empty_final_response_posts_nothing() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "first", "A question").await;
    let mut turn = completed(&mentioned, &conversation, vec![seq], "provider-turn-1").await;
    turn.response = Some(String::new());
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_personal_receipt_is_read_only_after_the_agent_observes_its_message() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "question", "A question").await;
    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    mentioned
        .pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    // Handing the wake to a terminal does not claim the model read it.
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), vec![seq])
        .await
        .unwrap();
    let ids = mention_ids(&opened.organization, &deliveries[0].id);
    parent_message(&mentioned.state, &mentioned.context, &ids.interaction_id).await;
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    super::super::inbox_digest_tests::worker_read(
        &mentioned.state,
        &mentioned.context,
        "read-personal-input",
        &json!(0),
        128,
        None,
    )
    .await;
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "read" }]));
}

#[tokio::test]
async fn an_agents_conversation_read_mark_counts_as_read_but_the_persons_does_not() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "read-in-cli",
        "Read this recent message",
    )
    .await;
    let mark = Command::MarkRead {
        conversation: conversation.clone(),
        seq,
    };
    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    command(&mentioned.state, None, &mark).await.unwrap();
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    command(&mentioned.state, Some(AGENT), &mark).await.unwrap();
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "read" }]));
}

#[tokio::test]
async fn chat_acceptance_stays_sent_until_the_completed_turn_proves_read() {
    let mut mentioned = Mentioned::start().await;
    let (mut chat, provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "receipt-agent",
        "Receipt agent",
        "receipt-conversation",
        "receipt-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "receipt-agent", &mentioned.notes).await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "chat-receipt",
        "A question",
    )
    .await;
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), vec![seq])
        .await
        .unwrap();
    let ids = mention_ids(&opened.organization, &deliveries[0].id);
    let intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("receipt-turn").unwrap(),
        client_message_id: AgentClientMessageIdV1::new(ids.input_id).unwrap(),
        input: "A question".into(),
        requested_at_ms: chat.at_ms(),
    };
    let effect = mentioned
        .state
        .agent_conversations
        .service()
        .start_turn(provider.as_ref(), &intent, None)
        .await
        .unwrap();
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);
    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    let late = post(
        &mentioned,
        &conversation,
        None,
        "chat-receipt-late",
        "Still queued",
    )
    .await;
    let mut done = chat.lifecycle(
        "receipt-completed",
        AgentTimelineLifecycleStateV1::TurnCompleted,
    );
    if let AgentTimelineMutationV1::Append { item } = &mut done {
        item.turn_id = Some(intent.turn_id);
        item.client_message_id = Some(intent.client_message_id);
    }
    chat.commit(&mentioned.state, vec![done]).await;
    let completed =
        crate::agent_final_response::turn::read(&mentioned.state, &chat.binding.agent_id)
            .await
            .unwrap()
            .unwrap();
    assert!(
        !answer(
            &mentioned.state,
            &opened,
            &mentioned.home(),
            &chat.binding.agent_id,
            &completed
        )
        .await
        .unwrap()
    );
    assert_eq!(
        receipts().await,
        json!([
            { "seq": seq, "status": "read" },
            { "seq": late, "status": "sent" },
        ])
    );
}

/// A stopped agent that something waits for is removed: its removal names
/// it, and what waited for it is refused.
#[tokio::test]
async fn a_stopped_agent_removed_has_what_waited_for_it_refused() {
    let mut mentioned = Mentioned::start().await;
    let (chat, _provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "removed-agent",
        "Removed agent",
        "removed-conversation",
        "removed-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "removed-agent", &mentioned.notes).await;
    chat.stop(&mentioned.state).await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "removed-1", "Still there?").await;
    let opened = mentioned.opened().await;
    let delivery = || async {
        opened
            .message_deliveries(conversation.clone(), vec![seq])
            .await
            .unwrap()[0]
            .state
    };
    let mut route = Route::default();
    pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(delivery().await, DeliveryState::Pending);

    let mut changes = mentioned
        .state
        .agent_runtime_changes
        .feed_with_coalesce(std::time::Duration::ZERO);
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: chat.binding.agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&mentioned.state, "remove-stopped", body)
        .await
        .unwrap();
    let changed = tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
        .await
        .unwrap()
        .unwrap();
    assert!(route.runtime_changed(&changed));
    pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(delivery().await, DeliveryState::Refused);
}

/// A Chat agent whose provider exited: what the person writes to it waits,
/// and the route rests, until its relaunched provider records its start.
#[tokio::test]
async fn a_chat_agent_takes_what_waited_once_its_provider_starts_again() {
    use crate::agent_conversation::AgentConversationNotificationKindV1 as Kind;
    use crate::phone_hub::personal_route::conversation_change;
    let mut mentioned = Mentioned::start().await;
    let (mut chat, _provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "relaunched-agent",
        "Relaunched agent",
        "relaunched-conversation",
        "relaunched-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "relaunched-agent", &mentioned.notes).await;
    let exited = chat.lifecycle(
        "relaunched-exited",
        AgentTimelineLifecycleStateV1::SessionExited,
    );
    chat.commit(&mentioned.state, vec![exited]).await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "relaunched-1",
        "Still there?",
    )
    .await;
    let opened = mentioned.opened().await;
    let delivery = || async {
        opened
            .message_deliveries(conversation.clone(), vec![seq])
            .await
            .unwrap()[0]
            .state
    };
    let mut route = Route::default();
    let passed = pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(passed, Passed::default());
    assert_eq!(delivery().await, DeliveryState::Pending);

    // Its relaunched provider records its start, which names it.
    let mut notifications = mentioned.state.agent_conversations.notifications();
    let ready = chat.lifecycle(
        "relaunched-ready",
        AgentTimelineLifecycleStateV1::SessionReady,
    );
    chat.commit(&mentioned.state, vec![ready]).await;
    let (notification, changed) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let notification = notifications.recv().await.unwrap();
            if let Some(changed) = conversation_change(&mentioned.state, &notification).await {
                break (notification, changed);
            }
        }
    })
    .await
    .unwrap();
    let mut streamed = notification.clone();
    streamed.kinds = vec![Kind::LiveText];
    assert!(
        conversation_change(&mentioned.state, &streamed)
            .await
            .is_none()
    );
    assert!(route.runtime_changed(&changed));
    let passed = pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert!(passed.moved, "{passed:?}");
    assert_eq!(delivery().await, DeliveryState::Taken);
}

#[tokio::test]
async fn a_chat_input_the_provider_did_not_take_does_not_get_an_answer() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "refused",
        "A queued question",
    )
    .await;
    let mut turn = completed(&mentioned, &conversation, vec![seq], "provider-turn-1").await;
    turn.inputs[0].taken = false;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_completed_turn_marks_only_its_received_cutoff_as_the_agent_once() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "read-first", "One thought").await;
    let second = post(
        &mentioned,
        &conversation,
        None,
        "read-second",
        "Its next line",
    )
    .await;
    let mut turn = completed(&mentioned, &conversation, vec![first, second], "read-turn").await;
    turn.response = None;
    let late = post(&mentioned, &conversation, None, "read-late", "Still queued").await;
    let marks = || read_marks(&mentioned, &conversation);
    let before = marks().await;
    assert_eq!(before.0, 0);
    turn.inputs_complete = false;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(marks().await, before, "acceptance alone proves no read");
    turn.inputs_complete = true;
    assert!(
        !reply(&mentioned, &turn).await,
        "an empty answer posts nothing"
    );
    assert_eq!(marks().await, (second, before.1));
    assert!(
        second < late,
        "the queued arrival stays beyond the read mark"
    );
    mentioned.restart().await;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        marks().await,
        (second, before.1),
        "a replay changes neither mark"
    );
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn recovery_discovery_is_read_only_and_runs_on_start_and_wake_not_a_timed_pass() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "waiting", "Still waiting").await;
    let opened = mentioned.opened().await;
    let before = messages(&mentioned, &conversation).await;
    let marks_before = read_marks(&mentioned, &conversation).await;
    let mut route = Route::default();
    assert!(
        route
            .discover_replies(&opened, &mentioned.home())
            .await
            .unwrap()
    );
    assert!(
        !route
            .discover_replies(&opened, &mentioned.home())
            .await
            .unwrap()
    );
    route.woken();
    assert!(
        route
            .discover_replies(&opened, &mentioned.home())
            .await
            .unwrap()
    );
    assert_eq!(messages(&mentioned, &conversation).await, before);
    assert_eq!(read_marks(&mentioned, &conversation).await, marks_before);
    let deliveries = opened
        .message_deliveries(conversation, vec![seq])
        .await
        .unwrap();
    let ids = mention_ids(&opened.organization, &deliveries[0].id);
    assert!(
        mentioned
            .state
            .store
            .orchestration_message_progress(&ids.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn recovery_discovery_stops_after_four_pages_of_fifty_conversations() {
    let mentioned = Mentioned::start().await;
    let opened = mentioned.opened().await;
    let home = mentioned.home();
    for number in 0..201 {
        let agent = AgentRef::new(format!("recovery-{number}")).unwrap();
        let crate::team::Decided::Done((conversation, _)) = opened
            .open_with(&home, agent.clone(), format!("Worker {number}"))
            .await
            .unwrap()
        else {
            panic!("a direct conversation");
        };
        let posted = opened
            .run(
                &home,
                crate::team::Who::Person {
                    present: std::collections::BTreeSet::from([agent.clone()]),
                },
                Command::Post {
                    conversation,
                    thread: None,
                    body: "A pending question".into(),
                    mentions: Vec::new(),
                    attachments: Vec::new(),
                    client_id: client(&format!("recovery-{number}")),
                    ask: None,
                    answers: None,
                    signed: None,
                },
            )
            .await
            .unwrap();
        assert!(matches!(posted, crate::team::Decided::Done(_)));
        assert_eq!(
            opened
                .reply_candidates(home.clone(), agent)
                .await
                .unwrap()
                .len(),
            1,
            "conversation {number} has one unanswered input"
        );
    }
    let discovered = crate::phone_hub::personal_replies::discover(&opened, &home)
        .await
        .unwrap();
    assert_eq!(discovered.len(), 200);
}

#[tokio::test]
async fn an_agents_message_page_reads_only_its_own_direct_conversation() {
    let mentioned = Mentioned::start().await;
    let own = direct(&mentioned).await;
    post(&mentioned, &own, None, "own-question", "Your question").await;
    let other = mentioned.seat("other-reader").await;
    let opened = command(
        &mentioned.state,
        None,
        &Command::OpenDm {
            with: other,
            via: None,
        },
    )
    .await
    .unwrap();
    let other: ResourceId = serde_json::from_value(opened["reply"]["id"].clone()).unwrap();
    post(
        &mentioned,
        &other,
        None,
        "private-question",
        "Another agent's question",
    )
    .await;
    let read = |conversation| Query::Messages {
        conversation,
        range: Range::Latest,
        limit: 50,
    };
    let own_page =
        super::super::team_personal_tests::query(&mentioned.state, Some(AGENT), &read(own.clone()))
            .await
            .unwrap();
    assert_eq!(
        own_page["answer"]["with"]["messages"][0]["body"],
        "Your question"
    );
    let denied = super::super::team_personal_tests::query(
        &mentioned.state,
        Some(AGENT),
        &read(other.clone()),
    )
    .await
    .unwrap();
    assert!(denied.get("refused").is_some(), "{denied}");
    let listed = super::super::team_personal_tests::query(
        &mentioned.state,
        Some(AGENT),
        &Query::Conversations {
            after: None,
            limit: 50,
        },
    )
    .await
    .unwrap();
    let ids: Vec<_> = listed["answer"]["with"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["conversation"]["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&own.as_str()));
    assert!(!ids.contains(&other.as_str()));
}

#[tokio::test]
async fn chat_reads_inputs_past_a_repeated_start_and_keeps_the_completed_turn() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut chat, _) = chat_coordinator(&state).await;
    let identify = |mut row: AgentTimelineMutationV1, turn: &str, input: &str| {
        if let AgentTimelineMutationV1::Append { item } = &mut row {
            item.turn_id = Some(AgentTurnIdV1::new(turn).unwrap());
            item.client_message_id = Some(AgentClientMessageIdV1::new(input).unwrap());
        }
        row
    };
    chat.commit(
        &state,
        vec![
            identify(
                chat.lifecycle("start-1", AgentTimelineLifecycleStateV1::TurnStarted),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.message(
                    "input-1",
                    AgentTimelineMessageRoleV1::User,
                    "The first question",
                ),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.lifecycle(
                    "provider-start-1",
                    AgentTimelineLifecycleStateV1::TurnStarted,
                ),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.message("steer-1", AgentTimelineMessageRoleV1::User, "A second line"),
                "turn-1",
                "team-mention-two",
            ),
            identify(
                chat.message(
                    "answer-1",
                    AgentTimelineMessageRoleV1::Assistant,
                    "The first answer",
                ),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.lifecycle("done-1", AgentTimelineLifecycleStateV1::TurnCompleted),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.lifecycle("start-2", AgentTimelineLifecycleStateV1::TurnStarted),
                "turn-2",
                "team-mention-three",
            ),
            identify(
                chat.message(
                    "input-2",
                    AgentTimelineMessageRoleV1::User,
                    "Still working on this",
                ),
                "turn-2",
                "team-mention-three",
            ),
        ],
    )
    .await;
    let turn = crate::agent_final_response::turn::read(&state, &chat.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(turn.chat_turn_id.unwrap().as_str(), "turn-1");
    assert!(turn.inputs_complete);
    assert!(
        turn.inputs.iter().all(|input| !input.taken),
        "timeline rows alone do not prove acceptance"
    );
    assert_eq!(turn.response.as_deref(), Some("The first answer"));
    assert_eq!(
        turn.inputs
            .iter()
            .filter_map(|input| input.client_message_id.as_deref())
            .collect::<Vec<_>>(),
        ["team-mention-one", "team-mention-two"]
    );
}

async fn nudge(mentioned: &Mentioned, now: i64) -> bool {
    crate::phone_hub::personal_nudges::give_at(
        &mentioned.state,
        &mentioned.opened().await,
        &mentioned.home(),
        &AgentIdV1::new(AGENT).unwrap(),
        now,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn only_a_completed_work_input_without_final_text_qualifies_for_a_nudge() {
    use crate::phone_hub::personal_replies::{TurnAnswer, conclude};

    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "pending", "A question").await;
    command(
        &mentioned.state,
        Some(AGENT),
        &Command::MarkRead {
            conversation: conversation.clone(),
            seq,
        },
    )
    .await
    .unwrap();
    let mut turn = completed(&mentioned, &conversation, vec![seq], "empty-turn").await;
    turn.response = None;
    async fn outcome(mentioned: &Mentioned, turn: &Completed) -> TurnAnswer {
        conclude(
            &mentioned.state,
            &mentioned.opened().await,
            &mentioned.home(),
            &AgentIdV1::new(AGENT).unwrap(),
            turn,
        )
        .await
        .unwrap()
    }
    let inputs = std::mem::take(&mut turn.inputs);
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::Skipped);
    turn.inputs = inputs;
    turn.inputs_complete = false;
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::Skipped);
    turn.inputs_complete = true;
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::NoText);
    turn.response = Some("The answer".into());
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::Posted);
}

#[tokio::test]
async fn a_partial_answer_and_restart_never_nudge_the_same_stretch_twice() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(
        &mentioned,
        &conversation,
        None,
        "nudge-first",
        "One thought",
    )
    .await;
    let second = post(
        &mentioned,
        &conversation,
        None,
        "nudge-second",
        "Its next line",
    )
    .await;
    let waiting = Turns::new(counted(0, false));
    let passed = mentioned.pass(&mut Route::default(), &waiting).await;
    assert!(passed.moved, "{passed:?}");
    assert!(
        !nudge(&mentioned, i64::MAX).await,
        "a delivered but unread message cannot consume its nudge"
    );
    let mut ignored = completed(&mentioned, &conversation, vec![first, second], "no-answer").await;
    ignored.response = None;
    assert!(!reply(&mentioned, &ignored).await);
    assert_eq!(read_marks(&mentioned, &conversation).await.0, second);
    let deliveries = mentioned
        .opened()
        .await
        .message_deliveries(conversation.clone(), vec![first, second])
        .await
        .unwrap();
    assert!(
        deliveries
            .iter()
            .all(|delivery| delivery.state == DeliveryState::Taken),
        "both inputs reached the inbox: {deliveries:?}"
    );
    assert!(
        !nudge(&mentioned, 0).await,
        "a new message gets time for its answer"
    );
    assert!(nudge(&mentioned, i64::MAX).await);
    mentioned.restart().await;
    assert!(!nudge(&mentioned, i64::MAX).await);
    let partial = completed(&mentioned, &conversation, vec![first], "partial-answer").await;
    assert!(reply(&mentioned, &partial).await);
    let opened = mentioned.opened().await;
    let stretch = opened
        .unanswered_stretch(mentioned.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stretch.first, first);
    assert_eq!(
        stretch
            .messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        [second]
    );
    mentioned.restart().await;
    assert!(
        !nudge(&mentioned, i64::MAX).await,
        "moving the first unanswered sequence is not a new stretch"
    );
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "all-answered",
        "The rest is done.",
    )
    .await;
    assert!(!nudge(&mentioned, i64::MAX).await);
    let next = post(
        &mentioned,
        &conversation,
        None,
        "new-stretch",
        "Another thought",
    )
    .await;
    mentioned.pass(&mut Route::default(), &waiting).await;
    let mut ignored = completed(&mentioned, &conversation, vec![next], "no-next-answer").await;
    ignored.response = None;
    assert!(!reply(&mentioned, &ignored).await);
    assert!(
        nudge(&mentioned, i64::MAX).await,
        "a fully answered stretch permits a later stretch"
    );
}

#[tokio::test]
async fn a_late_message_before_a_partial_reply_keeps_the_stretch_start() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(
        &mentioned,
        &conversation,
        None,
        "stretch-first",
        "First line",
    )
    .await;
    let turn = completed(&mentioned, &conversation, vec![first], "turn-before-late").await;
    let late = post(
        &mentioned,
        &conversation,
        None,
        "stretch-late",
        "While you worked",
    )
    .await;
    assert!(reply(&mentioned, &turn).await);
    let stretch = mentioned
        .opened()
        .await
        .unanswered_stretch(mentioned.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stretch.first, first);
    assert_eq!(stretch.messages[0].seq, late);
}
