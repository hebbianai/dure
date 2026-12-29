//! Real Work receipts, simulated provider histories and workspace time.
use super::*;

#[path = "personal_typed_reply_tests.rs"]
mod typed;

const DAY: i64 = 86_400_000;

/// Measure real route passes with independent Work stores and provider files.
/// Exclude setup, transcript generation and page assertions from the timer.
#[tokio::test]
#[ignore = "manual 50-agent measurement writes 1.2 GiB of disposable transcripts"]
async fn fifty_agents_with_long_waiting_turns() {
    use std::io::Write;
    let mut waiting = Vec::new();
    let mut bytes = 0;
    for index in 0..50 {
        let start = native(if index % 2 == 0 { "claude" } else { "codex" }).await;
        start.turns(&[("Write release notes", Some("Done"))]);
        let path = start.path();
        let history = fs::read_to_string(&path).unwrap();
        let end = history.rfind('\n').unwrap();
        let at = history[..end].rfind('\n').unwrap() + 1;
        let mut file = std::io::BufWriter::new(fs::File::create(&path).unwrap());
        file.write_all(&history.as_bytes()[..at]).unwrap();
        let row = json!({"type":"system","data":"x".repeat(8192)}).to_string();
        for _ in 0..3072 {
            writeln!(file, "{row}").unwrap();
        }
        file.flush().unwrap();
        bytes += fs::metadata(path).unwrap().len();
        start.report("waiting", "none", 1);
        waiting.push((start, Route::default(), history[at..].to_owned()));
    }
    for pass in [
        "waiting for the end",
        "still waiting",
        "answer available",
        "already posted",
    ] {
        if pass == "answer available" {
            for (start, _, answer) in &waiting {
                let mut file = fs::OpenOptions::new()
                    .append(true)
                    .open(start.path())
                    .unwrap();
                file.write_all(answer.as_bytes()).unwrap();
                bytes += answer.len() as u64;
            }
        }
        eprintln!("Beginning {pass}");
        let began = std::time::Instant::now();
        for (start, route, _) in &mut waiting {
            start.pass_with(route).await;
        }
        eprintln!(
            "50 agents, {bytes} source bytes, pass {pass} in {:?}",
            began.elapsed()
        );
    }
    for (start, _, _) in waiting {
        let page = start.page().await;
        assert_eq!(page.len(), 2);
        assert_eq!(page[1]["body"], "Done");
    }
}

fn failures() -> Vec<String> {
    crate::backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "work_step_failed")
        .filter_map(|event| event.field("reason")?.as_str().map(str::to_owned))
        .filter(|code| code.starts_with("reply_"))
        .collect()
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_overnight_prompt_gets_its_fresh_answer() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    start.transcript_at_ms += DAY;
    start.turns(&[("Write release notes", Some("Fresh answer"))]);
    start.report("waiting", "none", 1);
    let opened = personal_ops::opened_at_home(&start.state)
        .await
        .with_reply_time(start.transcript_at_ms + 50);
    let mut route = Route::default();
    for _ in 0..2 {
        pass(&start.state, &opened, &mut route, &Runtimes)
            .await
            .unwrap();
    }
    let page = start.page().await;
    assert_eq!(page.len(), 2);
    assert_eq!(page[1]["body"], "Fresh answer");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_expired_answer_is_reported_once_then_rests() {
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    start.turns(&[("Write release notes", Some("Too late"))]);
    start.report("waiting", "none", 1);
    let opened = personal_ops::opened_at_home(&start.state)
        .await
        .with_reply_time(crate::now_ms().unwrap() + DAY);
    let mut route = Route::default();
    failures();
    for _ in 0..3 {
        pass(&start.state, &opened, &mut route, &Runtimes)
            .await
            .unwrap();
    }
    assert_eq!(failures(), ["reply_expired"]);
    assert_eq!(start.page().await.len(), 1);
}

async fn native(provider: &str) -> TerminalStart {
    start_with(
        provider,
        DeliveryOutcome::Succeed,
        LaunchPromptObservation::TakenUp,
        1,
    )
    .await
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_old_notice_closes_discovery_but_a_recent_one_allows_recovery() {
    let start = native("claude").await;
    start.report("working", "none", 0);
    notify(&start).await;
    let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
    assert_eq!(
        personal_replies::discover(&opened, &home)
            .await
            .unwrap()
            .len(),
        1
    );
    let later = opened.with_reply_time(crate::now_ms().unwrap() + DAY);
    assert!(
        personal_replies::discover(&later, &home)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(start.page().await[1]["body"], "Agent notice");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn two_turns_appended_between_waiting_passes_arrive_once_in_order() {
    for provider in ["claude", "codex"] {
        let mut start = native(provider).await;
        let wake = follow_up(&mut start).await;
        start.turns(&[
            ("Write release notes", Some("First")),
            (&wake, Some("Second")),
        ]);
        let path = start.path();
        let history = fs::read_to_string(&path).unwrap();
        let at = history.find("First").unwrap();
        let split = history[..at].rfind('\n').unwrap() + 1;
        fs::write(&path, &history[..split]).unwrap();
        start.report("waiting", "none", 1);
        let mut route = Route::default();
        assert!(start.pass_with(&mut route).await.waiting);
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(&history.as_bytes()[split..])
            .unwrap();
        start.report("waiting", "none", 2);
        for _ in 0..2 {
            start.pass_with(&mut route).await;
        }
        let page = start.page().await;
        assert_eq!(page.len(), 4, "{provider}");
        assert_eq!(page[2]["body"], "First");
        assert_eq!(page[3]["body"], "Second");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_notify_deadline_after_storing_cannot_cancel_the_answer_alert() {
    use crate::phone_hub::notices;
    let start = native("claude").await;
    start.turns(&[("Write release notes", Some("First answer"))]);
    start.report("working", "none", 1);
    let run = recorded(&start.state, "terminal-start").await;
    let body =
        json!({"schemaVersion":1,"text":"Agent notice","sender":{"agentId":run.plan.agent_id}});
    let (subscriber, mut alerts) = start.state.phone_hub.notices.join().unwrap();
    let sent = personal_replies::LIMIT_PASSED_AFTER_STORING
        .scope(
            std::time::Duration::from_secs(60),
            notices::dispatch(&start.state, notices::NOTIFY, &body),
        )
        .await
        .unwrap();
    assert_eq!(sent["kept"]["seq"], 3);
    assert_eq!(start.page().await[1]["body"], "First answer");
    start.pass().await;
    let mut answers = Vec::new();
    while let Ok(event) = alerts.try_recv() {
        if event.text == "First answer" {
            answers.push(event.kept.unwrap().seq);
        }
    }
    assert_eq!(answers, [2]);
    start.state.phone_hub.notices.leave(&subscriber);
}

fn pad(start: &TerminalStart, after: &str, size: usize) {
    let path = start.path();
    let mut history = fs::read_to_string(&path).unwrap();
    let insert = history.find(after).unwrap();
    let end = insert + history[insert..].find('\n').unwrap() + 1;
    let row = json!({"type":"system","data":"x".repeat(size)});
    history.insert_str(end, &format!("{row}\n"));
    fs::write(path, history).unwrap();
}

async fn quiet(provider: &str, large: bool) {
    let mut start = native(provider).await;
    // The earlier turn ends before the message is written, also when a busy
    // machine takes long to set the agent up.
    start.transcript_at_ms -= 60 * 60 * 1000;
    start.turns(&[
        ("Prior input", Some("Previous")),
        ("Write release notes", None),
    ]);
    if large {
        pad(&start, "Prior input", 90_000);
    }
    start.report("working", "none", 1);
    failures();
    start.pass().await;
    assert_eq!(
        failures(),
        Vec::<String>::new(),
        "{provider}, large={large}"
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn claude_working_is_quiet() {
    quiet("claude", false).await;
}
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn claude_working_after_a_long_history_is_quiet() {
    quiet("claude", true).await;
}
#[tokio::test]
async fn codex_working_is_quiet() {
    quiet("codex", false).await;
}
#[tokio::test]
async fn codex_working_after_a_long_history_is_quiet() {
    quiet("codex", true).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_blocked_turn_read_does_not_block_notify() {
    use crate::phone_hub::notices;
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    start.report("working", "none", 1);
    let body = notice_body(&start).await;
    // Dispatch in this task so the query probe follows only the notice.
    let sent = crate::HMUX_TEST_QUERY_LOCK
        .while_blocked(
            1,
            Duration::from_millis(250),
            "keeping a notice waited for the Host",
            notices::dispatch(&start.state, notices::NOTIFY, &body),
        )
        .await
        .unwrap();
    assert!(sent["kept"]["seq"].is_u64(), "{sent}");
    start.turns(&[
        ("Write release notes", Some("Answer")),
        ("Private", Some("Private reply")),
    ]);
    start.report("waiting", "none", 2);
    start.pass().await;
    let page = start.page().await;
    assert_eq!(page.len(), 3);
    assert_eq!(page[1]["body"], "Agent notice");
    assert_eq!(page[2]["body"], "Answer");
}

async fn delayed_wake(provider: &str, over_limit: bool) {
    let mut start = native(provider).await;
    let wake = follow_up(&mut start).await;
    start.turns(&[("Write release notes", Some("First"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    assert_eq!(start.page().await.len(), 3);
    // The second turn started after a long wait for the provider. An
    // intervening tool result pushes the answer outside the newest block.
    start.transcript_at_ms = crate::now_ms().unwrap() + if over_limit { 0 } else { DAY };
    start.turns(&[
        ("Prior", Some("Before")),
        (&wake, Some("Wake answer")),
        ("Private", Some("Private reply")),
    ]);
    let path = start.path();
    let mut history = fs::read_to_string(&path).unwrap();
    let time = |at| {
        chrono::DateTime::from_timestamp_millis(at)
            .unwrap()
            .to_rfc3339()
    };
    let before_question = crate::now_ms().unwrap() - 60_000;
    for offset in 0..=2 {
        history = history.replace(
            &time(start.transcript_at_ms + offset),
            &time(before_question + offset),
        );
    }
    fs::write(&path, history).unwrap();
    pad(&start, "Wake answer", 75_000);
    // The older completion is in the second block, with a long prefix
    // before it. Recovery must cross the first block to reach the wake.
    pad(&start, "Prior", 220_000);
    if over_limit {
        let history = fs::read_to_string(&path).unwrap();
        let at = history.find("Before").unwrap();
        let at = at + history[at..].find('\n').unwrap() + 1;
        let mut prefix = String::new();
        use std::fmt::Write;
        for id in 0..10_001 {
            writeln!(
                prefix,
                r#"{{"type":"user","uuid":"{id}","message":{{"content":"Private"}}}}"#
            )
            .unwrap();
            writeln!(
                prefix,
                r#"{{"type":"assistant","message":{{"stop_reason":"end_turn","content":"Other"}}}}"#
            )
            .unwrap();
        }
        fs::write(
            path,
            format!("{}{}{}", &history[..at], prefix, &history[at..]),
        )
        .unwrap();
    }
    start.report("waiting", "none", 3);
    let opened = personal_ops::opened_at_home(&start.state)
        .await
        .with_reply_time(start.transcript_at_ms + 100);
    let mut route = Route::default();
    failures();
    for _ in 0..3 {
        pass(&start.state, &opened, &mut route, &Runtimes)
            .await
            .unwrap();
    }
    let page = start.page().await;
    assert_eq!(page.len(), 4, "{provider}");
    assert_eq!(page[3]["body"], "Wake answer");
    if over_limit {
        assert_eq!(
            failures()
                .iter()
                .filter(|code| *code == "reply_history_limit")
                .count(),
            1
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn claude_finish_searches_back_across_blocks() {
    delayed_wake("claude", false).await;
}
#[tokio::test]
async fn codex_finish_searches_back_across_blocks() {
    delayed_wake("codex", false).await;
}
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_history_limit_keeps_the_newest_proven_answer() {
    delayed_wake("claude", true).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn skips_are_returned_alongside_a_successful_post() {
    let mut start = terminal_start(DeliveryOutcome::Succeed).await;
    let wake = follow_up(&mut start).await;
    start.turns(&[
        ("Private", Some("Private reply")),
        (&wake, Some("Work reply")),
    ]);
    start.report("waiting", "none", 2);
    failures();
    start.pass().await;
    assert_eq!(start.page().await[2]["body"], "Work reply");
    assert_eq!(failures(), ["reply_skipped"]);
}
