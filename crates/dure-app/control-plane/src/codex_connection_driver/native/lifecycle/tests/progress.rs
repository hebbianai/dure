use super::*;

#[test]
fn message_turn_is_correlated_to_exact_request_not_unrelated_activity() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "unrelated", "inProgress"),
            &fence(),
        )
        .unwrap();
    let wake = "Dure inbox message: receipt-1\nRead and acknowledge it with the installed dure-orchestration tools.";
    projection.client(1, &json!({"id": 41, "method": "turn/start", "params": {"threadId":"thread-main", "input":[{"type":"text", "text":wake}]}})).unwrap();
    assert!(
        projection
            .provider(
                2,
                &json!({"id":41,"result":{"turn":{"id":"wrong-helper"}}}),
                &fence()
            )
            .unwrap()
            .is_none()
    );
    let report = projection
        .provider(
            1,
            &json!({"id":41,"result":{"turn":{"id":"actual-turn"}}}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    let progress = report.progress.unwrap();
    assert_eq!(progress.message_turns.len(), 1);
    assert_eq!(progress.message_turns[0].delivery_receipt_id, "receipt-1");
    assert_eq!(progress.message_turns[0].turn_id, "actual-turn");
    assert!(!report.turn_completed);
}

/// A digest wake names one delivery for its whole backlog; `dure wait
/// --message --until turn_started` follows the turn it starts.
#[test]
fn a_digest_wake_turn_is_correlated_to_the_delivery_it_names() {
    let mut projection = selected();
    let wake = [
        "Dure inbox message: 0123456789ab",
        "This wake stands for 624 unread messages since 2026-11-30 10:02 UTC. Nothing was dropped or marked read.",
        r#"From: Agent agent-lead 590, "nightly" 34."#,
        "Read them oldest first with orchestration_events_read, up to 128 at a time, and acknowledge each page once you have handled it.",
    ]
    .join("\n");
    projection.client(1, &json!({"id": 41, "method": "turn/start", "params": {"threadId":"thread-main", "input":[{"type":"text", "text":wake}]}})).unwrap();
    let report = projection
        .provider(
            1,
            &json!({"id":41,"result":{"turn":{"id":"digest-turn"}}}),
            &fence(),
        )
        .unwrap()
        .unwrap();
    let progress = report.progress.unwrap();
    assert_eq!(progress.message_turns.len(), 1);
    assert_eq!(
        progress.message_turns[0].delivery_receipt_id,
        "0123456789ab"
    );
    assert_eq!(progress.message_turns[0].turn_id, "digest-turn");
}

#[test]
fn a_main_thread_compaction_reports_both_edges_without_completing_a_turn() {
    let mut projection = selected();
    projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap();
    for (method, phase) in [
        ("item/started", hmux_client::AgentCompaction::Started),
        ("item/completed", hmux_client::AgentCompaction::Ended),
    ] {
        let item = json!({"method":method,"params":{"threadId":"thread-main","turnId":"turn-main","item":{"id":"compact-1","type":"contextCompaction"}}});
        let report = projection.provider(1, &item, &fence()).unwrap().unwrap();
        assert_eq!(report.compaction, Some(phase));
        assert!(!report.turn_completed);
    }
}

#[test]
fn a_compaction_edge_never_rides_on_a_report_the_host_would_refuse() {
    let mut projection = selected();
    for message in [
        event("turn/started", "turn-main", "inProgress"),
        json!({"method":"thread/status/changed","params":{"threadId":"thread-main","status":{"type":"active","activeFlags":["waitingOnApproval"]}}}),
    ] {
        projection.provider(1, &message, &fence()).unwrap();
    }
    let item = json!({"method":"item/started","params":{"threadId":"thread-main","turnId":"turn-main","item":{"id":"compact-1","type":"contextCompaction"}}});
    let report = projection.provider(1, &item, &fence()).unwrap().unwrap();
    assert_eq!(report.attention, AgentRuntimeAttention::ApprovalRequired);
    assert_eq!(report.compaction, None);

    // The edge is dropped, not kept for the next report.
    projection.provider(1, &goal("complete"), &fence()).unwrap();
    assert_eq!(projection.progress.compaction_edge, None);

    projection.progress.compaction_edge = Some(hmux_client::AgentCompaction::Ended);
    let report = projection
        .provider(
            1,
            &event("turn/completed", "turn-main", "completed"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert!(report.turn_completed);
    assert_eq!(report.compaction, None);
}

#[test]
fn progress_delta_is_scoped_and_throttled_without_fabricating_completion() {
    let mut projection = selected();
    let first = projection
        .provider(
            1,
            &event("turn/started", "turn-main", "inProgress"),
            &fence(),
        )
        .unwrap()
        .unwrap();
    assert!(first.progress.unwrap().is_valid());
    let tool = json!({"method":"item/started", "params":{"threadId":"thread-main","turnId":"turn-main","item":{"id":"tool-1","type":"commandExecution"}}});
    let report = projection.provider(1, &tool, &fence()).unwrap().unwrap();
    assert_eq!(
        report.progress.unwrap().phase,
        hmux_client::AgentProgressPhase::ToolRunning
    );
    assert!(!report.turn_completed);
    let delta = json!({"method":"item/commandExecution/outputDelta", "params":{"threadId":"thread-main","turnId":"turn-main","delta":"content"}});
    for _ in 0..100 {
        assert!(projection.provider(1, &delta, &fence()).unwrap().is_none());
    }
    let completed = json!({"method":"item/completed", "params":{"threadId":"thread-main","turnId":"turn-main","item":{"id":"tool-1","type":"commandExecution"}}});
    let report = projection
        .provider(1, &completed, &fence())
        .unwrap()
        .unwrap();
    assert_eq!(
        report.progress.unwrap().phase,
        hmux_client::AgentProgressPhase::Thinking
    );
    assert!(!report.turn_completed);
}
