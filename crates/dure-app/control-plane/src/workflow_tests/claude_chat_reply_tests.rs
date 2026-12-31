//! What Work shows of a Claude Chat, from rows exactly as Claude's bridge
//! writes them: only the start of a turn names it (#4743).
use super::*;
use crate::claude_sdk_host_client::{ClaudeDch1ProviderEvent, ClaudeDch1QueryIdentity};
use crate::phone_hub::personal_replies::finish;
use dure_app::{
    AgentInteractionBindingV1, AgentProviderEventCommitV1, AgentStartTurnIntentV1,
    AgentTimelineItemBodyV1, AgentTimelineItemDraftV1, AgentTimelineItemIdV1,
};

const AGENT_ID: &str = "claude-chat-agent";

struct Claude {
    mentioned: Mentioned,
    binding: AgentInteractionBindingV1,
    commands: Arc<super::super::super::child_result_delivery_tests::RecordingCommands>,
    dm: ResourceId,
    sequence: i64,
}

impl Claude {
    async fn start() -> Self {
        let mut mentioned = Mentioned::start().await;
        let (chat, commands) = super::super::super::child_result_delivery_tests::chat_agent_of(
            &mentioned.state,
            "claude",
            AGENT_ID,
            "Claude Chat",
            "claude-chat-conversation",
            "claude-chat-interaction",
        )
        .await;
        mentioned.agent = add(&mentioned.state, AGENT_ID, &mentioned.notes).await;
        let dm = direct(&mentioned).await;
        Self {
            mentioned,
            binding: chat.binding,
            commands,
            dm,
            sequence: 0,
        }
    }

    /// The person writes in Work and the message starts a turn.
    async fn ask(&self, key: &str) -> AgentStartTurnIntentV1 {
        let message = self.writes(key).await;
        self.starts(key, message).await
    }

    /// The person writes in Work; answers with the ID of the agent's input.
    async fn writes(&self, key: &str) -> String {
        let seq = post(&self.mentioned, &self.dm, None, key, "Question").await;
        let opened = self.mentioned.opened().await;
        let delivery = opened
            .message_deliveries(self.dm.clone(), vec![seq])
            .await
            .unwrap()
            .remove(0);
        let ids = mention_ids(&opened.organization, &delivery.id);
        self.mentioned
            .keep(Vec::new(), vec![(delivery.id, Settlement::Taken)])
            .await;
        ids.input_id
    }

    fn intent(&self, turn: &str, message: String) -> AgentStartTurnIntentV1 {
        AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: self.binding.interaction_session_id.clone(),
            runtime: self.binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new(turn).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(message).unwrap(),
            input: "Question".into(),
            requested_at_ms: crate::now_ms().unwrap(),
        }
    }

    /// The person writes in Work while `turn` still runs, and Claude gets it there.
    async fn adds(&self, turn: &AgentStartTurnIntentV1, key: &str) -> AgentStartTurnIntentV1 {
        let message = self.writes(key).await;
        self.joins(turn, message).await
    }

    async fn joins(
        &self,
        turn: &AgentStartTurnIntentV1,
        message: String,
    ) -> AgentStartTurnIntentV1 {
        let (intent, accepted) = self.steers(turn, message).await;
        assert!(accepted);
        intent
    }

    async fn steers(
        &self,
        turn: &AgentStartTurnIntentV1,
        message: String,
    ) -> (AgentStartTurnIntentV1, bool) {
        let intent = self.intent(turn.turn_id.as_str(), message);
        let service = self.mentioned.state.agent_conversations.service();
        let effect = service
            .steer_turn(self.commands.as_ref(), &intent, None)
            .await;
        let accepted = dure_app::AgentTurnEffectStateV1::Accepted;
        (intent, effect.is_ok_and(|effect| effect.state == accepted))
    }

    /// Claude ends something of its own and goes on in the same turn.
    async fn result(&mut self) {
        let result = json!({ "type": "result", "subtype": "success" });
        self.event("provider_event", result).await;
    }

    /// Claude answers these messages and goes on in the same turn, where
    /// another one waits.
    async fn answers(&mut self, messages: &[&AgentStartTurnIntentV1]) {
        self.ends_with(messages, false).await;
    }

    async fn ends_with(&mut self, messages: &[&AgentStartTurnIntentV1], failed: bool) {
        let answered: Vec<_> = messages.iter().map(|one| &one.client_message_id).collect();
        let result = json!({
            "type": "result", "subtype": "success", "answered": answered, "failed": failed,
        });
        self.event("provider_event", result).await;
    }

    async fn starts(&self, key: &str, message: String) -> AgentStartTurnIntentV1 {
        let intent = self.intent(key, message);
        let effect = self
            .mentioned
            .state
            .agent_conversations
            .service()
            .start_turn(self.commands.as_ref(), &intent, None)
            .await
            .unwrap();
        assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);
        intent
    }

    async fn commit(&self, commit: &AgentProviderEventCommitV1) {
        self.mentioned
            .state
            .agent_conversations
            .service()
            .commit_provider_event(commit)
            .await
            .unwrap();
    }

    fn mapped(&mut self, kind: &str, payload: Value) -> AgentProviderEventCommitV1 {
        self.sequence += 1;
        crate::claude_timeline_bridge::map_event(
            &self.binding.interaction_session_id,
            &ClaudeDch1QueryIdentity {
                runtime_generation: self.binding.runtime.runtime_generation.clone(),
                query_epoch: self.binding.runtime.provider_epoch.clone(),
                relay_id: "relay".into(),
            },
            &ClaudeDch1ProviderEvent {
                sequence: self.sequence,
                kind: kind.into(),
                payload,
            },
            crate::now_ms().unwrap(),
        )
        .unwrap()
    }

    async fn event(&mut self, kind: &str, payload: Value) {
        let commit = self.mapped(kind, payload);
        self.commit(&commit).await;
    }

    async fn says(&mut self, text: &str) {
        let message = format!("provider-message-{}", self.sequence);
        self.event(
            "assistant_delta",
            json!({ "providerMessageId": message, "blockIndex": 0, "text": text }),
        )
        .await;
        self.event(
            "assistant_message_completed",
            json!({ "providerMessageId": message }),
        )
        .await;
    }

    async fn ends(&mut self, kind: &str, message: &str) {
        self.event(kind, json!({ "clientMessageId": message }))
            .await;
    }

    /// Claude holds the message, or has taken it up.
    async fn holds(&mut self, turn: &AgentStartTurnIntentV1, state: &str) {
        self.event(
            "provider_prompt_state",
            json!({ "clientMessageId": turn.client_message_id, "state": state }),
        )
        .await;
    }

    async fn completes(&mut self, turn: &AgentStartTurnIntentV1) {
        self.ends("turn_completed", turn.client_message_id.as_str())
            .await;
    }

    /// What the person sees after Work looked for answers three times.
    async fn page(&self) -> Vec<String> {
        let opened = self.mentioned.opened().await;
        for _ in 0..3 {
            finish(
                &self.mentioned.state,
                &opened,
                &self.mentioned.home(),
                &self.binding.agent_id,
                true,
            )
            .await
            .unwrap();
        }
        messages(&self.mentioned, &self.dm)
            .await
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["body"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The receipts and the progress line of the conversation.
    async fn shown(&self) -> (Value, Value) {
        let with = self.annotations().await;
        (with["receipts"][0].clone(), with["progress"].clone())
    }

    async fn annotations(&self) -> Value {
        let read = super::super::super::team_personal_tests::query(
            &self.mentioned.state,
            None,
            &Query::Messages {
                conversation: self.dm.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap();
        read["answer"]["with"].clone()
    }
}

#[tokio::test]
async fn claudes_answers_that_waited_arrive_once_and_in_order() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("Let me look.").await;
    claude.says("First answer").await;
    claude.completes(&one).await;
    let two = claude.ask("two").await;
    // The provider was up again in the middle of this turn.
    claude.event("initialized", json!({})).await;
    claude.says("Second answer").await;
    claude.completes(&two).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "First answer", "Second answer"]
    );
}

#[tokio::test]
async fn a_turn_of_claude_that_fails_brings_no_answer_not_even_the_one_before() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question", "First answer"]);
    let two = claude.ask("two").await;
    claude.says("Half a sentence").await;
    claude
        .ends("turn_failed", two.client_message_id.as_str())
        .await;
    assert_eq!(
        claude.page().await,
        ["Question", "First answer", "Question"]
    );
    // The next turn has only its own words, and none here.
    let three = claude.ask("three").await;
    claude.completes(&three).await;
    assert_eq!(
        claude.page().await,
        ["Question", "First answer", "Question", "Question"]
    );
}

#[tokio::test]
async fn what_claude_did_by_itself_answers_nobody_and_stops_no_answer() {
    let mut claude = Claude::start().await;
    let waiting = claude.writes("one").await;
    // No input stands behind this turn, so no effect says who it is for.
    claude
        .event("turn_started", json!({ "clientMessageId": "woke-up" }))
        .await;
    claude.says("The background job ended").await;
    claude.ends("turn_completed", "woke-up").await;
    // Nor does an end that no start explains.
    claude.says("Said between two turns").await;
    claude.ends("turn_completed", "never-started").await;
    let one = claude.starts("one", waiting).await;
    claude.says("First answer").await;
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question", "First answer"]);
}

#[tokio::test]
async fn a_late_row_of_another_turn_is_no_answer_of_claudes_turn() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    claude.completes(&one).await;
    let two = claude.ask("two").await;
    claude.says("Second answer").await;
    let mut late = claude.mapped("initialized", json!({}));
    late.mutations = vec![AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new("late").unwrap(),
            turn_id: Some(one.turn_id),
            client_message_id: Some(one.client_message_id),
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "Late row".into(),
            },
            created_at_ms: crate::now_ms().unwrap(),
        },
    }];
    claude.commit(&late).await;
    claude.completes(&two).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "First answer", "Second answer"]
    );
}

#[tokio::test]
async fn an_answer_claude_already_sent_itself_does_not_come_twice() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    post(
        &claude.mentioned,
        &claude.dm,
        Some(AGENT_ID),
        "told",
        "Told with dure notify",
    )
    .await;
    claude.says("The same once more").await;
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question", "Told with dure notify"]);
}

#[tokio::test]
async fn what_claude_does_before_it_takes_a_message_up_is_no_answer_to_it() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.holds(&one, "waiting").await;
    for step in 0..=crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS {
        claude.says(&format!("Background step {step}")).await;
    }
    let (receipt, progress) = claude.shown().await;
    assert_eq!(receipt, json!({"seq": 1, "status": "sent"}));
    assert!(progress.is_null(), "{progress}");
    let runtimes = &claude.mentioned.state.agent_conversation_runtimes;
    let binding = &claude.binding;
    let commands = runtimes.resolve(binding).unwrap();
    assert!(
        runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );
    assert_eq!(claude.shown().await, (receipt, Value::Null));
    runtimes.register(binding.clone(), commands).unwrap();

    claude.holds(&one, "started").await;
    let (receipt, progress) = claude.shown().await;
    assert_eq!(
        receipt,
        json!({"seq": 1, "status": "sent", "inSession": true})
    );
    assert!(progress.is_null(), "{progress}");
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question"]);

    // A hold of less than a second leaves only the result of the other work.
    let quick = claude.ask("quick").await;
    claude.says("A quick job ended").await;
    claude.result().await;
    claude.completes(&quick).await;
    assert_eq!(claude.page().await, ["Question", "Question"]);

    let two = claude.ask("two").await;
    claude.holds(&two, "waiting").await;
    claude.says("Another job ended").await;
    claude.holds(&two, "started").await;
    claude.says("Second answer").await;
    let (_, progress) = claude.shown().await;
    assert!(progress.get("summary").is_none());
    assert!(progress["activityAtMs"].is_i64());
    claude.completes(&two).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "Question", "Second answer"]
    );
}

#[tokio::test]
async fn a_canceled_steer_never_inherits_the_turns_later_work() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    let two = claude.adds(&one, "two").await;
    claude.holds(&two, "waiting").await;
    claude.holds(&two, "canceled").await;
    for step in 0..=crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS {
        claude.says(&format!("For the first input {step}")).await;
        if step == 0 || step == crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS {
            assert_eq!(
                claude.annotations().await["receipts"],
                json!([
                    {"seq": 1, "status": "read"},
                    {"seq": 2, "status": "sent"}
                ])
            );
        }
    }
}

#[tokio::test]
async fn an_unreadable_input_omits_only_its_own_receipt() {
    let claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.adds(&one, "two").await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(claude.mentioned.state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE agent_turn_effects SET intent_json = '{}' WHERE interaction_session_id = ?1 AND client_message_id = ?2")
        .bind(one.interaction_session_id.as_str())
        .bind(one.client_message_id.as_str())
        .execute(&pool).await.unwrap();
    pool.close().await;
    assert_eq!(
        claude.annotations().await["receipts"],
        json!([
            {"seq": 2, "status": "sent", "inSession": true}
        ])
    );
}

#[tokio::test]
async fn every_answer_of_one_turn_arrives_in_order() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("A quick job ended").await;
    claude.result().await;
    claude.says("First answer").await;
    let two = claude.adds(&one, "two").await;
    let three = claude.adds(&one, "three").await;
    claude.answers(&[&one]).await;
    claude.says("Second answer").await;
    claude.adds(&one, "four").await;
    claude.answers(&[&two, &three]).await;
    // Work of its own ends once more before it takes up the last message.
    claude.says("Another job ended").await;
    claude.result().await;
    claude.says("Last answer").await;
    claude.completes(&one).await;
    let all = "First answer\n\nSecond answer\n\nLast answer";
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "Question", "Question", all]
    );
}

#[tokio::test]
async fn an_answer_to_somebody_else_in_the_same_turn_is_not_the_persons() {
    let mut claude = Claude::start().await;
    // Another agent's message, or one typed in the Chat.
    let other = claude.starts("other", "not-from-work".into()).await;
    claude.says("For somebody else").await;
    claude.adds(&other, "one").await;
    claude.answers(&[&other]).await;
    claude.says("First answer").await;
    claude.completes(&other).await;
    assert_eq!(claude.page().await, ["Question", "First answer"]);
}

#[tokio::test]
async fn an_answer_to_somebody_else_after_the_persons_is_not_the_persons() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    claude.joins(&one, "not-from-work".into()).await;
    claude.answers(&[&one]).await;
    claude.says("For somebody else").await;
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question", "First answer"]);
}

#[tokio::test]
async fn a_message_claude_never_took_does_not_open_somebody_elses_answer() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    claude.joins(&one, "not-from-work".into()).await;
    claude.answers(&[&one]).await;
    claude.commands.refuse_steers("turn_not_running");
    let two = claude.writes("two").await;
    let (_, accepted) = claude.steers(&one, two).await;
    assert!(!accepted);
    claude.says("For somebody else").await;
    claude.completes(&one).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "First answer"]
    );
}

#[tokio::test]
async fn half_words_of_a_failed_answer_stay_out() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("Let me look").await;
    claude.adds(&one, "two").await;
    claude.ends_with(&[&one], true).await;
    claude.says("Second answer").await;
    claude.completes(&one).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "Second answer"]
    );
}

#[tokio::test]
async fn a_message_that_got_no_words_is_not_answered_by_the_one_before() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    claude.adds(&one, "two").await;
    claude.answers(&[&one]).await;
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question", "Question"]);
}

#[tokio::test]
async fn nor_when_somebody_else_got_the_last_words() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    let two = claude.adds(&one, "two").await;
    claude.answers(&[&one]).await;
    claude.says("Let me look").await;
    claude.joins(&one, "not-from-work".into()).await;
    claude.ends_with(&[&two], true).await;
    claude.says("For somebody else").await;
    claude.completes(&one).await;
    assert_eq!(claude.page().await, ["Question", "Question"]);
}

#[tokio::test]
async fn an_answer_that_a_notice_replaced_stays_replaced_when_a_message_follows() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    let (dm, told) = (claude.dm.clone(), "Told with dure notify");
    post(&claude.mentioned, &dm, Some(AGENT_ID), "told", told).await;
    claude.says("I sent it to you").await;
    claude.adds(&one, "two").await;
    claude.answers(&[&one]).await;
    claude.says("Second answer").await;
    claude.completes(&one).await;
    assert_eq!(
        claude.page().await,
        [
            "Question",
            "Told with dure notify",
            "Question",
            "Second answer"
        ]
    );
}

#[tokio::test]
async fn a_long_earlier_answer_never_pushes_the_newest_one_out() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    let long = "long ".repeat(dure_team::conversation::MAX_BODY_BYTES / 5);
    claude.says(&long).await;
    claude.adds(&one, "two").await;
    claude.answers(&[&one]).await;
    claude.says("Second answer").await;
    claude.completes(&one).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "Second answer"]
    );
}

#[tokio::test]
async fn an_unexplained_end_inside_a_turn_takes_no_answer_away() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("The background job ended").await;
    claude.ends("turn_completed", "never-started").await;
    claude.says("First answer").await;
    claude.completes(&one).await;
    let two = claude.ask("two").await;
    claude.says("Another job ended").await;
    claude.ends("turn_failed", "never-started-either").await;
    claude.completes(&two).await;
    assert_eq!(
        claude.page().await,
        ["Question", "Question", "First answer"]
    );
}

#[tokio::test]
async fn work_shows_that_claude_read_a_message_without_sharing_its_transcript() {
    let mut claude = Claude::start().await;
    // Words of a turn before the question are neither.
    claude
        .event("turn_started", json!({ "clientMessageId": "woke-up" }))
        .await;
    claude.says("The background job ended").await;
    claude.ends("turn_completed", "woke-up").await;
    claude.ask("one").await;
    let (receipt, progress) = claude.shown().await;
    assert_eq!(receipt["status"], "sent");
    assert!(progress.get("summary").is_none(), "{progress}");
    assert!(progress.get("activityAtMs").is_none(), "{progress}");

    claude
        .event(
            "tool_started",
            json!({
                "providerMessageId": "provider-tool",
                "parentToolUseId": null,
                "toolCallId": "call-1",
                "name": "Bash",
                "input": { "command": "true" },
            }),
        )
        .await;
    let (receipt, progress) = claude.shown().await;
    assert_eq!(receipt["status"], "read");
    assert!(progress["activityAtMs"].is_i64(), "{progress}");

    claude.says("The cause is a stale cache.").await;
    let (_, progress) = claude.shown().await;
    assert!(progress.get("summary").is_none());
    assert!(progress["activityAtMs"].is_i64());
}

#[tokio::test]
async fn runs_response_keeps_the_last_finished_answer_during_a_long_chat_turn() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    claude.says("First answer").await;
    claude.completes(&one).await;

    let two = claude.ask("two").await;
    for step in 0..dure_app::MAX_AGENT_TIMELINE_PAGE_ITEMS_V1 {
        claude.says(&format!("Working on step {step}")).await;
    }
    let body = json!({ "schemaVersion": 1, "agentId": AGENT_ID });
    let read = crate::agent_final_response::read(&claude.mentioned.state, &body)
        .await
        .unwrap();
    assert_eq!(read["response"], "First answer");

    claude.says("Second answer").await;
    claude.completes(&two).await;
    let read = crate::agent_final_response::read(&claude.mentioned.state, &body)
        .await
        .unwrap();
    assert_eq!(read["response"], "Second answer");
}

#[tokio::test]
async fn a_long_turn_of_claude_keeps_its_progress_when_its_start_is_far_back() {
    let mut claude = Claude::start().await;
    let one = claude.ask("one").await;
    let rows = crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS;
    for step in 0..=rows {
        claude.says(&format!("Step {step} is done.")).await;
    }
    let (receipt, progress) = claude.shown().await;
    assert_eq!(receipt["status"], "read");
    assert!(progress.get("summary").is_none());
    assert!(progress["activityAtMs"].is_i64());
    // An end that no start explains changes nothing about it.
    claude.ends("turn_completed", "never-started").await;
    let (receipt, progress) = claude.shown().await;
    assert_eq!(receipt["status"], "read");
    assert!(progress.get("summary").is_none());
    assert!(progress["activityAtMs"].is_i64());
    // A turn that failed did read the message.
    claude
        .ends("turn_failed", one.client_message_id.as_str())
        .await;
    assert_eq!(claude.shown().await.0["status"], "read");
}
