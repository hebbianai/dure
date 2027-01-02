use super::*;
use crate::agent_conversation::continuation::advance;
use crate::agent_conversation_api::{DELIVER_INPUT_OPERATION, ReadForm};
use dure_app::{
    AgentInputOriginV1, AgentTimelineItemBodyV1 as Body, AgentTimelineMessageRoleV1 as Role,
    AgentTimelinePageV1,
};
use std::time::Duration;

const CLIENT: &str = r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo check >> "$0.checks"; echo codex-cli 0.179.0; exit; fi
input=$(cat)
echo "$input" >> "$0.attempts"
if [ "$4" = resume ]; then
  while [ -f "$0.hold" ]; do sleep 0.01; done
  if [ -f "$0.race" ]; then
    (sleep 0.4; touch "$0.lost") </dev/null >/dev/null 2>&1 &
  fi
  if [ -f "$0.eof" ]; then exit 1; fi
  if [ -f "$0.refused" ]; then
    echo '{"type":"turn.failed","error":{"message":"Thread refused the request"}}'
    exit 1
  fi
  if [ -f "$0.connect" ]; then
    echo '{"type":"error","message":"Failed to connect: Network is unreachable"}'
    exit 1
  fi
  if [ -f "$0.offline" ]; then echo 'Error: failed to connect: Network is unreachable' >&2; exit 1; fi
  if [ -f "$0.usage" ]; then echo 'Usage limit' >&2; exit 1; fi
  if [ -f "$0.login" ]; then echo 'Not signed in' >&2; exit 1; fi
  if [ -f "$0.limit" ]; then echo 'Rate limit' >&2; exit 1; fi
  if [ -f "$0.limited" ]; then
    echo '{"type":"turn.failed","error":{"message":"Rate limit"}}'
    exit 1
  fi
  if [ ! -f "$0.free" ]; then
    if [ -f "$0.noisy" ]; then printf '%9000s\n' 'WARNING: retrying connection' >&2; fi
    echo "Error: remote thread already has an active turn" >&2
    if [ -f "$0.noisy" ]; then echo "client shutting down" >&2; fi
    exit 1
  fi
fi
echo "$input" >> "$0.heard"
if [ "$4" = resume ] && [ -f "$0.reconnect" ]; then
  echo '{"type":"error","message":"Reconnecting"}'
  if [ -f "$0.refusal" ]; then cat "$0.refusal"; exit 1; fi
  if [ -f "$0.late" ]; then
    echo '{"type":"error","error":{"message":"Could not connect"}}'
    exit 1
  fi
  if [ -f "$0.drop" ]; then
    echo 'Error: failed to connect: Network is unreachable' >&2
    exit 1
  fi
fi
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
if [ "$4" != resume ]; then
  echo $$ > "$0.pid"
  while [ -d "${0%/*}" ] && [ ! -f "$0.lost" ]; do sleep 0.01; done
  if [ -f "$0.finish" ]; then
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"Last answer"}}'
    echo '{"type":"turn.completed"}'
    exit 0
  fi
  exit 1
fi
if [ -f "$0.reply" ]; then cat "$0.reply"; exit; fi
if [ -f "$0.note" ]; then cat "$0.note"; fi
if [ -f "$0.answer" ]; then
  echo '{"type":"item.completed","item":{"type":"agent_message","text":"The answer"}}'
fi
while [ -f "$0.running" ]; do sleep 0.01; done
if [ -f "$0.end" ]; then exit 1; fi
echo '{"type":"turn.completed"}'
"#;

struct Cloud {
    root: TempDir,
    repo: TempDir,
    state: Arc<ServiceState>,
    binding: AgentInteractionBindingV1,
}

impl Cloud {
    async fn new() -> Self {
        let (root, state, _, _) = backend().await;
        Self::launch(root, state, Value::Null).await
    }

    async fn launch(root: TempDir, mut state: ServiceState, parent: Value) -> Self {
        let repo = register_child_project(&state).await;
        let service = install_codex_chat(&root, &mut state, CLIENT);
        let child = apply_registered_child(
            &state,
            json!({"worktree":{"kind":"cloud"},"interactionPreference":null,"parent":parent}),
            Some("First"),
        )
        .await;
        let binding = service
            .binding_for_agent(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        Self {
            root,
            repo,
            state: Arc::new(state),
            binding,
        }
    }

    fn flag(&self, name: &str) {
        fs::write(self.root.path().join(format!("codex.{name}")), "").unwrap();
    }

    fn read(&self, name: &str) -> String {
        let text = fs::read_to_string(self.root.path().join(format!("codex.{name}"))).unwrap();
        if matches!(name, "attempts" | "heard") {
            return crate::managed_structured_runtime::cloud::without_push_request(&text);
        }
        text
    }

    async fn page(&self) -> AgentTimelinePageV1 {
        newest_page(self.state.agent_conversations.service(), &self.binding).await
    }

    async fn response(&self) -> Value {
        let body = json!({"schemaVersion": 1, "agentId": self.binding.agent_id});
        crate::agent_final_response::read(&self.state, &body)
            .await
            .unwrap()["response"]
            .clone()
    }

    async fn idle(&self) {
        eventually(async || self.page().await.active_turn.is_none())
            .await
            .unwrap();
    }

    async fn restart(&mut self) {
        self.reopen(true).await.unwrap();
    }

    /// Restarts the backend, on a computer with or without the Codex CLI.
    async fn reopen(
        &mut self,
        cli: bool,
    ) -> Result<(), crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1> {
        let mut state =
            reopen_goal_runtime_fixture(&self.state, &self.root.path().join("domain.sqlite")).await;
        install_codex_chat(&self.root, &mut state, CLIENT);
        if !cli {
            fs::remove_file(self.root.path().join("codex")).unwrap();
        }
        self.state = Arc::new(state);
        let selection = self
            .state
            .store
            .agent_runtime_selection(&self.binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        self.state
            .structured_runtimes
            .resolve(&self.binding.provider_id)
            .unwrap()
            .attach_existing(&selection, &self.binding)
            .await
            .map(drop)
    }

    async fn send(&self, id: &str) -> Value {
        let body = json!({"schemaVersion":1,"interactionSessionId":self.binding.interaction_session_id,
            "turnId":format!("turn-{id}"),"clientMessageId":id,"input":id,"requestedAtMs":123});
        self.state
            .agent_conversations
            .dispatch_as(
                DELIVER_INPUT_OPERATION,
                &body,
                ReadForm::V10,
                (!id.starts_with("dure-send-")).then_some(AgentInputOriginV1::Person),
            )
            .await
            .unwrap()
            .unwrap()
    }

    async fn step(&self) -> Option<i64> {
        advance(&self.state, &self.binding.agent_id, None)
            .await
            .unwrap()
    }

    async fn lose(&self) {
        self.flag("lost");
        self.idle().await;
    }

    /// Loses the turn, and has nobody ask for its answer.
    async fn lose_unasked(&self) {
        self.lose().await;
        let asked = crate::agent_conversation::continuation::cut_turn::ask_for_lost_answer(
            &self.state,
            &self.binding,
            0,
        )
        .await;
        assert!(asked.is_ok());
        self.state
            .agent_conversations
            .dispatch(
                "agent_conversation.cancel_queued_turn",
                &json!({"schemaVersion":1,"interactionSessionId":self.binding.interaction_session_id,
                "clientMessageId":self.waiting().await[0]}),
            )
            .await
            .unwrap()
            .unwrap();
    }

    async fn waiting(&self) -> Vec<String> {
        let page = self.page().await;
        assert!(page.latest_failure.is_none());
        assert!(
            !page
                .rows
                .iter()
                .any(|r| matches!(r.item.body, Body::Error { .. }))
        );
        page.queued_inputs
            .inputs
            .into_iter()
            .map(|i| i.client_message_id.to_string())
            .collect()
    }
}

async fn elapse(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
}

#[tokio::test]
async fn queued_before_loss_three_refusals_keep_the_first_message_ahead_and_deliver_once() {
    let chat = Cloud::new().await;
    for id in ["next", "last"] {
        assert_eq!(chat.send(id).await["delivery"], "queued");
    }
    chat.lose_unasked().await;
    for (index, delay) in [30, 60, 120].into_iter().enumerate() {
        assert!(chat.step().await.is_some());
        assert_eq!(chat.waiting().await, ["next-queued", "last"]);
        elapse(delay - 2).await;
        assert!(chat.step().await.is_some());
        assert_eq!(
            chat.read("attempts"),
            format!("First\n{}", "next\n".repeat(index + 1))
        );
        elapse(3).await;
    }
    chat.flag("free");
    for _ in 0..2 {
        chat.step().await;
        chat.idle().await;
    }
    assert!(chat.waiting().await.is_empty());
    assert_eq!(chat.read("heard"), "First\nnext\nlast\n");
    let page = chat.page().await;
    assert_eq!(
        page.rows
            .iter()
            .filter(|r| matches!(
                r.item.body,
                Body::Lifecycle {
                    state: dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                }
            ))
            .count(),
        3
    );
    assert_eq!(
        page.rows
            .iter()
            .filter_map(|r| match &r.item.body {
                Body::Message {
                    role: Role::User,
                    markdown,
                } => Some(markdown.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        ["First", "next", "last"]
    );
}

/// What the conversation says of its lost turn: what the parent is told, and
/// whether the agent reads as working.
async fn lost_reading(chat: &Cloud) -> (bool, bool) {
    let page = chat.page().await;
    let reading = crate::agent_conversation_outcome::ConversationOutcome::from_page(&page);
    (reading.client_exit.is_some(), reading.activity.working)
}

/// Drives the conversation until the cloud has answered Dure's question.
async fn hear_the_answer(chat: &Cloud) {
    chat.step().await;
    assert_eq!(chat.waiting().await.len(), 1);
    for delay in [31, 61] {
        chat.step().await;
        assert_eq!(chat.waiting().await.len(), 1, "the thread still works");
        assert_eq!(lost_reading(chat).await, (false, true));
        elapse(delay).await;
    }
    chat.flag("answer");
    chat.flag("free");
    chat.step().await;
    chat.idle().await;
    assert!(chat.waiting().await.is_empty());
    let reading =
        crate::agent_conversation_outcome::ConversationOutcome::from_page(&chat.page().await);
    assert_eq!(
        reading.turn_completed.unwrap().final_response.as_deref(),
        Some("The answer")
    );
    assert!(reading.client_exit.is_none());
    assert!(reading.activity.quiescent);
    let heard = chat.read("heard");
    assert_eq!(heard.matches("Repeat your final answer").count(), 1);
    // It reads as Dure's, never as the person's message.
    let page = chat.page().await;
    let asked = page.rows.iter().filter_map(|row| match &row.item.body {
        Body::Notice { notice, .. } => Some(notice.kind),
        _ => None,
    });
    assert_eq!(
        asked.collect::<Vec<_>>(),
        [dure_app::AgentNoticeKindV1::LostAnswer]
    );
    chat.step().await;
    chat.idle().await;
    assert_eq!(chat.read("heard"), heard, "it is asked once");
}

#[tokio::test]
async fn a_lost_turn_reads_as_working_until_its_answer_arrives() {
    let chat = Cloud::new().await;
    chat.lose().await;
    assert_eq!(lost_reading(&chat).await, (false, true));
    hear_the_answer(&chat).await;
}

/// The phone hub's feed reads a lost turn as unconfirmed until its answer is
/// there, also of an agent that ended meanwhile (#4607). The app's reads
/// nothing of it.
#[tokio::test]
async fn the_phones_feed_says_a_lost_turn_is_unconfirmed_until_its_answer_arrives() {
    use crate::agent_conversation_activity::{ActivityEvent, ActivityFeed, ActivityLifecycle};
    async fn read(chat: &Cloud) -> (ActivityLifecycle, bool) {
        let (_, mut agents) = ActivityFeed::open_with_cloud_turns(
            &chat.state.store,
            Arc::clone(&chat.state.agent_conversation_runtimes),
            chat.state.agent_conversations.notifications(),
            Duration::ZERO,
        )
        .await
        .unwrap();
        agents.retain(|agent| agent.agent_id == chat.binding.agent_id);
        let read = agents.pop().unwrap();
        let (_, app) = ActivityFeed::open(&chat.state).await.unwrap();
        assert!(app.iter().all(|agent| !agent.cloud_turn_unconfirmed));
        (read.lifecycle, read.cloud_turn_unconfirmed)
    }

    let chat = Cloud::new().await;
    assert_eq!(read(&chat).await, (ActivityLifecycle::Running, true));
    chat.lose().await;
    assert_eq!(read(&chat).await, (ActivityLifecycle::Running, true));
    hear_the_answer(&chat).await;
    assert_eq!(read(&chat).await, (ActivityLifecycle::Running, false));

    let ended = Cloud::new().await;
    ended.lose().await;
    crate::agent_runtime_close_apply::apply(
        &ended.state,
        "cloud-stop",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: ended.binding.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(read(&ended).await, (ActivityLifecycle::Exited, true));

    // A start that can't be read now is no word that the agent runs here: it
    // is left out as if unobserved, and read again.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(ended.state.store.database_path()),
    )
    .await
    .unwrap();
    let run = async |sql: &'static str| {
        sqlx::query(sql).execute(&pool).await.unwrap();
    };
    run("ALTER TABLE agent_spawn_events RENAME TO agent_spawn_events_away").await;
    let (mut feed, agents) = ActivityFeed::open_with_cloud_turns(
        &ended.state.store,
        Arc::clone(&ended.state.agent_conversation_runtimes),
        ended.state.agent_conversations.notifications(),
        Duration::ZERO,
    )
    .await
    .unwrap();
    assert!(agents.is_empty() && !feed.snapshot_complete());
    run("ALTER TABLE agent_spawn_events_away RENAME TO agent_spawn_events").await;
    let ActivityEvent::Changes { changes, removed } = feed.next(&ended.state.store).await.unwrap()
    else {
        panic!("one agent was read again");
    };
    assert!(removed.is_empty());
    assert_eq!(changes.len(), 1);
    assert!(changes[0].cloud_turn_unconfirmed);
}

#[tokio::test]
async fn a_turn_a_restart_cut_off_brings_its_answer() {
    let mut chat = Cloud::new().await;
    chat.restart().await;
    chat.idle().await;
    assert_eq!(lost_reading(&chat).await, (false, true));
    hear_the_answer(&chat).await;
}

/// The messages the cloud's agent was given, Dure's question as "?".
fn heard(chat: &Cloud) -> Vec<String> {
    chat.read("heard")
        .lines()
        .map(|line| {
            if line.contains("Repeat your final answer") {
                "?".into()
            } else {
                line.into()
            }
        })
        .collect()
}

#[tokio::test]
async fn the_question_for_a_lost_answer_goes_before_the_messages_that_wait() {
    let chat = Cloud::new().await;
    for id in ["next", "last"] {
        assert_eq!(chat.send(id).await["delivery"], "queued");
    }
    chat.lose().await;
    chat.step().await;
    let waiting = chat.waiting().await;
    assert!(waiting[0].starts_with(dure_app::CODEX_CLOUD_ANSWER_INPUT_PREFIX));
    assert_eq!(waiting[1..], ["next", "last"]);
    assert_eq!(lost_reading(&chat).await, (false, true));
    elapse(31).await;
    chat.flag("free");
    for _ in 0..3 {
        chat.step().await;
        chat.idle().await;
    }
    assert_eq!(heard(&chat), ["First", "?", "next", "last"]);
}

#[tokio::test]
async fn the_question_for_a_lost_answer_outlasts_a_broken_connection_and_a_rate_limit() {
    for refusal in ["offline", "connect", "limit", "limited"] {
        let chat = Cloud::new().await;
        chat.lose().await;
        chat.flag(refusal);
        for delay in [31, 61] {
            chat.step().await;
            assert_eq!(chat.waiting().await.len(), 1, "{refusal}");
            assert_eq!(lost_reading(&chat).await, (false, true), "{refusal}");
            elapse(delay).await;
        }
        fs::remove_file(chat.root.path().join(format!("codex.{refusal}"))).unwrap();
        chat.flag("free");
        chat.step().await;
        chat.idle().await;
        assert_eq!(heard(&chat), ["First", "?"], "{refusal}");
    }
}

#[tokio::test]
async fn a_question_the_account_cannot_ask_reports_the_loss() {
    let chat = Cloud::new().await;
    chat.lose().await;
    chat.flag("login");
    // The refusal is this step's error, and is recorded.
    let _ = advance(&chat.state, &chat.binding.agent_id, None).await;
    let page = chat.page().await;
    assert!(page.queued_inputs.inputs.is_empty());
    assert!(!lost_reading(&chat).await.1, "nobody asks any more");
}

#[tokio::test]
async fn a_turn_a_restart_cut_off_is_reported_when_no_codex_can_ask() {
    let mut chat = Cloud::new().await;
    assert!(chat.reopen(false).await.is_err());
    assert_eq!(lost_reading(&chat).await, (true, false));
}

#[tokio::test]
async fn a_question_nobody_answers_for_a_day_reports_the_loss_also_without_codex() {
    use crate::agent_conversation::continuation::cut_turn::ask_for_lost_answer;
    let mut chat = Cloud::new().await;
    assert_eq!(chat.send("next").await["delivery"], "queued");
    chat.lose().await;
    // Not the last row, which says that the session is ready again.
    let page = chat.page().await;
    let lost = crate::agent_conversation_outcome::lost_turn(&chat.binding, &page.rows);
    let lost_at = lost.unwrap().exit.created_at_ms;
    let day = lost_at + 24 * 60 * 60 * 1000;
    assert_eq!(chat.step().await.map(|at| at < day), Some(true));
    // The CLI goes away while the question waits.
    assert!(chat.reopen(false).await.is_err());
    assert_eq!(chat.step().await, Some(day), "the loop comes back for it");
    let ask = async |now| {
        let asked = ask_for_lost_answer(&chat.state, &chat.binding, now).await;
        assert!(asked.is_ok());
        asked.ok().flatten()
    };
    assert_eq!(ask(day - 1).await, Some(day));
    assert_eq!(lost_reading(&chat).await, (false, true));
    // Recovery has not said yet that nothing can run it.
    assert_eq!(ask(day).await, Some(day + 60_000));
    assert_eq!(chat.waiting().await.len(), 2);
    chat.state
        .stable_runtime_requests
        .leave_without_provider(&chat.binding);
    assert_eq!(ask(day).await, None);
    assert_eq!(chat.waiting().await, ["next"]);
    assert!(lost_reading(&chat).await.0, "the parent hears of the loss");
    assert_eq!(ask(day).await, None, "it is not asked again");
}

/// The computer slept the day after the loss: the thread can be free by now.
#[tokio::test]
async fn a_question_whose_day_is_over_gets_one_last_try() {
    use crate::agent_conversation::continuation::cut_turn::ask_for_lost_answer;
    for free in [false, true] {
        let chat = Cloud::new().await;
        chat.lose().await;
        chat.step().await;
        assert_eq!(chat.waiting().await.len(), 1, "the thread still works");
        let day =
            chat.page().await.rows.last().unwrap().item.created_at_ms + 2 * 24 * 60 * 60 * 1000;
        let ask = async || {
            let asked = ask_for_lost_answer(&chat.state, &chat.binding, day).await;
            assert!(asked.is_ok());
            asked.ok().flatten()
        };
        for _ in 0..2 {
            assert_eq!(ask().await, Some(day + 60_000), "it was not tried since");
        }
        if free {
            chat.flag("answer");
            chat.flag("free");
        }
        chat.step().await;
        chat.idle().await;
        if !free {
            assert_eq!(ask().await, None);
        }
        assert!(chat.waiting().await.is_empty());
        assert_eq!(lost_reading(&chat).await, (!free, false));
    }
}

#[tokio::test]
async fn a_stopped_agent_is_not_asked_for_its_lost_answer() {
    let chat = Cloud::new().await;
    chat.lose().await;
    agent_runtime_close_apply::apply(
        &chat.state,
        "stop",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.binding.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    assert!(chat.step().await.is_none());
    assert_eq!(heard(&chat), ["First"]);
}

#[tokio::test]
async fn withdrawing_the_question_for_a_lost_answer_reports_the_loss() {
    let chat = Cloud::new().await;
    chat.lose_unasked().await;
    assert_eq!(lost_reading(&chat).await, (true, false));
    chat.step().await;
    assert!(chat.waiting().await.is_empty(), "it is not asked again");
}

#[tokio::test]
async fn a_question_the_cloud_never_confirms_reports_the_loss() {
    let chat = Cloud::new().await;
    chat.lose().await;
    chat.flag("eof");
    // The step that asks hears that its input may not have arrived.
    let asked = advance(&chat.state, &chat.binding.agent_id, None).await;
    assert!(asked.is_err());
    chat.step().await;
    assert!(chat.page().await.queued_inputs.inputs.is_empty());
    assert_eq!(lost_reading(&chat).await, (true, false));
    chat.step().await;
    assert!(
        chat.page().await.queued_inputs.inputs.is_empty(),
        "it is not asked again"
    );
}

#[tokio::test]
async fn a_refused_question_is_not_asked_again() {
    let mut chat = Cloud::new().await;
    chat.lose().await;
    chat.flag("refused");
    assert!(
        advance(&chat.state, &chat.binding.agent_id, None)
            .await
            .is_err()
    );
    chat.restart().await;
    chat.step().await;
    assert!(!lost_reading(&chat).await.1);
    assert!(chat.page().await.queued_inputs.inputs.is_empty());
    assert_eq!(
        chat.read("attempts")
            .matches("Repeat your final answer")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_question_whose_client_ends_is_reported_and_not_asked_again() {
    let chat = Cloud::new().await;
    chat.lose().await;
    chat.flag("free");
    chat.flag("running");
    chat.step().await;
    chat.step().await;
    assert!(chat.page().await.active_turn.is_some());
    chat.flag("end");
    fs::remove_file(chat.root.path().join("codex.running")).unwrap();
    chat.idle().await;
    assert_eq!(lost_reading(&chat).await, (true, false));
    chat.step().await;
    assert!(chat.waiting().await.is_empty());
    assert_eq!(heard(&chat), ["First", "?"]);
}

#[tokio::test]
async fn a_restart_while_the_question_waits_keeps_one_question() {
    let mut chat = Cloud::new().await;
    chat.lose().await;
    chat.restart().await;
    chat.step().await;
    let waiting = chat.waiting().await;
    assert_eq!(waiting.len(), 1);
    chat.restart().await;
    assert_eq!(chat.waiting().await, waiting);
    chat.flag("free");
    chat.flag("answer");
    chat.step().await;
    chat.idle().await;
    chat.restart().await;
    chat.step().await;
    assert_eq!(heard(&chat), ["First", "?"]);
    assert!(chat.waiting().await.is_empty());
}

/// The Stop was kept, but Dure ended before the cloud's client heard of it.
#[tokio::test]
async fn a_turn_a_person_stopped_is_not_asked_about_after_a_restart() {
    for question in [false, true] {
        let mut chat = Cloud::new().await;
        if question {
            chat.lose().await;
            chat.flag("free");
            chat.flag("running");
            chat.step().await;
        }
        let page = chat.page().await;
        let turn = page.active_turn.unwrap();
        let stop = dure_app::AgentInterruptTurnRequestV1 {
            schema_version: 1,
            interaction_session_id: chat.binding.interaction_session_id.clone(),
            runtime: page.binding.runtime,
            turn_id: turn.turn_id,
            client_message_id: turn.client_message_id,
            interrupt_request_id: "stop".into(),
            requested_at_ms: 123,
        };
        let store = &chat.state.store;
        assert!(store.record_agent_turn_stop_asked(&stop).await.unwrap());
        let before = heard(&chat);
        chat.restart().await;
        assert_eq!(lost_reading(&chat).await, (true, false), "{question}");
        chat.step().await;
        assert!(chat.waiting().await.is_empty());
        assert_eq!(heard(&chat), before);
    }
}

async fn child_with_parent() -> (Cloud, Value, Value) {
    use crate::workflow_tests::child_result_delivery_tests::{PARENT_SESSION, PARENT_WORKSPACE};
    use crate::workflow_tests::inbox_digest_tests::worker_read;

    let (root, state, _, _) = backend().await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let initial = worker_read(&state, &context, "initial", &json!(0), 128, None).await;
    let parent = json!({"sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE});
    let chat = Cloud::launch(root, state, parent).await;
    (chat, context, initial["nextCursor"].clone())
}

async fn one_child_result(chat: &Cloud, context: &Value, cursor: &Value) -> String {
    use crate::child_result_delivery::{self, ChildResultDeliveries};
    use crate::workflow_tests::child_result_delivery_tests::parent_message;
    use crate::workflow_tests::inbox_digest_tests::worker_read;

    let state = &chat.state;
    for _ in 0..2 {
        child_result_delivery::tick(state, &mut ChildResultDeliveries::new(state))
            .await
            .unwrap();
    }
    let read = worker_read(state, context, "result", cursor, 128, None).await;
    let events = read["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    let id = events[0]["kind"]["interactionId"].as_str().unwrap();
    let message = parent_message(state, context, id).await;
    assert_eq!(message["common"]["title"], "fix-12 finished a turn");
    message["common"]["descriptionMarkdown"]
        .as_str()
        .unwrap()
        .into()
}

async fn wait_for_assistant_message(chat: &Cloud, text: &str) {
    eventually(async || chat.page().await.rows.iter().any(|row| {
        matches!(&row.item.body, Body::Message { role: Role::Assistant, markdown } if markdown == text)
    })).await.unwrap();
}

#[tokio::test]
async fn a_restart_after_an_answer_without_a_commit_asks_again_and_reports_one_result() {
    let (mut chat, context, cursor) = child_with_parent().await;
    chat.lose().await;
    chat.flag("free");
    chat.flag("running");
    chat.flag("answer");
    chat.step().await;
    wait_for_assistant_message(&chat, "The answer").await;
    chat.restart().await;
    assert_eq!(lost_reading(&chat).await, (false, true));
    assert_eq!(chat.response().await, Value::Null);
    fs::remove_file(chat.root.path().join("codex.running")).unwrap();
    chat.step().await;
    chat.idle().await;
    assert_eq!(heard(&chat), ["First", "?", "?"]);
    assert_eq!(chat.response().await, "The answer");
    assert_eq!(lost_reading(&chat).await, (false, false));
    let text = one_child_result(&chat, &context, &cursor).await;
    assert_eq!(text.matches("The answer").count(), 1);
}

#[tokio::test]
async fn a_restart_during_the_question_a_day_after_the_first_loss_reports_it() {
    let mut chat = Cloud::new().await;
    chat.lose().await;
    chat.flag("free");
    chat.flag("running");
    chat.step().await;
    assert!(chat.page().await.active_turn.is_some());
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(chat.state.store.database_path()),
    )
    .await
    .unwrap();
    let aged = sqlx::query(
        "UPDATE agent_timeline_rows SET created_at_ms = created_at_ms - 86400000 \
         WHERE lifecycle_state = 'session_exited'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(aged.rows_affected(), 1);
    chat.restart().await;
    assert_eq!(lost_reading(&chat).await, (true, false));
    chat.step().await;
    assert_eq!(heard(&chat), ["First", "?"]);
    assert!(chat.waiting().await.is_empty());
}

#[tokio::test]
async fn restarts_during_the_question_bring_one_answer_and_one_child_result_with_the_branch() {
    use crate::child_result_delivery::{self, ChildResultDeliveries};
    use crate::workflow_tests::inbox_digest_tests::worker_read;
    use crate::workspace_git::{git_output, resolve_branch_base};
    use dure_app::{AgentCloudResultStateV1, AgentCloudResultV1};

    let progress = "I'm checking the branch first.";
    for (restarts, note) in [(1, None), (2, None), (1, Some(progress))] {
        let (mut chat, context, cursor) = child_with_parent().await;
        chat.lose().await;
        chat.flag("free");
        chat.flag("running");
        if let Some(text) = note {
            // An agent_message without a phase is stored as an assistant message.
            let event =
                json!({"type":"item.completed","item":{"type":"agent_message","text":text}});
            fs::write(chat.root.path().join("codex.note"), format!("{event}\n")).unwrap();
        }
        let deadline = chat.step().await.unwrap();
        if let Some(text) = note {
            wait_for_assistant_message(&chat, text).await;
        }
        for attempt in 1..=restarts {
            assert!(chat.page().await.active_turn.is_some());
            chat.restart().await;
            assert_eq!(lost_reading(&chat).await, (false, true));
            fs::remove_file(chat.root.path().join("codex.free")).unwrap();
            chat.step().await;
            assert_eq!(chat.waiting().await.len(), 1);
            assert_eq!(lost_reading(&chat).await, (false, true));
            assert_eq!(chat.response().await, Value::Null);
            let state = &chat.state;
            let settled = child_result_delivery::settlement(state, &chat.binding.agent_id).await;
            assert_eq!(settled.reading["state"], "working");
            child_result_delivery::tick(state, &mut ChildResultDeliveries::new(state))
                .await
                .unwrap();
            let request = format!("waiting-{attempt}");
            let before = worker_read(state, &context, &request, &cursor, 128, None).await;
            assert_eq!(before["events"], json!([]));
            chat.flag("free");
            elapse(31).await;
            if attempt < restarts {
                assert_eq!(chat.step().await, Some(deadline));
            }
        }
        let branch = crate::managed_structured_runtime::cloud::result_branch(&chat.binding);
        let origin = crate::workspace_git::tests::repository().await;
        let commit = crate::workspace_git::tests::branch_behind_head(origin.path(), &branch).await;
        let repo = chat.repo.path();
        let remote = ["remote", "add", "origin", origin.path().to_str().unwrap()];
        assert!(
            git_output(repo, remote, None)
                .await
                .unwrap()
                .status
                .success()
        );
        let answer = format!("Done.\n\nBranch `{branch}` at `{commit}`");
        let event = json!({"type":"item.completed","item":{"type":"agent_message","text":answer}});
        fs::write(
            chat.root.path().join("codex.reply"),
            format!("{event}\n{{\"type\":\"turn.completed\"}}\n"),
        )
        .unwrap();
        assert_eq!(chat.step().await, Some(deadline));
        chat.idle().await;
        chat.step().await;
        assert_eq!(heard(&chat)[1..], vec!["?"; restarts + 1]);
        let page = chat.page().await;
        let answers = page.rows.iter().filter_map(|row| match &row.item.body {
            Body::Message {
                role: Role::Assistant,
                markdown,
            } => Some(markdown.as_str()),
            _ => None,
        });
        let expected = note
            .into_iter()
            .chain([answer.as_str()])
            .collect::<Vec<_>>();
        assert_eq!(answers.collect::<Vec<_>>(), expected);
        assert_eq!(chat.response().await, answer);
        let results: Vec<_> = page
            .rows
            .iter()
            .filter_map(|row| AgentCloudResultV1::read(&row.item.body))
            .collect();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, AgentCloudResultStateV1::Here);
        assert_eq!(resolve_branch_base(repo, &branch).await.unwrap(), commit);
        let text = one_child_result(&chat, &context, &cursor).await;
        assert_eq!(text.matches("Done.").count(), 1);
        assert!(!text.contains(progress));
        assert!(text.contains(&results[0].summary()));
    }
}

#[tokio::test]
async fn a_person_writing_after_lost_contact_can_withdraw_and_edit() {
    let chat = Cloud::new().await;
    chat.lose_unasked().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    assert_eq!(chat.waiting().await, ["note-queued"]);
    chat.state
        .agent_conversations
        .dispatch(
            "agent_conversation.cancel_queued_turn",
            &json!({"schemaVersion":1,"interactionSessionId":chat.binding.interaction_session_id,
            "clientMessageId":"note-queued"}),
        )
        .await
        .unwrap()
        .unwrap();
    chat.flag("free");
    elapse(301).await;
    assert!(chat.step().await.is_none());
    assert_eq!(chat.read("attempts"), "First\nnote\n");
    assert_eq!(chat.send("note").await["delivery"], "withdrawn");
    assert_eq!(chat.send("note-edited-1").await["delivery"], "started");
    chat.idle().await;
    assert_eq!(chat.read("heard"), "First\nnote-edited-1\n");
}

#[tokio::test]
async fn a_parent_send_reports_queued_and_survives_backend_restart() {
    let mut chat = Cloud::new().await;
    chat.lose_unasked().await;
    for _ in 0..2 {
        let reply = chat.send("dure-send-parent").await;
        assert_eq!(reply["delivery"], "queued");
        assert_eq!(
            reply["input"]["receipt"]["intent"]["clientMessageId"],
            "dure-send-parent-queued"
        );
    }
    chat.restart().await;
    chat.flag("free");
    let state = chat.state.clone();
    let owner = tokio::spawn(crate::agent_conversation::continuation::run(state.clone()));
    eventually(async || {
        let page = newest_page(state.agent_conversations.service(), &chat.binding).await;
        page.queued_inputs.inputs.is_empty()
            && page.active_turn.is_none()
            && page.rows.iter().any(|row| {
                matches!(
                    row.item.body,
                    Body::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                        ..
                    }
                )
            })
    })
    .await
    .unwrap();
    owner.abort();
    let _ = owner.await;
    chat.idle().await;
    assert_eq!(
        chat.read("attempts"),
        "First\ndure-send-parent\ndure-send-parent\n"
    );
    assert_eq!(chat.read("heard"), "First\ndure-send-parent\n");
}

#[tokio::test]
async fn stopping_between_attempts_prevents_another_resume() {
    let chat = Cloud::new().await;
    chat.lose_unasked().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    agent_runtime_close_apply::apply(
        &chat.state,
        "stop",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.binding.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    chat.flag("free");
    elapse(301).await;
    assert!(matches!(
        chat.state
            .agent_conversation_runtimes
            .resolve(&chat.binding),
        Err(crate::agent_conversation_api::AgentConversationApiErrorV1::NotFound)
    ));
    assert!(chat.step().await.is_none());
    assert_eq!(chat.read("attempts"), "First\nnote\n");
}

#[tokio::test]
async fn a_quiet_client_stays_until_the_waiting_message_is_accepted() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    elapse(890).await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    assert!(chat.step().await.is_some());
    assert_eq!(chat.read("attempts"), "First\n");
    elapse(11).await;
    assert!(chat.step().await.is_some());
    assert_eq!(chat.read("attempts"), "First\nnote\n");
    assert_eq!(chat.page().await.active_turn.as_ref(), Some(&first));
    assert_eq!(chat.waiting().await, ["note-queued"]);
    chat.flag("free");
    chat.flag("hold");
    chat.flag("running");
    elapse(31).await;
    let check = async {
        eventually(async || chat.read("attempts") == "First\nnote\nnote\n")
            .await
            .unwrap();
        assert_eq!(chat.page().await.active_turn, Some(first));
        let pid = chat.read("pid");
        assert!(Path::new(&format!("/proc/{}", pid.trim())).exists() || !cfg!(target_os = "linux"));
        fs::remove_file(chat.root.path().join("codex.hold")).unwrap();
    };
    tokio::join!(chat.step(), check);
    let page = chat.page().await;
    assert_eq!(
        page.active_turn.unwrap().client_message_id.as_str(),
        "note-queued"
    );
    assert_eq!(
        page.rows
            .iter()
            .filter_map(|r| r.item.codex_cloud_client_exit(&chat.binding.provider_id))
            .count(),
        1
    );
    fs::remove_file(chat.root.path().join("codex.running")).unwrap();
    chat.idle().await;
    assert_eq!(chat.read("heard"), "First\nnote\n");
}

#[tokio::test]
async fn restarting_during_an_unanswered_try_leaves_the_input_unconfirmed() {
    let mut chat = Cloud::new().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.lose_unasked().await;
    chat.flag("hold");
    tokio::select! {
        _ = chat.step() => panic!("no answer yet"),
        result = eventually(async || chat.read("attempts") == "First\nnote\n") => result.unwrap(),
    }
    chat.restart().await;
    assert_eq!(chat.send("note").await["delivery"], "unconfirmed");
    let page = chat.page().await;
    assert!(page.rows.iter().any(|r| matches!(&r.item.body, Body::Message { role: Role::User, markdown } if markdown == "note")));
    assert!(page.rows.iter().any(|r| {
        r.item
            .client_message_id
            .as_ref()
            .is_some_and(|id| id.as_str() == "note")
            && r.item
                .codex_cloud_client_exit(&chat.binding.provider_id)
                .is_some()
    }));
    chat.restart().await;
    assert_eq!(chat.page().await.rows, page.rows);
    elapse(301).await;
    chat.step().await;
    assert_eq!(chat.read("attempts"), "First\nnote\n");
    assert!(chat.waiting().await.is_empty());
}

#[tokio::test]
async fn a_long_wait_caps_retries_and_interrupt_sends_now() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    let checks = chat.read("checks");
    elapse(901).await;
    assert!(chat.step().await.is_none());
    assert_eq!(chat.read("attempts"), "First\n");
    assert_eq!(chat.send("note").await["delivery"], "queued");
    for (n, delay) in [30, 60, 120, 240, 300, 300].into_iter().enumerate() {
        assert!(chat.step().await.is_some());
        elapse(delay - 2).await;
        assert!(chat.step().await.is_some());
        assert_eq!(chat.read("attempts").lines().count(), n + 2);
        elapse(3).await;
    }
    assert!(chat.step().await.is_some());
    assert_eq!(chat.read("attempts").lines().count(), 8);
    assert_eq!(chat.read("checks"), checks);
    chat.flag("free");
    chat.state.agent_conversations.dispatch("agent_conversation.interrupt_turn",
        &json!({"schemaVersion":1,"interactionSessionId":chat.binding.interaction_session_id,
            "runtime": chat.binding.runtime, "turnId": first.turn_id, "clientMessageId": first.client_message_id,
            "interruptRequestId":"now", "requestedAtMs":123})).await.unwrap().unwrap();
    chat.idle().await;
    chat.step().await;
    chat.idle().await;
    assert_eq!(chat.read("heard"), "First\nnote\n");
}

#[tokio::test]
async fn a_quiet_probe_rate_limit_preserves_the_original_running_turn() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    elapse(901).await;
    chat.flag("limit");
    assert_eq!(chat.send("note").await["delivery"], "queued");
    assert!(chat.step().await.is_some());
    assert_eq!(chat.page().await.queued_inputs.inputs[0].preview, "note");
    let page = chat.page().await;
    assert!(
        page.rows.iter().any(
            |r| matches!(&r.item.body, Body::Error { code, .. } if code == "cloud_rate_limit")
        )
    );
    assert_eq!(page.active_turn, Some(first));
    chat.lose().await;
}

impl Cloud {
    async fn hang(&self) {
        self.flag("finish");
        self.lose().await;
        self.flag("hold");
    }

    async fn attempted(&self) {
        eventually(async || self.read("attempts") == "First\nnote\n")
            .await
            .unwrap();
    }

    async fn interrupt(&self, turn: &dure_app::AgentTimelineActiveTurnV1) {
        self.state.agent_conversations.dispatch("agent_conversation.interrupt_turn",
            &json!({"schemaVersion":1,"interactionSessionId":self.binding.interaction_session_id,
                "runtime": self.binding.runtime, "turnId": turn.turn_id, "clientMessageId": turn.client_message_id,
                "interruptRequestId":"stop", "requestedAtMs":123})).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn an_idle_follow_up_is_visible_and_stoppable_before_start() {
    let chat = Cloud::new().await;
    chat.hang().await;
    let check = async {
        chat.attempted().await;
        let page = chat.page().await;
        assert!(page.rows.iter().any(|r| matches!(&r.item.body, Body::Message { role: Role::User, markdown } if markdown == "note")));
        let turn = page.active_turn.unwrap();
        assert_eq!(turn.client_message_id.as_str(), "note");
        chat.interrupt(&turn).await;
    };
    let (reply, ()) = tokio::join!(chat.send("note"), check);
    assert_eq!(reply["delivery"], "unconfirmed");
    chat.idle().await;
}

#[tokio::test]
async fn a_second_input_queues_while_the_first_is_unanswered() {
    let chat = Cloud::new().await;
    chat.hang().await;
    let check = async {
        chat.attempted().await;
        let next = tokio::time::timeout(Duration::from_secs(2), chat.send("next"))
            .await
            .expect("must not wait for acknowledgment");
        assert_eq!(next["delivery"], "queued");
        assert_eq!(chat.waiting().await, ["next"]);
        chat.flag("free");
        fs::remove_file(chat.root.path().join("codex.hold")).unwrap();
    };
    let (reply, ()) = tokio::join!(chat.send("note"), check);
    assert_eq!(reply["delivery"], "started");
    chat.idle().await;
    chat.step().await;
    chat.idle().await;
    assert_eq!(chat.read("heard"), "First\nnote\nnext\n");
}

#[tokio::test]
async fn a_direct_follow_up_can_take_five_minutes_to_start() {
    let chat = Cloud::new().await;
    chat.hang().await;
    let check = async {
        chat.attempted().await;
        elapse(300).await;
        chat.flag("free");
        fs::remove_file(chat.root.path().join("codex.hold")).unwrap();
    };
    let (reply, ()) = tokio::join!(chat.send("note"), check);
    assert_eq!(reply["delivery"], "started");
    chat.assert_one_delivery().await;
}

#[tokio::test]
async fn a_direct_follow_up_can_still_be_stopped_after_twenty_minutes() {
    let chat = Cloud::new().await;
    chat.hang().await;
    let check = async {
        chat.attempted().await;
        elapse(1200).await;
        assert_eq!(chat.send("later").await["delivery"], "queued");
        assert_eq!(chat.waiting().await, ["later"]);
        let turn = chat
            .page()
            .await
            .active_turn
            .expect("still waiting for start");
        assert_eq!(turn.client_message_id.as_str(), "note");
        chat.interrupt(&turn).await;
    };
    let (reply, ()) = tokio::join!(chat.send("note"), check);
    assert_eq!(reply["delivery"], "unconfirmed");
    chat.idle().await;
    assert_eq!(chat.read("attempts"), "First\nnote\n");
}

#[tokio::test]
async fn a_hung_resume_times_out_unconfirmed_without_retrying() {
    let chat = Cloud::new().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.hang().await;
    let outcome = hung_queue_attempt(&chat).await;
    assert!(matches!(outcome,
        Err(crate::agent_conversation_api::AgentConversationApiErrorV1::ProviderFailed(error))
        if error.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE));
    chat.idle().await;
    chat.assert_unconfirmed().await;
}

#[tokio::test]
async fn a_hung_probe_times_out_without_releasing_the_original_turn() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.flag("hold");
    elapse(901).await;
    assert!(hung_queue_attempt(&chat).await.unwrap().is_none());
    assert_eq!(chat.page().await.active_turn, Some(first));
    chat.assert_unconfirmed().await;
    chat.lose().await;
}

async fn hung_queue_attempt(
    chat: &Cloud,
) -> Result<
    Option<dure_app::AgentTurnEffectReceiptV1>,
    crate::agent_conversation_api::AgentConversationApiErrorV1,
> {
    let attempt = chat
        .state
        .agent_conversations
        .start_queued_turn(&chat.binding);
    tokio::pin!(attempt);
    tokio::select! {
        _ = &mut attempt => panic!("no answer yet"),
        () = chat.attempted() => {}
    }
    elapse(599).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut attempt)
            .await
            .is_err()
    );
    assert_eq!(chat.waiting().await, ["note"]);
    elapse(2).await;
    tokio::time::timeout(Duration::from_secs(3), attempt)
        .await
        .expect("a queued resume must be bounded")
}

impl Cloud {
    fn reconnect(&self) {
        self.flag("free");
        self.flag("reconnect");
    }

    async fn assert_one_delivery(&self) {
        self.idle().await;
        assert!(self.waiting().await.is_empty());
        elapse(901).await;
        assert!(self.step().await.is_none());
        assert_eq!(self.read("attempts"), "First\nnote\n");
        assert_eq!(self.read("heard"), "First\nnote\n");
    }

    async fn assert_unconfirmed(&self) {
        assert_eq!(self.send("note").await["delivery"], "unconfirmed");
        assert!(self.page().await.queued_inputs.inputs.is_empty());
        elapse(901).await;
        assert!(self.step().await.is_none());
        assert_eq!(self.read("attempts"), "First\nnote\n");
        assert_eq!(self.send("note").await["delivery"], "unconfirmed");
    }
}

#[tokio::test]
async fn a_direct_resume_starts_once_after_reconnecting() {
    let chat = Cloud::new().await;
    chat.lose_unasked().await;
    chat.reconnect();
    assert_eq!(chat.send("note").await["delivery"], "started");
    chat.assert_one_delivery().await;
}

#[tokio::test]
async fn a_probe_starts_once_after_reconnecting() {
    let chat = Cloud::new().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.reconnect();
    elapse(901).await;
    assert!(chat.step().await.is_none());
    chat.assert_one_delivery().await;
}

#[tokio::test]
async fn a_direct_resume_that_ends_while_reconnecting_is_unconfirmed() {
    let chat = Cloud::new().await;
    chat.lose_unasked().await;
    chat.reconnect();
    chat.flag("drop");
    assert_eq!(chat.send("note").await["delivery"], "unconfirmed");
    chat.assert_unconfirmed().await;
}

#[tokio::test]
async fn a_probe_that_ends_while_reconnecting_is_unconfirmed() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.reconnect();
    chat.flag("drop");
    elapse(901).await;
    chat.step().await;
    assert_eq!(chat.page().await.active_turn, first);
    chat.assert_unconfirmed().await;
    chat.lose().await;
}

#[tokio::test]
async fn a_later_connection_error_cannot_prove_a_probe_was_refused() {
    let chat = Cloud::new().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.reconnect();
    chat.flag("late");
    elapse(901).await;
    chat.step().await;
    chat.assert_unconfirmed().await;
    chat.lose().await;
}

/// What Codex can say after a reconnect, when the cloud may have the input.
const REFUSALS_AFTER_RECONNECTING: [&str; 3] = [
    r#"{"type":"error","message":"exceeded retry limit, last status: 429 Too Many Requests"}"#,
    r#"{"type":"error","message":"remote thread already has an active turn"}"#,
    r#"{"type":"turn.failed","error":{"message":"remote thread already has an active turn"}}"#,
];

#[tokio::test]
async fn a_refusal_after_reconnecting_never_sends_a_direct_input_again() {
    for refusal in REFUSALS_AFTER_RECONNECTING {
        let chat = Cloud::new().await;
        chat.lose_unasked().await;
        chat.reconnect();
        fs::write(
            chat.root.path().join("codex.refusal"),
            format!("{refusal}\n"),
        )
        .unwrap();
        assert_eq!(
            chat.send("note").await["delivery"],
            "unconfirmed",
            "{refusal}"
        );
        chat.assert_unconfirmed().await;
    }
}

#[tokio::test]
async fn a_refusal_after_reconnecting_never_sends_a_probe_again() {
    for refusal in REFUSALS_AFTER_RECONNECTING {
        let chat = Cloud::new().await;
        assert_eq!(chat.send("note").await["delivery"], "queued");
        chat.reconnect();
        fs::write(
            chat.root.path().join("codex.refusal"),
            format!("{refusal}\n"),
        )
        .unwrap();
        elapse(901).await;
        chat.step().await;
        chat.assert_unconfirmed().await;
        chat.lose().await;
    }
}

#[tokio::test]
async fn an_initial_connection_error_keeps_the_queue() {
    refused_probe("connect", "cloud_turn_failed").await;
}

#[tokio::test]
async fn stop_before_ack_is_unconfirmed_and_never_canceled() {
    let chat = Cloud::new().await;
    chat.hang().await;
    let check = async {
        chat.attempted().await;
        chat.interrupt(&dure_app::AgentTimelineActiveTurnV1 {
            turn_id: dure_app::AgentTurnIdV1::new("turn-note").unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new("note").unwrap(),
        })
        .await;
    };
    let (reply, ()) = tokio::join!(chat.send("note"), check);
    assert_eq!(reply["delivery"], "unconfirmed");
    let page = chat.page().await;
    assert!(page.active_turn.is_none());
    assert!(!page.rows.iter().any(|r| matches!(
        r.item.body,
        Body::Lifecycle {
            state: dure_app::AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    )));
}

#[tokio::test]
async fn a_noisy_refusal_returns_the_input_to_the_queue() {
    let chat = Cloud::new().await;
    chat.lose().await;
    chat.flag("noisy");
    assert_eq!(chat.send("note").await["delivery"], "queued");
    assert_eq!(chat.waiting().await, ["note-queued"]);
    let page = chat.page().await;
    assert!(page.active_turn.is_none());
    assert!(!page.rows.iter().any(|row| matches!(&row.item.body, Body::Message {role: Role::User, markdown} if markdown=="note")));
    assert!(!page.rows.iter().any(|row| matches!(
        row.item.body,
        Body::Lifecycle {
            state: dure_app::AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    )));
}

async fn refused_probe(reason: &str, code: &str) {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    for id in ["note", "second", "third"] {
        assert_eq!(chat.send(id).await["delivery"], "queued");
    }
    chat.flag(reason);
    elapse(901).await;
    for delay in [30, 60] {
        assert!(chat.step().await.is_some());
        let page = chat.page().await;
        assert_eq!(page.active_turn.as_ref(), Some(&first));
        assert_eq!(
            page.queued_inputs
                .inputs
                .iter()
                .map(|r| r.preview.as_str())
                .collect::<Vec<_>>(),
            ["note", "second", "third"]
        );
        assert_eq!(
            page.rows
                .iter()
                .filter(|r| matches!(&r.item.body,Body::Error {code:c,..} if c==code))
                .count(),
            1
        );
        assert!(page.latest_failure.is_none());
        elapse(delay - 2).await;
        assert!(chat.step().await.is_some());
        elapse(3).await;
    }
    assert_eq!(chat.read("attempts"), "First\nnote\nnote\n");
    chat.lose().await;
}

#[tokio::test]
async fn an_offline_probe_keeps_all_three_messages() {
    refused_probe("offline", "cloud_turn_failed").await;
}

#[tokio::test]
async fn a_usage_limit_probe_keeps_all_three_messages() {
    refused_probe("usage", "cloud_usage_limit").await;
}

#[tokio::test]
async fn a_signed_out_probe_keeps_all_three_messages() {
    refused_probe("login", "cloud_sign_in").await;
}

#[tokio::test]
async fn a_probe_keeps_its_input_visible_until_ack() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.flag("hold");
    elapse(901).await;
    let check = async {
        chat.attempted().await;
        assert_eq!(chat.waiting().await, ["note"]);
        assert_eq!(chat.page().await.active_turn, Some(first));
        fs::remove_file(chat.root.path().join("codex.hold")).unwrap();
    };
    tokio::join!(chat.step(), check);
    chat.lose().await;
}

#[tokio::test]
async fn a_finishing_client_can_deliver_its_last_answer_during_handoff() {
    let chat = Cloud::new().await;
    chat.flag("finish");
    chat.flag("race");
    chat.flag("free");
    assert_eq!(chat.send("note").await["delivery"], "queued");
    elapse(901).await;
    chat.step().await;
    chat.idle().await;
    let page = chat.page().await;
    let last=page.rows.iter().position(|row| matches!(&row.item.body, Body::Message { role:Role::Assistant, markdown } if markdown=="Last answer")).expect("old client's final answer");
    let note=page.rows.iter().position(|row| matches!(&row.item.body, Body::Message { role:Role::User, markdown } if markdown=="note")).unwrap();
    assert!(last < note);
}

#[tokio::test]
async fn continuation_retries_on_its_timer_without_notifications() {
    let chat = Cloud::new().await;
    chat.lose_unasked().await;
    let owner = tokio::spawn(crate::agent_conversation::continuation::run(
        chat.state.clone(),
    ));
    assert_eq!(chat.send("note").await["delivery"], "queued");
    for (index, delay) in [30, 60, 120].into_iter().enumerate() {
        // Let the loop settle the store notification before advancing only its timer.
        tokio::time::sleep(Duration::from_millis(150)).await;
        elapse(delay - 2).await;
        assert_eq!(chat.read("attempts").lines().count(), index + 2);
        if index == 2 {
            chat.flag("free");
        }
        elapse(3).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while chat.read("attempts").lines().count() < index + 3 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the queue owner must wake itself");
    }
    eventually(async || chat.read("heard") == "First\nnote\n")
        .await
        .unwrap();
    chat.idle().await;
    owner.abort();
    let _ = owner.await;
}

#[tokio::test]
async fn a_probe_that_vanishes_without_an_answer_is_never_retried() {
    let chat = Cloud::new().await;
    let first = chat.page().await.active_turn.unwrap();
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.flag("eof");
    elapse(901).await;
    chat.step().await;
    assert_eq!(chat.send("note").await["delivery"], "unconfirmed");
    let page = chat.page().await;
    assert!(page.queued_inputs.inputs.is_empty());
    assert_eq!(page.active_turn, Some(first));
    assert!(page.rows.iter().any(|row| matches!(&row.item.body,Body::Message { role:Role::User, markdown } if markdown=="note")));
    elapse(600).await;
    chat.step().await;
    assert_eq!(chat.read("attempts"), "First\nnote\n");
    chat.lose().await;
}

#[tokio::test]
async fn a_duplicate_send_during_a_probe_does_not_withdraw_or_restart_it() {
    let chat = Cloud::new().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.flag("hold");
    elapse(901).await;
    let check = async {
        chat.attempted().await;
        assert_eq!(chat.send("note").await["delivery"], "queued");
        assert_eq!(chat.send("later").await["delivery"], "queued");
        assert_eq!(chat.waiting().await, ["note", "later"]);
        let result=chat.state.agent_conversations.dispatch("agent_conversation.cancel_queued_turn",
            &json!({"schemaVersion":1,"interactionSessionId":chat.binding.interaction_session_id,
            "clientMessageId":"note"})).await.unwrap();
        assert!(result.is_err());
        fs::remove_file(chat.root.path().join("codex.hold")).unwrap();
    };
    tokio::join!(chat.step(), check);
    assert_eq!(chat.waiting().await, ["note-queued", "later"]);
    assert_eq!(chat.read("attempts"), "First\nnote\n");
    chat.lose().await;
}

#[tokio::test]
async fn a_person_can_withdraw_a_claim_before_the_restarted_backend_attaches() {
    use dure_app::AgentQueuedTurnStore as _;
    let chat = Cloud::new().await;
    assert_eq!(chat.send("note").await["delivery"], "queued");
    chat.lose().await;
    let session = &chat.binding.interaction_session_id;
    chat.state
        .store
        .prepare_queued_agent_turn_with_admission(
            session,
            &chat.binding.runtime,
            now_ms().unwrap(),
            true,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    let reopened =
        reopen_goal_runtime_fixture(&chat.state, &chat.root.path().join("domain.sqlite")).await;
    reopened
        .agent_conversations
        .dispatch(
            "agent_conversation.cancel_queued_turn",
            &json!({"schemaVersion":1,"interactionSessionId":session, "clientMessageId":"note"}),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        reopened
            .store
            .interrupted_turn(&chat.binding)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(chat.send("note").await["delivery"], "unconfirmed");
    assert_eq!(chat.read("attempts"), "First\n");
}

mod phone_list;
mod stops;
