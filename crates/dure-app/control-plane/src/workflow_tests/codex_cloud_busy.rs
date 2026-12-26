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
  if [ -f "$0.limit" ]; then echo 'Rate limit' >&2; exit 1; fi
  if [ ! -f "$0.free" ]; then
    echo "Error: remote thread already has an active turn" >&2
    exit 1
  fi
fi
echo "$input" >> "$0.heard"
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
if [ "$4" != resume ]; then
  echo $$ > "$0.pid"
  while [ -d "${0%/*}" ] && [ ! -f "$0.lost" ]; do sleep 0.01; done
  exit 1
fi
while [ -f "$0.running" ]; do sleep 0.01; done
echo '{"type":"turn.completed"}'
"#;

struct Cloud {
    root: TempDir,
    _repo: TempDir,
    state: Arc<ServiceState>,
    binding: AgentInteractionBindingV1,
}

impl Cloud {
    async fn new() -> Self {
        let (root, mut state, _, _) = backend().await;
        let repo = register_child_project(&state).await;
        let service = install_codex_chat(&root, &mut state, CLIENT);
        let child = apply_registered_child(
            &state,
            json!({"worktree":{"kind":"cloud"},"interactionPreference":null}),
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
            _repo: repo,
            state: Arc::new(state),
            binding,
        }
    }

    fn flag(&self, name: &str) {
        fs::write(self.root.path().join(format!("codex.{name}")), "").unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.path().join(format!("codex.{name}"))).unwrap()
    }

    async fn page(&self) -> AgentTimelinePageV1 {
        newest_page(self.state.agent_conversations.service(), &self.binding).await
    }

    async fn idle(&self) {
        eventually(async || self.page().await.active_turn.is_none())
            .await
            .unwrap();
    }

    async fn restart(&mut self) {
        let mut state =
            reopen_goal_runtime_fixture(&self.state, &self.root.path().join("domain.sqlite")).await;
        install_codex_chat(&self.root, &mut state, CLIENT);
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
            .unwrap();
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
    chat.lose().await;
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

#[tokio::test]
async fn a_person_writing_after_lost_contact_can_withdraw_and_edit() {
    let chat = Cloud::new().await;
    chat.lose().await;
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
    chat.lose().await;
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
    chat.lose().await;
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
    chat.step().await;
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
    chat.lose().await;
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
    assert!(
        advance(&chat.state, &chat.binding.agent_id, None)
            .await
            .is_err()
    );
    let page = chat.page().await;
    assert!(
        page.rows.iter().any(
            |r| matches!(&r.item.body, Body::Error { code, .. } if code == "cloud_rate_limit")
        )
    );
    assert_eq!(page.active_turn, Some(first));
    chat.lose().await;
}
