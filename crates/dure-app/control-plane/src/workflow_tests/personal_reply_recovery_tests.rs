//! Replies delayed beyond a later completion or a direct agent post.
use super::*;

#[path = "personal_reply_window_tests.rs"]
mod window;

async fn two_waiting_turns(restart: bool) {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    let wake = follow_up(&mut start).await;
    let mut route = Route::default();
    start.report("waiting", "none", 1);
    // The provider has finished but the history isn't readable on this pass.
    assert!(start.pass_with(&mut route).await.waiting);
    if restart {
        start.restart().await;
        route = Route::default();
    }
    start.turns(&[
        ("Write release notes", Some("First answer")),
        (&wake, Some("Second answer")),
    ]);
    start.report("waiting", "none", 2);
    for _ in 0..3 {
        start.pass_with(&mut route).await;
    }
    let page = start.page().await;
    assert_eq!(page.len(), 4, "{page:?}");
    assert_eq!(page[2]["body"], "First answer");
    assert_eq!(page[3]["body"], "Second answer");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn both_waiting_turns_answer_once_in_order_after_a_read_failure() {
    two_waiting_turns(false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn both_waiting_turns_answer_once_in_order_after_restart() {
    two_waiting_turns(true).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_later_private_turn_cannot_replace_a_pending_answer() {
    for provider in ["claude", "codex"] {
        let start = start_with(
            provider,
            DeliveryOutcome::Succeed,
            LaunchPromptObservation::TakenUp,
            1,
        )
        .await;
        start.turns(&[
            ("Write release notes", Some("First answer")),
            ("A private question", Some("Private answer")),
        ]);
        start.report("waiting", "none", 2);
        start.pass().await;
        start.pass().await;
        let page = start.page().await;
        assert_eq!(page.len(), 2, "{provider}");
        assert_eq!(page[1]["body"], "First answer");
    }
}

async fn notice_body(start: &TerminalStart) -> Value {
    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    let run = recorded(&start.state, "terminal-start").await;
    json!({"schemaVersion": 1, "text":"Agent notice","sender":{"agentId":run.plan.agent_id}})
}

async fn notify(start: &TerminalStart) {
    let result = kept_notice_tests::notify(&start.state, notice_body(start).await).await;
    assert!(result["result"]["kept"]["seq"].is_u64(), "{result}");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_later_notify_keeps_the_previous_answer_ahead_of_it() {
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    start.turns(&[
        ("Write release notes", Some("First answer")),
        ("Private", None),
    ]);
    start.report("working", "none", 1);
    notify(&start).await;
    start.turns(&[
        ("Write release notes", Some("First answer")),
        ("Private", Some("Private answer")),
    ]);
    start.report("waiting", "none", 2);
    start.pass().await;
    let page = start.page().await;
    assert_eq!(page.len(), 3);
    assert_eq!(page[1]["body"], "First answer");
    assert_eq!(page[2]["body"], "Agent notice");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_notice_kept_during_a_history_outage_survives_restart_with_the_earlier_answer() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    start.report("working", "none", 1);
    notify(&start).await;
    start.restart().await;
    start.turns(&[
        ("Write release notes", Some("First answer")),
        ("Private", Some("Private answer")),
    ]);
    start.report("waiting", "none", 2);
    start.pass().await;
    start.pass().await;
    let page = start.page().await;
    assert_eq!(page.len(), 3);
    assert_eq!(page[1]["body"], "Agent notice");
    assert_eq!(page[2]["body"], "First answer");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_work_wake_during_a_running_turn_is_recovered_before_a_private_turn() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    let wake = follow_up(&mut start).await;
    start.turns(&[("Write release notes", Some("First answer"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    let mut route = Route::default();
    start.turns(&[
        ("Write release notes", Some("First answer")),
        ("In the terminal", None),
        (&wake, Some("Answer to the wake")),
        ("Private", Some("Private answer")),
    ]);
    start.report("waiting", "none", 3);
    route.woken();
    start.pass_with(&mut route).await;
    start.pass_with(&mut route).await;
    let page = start.page().await;
    assert_eq!(page.len(), 4);
    assert_eq!(page[3]["body"], "Answer to the wake");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_later_notice_does_not_close_the_wake_taken_mid_turn() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    let wake = follow_up(&mut start).await;
    start.turns(&[("Write release notes", Some("First answer"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    // The transcript still ends at the previous answer when notify runs.
    start.report("working", "none", 2);
    notify(&start).await;
    start.restart().await;
    start.turns(&[
        ("Write release notes", Some("First answer")),
        ("In the terminal", None),
        (&wake, Some("Answer to the wake")),
        ("Private", Some("Private answer")),
    ]);
    start.report("waiting", "none", 3);
    let mut route = Route::default();
    for _ in 0..3 {
        start.pass_with(&mut route).await;
    }
    let page = start.page().await;
    assert_eq!(page.len(), 5, "{page:?}");
    assert_eq!(page[3]["body"], "Agent notice");
    assert_eq!(page[4]["body"], "Answer to the wake");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_same_turn_notice_still_suppresses_the_final_text_after_restart() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    start.report("working", "none", 0);
    start.history(&["Write release notes"]);
    notify(&start).await;
    start.restart().await;
    start.turns(&[("Write release notes", Some("Do not repeat"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    let page = start.page().await;
    assert_eq!(page.len(), 2);
    assert_eq!(page[1]["body"], "Agent notice");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_earlier_answer_is_kept_before_considering_a_reminder() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    let wake = follow_up(&mut start).await;
    start.turns(&[
        ("Write release notes", Some("First answer")),
        (&wake, Some("")),
    ]);
    start.report("waiting", "none", 2);
    let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
    let run = recorded(&start.state, "terminal-start").await;
    let result = personal_replies::finish(&start.state, &opened, &home, &run.plan.agent_id, true)
        .await
        .unwrap();
    assert!(result.posted && !result.unanswered);
    assert_eq!(start.page().await[2]["body"], "First answer");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_old_unanswered_message_does_not_resurface_on_restart() {
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    start.turns(&[("Write release notes", Some("Stale answer"))]);
    start.report("waiting", "none", 1);
    let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
    let run = recorded(&start.state, "terminal-start").await;
    let day_later = opened.with_reply_time(crate::now_ms().unwrap() + 86_400_000);
    // Age is decided by the provider end. Discovery must still find
    // the message in case it only got an answer today.
    assert_eq!(
        personal_replies::discover(&day_later, &home)
            .await
            .unwrap()
            .len(),
        1
    );
    let status =
        personal_replies::finish(&start.state, &day_later, &home, &run.plan.agent_id, true)
            .await
            .unwrap();
    assert!(!status.posted && !status.waiting);
    assert_eq!(start.page().await.len(), 1);
}

async fn logged_once(code: &str, history: impl FnOnce(&TerminalStart)) {
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    start.report("waiting", "none", 1);
    history(&start);
    let mut route = Route::default();
    let _ = crate::backend_log::take_recorded();
    for _ in 0..3 {
        start.pass_with(&mut route).await;
    }
    let events = crate::backend_log::take_recorded();
    assert_eq!(start.page().await.len(), 1);
    let failures: Vec<_> = events
        .iter()
        .filter(|event| {
            event.name() == "work_step_failed" && event.field("reason") == Some(&json!(code))
        })
        .collect();
    assert_eq!(failures.len(), 1, "{events:?}");
    let line = format!("{:?}", failures[0]);
    for secret in [
        "Private",
        "Write release notes",
        "first-conversation",
        "accounts/",
        "claude-start",
    ] {
        assert!(!line.contains(secret));
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_skipped_turn_logs_once_without_content() {
    logged_once("reply_skipped", |start| {
        start.turns(&[("Private question", Some("Private answer"))])
    })
    .await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_unreadable_turn_logs_once_without_content() {
    logged_once("reply_unreadable", |_| {}).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_reported_completion_missing_from_the_file_logs_once() {
    logged_once("reply_unreadable", |start| {
        start.history(&["Write release notes"])
    })
    .await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn exceeding_the_reply_history_limit_logs_once_and_posts_nothing() {
    logged_once("reply_history_limit", |start| {
        // No provable earlier completion time. Returning a partial set
        // would let a later answer advance the cutoff past an older one.
        start.history(&[]);
        let path = start.root.path().join("accounts/claude-start/projects/project/first-conversation.jsonl");
        use std::fmt::Write;
        let mut records = String::new();
        for id in 0..10_001 {
            writeln!(records, r#"{{"type":"user","uuid":"{id}","message":{{"content":"Write release notes"}}}}"#).unwrap();
            writeln!(records, r#"{{"type":"assistant","message":{{"stop_reason":"end_turn","content":"Questionable"}}}}"#).unwrap();
        }
        fs::write(path, records).unwrap();
    }).await;
}
