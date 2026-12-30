//! What a sender is told once the Host that held its message as an agent's
//! first prompt has typed it, let it go or stopped (#4363).

use super::team_personal_files_tests::direct_with;
use super::team_personal_tests::{command, latest, post, query};
use super::terminal_inbox_tests::{pass_once, terminal};
use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::first_prompt::{FirstPrompt, settle_all};
use hmux_session_protocol::FreshPromptLetGoReason::{AgentExited, PersonPrompt, WriteFailed};

/// The Host says of the first prompt it was given what `said` is, on the
/// agent state of its own terminal.
pub(super) async fn host_says(state: &ServiceState, agent: &AgentIdV1, said: Value) {
    let authority = state.store.agent_checkpoint_binding_authority(agent).await;
    let shown = state.hmux_identity.discovery_root.join(format!(
        "session-{}.json",
        authority.unwrap().unwrap().binding.session_id
    ));
    let mut session: Value = serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
    session["agentRuntimeState"]["fresh_prompt"] = said;
    fs::write(&shown, session.to_string()).unwrap();
}

/// The agent runs in another terminal now, as after a move to another
/// account or a restart.
pub(super) async fn runs_elsewhere_now(state: &ServiceState, agent: &AgentIdV1) {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let moved = sqlx::query(
        "UPDATE agent_checkpoint_binding_authorities SET terminal_epoch = 'the-next-terminal' \
         WHERE agent_id = ?",
    )
    .bind(agent.as_str())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    pool.close().await;
}

fn held() -> DeliveryOutcome {
    DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true)
}

/// A message from the person that the agent's Host took to hold.
struct HeldNote {
    _root: TempDir,
    _repository: TempDir,
    state: Arc<ServiceState>,
    agent: AgentIdV1,
    prompts: FakePromptDeliverer,
    direct: dure_team::id::ResourceId,
}

impl HeldNote {
    async fn sent(said: Value) -> Self {
        Self::sent_with(said, vec![held()]).await
    }

    async fn sent_with(said: Value, outcomes: Vec<DeliveryOutcome>) -> Self {
        let (root, repository, state, agent, prompts, _) = terminal(outcomes, 0).await;
        host_says(&state, &agent, said).await;
        let direct = direct_with(&state, agent.as_str()).await;
        let first = post(&direct, "first", "first");
        command(&state, None, &first).await.unwrap();
        pass_once(&state).await;
        assert_eq!(prompts.requests().len(), 1);
        Self {
            _root: root,
            _repository: repository,
            state,
            agent,
            prompts,
            direct,
        }
    }

    /// What the message's line says, on the page.
    async fn line(&self) -> Value {
        line(&self.state, &self.direct).await
    }

    /// The same, as a backend that started since reads it.
    async fn line_after_a_restart(self) -> Value {
        self.state.phone_hub.shutdown().await;
        self.state.store.close().await;
        let path = self.state.store.database_path();
        let (next, _) = reopen_fixture_service_state(&self.state, path).await;
        next.phone_hub.host(std::sync::Weak::new()).await.unwrap();
        line(&next, &self.direct).await
    }
}

async fn line(state: &ServiceState, direct: &dure_team::id::ResourceId) -> Value {
    let page = query(state, None, &latest(direct)).await.unwrap();
    page["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"].clone()
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_the_agent_never_got_says_why_and_is_not_sent_again_by_itself() {
    for (reason, told) in [
        (PersonPrompt, "delivery.person_prompt"),
        (AgentExited, "delivery.agent_exited"),
        (WriteFailed, "delivery.write_failed"),
    ] {
        let note = HeldNote::sent(json!({ "state": "held" })).await;
        assert_eq!(note.line().await, "delivery.waiting");
        assert_eq!(settle_all(&note.state, FirstPrompt::LetGo(reason)).await, 1);
        assert_eq!(note.line().await, told);
        // The same post again is the same message, told the same.
        let again = post(&note.direct, "first", "first");
        let again = command(&note.state, None, &again).await.unwrap();
        assert_eq!(again["reply"]["notDelivered"][0]["limit"], told, "{again}");
        pass_once(&note.state).await;
        assert_eq!(note.prompts.requests().len(), 1);
        // Nothing of it is stored: a backend started since says what it knows.
        assert_eq!(note.line_after_a_restart().await, "delivery.unconfirmed");
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_held_message_that_was_typed_has_no_line_then_or_after_a_restart() {
    let note = HeldNote::sent(json!({ "state": "held" })).await;
    assert_eq!(settle_all(&note.state, FirstPrompt::Written).await, 1);
    assert_eq!(note.line().await, Value::Null);
    assert_eq!(note.line_after_a_restart().await, Value::Null);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_held_message_whose_host_stopped_may_not_have_been_received() {
    let note = HeldNote::sent(json!({ "state": "held" })).await;
    assert_eq!(settle_all(&note.state, FirstPrompt::Unknown).await, 1);
    assert_eq!(note.line().await, "delivery.unconfirmed");
}

/// What an older Host leaves out, and what this backend doesn't know, read as
/// before a Host could say: the message was taken.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_host_that_does_not_say_leaves_a_held_message_as_taken() {
    for said in [
        Value::Null,
        json!({ "state": "handed_over" }),
        json!({ "state": "let_go", "reason": "moon_phase" }),
        json!("held"),
    ] {
        let note = HeldNote::sent(said).await;
        assert_eq!(note.line().await, Value::Null);
        assert_eq!(settle_all(&note.state, FirstPrompt::Unknown).await, 0);
        assert_eq!(note.line_after_a_restart().await, Value::Null);
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn why_an_old_terminal_let_a_message_go_is_not_said_of_the_agents_next_one() {
    let note = HeldNote::sent(json!({ "state": "held" })).await;
    settle_all(&note.state, FirstPrompt::LetGo(AgentExited)).await;
    assert_eq!(note.line().await, "delivery.agent_exited");
    runs_elsewhere_now(&note.state, &note.agent).await;
    assert_eq!(note.line().await, "delivery.unconfirmed");
}

/// Pressed twice, Send again posts the words twice under one client id. The
/// agent is given them once.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_sent_again_twice_is_typed_once() {
    let outcomes = vec![held(), DeliveryOutcome::Succeed];
    let note = HeldNote::sent_with(json!({ "state": "held" }), outcomes).await;
    settle_all(&note.state, FirstPrompt::LetGo(WriteFailed)).await;
    for _ in 0..2 {
        let again = post(&note.direct, "first", "again-first");
        command(&note.state, None, &again).await.unwrap();
        pass_once(&note.state).await;
    }
    let requests = note.prompts.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert!(
            request.handoff.ends_with("> first\n"),
            "{}",
            request.handoff
        );
    }
    let page = query(&note.state, None, &latest(&note.direct))
        .await
        .unwrap();
    let messages = page["answer"]["with"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{page}");
}

/// A Message from Dure or another agent, which has no line in Work.
fn message() -> InboxMessage {
    InboxMessage {
        ids: InboxMessageIds {
            interaction_id: "message.first-prompt".into(),
            input_id: "first-prompt".into(),
        },
        title: "From the lead".into(),
        markdown: "Look at the build.".into(),
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_without_a_line_is_typed_once_more_when_its_agent_never_got_it() {
    for (answer, typed) in [
        (FirstPrompt::LetGo(PersonPrompt), 2),
        (FirstPrompt::LetGo(WriteFailed), 2),
        (FirstPrompt::LetGo(AgentExited), 1),
        (FirstPrompt::Written, 1),
        (FirstPrompt::Unknown, 1),
    ] {
        let outcomes = vec![held(), DeliveryOutcome::Succeed];
        let (_root, _repository, state, agent_id, prompts, _) = terminal(outcomes, 0).await;
        host_says(&state, &agent_id, json!({ "state": "held" })).await;
        let recipient = ChildParent::Agent {
            agent_id,
            session: None,
        };
        let give = async || {
            let inbox = AgentInbox::of(&state, &recipient).await.unwrap().unwrap();
            inbox
                .deliver_with(&state, message(), true, None, None)
                .await
                .unwrap();
        };
        give().await;
        // Handed on again while the Host holds it, it is not typed twice.
        give().await;
        assert_eq!(prompts.requests().len(), 1);
        assert_eq!(settle_all(&state, answer).await, 1);
        give().await;
        let requests = prompts.requests();
        assert_eq!(requests.len(), typed, "{answer:?}");
        assert_eq!(requests[0].handoff, requests[typed - 1].handoff);
        assert_eq!(requests[0].session, requests[typed - 1].session);
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_held_delegation_records_loss_without_making_up_a_write_receipt() {
    for answer in [
        FirstPrompt::LetGo(AgentExited),
        FirstPrompt::Written,
        FirstPrompt::Unknown,
        FirstPrompt::NotSaid,
    ] {
        let (_root, state, _, prompts) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
        let failure = delegate_once(&state, request()).await.unwrap_err();
        assert_eq!(
            failure.code,
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START
        );
        let task = receipt(failure.details.as_ref().unwrap());
        assert_eq!(settle_all(&state, answer).await, 1);
        let show = || {
            show_delegate_once(
                &state,
                DelegateOnceShowBody {
                    schema_version: 1,
                    task_id: task.task_id.clone(),
                    dispatch_id: task.dispatch_id.clone(),
                    generation: task.generation,
                },
            )
        };
        let shown = show().await.unwrap();
        assert_eq!(shown.get("firstPrompt"), answer.wire().as_ref(), "{shown}");
        let prompt = &shown["receipt"]["promptDelivery"];
        if matches!(answer, FirstPrompt::LetGo(_)) {
            assert_eq!(prompt["state"], "failed");
            assert_eq!(prompt["errorCode"], "agent_exited");
            state.phone_hub.shutdown().await;
            state.store.close().await;
            let (next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
            assert_eq!(delegate_once(&next, request()).await.unwrap(), shown);
        } else {
            assert_eq!(prompt["state"], "uncertain");
            assert!(prompt.get("evidence").is_none());
        }
        assert_eq!(prompts.requests().len(), 1);
    }
}

async fn complete_held_task(answer: FirstPrompt) {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
    let failure = delegate_once(&state, request()).await.unwrap_err();
    let active = receipt(failure.details.as_ref().unwrap());
    assert_eq!(settle_all(&state, answer).await, 1);
    bind_fixture_worker_context(&state, &active).await;
    let completed = complete_delegate_once(
        &state,
        DelegateOnceCompleteBody {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: active.task_id,
            dispatch_id: active.dispatch_id,
            generation: active.generation,
            session: active.session.unwrap(),
            result: Some("done".into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        receipt(&completed).status,
        WorkflowDispatchStateV1::Completed
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_worker_completes_a_held_delegation_after_the_host_types_it() {
    complete_held_task(FirstPrompt::Written).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_worker_completes_a_held_delegation_after_a_second_send() {
    complete_held_task(FirstPrompt::LetGo(WriteFailed)).await;
}

fn worker_report(
    state: &ServiceState,
    task: &DelegateOnceReceiptV1,
    answer: Value,
    activity: &str,
) {
    let session = task.session.as_ref().unwrap();
    let shown = json!({
        "schema_version":1, "session_id":session.session_id, "workspace_id":session.workspace_id,
        "session_class":"managed", "provider_id":session.provider_id, "lifecycle":"ready","health":"healthy",
        "runner_principal":session.runner_principal,"runner_instance":session.runner_instance,
        "channel_epoch":session.channel_epoch,"host_instance_id":session.host_instance_id,
        "terminal_epoch":session.terminal_epoch,"output_seq":"1",
        "agentRuntimeState":{"terminal_epoch":session.terminal_epoch,"revision":"1",
        "observed_through_output_seq":"1","lifecycle":"running","activity":activity,"attention":"none",
        "turn_completed_count":"0","fresh_prompt":answer}
    });
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", session.session_id)),
        shown.to_string(),
    )
    .unwrap();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_worker_still_holding_the_prompt_corrects_a_remembered_unknown() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
    let task = receipt(
        delegate_once(&state, request())
            .await
            .unwrap_err()
            .details
            .as_ref()
            .unwrap(),
    );
    settle_all(&state, FirstPrompt::Unknown).await;
    worker_report(&state, &task, json!({"state":"held"}), "waiting");
    let read = delegation_receipt(&state, task).await.unwrap();
    assert_eq!(read["firstPrompt"]["state"], "held");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_completed_worker_after_restart_can_show_its_lost_first_prompt() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
    let task = receipt(
        delegate_once(&state, request())
            .await
            .unwrap_err()
            .details
            .as_ref()
            .unwrap(),
    );
    state.phone_hub.shutdown().await;
    state.store.close().await;
    let (next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    let loss = json!({"state":"let_go","reason":"person_prompt"});
    worker_report(&next, &task, loss.clone(), "working");
    bind_fixture_worker_context(&next, &task).await;
    complete_delegate_once(
        &next,
        DelegateOnceCompleteBody {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: task.task_id.clone(),
            dispatch_id: task.dispatch_id.clone(),
            generation: task.generation,
            session: task.session.clone().unwrap(),
            result: Some("done".into()),
        },
    )
    .await
    .unwrap();
    let shown = show_delegate_once(
        &next,
        DelegateOnceShowBody {
            schema_version: 1,
            task_id: task.task_id.clone(),
            dispatch_id: task.dispatch_id.clone(),
            generation: task.generation,
        },
    )
    .await
    .unwrap();
    assert_eq!(shown["receipt"]["status"], "completed");
    assert_eq!(shown["firstPrompt"], loss);
    // A stale active receipt races completion. Recording must not fail the read.
    assert!(delegation_receipt(&next, task).await.is_ok());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_worker_busy_after_loss_reports_the_first_prompt_as_history() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
    let task = receipt(
        delegate_once(&state, request())
            .await
            .unwrap_err()
            .details
            .as_ref()
            .unwrap(),
    );
    settle_all(&state, FirstPrompt::LetGo(WriteFailed)).await;
    worker_report(
        &state,
        &task,
        FirstPrompt::LetGo(WriteFailed).wire().unwrap(),
        "working",
    );
    let shown = show_delegate_once(
        &state,
        DelegateOnceShowBody {
            schema_version: 1,
            task_id: task.task_id,
            dispatch_id: task.dispatch_id,
            generation: task.generation,
        },
    )
    .await
    .unwrap();
    assert_eq!(shown["settlement"]["state"], "working", "{shown}");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn sessions_show_keeps_a_first_prompt_when_the_session_is_gone() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
    let task = receipt(
        delegate_once(&state, request())
            .await
            .unwrap_err()
            .details
            .as_ref()
            .unwrap(),
    );
    settle_all(&state, FirstPrompt::Written).await;
    let session = task.session.unwrap();
    let request = test_request(
        &state,
        "sessions.show",
        &["sessions.show", "agent_spawn.first_prompt.v1"],
        json!({"schemaVersion":1,"sessionId":session.session_id,"workspaceId":session.workspace_id}),
    );
    let read = dispatch(&state, &serde_json::from_value(request).unwrap())
        .await
        .unwrap();
    assert_eq!(read["firstPrompt"]["state"], "written");
    assert_eq!(read["session"]["terminal_epoch"], session.terminal_epoch);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_unread_worker_does_not_end_a_first_prompt_wait() {
    for answer in [FirstPrompt::LetGo(WriteFailed), FirstPrompt::Unknown] {
        let (_root, state, _, _) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![held()]).await;
        let failure = delegate_once(&state, request()).await.unwrap_err();
        let task = receipt(failure.details.as_ref().unwrap());
        settle_all(&state, answer).await;
        let session = task.session.as_ref().unwrap();
        fs::write(
            state
                .hmux_identity
                .discovery_root
                .join(format!("session-{}.json", session.session_id)),
            "malformed",
        )
        .unwrap();
        if answer == FirstPrompt::Unknown {
            assert!(
                state
                    .first_prompts
                    .remembered(&session.session_id, &session.workspace_id)
                    .is_none()
            );
        }
        let read = delegation_receipt(&state, task.clone()).await.unwrap();
        assert_eq!(read["settlement"]["state"], "unavailable", "{read}");
        worker_report(&state, &task, answer.wire().unwrap(), "working");
        let read = delegation_receipt(&state, task).await.unwrap();
        assert_eq!(read["settlement"]["state"], "working", "{read}");
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn a_failed_first_prompt_query_only_reports_a_proven_absence() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let tool = &state.hmux_identity;
    write_fixture_executable(&tool.executable_path, "#!/bin/sh\nexit 1\n");
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &tool.executable_path,
        &tool.runtime_executable_path,
        &tool.discovery_root,
    )
    .unwrap();
    let body = SessionsShowBody {
        schema_version: 1,
        session_id: "absent".into(),
        workspace_id: Some("workspace-1".into()),
    };
    assert_eq!(
        show_session(&state, &body).await.unwrap_err(),
        "hmux_session_not_found"
    );
    // Discovery refuses a folder others can read, so nothing proves that the
    // Session is gone.
    let folder = &state.hmux_identity.discovery_root;
    crate::fixture_files::share_directory(folder);
    assert_eq!(
        show_session(&state, &body).await.unwrap_err(),
        "hmux_session_query_failed"
    );
}
