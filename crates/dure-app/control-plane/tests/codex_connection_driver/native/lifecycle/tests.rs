use crate::driver::native::lifecycle::Lifecycle;
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStartupGate, AgentStateReport,
    AgentTurnFailure, SessionFence,
};
use serde_json::Value;
use serde_json::json;
use std::fs;

mod descendants;
mod tools;

fn durable_thread_path() -> String {
    std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn fence() -> SessionFence {
    SessionFence {
        workspace_id: "fixture-workspace".into(),
        session_id: "fixture-session".into(),
        runner_principal: "fixture-user".into(),
        runner_instance: "fixture-runner".into(),
        channel_epoch: 1,
        host_instance_id: "fixture-host".into(),
        terminal_epoch: "fixture-terminal".into(),
    }
}

fn selected() -> Lifecycle {
    let mut projection = Lifecycle::default();
    projection
        .client(1, &json!({"id": 1, "method": "thread/start", "params": {}}))
        .unwrap();
    let report = projection
        .provider(
            1,
            &json!({"id": 1, "result": {"thread": {"id": "thread-main", "path": durable_thread_path()}}}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert!(report.identity_only);
    assert_eq!(
        report.conversation_identity.unwrap().expected_fence,
        Some(fence())
    );
    projection
}

#[test]
fn active_wait_flags_project_attention_and_clear_after_the_answer() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap();
    for (flags, activity, attention) in [
        (
            json!(["waitingOnApproval"]),
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
        ),
        (
            json!(["waitingOnUserInput"]),
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::InputRequired,
        ),
        (
            json!(["waitingOnUserInput", "waitingOnApproval"]),
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
        ),
        (
            json!([]),
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        ),
    ] {
        let message = json!({"method": "thread/status/changed", "params": {
            "threadId": "thread-main", "status": {"type": "active", "activeFlags": flags}
        }});
        assert!(
            projection
                .provider(2, &message, &fence())
                .unwrap()
                .is_none()
        );
        let report = projection
            .provider(1, &message, &fence())
            .unwrap()
            .expect("the selected provider's waiting state must reach the Host");
        assert_eq!(report.activity, activity);
        assert_eq!(report.attention, attention);
        assert!(!report.identity_only);
        assert!(!report.turn_completed);
    }
}

#[test]
fn active_resume_and_reconciliation_retain_approval_attention() {
    let mut projection = Lifecycle::default();
    projection
        .client(
            1,
            &json!({"id": 1, "method": "thread/resume", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    let thread = json!({"id": "thread-main", "path": durable_thread_path(),
        "status": {"type": "active", "activeFlags": ["waitingOnApproval"]},
        "turns": [{"id": "turn-main", "status": "inProgress"}]});
    let resumed = projection
        .provider(1, &json!({"id": 1, "result": {"thread": thread}}), &fence())
        .unwrap()
        .unwrap();
    assert_eq!(resumed.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(resumed.attention, AgentRuntimeAttention::ApprovalRequired);
    assert!(!resumed.identity_only);
    let request = projection.reconciliation_request(1).unwrap();
    let reply = json!({"id": request["id"], "result": {"thread": thread}});
    let report = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(report.attention, AgentRuntimeAttention::ApprovalRequired);
    let stale = projection.reconciliation_request(1).unwrap();
    projection
        .provider(
            1,
            &json!({"method": "thread/status/changed", "params": {
                "threadId": "thread-main", "status": {"type": "active", "activeFlags": []}
            }}),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(
                1,
                &json!({"id": stale["id"], "result": {"thread": thread}}),
                &fence()
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn working_descendant_keeps_completed_parent_working() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "parent-turn", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(
            1,
            &json!({"method": "thread/started", "params": {"thread": {
                "id": "child", "parentThreadId": "thread-main", "status": {"type": "active"}
            }}}),
            &fence(),
        )
        .unwrap();
    let report = projection
        .provider(
            1,
            &event("turn/completed", "parent-turn", "completed"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        report.activity,
        AgentRuntimeActivity::Working,
        "parent completion must not declare the still-working subtree idle"
    );
    assert!(!report.turn_completed);
    let report = projection
        .provider(
            1,
            &json!({"method": "thread/status/changed", "params": {
                "threadId": "child", "status": {"type": "idle"}
            }}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(report.turn_completion_id.as_deref(), Some("parent-turn"));
}

#[test]
fn fresh_thread_path_must_exist_before_publishing_resume_identity() {
    let root = tempfile::tempdir().unwrap();
    let thread_path = root.path().join("fresh-thread.jsonl");
    let mut projection = Lifecycle::default();
    projection
        .client(1, &json!({"id": 1, "method": "thread/start", "params": {}}))
        .unwrap();
    assert!(
        projection
            .provider(
                1,
                &json!({"id": 1, "result": {"thread": {"id": "thread-main", "path": thread_path.to_string_lossy()}}}),
                &fence()
            )
            .unwrap()
            .is_none(),
        "a fresh Codex thread is not exact-resumable until its announced file exists"
    );

    fs::write(&thread_path, "{}\n").unwrap();
    let report = projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Working);
    assert_eq!(
        report.conversation_identity.unwrap().conversation_id,
        "thread-main"
    );
}

#[test]
fn picker_initialization_cannot_consume_the_tuis_pending_selection() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .client(
            1,
            &json!({"id": 7, "method": "thread/resume", "params": {"threadId": "thread-next"}}),
        )
        .unwrap();
    projection
        .client(2, &json!({"id": 7, "method": "initialize", "params": {}}))
        .unwrap();
    assert!(
        projection
            .provider(
                2,
                &json!({"id": 7, "result": {"userAgent": "picker"}}),
                &fence()
            )
            .unwrap()
            .is_none()
    );
    let selected = projection
        .provider(
            1,
            &json!({"id": 7, "result": {"thread": {"id": "thread-next", "path": durable_thread_path()}}}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        selected.conversation_identity.unwrap().conversation_id,
        "thread-next"
    );
    assert!(projection.is_selected_connection(1));
}

#[test]
fn helper_notifications_and_disconnect_do_not_settle_the_selected_turn() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(
                2,
                &event("turn/completed", "turn-one", "completed"),
                &fence()
            )
            .unwrap()
            .is_none()
    );
    projection.disconnected(2);
    assert!(projection.is_selected_connection(1));
    let completed = projection
        .provider(
            1,
            &event("turn/completed", "turn-one", "completed"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(completed.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(completed.turn_completion_id.as_deref(), Some("turn-one"));
}

#[test]
fn temporary_clients_retire_pending_requests_and_a_new_selection_owns_events() {
    let mut projection = selected();
    for connection in 2..40 {
        projection
            .client(
                connection,
                &json!({"id": 0, "method": "initialize", "params": {}}),
            )
            .unwrap();
        projection.disconnected(connection);
    }
    projection.disconnected(1);
    assert!(projection.reconciliation_request(1).is_none());
    projection
        .client(
            40,
            &json!({"id": 0, "method": "thread/resume", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    projection
        .provider(
            40,
            &json!({"id": 0, "result": {"thread": {"id": "thread-main", "path": durable_thread_path()}}}),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(
                1,
                &event("turn/started", "stale-turn", "inProgress"),
                &fence()
            )
            .unwrap()
            .is_none()
    );
    let started = projection
        .provider(
            40,
            &event("turn/started", "new-turn", "inProgress"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(started.activity, AgentRuntimeActivity::Working);
    assert_eq!(
        started.conversation_identity.unwrap().conversation_id,
        "thread-main"
    );
}

#[test]
fn reconciliation_is_private_to_the_selected_connection() {
    let mut projection = selected();
    assert!(projection.reconciliation_request(2).is_none());
    let request = projection.reconciliation_request(1).unwrap();
    let reply = json!({"id": request["id"], "result": {"thread": {"id": "thread-main", "status": {"type": "idle"}}}});
    assert!(projection.provider(2, &reply, &fence()).unwrap().is_none());
    assert!(projection.provider(1, &reply, &fence()).unwrap().is_some());
}

#[test]
fn fresh_server_initialization_establishes_input_readiness_before_the_lazy_thread() {
    let mut projection = Lifecycle::default();
    projection
        .client(1, &json!({"id": 0, "method": "initialize", "params": {}}))
        .unwrap();
    let report = projection
        .provider(
            1,
            &json!({"id": 0, "result": {"userAgent": "codex"}}),
            &fence(),
        )
        .unwrap();
    assert!(
        report.is_some(),
        "first Enter needs an authoritative runtime baseline"
    );
    let report = report.unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert!(!report.identity_only);
    assert!(report.conversation_identity.is_none());
    projection
        .client(2, &json!({"id": 0, "method": "initialize", "params": {}}))
        .unwrap();
    assert!(
        projection
            .provider(
                2,
                &json!({"id": 0, "result": {"userAgent": "picker"}}),
                &fence()
            )
            .unwrap()
            .is_none(),
        "a helper must not publish another fresh-server boundary over subsequent input"
    );
}

/// The app-server's answer for an account whose login is missing or expired,
/// recorded from Codex 0.166.0 for both cases.
fn signed_out_account(id: u64) -> Value {
    json!({"id": id, "result": {"account": null, "requiresOpenaiAuth": true, "workspaceRouting": null}})
}

/// Codex shows its sign-in screen and reads no input, not even the prompt its
/// launch command carried, when the account it starts with has no usable
/// login. Without this report the Host shows a merely waiting agent.
#[test]
fn signed_out_account_before_a_session_reports_that_codex_needs_a_person() {
    let mut projection = Lifecycle::default();
    projection
        .client(1, &json!({"id": 0, "method": "initialize", "params": {}}))
        .unwrap();
    projection
        .provider(
            1,
            &json!({"id": 0, "result": {"userAgent": "codex"}}),
            &fence(),
        )
        .unwrap();
    projection
        .client(
            1,
            &json!({"id": 1, "method": "account/read", "params": {"refreshToken": true}}),
        )
        .unwrap();

    let report = projection
        .provider(1, &signed_out_account(1), &fence())
        .unwrap()
        .expect("the sign-in screen must reach the Host");
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(report.attention, AgentRuntimeAttention::InputRequired);
    // The typed gate is what lets the Host name a sign-in exit; nothing here
    // reads the terminal.
    assert_eq!(report.startup_gate, Some(AgentStartupGate::Login));
    assert!(!report.identity_only);
    assert!(!report.turn_completed);
    assert!(report.conversation_identity.is_none());

    // After sign-in Codex starts its session and takes up the queued prompt;
    // that first turn is what moves the Host off the attention.
    projection
        .client(1, &json!({"id": 2, "method": "thread/start", "params": {}}))
        .unwrap();
    projection
        .provider(
            1,
            &json!({"id": 2, "result": {"thread": {"id": "thread-main", "path": durable_thread_path()}}}),
            &fence(),
        )
        .unwrap();
    let report = projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Working);
    assert_eq!(report.attention, AgentRuntimeAttention::None);
    assert_eq!(report.startup_gate, None);
}

#[test]
fn only_an_explicit_signed_out_reading_before_a_session_claims_the_sign_in_screen() {
    let readings = [
        // Signed in.
        json!({"id": 1, "result": {"account": {"type": "chatgpt"}, "requiresOpenaiAuth": true}}),
        // A provider that needs no OpenAI login never shows the screen.
        json!({"id": 1, "result": {"account": null, "requiresOpenaiAuth": false}}),
        // Missing evidence claims nothing.
        json!({"id": 1, "result": {"account": null}}),
        json!({"id": 1, "result": {}}),
        json!({"id": 1, "error": {"code": -32603, "message": "account/read failed"}}),
    ];
    for reading in readings {
        let mut projection = Lifecycle::default();
        projection
            .client(1, &json!({"id": 1, "method": "account/read", "params": {}}))
            .unwrap();
        assert!(
            projection
                .provider(1, &reading, &fence())
                .unwrap()
                .is_none(),
            "{reading} must not report a sign-in screen"
        );
    }

    // Once a conversation runs, an account reading is not Codex's start-up
    // screen; a helper's read must not raise attention over live work.
    let mut projection = selected();
    projection
        .client(2, &json!({"id": 1, "method": "account/read", "params": {}}))
        .unwrap();
    assert!(
        projection
            .provider(2, &signed_out_account(1), &fence())
            .unwrap()
            .is_none()
    );

    // A response nobody asked for is not an account reading either.
    let mut projection = Lifecycle::default();
    assert!(
        projection
            .provider(1, &signed_out_account(7), &fence())
            .unwrap()
            .is_none()
    );
}

/// A `hooks/list` reply with one hook of each `trust`, in the fields that
/// Codex 0.142.5 and 0.179.0 share.
fn listed_hooks(id: u64, trust: &[&str]) -> Value {
    let hooks: Vec<Value> = trust
        .iter()
        .map(|trust| json!({"key": "hooks.json:stop:0:0", "eventName": "stop", "enabled": true, "trustStatus": trust}))
        .collect();
    json!({"id": id, "result": {"data": [{"cwd": "/project", "hooks": hooks, "warnings": [], "errors": []}]}})
}

/// A Codex that has listed its hooks at its start, as its screen asks for them.
fn listing(trust: &[&str]) -> (Lifecycle, Option<AgentStateReport>) {
    let mut projection = Lifecycle::default();
    projection
        .client(
            1,
            &json!({"id": 1, "method": "hooks/list", "params": {"cwds": ["/project"]}}),
        )
        .unwrap();
    let report = projection
        .provider(1, &listed_hooks(1, trust), &fence())
        .unwrap();
    (projection, report)
}

/// With a hook that is new or changed Codex asks about it and reads no input,
/// not even the prompt its launch command carried (#2613). It starts its
/// conversation once the person has answered, also without a prompt.
#[test]
fn hooks_to_review_before_a_session_report_that_codex_needs_a_person_until_it_starts() {
    for (trust, method) in [
        (&["trusted", "untrusted"][..], "thread/start"),
        (&["modified"], "thread/resume"),
        (&["untrusted"], "thread/fork"),
    ] {
        let (mut projection, report) = listing(trust);
        let question = report.expect("the question must reach the Host");
        assert_eq!(question.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(question.attention, AgentRuntimeAttention::InputRequired);
        // No sign-in, and a Host names no other gate.
        assert_eq!(question.startup_gate, None);
        assert!(!question.identity_only && !question.turn_completed);
        // The Host takes the question, and recovery can repeat it until then.
        assert_eq!(
            projection.unsettled_hook_review(&fence()).as_ref(),
            Some(&question)
        );
        assert_eq!(
            projection.host_reports(question.clone(), &fence()),
            std::slice::from_ref(&question)
        );
        projection.admitted(&question);
        assert!(projection.hook_review_is_unsettled(), "{method}");

        projection
            .client(1, &json!({"id": 2, "method": method, "params": {}}))
            .unwrap();
        let rest = projection
            .provider(
                1,
                &json!({"id": 2, "result": {"thread": {"id": "thread-main"}}}),
                &fence(),
            )
            .unwrap()
            .expect("the answer must reach the Host");
        // Recovery asks Codex about the selected conversation, including a fork.
        assert_eq!(projection.unsettled_hook_review(&fence()), None);
        let read = projection.reconciliation_request(1).unwrap();
        assert_eq!(read["params"]["threadId"], "thread-main");
        // The Host keeps a question open over a report that only rests, so one
        // of work goes ahead, and both go again when it took only that one.
        for _ in 0..2 {
            let reports = projection.host_reports(rest.clone(), &fence());
            let said: Vec<_> = reports
                .iter()
                .map(|report| (report.activity, report.attention))
                .collect();
            assert_eq!(
                said,
                [
                    (AgentRuntimeActivity::Working, AgentRuntimeAttention::None),
                    (AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None),
                ],
                "{method}"
            );
            assert!(
                reports
                    .iter()
                    .all(|report| !report.identity_only && !report.turn_completed)
            );
            projection.admitted(&reports[0]);
            assert!(projection.hook_review_is_unsettled(), "{method}");
        }
        projection.admitted(&rest);
        assert!(!projection.hook_review_is_unsettled(), "{method}");
        assert_eq!(projection.unsettled_hook_review(&fence()), None);
        assert_eq!(projection.host_reports(rest.clone(), &fence()), [rest]);

        // From now on a list is the person's own look at the hooks (`/hooks`).
        projection
            .client(1, &json!({"id": 3, "method": "hooks/list", "params": {}}))
            .unwrap();
        assert_eq!(
            projection
                .provider(1, &listed_hooks(3, &["untrusted"]), &fence())
                .unwrap(),
            None,
            "{method}"
        );
    }
}

/// A resumed conversation that already works says itself that the question is
/// over, and nothing may repeat it later.
#[test]
fn a_resumed_turn_settles_the_question_about_hooks() {
    let (mut projection, question) = listing(&["untrusted"]);
    projection.admitted(&question.unwrap());
    projection
        .client(
            1,
            &json!({"id": 2, "method": "thread/resume", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    let reply = json!({"id": 2, "result": {"thread": {
        "id": "thread-main",
        "status": {"type": "active", "activeFlags": []},
        "turns": [{"id": "turn-1", "status": "inProgress"}]
    }}});
    let working = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(working.activity, AgentRuntimeActivity::Working);
    assert_eq!(projection.unsettled_hook_review(&fence()), None);
    assert_eq!(
        projection.host_reports(working.clone(), &fence()),
        std::slice::from_ref(&working)
    );
    projection.admitted(&working);
    assert!(!projection.hook_review_is_unsettled());
}

/// The driver follows no subagent's conversation, but resuming one ends the
/// question as well.
#[test]
fn a_resumed_subagent_ends_the_question_about_hooks() {
    let (mut projection, question) = listing(&["untrusted"]);
    projection.admitted(&question.unwrap());
    projection
        .client(
            1,
            &json!({"id": 2, "method": "thread/resume", "params": {}}),
        )
        .unwrap();
    let reply = json!({"id": 2, "result": {"thread": {"id": "thread-sub", "parentThreadId": "thread-main"}}});
    let rest = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(rest.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(rest.attention, AgentRuntimeAttention::None);
    assert_eq!(projection.host_reports(rest, &fence()).len(), 2);
}

/// The Host missed the answer and the whole first turn. What it learns later is
/// that the turn finished, and a side conversation in between claims nothing.
#[test]
fn a_turn_the_host_missed_after_the_question_is_still_reported_as_finished() {
    let (mut projection, question) = listing(&["untrusted"]);
    projection.admitted(&question.unwrap());
    for (id, method, reply) in [
        (2, "thread/start", json!({"id": "thread-main"})),
        (
            3,
            "thread/fork",
            json!({"id": "thread-side", "ephemeral": true}),
        ),
    ] {
        projection
            .client(1, &json!({"id": id, "method": method, "params": {}}))
            .unwrap();
        let reply = json!({"id": id, "result": {"thread": reply}});
        let report = projection.provider(1, &reply, &fence()).unwrap();
        assert_eq!(report.is_some(), method == "thread/start");
        if method == "thread/start" {
            let started = json!({"method": "turn/started", "params": {"threadId": "thread-main", "turn": {"id": "turn-1"}}});
            projection.provider(1, &started, &fence()).unwrap().unwrap();
        }
    }
    let completed = json!({"method": "turn/completed", "params": {"threadId": "thread-main", "turn": {"id": "turn-1", "status": "completed"}}});
    projection.provider(1, &completed, &fence()).unwrap();

    assert_eq!(projection.unsettled_hook_review(&fence()), None);
    let request = projection.reconciliation_request(1).unwrap();
    let reply = json!({"id": request["id"], "result": {"thread": {"id": "thread-main", "status": {"type": "idle"}}}});
    let finished = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(finished.turn_completion_id.as_deref(), Some("turn-1"));
    let reports = projection.host_reports(finished.clone(), &fence());
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1], finished);
}

/// Codex lists its hooks right after the person signed in.
#[test]
fn hooks_to_review_after_a_sign_in_replace_the_sign_in_gate() {
    let mut projection = Lifecycle::default();
    let mut answer = |id: u64, method: &str, reply: Value| {
        projection
            .client(1, &json!({"id": id, "method": method, "params": {}}))
            .unwrap();
        projection.provider(1, &reply, &fence()).unwrap()
    };
    let signed_out = answer(1, "account/read", signed_out_account(1)).unwrap();
    assert_eq!(signed_out.startup_gate, Some(AgentStartupGate::Login));
    let account =
        json!({"id": 2, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}});
    assert_eq!(answer(2, "account/read", account), None);
    let question = answer(3, "hooks/list", listed_hooks(3, &["untrusted"])).unwrap();
    assert_eq!(question.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(question.startup_gate, None);
}

#[test]
fn only_hooks_to_review_before_a_session_claim_the_question() {
    for trust in [&[][..], &["trusted", "managed"]] {
        assert_eq!(listing(trust).1, None, "{trust:?}");
    }
    // A reply that says nothing about trust claims nothing.
    let mut projection = Lifecycle::default();
    projection
        .client(1, &json!({"id": 1, "method": "hooks/list", "params": {}}))
        .unwrap();
    let untold = json!({"id": 1, "result": {"data": [{"hooks": [{"eventName": "stop"}]}]}});
    assert_eq!(projection.provider(1, &untold, &fence()).unwrap(), None);

    // The person's own look at the hooks, in a running conversation.
    let mut projection = selected();
    projection
        .client(1, &json!({"id": 9, "method": "hooks/list", "params": {}}))
        .unwrap();
    assert_eq!(
        projection
            .provider(1, &listed_hooks(9, &["untrusted"]), &fence())
            .unwrap(),
        None
    );
}

fn event(method: &str, id: &str, status: &str) -> Value {
    json!({"method": method, "params": {"threadId": "thread-main", "turn": {"id": id, "status": status}}})
}

fn goal(status: &str) -> Value {
    json!({"method": "thread/goal/updated", "params": {"threadId": "thread-main", "goal": {"threadId": "thread-main", "status": status}}})
}

/// A goal's turn that fails at the account's limit names the limit, so the
/// goal moves to another account at once; one the person interrupted ends
/// plain, whatever error it carries. Neither completes the goal.
#[test]
fn failed_and_interrupted_turns_settle_an_active_goal_without_completing_it() {
    for (status, attention, failure) in [
        (
            "failed",
            AgentRuntimeAttention::Error,
            Some(AgentTurnFailure::UsageLimit),
        ),
        ("interrupted", AgentRuntimeAttention::None, None),
    ] {
        let mut projection = selected();
        projection.provider(1, &goal("active"), &fence()).unwrap();
        let working = projection
            .provider(
                1,
                &event("turn/started", "turn-one", "inProgress"),
                &fence(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(working.activity, AgentRuntimeActivity::Working);
        let mut ended = event("turn/completed", "turn-one", status);
        ended["params"]["turn"]["error"] = json!({"codexErrorInfo": "usageLimitExceeded"});
        let idle = projection.provider(1, &ended, &fence()).unwrap().unwrap();
        assert_eq!(idle.activity, AgentRuntimeActivity::Waiting, "{status}");
        assert_eq!(idle.attention, attention, "{status}");
        assert_eq!(idle.turn_failure, failure, "{status}");
        assert!(!idle.turn_completed, "{status}");
        assert_eq!(idle.turn_completion_id, None, "{status}");
    }
}

/// While a child agent still works, the parent's failed turn reports work
/// alone: the Host refuses a gate or a failure beside it. Once the child
/// settles, the kept report says what ended the turn.
#[test]
fn a_working_child_holds_back_the_parents_sign_out_or_limit_until_it_settles() {
    let login = Some(AgentStartupGate::Login);
    let usage = Some(AgentTurnFailure::UsageLimit);
    for (info, attention, gate, failure) in [
        (
            "unauthorized",
            AgentRuntimeAttention::InputRequired,
            login,
            None,
        ),
        (
            "usageLimitExceeded",
            AgentRuntimeAttention::Error,
            None,
            usage,
        ),
    ] {
        let mut projection = selected();
        projection
            .provider(
                1,
                &event("turn/started", "parent-turn", "inProgress"),
                &fence(),
            )
            .unwrap();
        projection
            .provider(
                1,
                &json!({"method": "thread/started", "params": {"thread": {
                    "id": "child", "parentThreadId": "thread-main", "status": {"type": "active"}
                }}}),
                &fence(),
            )
            .unwrap();
        let mut failed = event("turn/completed", "parent-turn", "failed");
        failed["params"]["turn"]["error"] = json!({"message": "m", "codexErrorInfo": info});
        let held = projection.provider(1, &failed, &fence()).unwrap().unwrap();
        assert_eq!(held.activity, AgentRuntimeActivity::Working, "{info}");
        assert_eq!(held.attention, AgentRuntimeAttention::None, "{info}");
        assert_eq!(held.startup_gate, None, "{info}");
        assert_eq!(held.turn_failure, None, "{info}");
        let settled = projection
            .provider(
                1,
                &json!({"method": "thread/status/changed", "params": {
                    "threadId": "child", "status": {"type": "idle"}
                }}),
                &fence(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(settled.activity, AgentRuntimeActivity::Waiting, "{info}");
        assert!(!settled.turn_completed, "{info}");
        assert_eq!(settled.attention, attention, "{info}");
        assert_eq!(settled.startup_gate, gate, "{info}");
        assert_eq!(settled.turn_failure, failure, "{info}");
    }
}

/// A failed turn tells the Host what about the account ended it, from the
/// app-server's `codexErrorInfo` (codex app-server protocol v2, the same
/// classification the Chat bridge reads): refused as unauthorized, the account
/// is signed out mid-conversation and the Host holds prompts at the sign-in
/// gate; stopped at the account's limit, the Host keeps the typed limit, so a
/// move to another account goes at once (#3246). A status read after the turn
/// says the same, and the next turn moves both off. So does a fault that passes,
/// which recovery goes on after. Any other failure stays a plain ended turn.
#[test]
fn a_failed_turn_tells_the_host_a_sign_out_or_the_accounts_limit() {
    use AgentRuntimeAttention::{Error, InputRequired, None as Resting};
    let login = Some(AgentStartupGate::Login);
    let usage = Some(AgentTurnFailure::UsageLimit);
    let rate = Some(AgentTurnFailure::RateLimit);
    let fault = Some(AgentTurnFailure::ProviderError);
    for (info, attention, gate, failure) in [
        (json!("unauthorized"), InputRequired, login, None),
        (
            json!({"responseStreamConnectionFailed": {"httpStatusCode": 401}}),
            InputRequired,
            login,
            None,
        ),
        (json!("usageLimitExceeded"), Error, None, usage),
        (json!("organizationSpendLimitExceeded"), Error, None, usage),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 402}}),
            Error,
            None,
            usage,
        ),
        (json!("rateLimitExceeded"), Error, None, rate),
        (
            json!({"responseTooManyFailedAttempts": {"httpStatusCode": 429}}),
            Error,
            None,
            rate,
        ),
        (json!("sessionBudgetExceeded"), Resting, None, None),
        (json!("badRequest"), Resting, None, None),
        // A fault that passes cut the turn off (#4529).
        (json!("internalServerError"), Error, None, fault),
        (json!("serverOverloaded"), Error, None, fault),
        (
            json!({"responseStreamDisconnected": {"httpStatusCode": null}}),
            Error,
            None,
            fault,
        ),
    ] {
        let mut projection = selected();
        projection
            .provider(
                1,
                &event("turn/started", "turn-one", "inProgress"),
                &fence(),
            )
            .unwrap();
        let mut failed = event("turn/completed", "turn-one", "failed");
        failed["params"]["turn"]["error"] = json!({"message": "m", "codexErrorInfo": info});
        let ended = projection.provider(1, &failed, &fence()).unwrap().unwrap();
        let read_after = |projection: &mut Lifecycle, status: &str| {
            let reply = reconciliation(projection, status);
            projection.provider(1, &reply, &fence()).unwrap().unwrap()
        };
        let idle = read_after(&mut projection, "idle");
        let system_error = read_after(&mut projection, "systemError");
        for report in [ended, idle, system_error] {
            // The shape the Host accepts a typed failure in.
            assert_eq!(report.activity, AgentRuntimeActivity::Waiting, "{info}");
            assert!(!report.turn_completed, "{info}");
            assert!(!report.identity_only, "{info}");
            assert!(!report.background_work, "{info}");
            assert_eq!(report.attention, attention, "{info}");
            assert_eq!(report.startup_gate, gate, "{info}");
            assert_eq!(report.turn_failure, failure, "{info}");
        }
        let next = projection
            .provider(
                1,
                &event("turn/started", "turn-two", "inProgress"),
                &fence(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(next.activity, AgentRuntimeActivity::Working, "{info}");
        assert_eq!(next.attention, Resting, "{info}");
        assert_eq!(next.startup_gate, None, "{info}");
        assert_eq!(next.turn_failure, None, "{info}");
    }
}

/// A broken stream, as Codex 0.180 words it, is told once the parent's last
/// child settled. When a child works again later, the parent only rests after
/// it: told again, the old fault would read as a new one, and an agent the
/// person left stopped would go on (#4529).
#[test]
fn a_turn_a_fault_cut_off_is_told_once() {
    let broke = "stream disconnected before completion: error sending request";
    for (message, failure) in [
        (broke, Some(AgentTurnFailure::ProviderError)),
        ("the request was refused", None),
    ] {
        let mut projection = selected();
        let mut told = |message: Value| {
            let report = projection.provider(1, &message, &fence()).unwrap().unwrap();
            projection.admitted(&report);
            (report.activity, report.turn_failure)
        };
        let child = |status: &str| {
            json!({"method": "thread/status/changed", "params": {
                "threadId": "child", "status": {"type": status}
            }})
        };
        let working = (AgentRuntimeActivity::Working, None);
        let resting = (AgentRuntimeActivity::Waiting, None);
        told(event("turn/started", "parent-turn", "inProgress"));
        told(json!({"method": "thread/started", "params": {"thread": {
            "id": "child", "parentThreadId": "thread-main", "status": {"type": "active"}
        }}}));
        let mut failed = event("turn/completed", "parent-turn", "failed");
        failed["params"]["turn"]["error"] = json!({"message": message, "codexErrorInfo": "other"});
        assert_eq!(told(failed), working, "{message}");
        assert_eq!(
            told(child("idle")),
            (AgentRuntimeActivity::Waiting, failure),
            "{message}"
        );
        assert_eq!(told(child("active")), working, "{message}");
        assert_eq!(told(child("idle")), resting, "{message}");
        let reply = reconciliation(&mut projection, "systemError");
        let read = projection.provider(1, &reply, &fence()).unwrap().unwrap();
        assert_eq!((read.activity, read.turn_failure), resting, "{message}");
    }
}

/// A resumed thread whose last turn stopped at a limit, maybe on the account
/// the limit moved it off, does not stop at that limit again.
#[test]
fn a_resumed_threads_old_limit_is_not_this_sessions() {
    let mut projection = Lifecycle::default();
    projection
        .client(
            1,
            &json!({"id": 1, "method": "thread/resume", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    let resumed = projection
        .provider(
            1,
            &json!({"id": 1, "result": {"thread": {
                "id": "thread-main",
                "path": durable_thread_path(),
                "status": {"type": "idle"},
                "turns": [{"id": "turn-old", "status": "failed",
                    "error": {"message": "m", "codexErrorInfo": "usageLimitExceeded"}}]
            }}}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(resumed.attention, AgentRuntimeAttention::None);
    assert_eq!(resumed.turn_failure, None);
    let reply = reconciliation(&mut projection, "idle");
    let read = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(read.attention, AgentRuntimeAttention::None);
    assert_eq!(read.turn_failure, None);
}

#[test]
fn only_successful_nonactive_goal_boundaries_count_as_completion() {
    for (goal_state, activity, completed) in [
        ("none", AgentRuntimeActivity::Waiting, true),
        ("complete", AgentRuntimeActivity::Waiting, true),
        ("active", AgentRuntimeActivity::Working, false),
        ("usageLimited", AgentRuntimeActivity::Waiting, false),
        ("budgetLimited", AgentRuntimeActivity::Waiting, false),
        ("unknown-future-state", AgentRuntimeActivity::Working, false),
    ] {
        let mut projection = selected();
        projection.provider(1, &goal(goal_state), &fence()).unwrap();
        projection
            .provider(
                1,
                &event("turn/started", "turn-one", "inProgress"),
                &fence(),
            )
            .unwrap();
        let report = projection
            .provider(
                1,
                &event("turn/completed", "turn-one", "completed"),
                &fence(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(report.activity, activity);
        assert_eq!(report.turn_completed, completed);
    }
}

#[test]
fn another_threads_failure_does_not_settle_the_selected_pane() {
    let mut projection = selected();
    let mut failure = event("turn/completed", "child-turn", "failed");
    failure["params"]["threadId"] = json!("thread-child");
    assert!(
        projection
            .provider(1, &failure, &fence())
            .unwrap()
            .is_none()
    );
}

#[test]
fn older_completion_cannot_overwrite_a_newer_active_turn() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(
            1,
            &event("turn/started", "turn-two", "inProgress"),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(1, &event("turn/completed", "turn-one", "failed"), &fence())
            .unwrap()
            .is_none()
    );
}

#[test]
fn old_success_cannot_complete_a_newer_failed_turn() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-old", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(
            1,
            &event("turn/started", "turn-current", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(
            1,
            &event("turn/completed", "turn-current", "failed"),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(
                1,
                &event("turn/completed", "turn-old", "completed"),
                &fence()
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn repeated_start_cannot_reopen_an_already_ended_turn() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-current", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(
            1,
            &event("turn/completed", "turn-current", "interrupted"),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(
                1,
                &event("turn/started", "turn-current", "inProgress"),
                &fence()
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn late_goal_read_cannot_replace_a_newer_goal_notification() {
    let mut projection = selected();
    projection
        .client(
            1,
            &json!({"id": 2, "method": "thread/goal/get", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    projection.provider(1, &goal("active"), &fence()).unwrap();
    projection
        .provider(1, &json!({"id": 2, "result": {"goal": null}}), &fence())
        .unwrap();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    let report = projection
        .provider(
            1,
            &event("turn/completed", "turn-one", "completed"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Working);
    assert!(!report.turn_completed);
}

#[test]
fn native_fork_reports_the_child_turn_without_a_goal_read() {
    // The fork reply includes history in Codex 0.142.5 and omits it in 0.179.0.
    for turns in [json!([{"id": "past", "status": "completed"}]), json!([])] {
        let mut projection = Lifecycle::default();
        let request = json!({"id": 1, "method": "thread/fork", "params": {"threadId": "source"}});
        projection.client(1, &request).unwrap();
        let reply = json!({"id": 1, "result": {"thread": {
            "id": "thread-main", "forkedFromId": "source", "path": durable_thread_path(),
            "status": {"type": "idle"}, "turns": turns
        }}});
        let fork = projection.provider(1, &reply, &fence()).unwrap();
        let started = event("turn/started", "new", "inProgress");
        let completed = event("turn/completed", "new", "completed");
        let working = projection.provider(1, &started, &fence()).unwrap();
        let finished = projection.provider(1, &completed, &fence()).unwrap();
        assert_eq!(
            working.map(|report| report.activity),
            Some(AgentRuntimeActivity::Working)
        );
        let fork = fork.unwrap();
        assert!(fork.identity_only);
        let identity = fork.conversation_identity.unwrap();
        assert_eq!(identity.conversation_id, "thread-main");
        assert_eq!(identity.expected_fence, Some(fence()));
        let finished = finished.unwrap();
        assert_eq!(finished.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(finished.turn_completion_id.as_deref(), Some("new"));
    }
}

#[test]
fn a_later_fork_cannot_replace_the_host_conversation_mid_turn() {
    let mut projection = selected();
    let started = event("turn/started", "original", "inProgress");
    projection.provider(1, &started, &fence()).unwrap().unwrap();
    let request = json!({"id": 2, "method": "thread/fork", "params": {"threadId": "thread-main"}});
    projection.client(1, &request).unwrap();
    let reply = json!({"id": 2, "result": {"thread": {
        "id": "fork", "forkedFromId": "thread-main", "path": durable_thread_path()
    }}});
    assert!(projection.provider(1, &reply, &fence()).unwrap().is_none());
    let completed = event("turn/completed", "original", "completed");
    let report = projection
        .provider(1, &completed, &fence())
        .unwrap()
        .unwrap();
    assert_eq!(report.turn_completion_id.as_deref(), Some("original"));
    assert_eq!(
        report.conversation_identity.unwrap().conversation_id,
        "thread-main"
    );
}

#[test]
fn ephemeral_fork_cannot_displace_a_pending_selection() {
    let mut projection = Lifecycle::default();
    let start = json!({"id": 1, "method": "thread/start", "params": {}});
    let side = json!({"id": 2, "method": "thread/fork", "params": {
        "threadId": "source", "ephemeral": true
    }});
    projection.client(1, &start).unwrap();
    projection.client(1, &side).unwrap();
    let reply = json!({"id": 2, "result": {"thread": {"id": "side", "ephemeral": true}}});
    assert!(projection.provider(1, &reply, &fence()).unwrap().is_none());
    let reply = json!({"id": 1, "result": {"thread": {"id": "thread-main"}}});
    projection.provider(1, &reply, &fence()).unwrap();
    let read = projection.reconciliation_request(1).unwrap();
    assert_eq!(read["params"]["threadId"], "thread-main");
}

#[test]
fn ephemeral_title_thread_does_not_replace_the_native_conversation() {
    let mut projection = selected();
    projection
        .client(
            1,
            &json!({"id": 2, "method": "thread/start", "params": {"ephemeral": true}}),
        )
        .unwrap();
    assert!(
        projection
            .provider(
                1,
                &json!({"id": 2, "result": {"thread": {"id": "title-thread", "ephemeral": true}}}),
                &fence()
            )
            .unwrap()
            .is_none()
    );
    projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap();
    let report = projection
        .provider(1, &event("turn/completed", "turn-main", "failed"), &fence())
        .unwrap()
        .unwrap();
    assert_eq!(
        report.conversation_identity.unwrap().conversation_id,
        "thread-main"
    );
}

#[test]
fn server_request_ids_cannot_consume_client_response_correlations() {
    let mut projection = Lifecycle::default();
    projection
        .client(1, &json!({"id": 1, "method": "thread/start", "params": {}}))
        .unwrap();
    assert!(projection.provider(1, &json!({"id": 1, "method": "item/commandExecution/requestApproval", "params": {"threadId": "other-thread"}}), &fence()).unwrap().is_none());
    let report = projection
        .provider(
            1,
            &json!({"id": 1, "result": {"thread": {"id": "thread-main", "path": durable_thread_path()}}}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        report.conversation_identity.unwrap().conversation_id,
        "thread-main"
    );
}

#[test]
fn goal_completion_after_the_turn_settles_the_same_completion_once() {
    let mut projection = selected();
    projection.provider(1, &goal("active"), &fence()).unwrap();
    projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap();
    let ended = projection
        .provider(
            1,
            &event("turn/completed", "turn-main", "completed"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(ended.activity, AgentRuntimeActivity::Working);
    assert!(!ended.turn_completed);
    let complete = projection
        .provider(1, &goal("complete"), &fence())
        .unwrap()
        .unwrap();
    assert_eq!(complete.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(complete.turn_completion_id.as_deref(), Some("turn-main"));
    projection
        .provider(
            1,
            &event("turn/started", "turn-next", "inProgress"),
            &fence(),
        )
        .unwrap();
    assert!(
        projection
            .provider(1, &goal("complete"), &fence())
            .unwrap()
            .is_none()
    );
}

#[test]
fn resumed_active_turn_is_not_projected_as_idle() {
    let mut projection = Lifecycle::default();
    projection
        .client(
            1,
            &json!({"id": 1, "method": "thread/resume", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    let report = projection.provider(1, &json!({"id": 1, "result": {"thread": {"id": "thread-main", "path": durable_thread_path(), "status": {"type": "active", "activeFlags": []}, "turns": [{"id": "turn-main", "status": "inProgress"}]}}}), &fence()).unwrap().unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Working);
    assert!(!report.identity_only);
    let report = projection
        .provider(
            1,
            &event("turn/completed", "turn-main", "completed"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        report.activity,
        AgentRuntimeActivity::Working,
        "unknown goal cannot prove a safe idle boundary"
    );
    projection
        .client(
            1,
            &json!({"id": 2, "method": "thread/goal/get", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    let report = projection
        .provider(1, &json!({"id": 2, "result": {"goal": null}}), &fence())
        .unwrap()
        .unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert!(report.turn_completed);
}

fn reconciliation(projection: &mut Lifecycle, status: &str) -> Value {
    let id = "dure/native-state/1";
    projection
        .client(
            1,
            &json!({"id": id, "method": "thread/read", "params": {
                "threadId": "thread-main", "includeTurns": false
            }}),
        )
        .unwrap();
    json!({"id": id, "result": {"thread": {"id": "thread-main", "status": {"type": status}}}})
}

#[test]
fn reconciliation_confirms_the_failed_turn_without_fabricating_completion() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(1, &event("turn/completed", "turn-one", "failed"), &fence())
        .unwrap();
    let reply = reconciliation(&mut projection, "idle");
    let report = projection.provider(1, &reply, &fence()).unwrap();
    assert!(
        report.is_some(),
        "recover a failed admission from the current provider state"
    );
    let report = report.unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert!(!report.turn_completed);
    assert_eq!(
        report.conversation_identity.unwrap().expected_fence,
        Some(fence())
    );
    let reply = reconciliation(&mut projection, "systemError");
    let report = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert!(!report.turn_completed);
}

#[test]
fn reconciliation_never_replays_waiting_over_a_newer_turn() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(1, &event("turn/completed", "turn-one", "failed"), &fence())
        .unwrap();
    let stale = reconciliation(&mut projection, "idle");
    projection
        .provider(
            1,
            &event("turn/started", "turn-two", "inProgress"),
            &fence(),
        )
        .unwrap();
    assert!(projection.provider(1, &stale, &fence()).unwrap().is_none());
    let current = reconciliation(&mut projection, "active");
    let report = projection.provider(1, &current, &fence()).unwrap();
    assert!(
        report.is_some(),
        "reconcile the newer active turn, not the old failure"
    );
    let report = report.unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Working);
    assert!(!report.turn_completed);
}

#[test]
fn reconciliation_refuses_unknown_identity_status_and_unconfirmed_termination() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    for status in ["idle", "notLoaded", "systemError", "unknown"] {
        let reply = reconciliation(&mut projection, status);
        assert!(projection.provider(1, &reply, &fence()).unwrap().is_none());
    }
    let mut other = reconciliation(&mut projection, "active");
    other["result"]["thread"]["id"] = json!("other-thread");
    assert!(projection.provider(1, &other, &fence()).unwrap().is_none());
}

#[test]
fn fresh_idle_reconciliation_confirms_runtime_without_a_fake_completion() {
    let mut projection = selected();
    let reply = reconciliation(&mut projection, "idle");
    let report = projection.provider(1, &reply, &fence()).unwrap().unwrap();
    assert_eq!(report.activity, AgentRuntimeActivity::Waiting);
    assert!(
        !report.identity_only,
        "a current idle read settles runtime admission, not just identity"
    );
    assert!(!report.turn_completed);
}

#[test]
fn submitting_a_successor_invalidates_idle_reads_before_its_start_event_arrives() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-one", "inProgress"),
            &fence(),
        )
        .unwrap();
    projection
        .provider(1, &event("turn/completed", "turn-one", "failed"), &fence())
        .unwrap();
    let stale = reconciliation(&mut projection, "idle");
    projection
        .client(
            1,
            &json!({"id": 2, "method": "turn/start", "params": {"threadId": "thread-main"}}),
        )
        .unwrap();
    assert!(
        projection.provider(1, &stale, &fence()).unwrap().is_none(),
        "input intent invalidates an earlier idle read"
    );
    let pending = reconciliation(&mut projection, "idle");
    assert!(
        projection
            .provider(1, &pending, &fence())
            .unwrap()
            .is_none(),
        "pending native start is not confirmed idle"
    );
    projection
        .provider(1, &json!({"id": 2, "error": {"code": -1}}), &fence())
        .unwrap();
    let refused = reconciliation(&mut projection, "idle");
    assert_eq!(
        projection
            .provider(1, &refused, &fence())
            .unwrap()
            .unwrap()
            .activity,
        AgentRuntimeActivity::Waiting
    );
}

mod progress;
