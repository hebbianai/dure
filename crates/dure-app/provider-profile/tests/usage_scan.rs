use dure_provider_profile::usage_scan::{CallCache, Scan};
use serde_json::json;
use std::io::Write;
use std::{fs, path::Path, time::Instant};

const FROM: i64 = 1_767_225_600_000; // 2026-01-01 UTC
fn meta(id: &str) -> String {
    format!("{}\n", json!({"type":"session_meta","payload":{"id":id}}))
}
fn codex(second: u32, input: u64, cached: u64, output: u64) -> String {
    format!(
        "{}\n",
        json!({"timestamp":format!("2026-01-01T00:00:{second:02}Z"),
        "type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{
        "input_tokens":input,"cached_input_tokens":cached,"output_tokens":output}}}})
    )
}
fn claude(id: &str, output: u64) -> String {
    format!(
        "{}\n",
        json!({"timestamp":"2026-01-01T00:00:01Z","sessionId":"original",
        "message":{"id":id,"usage":{"input_tokens":9,"output_tokens":output,
        "cache_read_input_tokens":40,"cache_creation_input_tokens":13}}})
    )
}
fn scan(cache: &mut CallCache, root: &Path) -> Scan {
    cache.scan(root, None, FROM + 1000, FROM + 60000)
}
#[test]
fn running_totals_use_the_pre_window_baseline_and_skip_resume_and_fork_history() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    let first = codex(0, 30, 10, 2);
    let next = codex(1, 40, 13, 6);
    let history = format!("{first}{next}{next}");
    fs::write(dir.join("a.jsonl"), format!("{}{history}", meta("main"))).unwrap();
    fs::write(
        dir.join("b.jsonl"),
        format!("{}{history}{}", meta("main"), codex(2, 45, 16, 7)),
    )
    .unwrap();
    let fork = json!({"type":"session_meta","payload":{"id":"child","forked_from_id":"main"}});
    fs::write(
        dir.join("c.jsonl"),
        format!(
            "{fork}\n{history}{}{{\"type\":\"compacted\"}}\n{}",
            codex(3, 60, 14, 8),
            codex(4, 4, 1, 1)
        ),
    )
    .unwrap();
    let mut cache = CallCache::default();
    let result = scan(&mut cache, temp.path());
    assert!(result.complete);
    let mut calls = result.calls;
    calls.sort_by_key(|c| c.at);
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].conversation, "main");
    assert_eq!(calls[2].conversation, "child");
    assert_eq!(
        calls
            .iter()
            .map(|c| (c.input, c.cached, c.output))
            .collect::<Vec<_>>(),
        [(7, 3, 4), (2, 3, 1), (19, 1, 2), (3, 1, 1)]
    );
    assert_eq!(scan(&mut cache, temp.path()).bytes, 0);
}

#[test]
fn streaming_messages_keep_the_final_counts_and_tail_only_complete_lines() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects/project");
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join("original.jsonl");
    let one = claude("first", 1);
    let two = claude("second", 3);
    fs::write(
        &log,
        format!(
            "{one}{}{{\"usage\":broken}}\n{}",
            claude("first", 8),
            two.trim()
        ),
    )
    .unwrap();
    fs::write(dir.join("fork.jsonl"), one.replace("original", "fork")).unwrap();
    let mut cache = CallCache::default();
    let result = scan(&mut cache, temp.path());
    assert!(!result.complete);
    assert_eq!(result.calls.len(), 1);
    let call = &result.calls[0];
    assert_eq!(call.conversation, "original");
    assert_eq!(
        (call.input, call.cached, call.cache_write, call.output),
        (9, 40, Some(13), 8)
    );
    fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"\n")
        .unwrap();
    let result = scan(&mut cache, temp.path());
    assert_eq!(result.calls.len(), 2);
    assert_eq!(result.bytes, two.len() as u64);
    assert_eq!(scan(&mut cache, temp.path()).bytes, 0);
}

#[test]
#[ignore = "local scan measurement"]
fn measure_two_thousand_files() {
    let temp = tempfile::tempdir().unwrap();
    let claude_dir = temp.path().join(".claude/projects");
    let codex_dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::create_dir_all(&codex_dir).unwrap();
    for i in 0..1000 {
        fs::write(
            claude_dir.join(format!("{i}.jsonl")),
            claude(&format!("m{i}"), 1),
        )
        .unwrap();
        fs::write(
            codex_dir.join(format!("{i}.jsonl")),
            meta(&format!("s{i}")) + &codex(1, 10, 5, 1),
        )
        .unwrap();
    }
    let mut cache = CallCache::default();
    for turn in 0..3 {
        if turn == 2 {
            fs::OpenOptions::new()
                .append(true)
                .open(codex_dir.join("0.jsonl"))
                .unwrap()
                .write_all(codex(2, 12, 6, 2).as_bytes())
                .unwrap();
        }
        let start = Instant::now();
        let result = scan(&mut cache, temp.path());
        println!(
            "scan {turn}: {:?}, {} log bytes, {} calls",
            start.elapsed(),
            result.bytes,
            result.calls.len()
        );
        assert_eq!(result.calls.len(), 2000 + usize::from(turn == 2));
        assert!(result.complete);
    }
}

#[test]
fn unshared_login_logs_hold_unknown_messages_apart_and_never_follow_overlay_links() {
    let temp = tempfile::tempdir().unwrap();
    let mut folders = Vec::new();
    for account in ["work", "spare"] {
        let folder = temp.path().join(account);
        fs::create_dir_all(folder.join("projects")).unwrap();
        fs::write(folder.join("projects/a.jsonl"), claude(account, 5)).unwrap();
        folders.push(("claude", account.to_owned(), folder));
    }
    let mut cache = CallCache::default();
    let result = cache.scan_folders(temp.path(), None, FROM, FROM + 60000, &folders);
    let mut accounts: Vec<_> = result
        .calls
        .iter()
        .map(|c| c.account.as_deref().unwrap())
        .collect();
    accounts.sort();
    assert_eq!(accounts, ["spare", "work"]);
}
#[test]
fn a_too_long_line_costs_only_that_line_and_a_partial_scan_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("session.jsonl"),
        "x".repeat(5 * 1024 * 1024) + "\n" + &claude("good", 7),
    )
    .unwrap();
    let result = scan(&mut CallCache::default(), temp.path());
    assert!(!result.complete);
    assert_eq!(result.calls.len(), 1);
    assert_eq!(result.calls[0].output, 7);
}

#[test]
fn filters_keep_warm_logs_exclude_old_files_and_count_identical_calls_in_distinct_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    let old = dir.join("old.jsonl");
    fs::write(&old, meta("old") + &codex(3, 4, 2, 1)).unwrap();
    fs::File::open(old)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    for session in ["a", "b"] {
        fs::write(
            dir.join(format!("{session}.jsonl")),
            meta(session) + &codex(1, 4, 2, 1),
        )
        .unwrap();
    }
    let mut cache = CallCache::default();
    assert_eq!(scan(&mut cache, temp.path()).calls.len(), 2);
    assert!(
        cache
            .scan(temp.path(), Some("claude"), FROM, FROM + 60000)
            .calls
            .is_empty()
    );
    assert_eq!(scan(&mut cache, temp.path()).bytes, 0);
}
#[test]
fn a_fork_without_the_parent_log_never_claims_pre_fork_events() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    let child = json!({"type":"session_meta","timestamp":"2026-01-01T00:00:02Z","payload":{"id":"child","forked_from_id":"parent"}});
    fs::write(
        dir.join("child.jsonl"),
        format!("{child}\n{}{}", codex(1, 24, 12, 1), codex(3, 30, 15, 3)),
    )
    .unwrap();
    let result = scan(&mut CallCache::default(), temp.path());
    assert_eq!(result.calls.len(), 1);
    assert_eq!((result.calls[0].input, result.calls[0].cached), (3, 3));
}
#[test]
fn a_claude_log_can_hold_more_than_one_session_and_an_identical_anonymous_line() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let line = claude("anonymous", 7).replace("\"id\":\"anonymous\",", "");
    fs::write(
        dir.join("part.jsonl"),
        format!(
            "{line}{line}{}",
            claude("second", 9).replace("original", "resumed")
        ),
    )
    .unwrap();
    let result = scan(&mut CallCache::default(), temp.path());
    assert_eq!(result.calls.len(), 2);
    assert!(
        result
            .calls
            .iter()
            .any(|c| c.output == 7 && c.conversation == "original")
    );
}

#[test]
fn a_copied_claude_message_with_two_owners_is_counted_once_and_marked_uncertain() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let line = claude("same", 42);
    fs::write(dir.join("original.jsonl"), &line).unwrap();
    fs::write(dir.join("fork.jsonl"), line.replace("original", "fork")).unwrap();
    let result = scan(&mut CallCache::default(), temp.path());
    assert_eq!(result.calls.len(), 1);
    assert!(result.calls[0].uncertain);
}

#[test]
fn the_tail_of_an_oversized_partial_line_cannot_become_a_new_record() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("log.jsonl");
    fs::write(&file, "x".repeat(5 * 1024 * 1024)).unwrap();
    let mut cache = CallCache::default();
    assert!(!scan(&mut cache, temp.path()).complete);
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(claude("tail", 1).as_bytes())
        .unwrap();
    assert!(scan(&mut cache, temp.path()).calls.is_empty());
}
