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
    assert!(!result.resumable);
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
        "{\"usage\":".to_owned() + &"x".repeat(5 * 1024 * 1024) + "}\n" + &claude("good", 7),
    )
    .unwrap();
    let result = scan(&mut CallCache::default(), temp.path());
    assert!(!result.complete);
    assert!(!result.resumable);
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
    fs::File::options()
        .write(true)
        .open(old)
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

// These envelopes mirror RolloutLineRef. SessionMeta identifies both the
// root session and the local thread whose totals this writer publishes.
fn thread_meta(thread: &str, root: &str, parent: Option<&str>) -> String {
    let mut payload = json!({"id":thread, "session_id":root, "timestamp":"2026-01-01T00:00:00.000Z",
        "originator":"codex_cli_rs","cli_version":"0.0.0","cwd":"/fixture","source":"cli"});
    if let Some(parent) = parent {
        payload["forked_from_id"] = json!(parent);
    }
    format!(
        "{}\n",
        json!({"timestamp":"2026-01-01T00:00:00.000Z","type":"session_meta","payload":payload})
    )
}

fn token(second: u32, total: u64, last: u64) -> String {
    let usage = |input: u64| {
        json!({"input_tokens":input,"cached_input_tokens":input/2,"output_tokens":input/10,
        "reasoning_output_tokens":0,"total_tokens":input+input/10})
    };
    format!(
        "{}\n",
        json!({"timestamp":format!("2026-01-01T00:00:{second:02}.123Z"),
        "type":"event_msg","payload":{"type":"token_count","info":{
            "total_token_usage":usage(total),"last_token_usage":usage(last),"model_context_window":200000},
            "rate_limits":null}})
    )
}

#[test]
fn interleaved_subagents_have_independent_totals_but_the_same_agent_conversation() {
    for parent in [None, Some("root")] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join(".codex/sessions");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("a.jsonl"),
            thread_meta("root", "root", None)
                + &token(1, 1_000_000, 1_000_000)
                + &token(3, 1_010_000, 10_000),
        )
        .unwrap();
        fs::write(
            dir.join("b.jsonl"),
            thread_meta("child", "root", parent)
                + &token(2, 50_000, 50_000)
                + &token(4, 70_000, 20_000),
        )
        .unwrap();
        let mut calls = scan(&mut CallCache::default(), temp.path()).calls;
        calls.sort_by_key(|c| c.at);
        assert_eq!(
            calls.iter().map(|c| c.input + c.cached).collect::<Vec<_>>(),
            [1_000_000, 50_000, 10_000, 20_000]
        );
        assert!(
            calls
                .iter()
                .all(|c| c.conversation == "root" && !c.uncertain)
        );
    }
}

#[test]
fn copied_fork_rewrites_timestamps_and_only_its_matching_prefix_is_inherited() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("a.jsonl"),
        thread_meta("a", "a", None)
            + &token(1, 100, 100)
            + &token(2, 240, 140)
            + &token(3, 400, 160),
    )
    .unwrap();
    // Copied history is emitted by the new writer. A later independent
    // total can coincide with the parent's next total after divergence.
    fs::write(
        dir.join("b.jsonl"),
        thread_meta("b", "b", Some("a"))
            + &token(5, 100, 100)
            + &token(5, 240, 140)
            + &token(6, 300, 60)
            + &token(7, 400, 100),
    )
    .unwrap();
    let mut cache = CallCache::default();
    let answer = scan(&mut cache, temp.path());
    assert_eq!(
        answer
            .calls
            .iter()
            .filter(|c| c.conversation == "b")
            .map(|c| c.input + c.cached)
            .collect::<Vec<_>>(),
        [60, 100]
    );
    fs::remove_file(dir.join("a.jsonl")).unwrap();
    let missing = scan(&mut cache, temp.path());
    assert!(!missing.calls.is_empty());
    assert!(missing.calls.iter().all(|c| c.uncertain));
}

#[test]
fn a_referenced_fork_does_not_replay_the_parent_even_when_counts_match() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("a.jsonl"),
        thread_meta("a", "a", None) + &token(1, 100, 100),
    )
    .unwrap();
    let mut meta: serde_json::Value =
        serde_json::from_str(&thread_meta("b", "b", Some("a"))).unwrap();
    meta["payload"]["history_base"] =
        json!({"thread_id":"a","end_ordinal_exclusive":3,"end_byte_offset":900});
    fs::write(
        dir.join("b.jsonl"),
        format!("{meta}\n{}", token(2, 100, 20)),
    )
    .unwrap();
    let answer = scan(&mut CallCache::default(), temp.path());
    let child = answer.calls.iter().find(|c| c.conversation == "b").unwrap();
    assert_eq!(child.input + child.cached, 20);
}

#[test]
fn empty_claude_usage_is_not_a_call_and_copied_messages_prefer_the_original_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let original = dir.join("original.jsonl");
    let line = claude("message", 4);
    fs::write(&original, &line).unwrap();
    fs::File::options()
        .write(true)
        .open(original)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(FROM as u64 + 2000))
        .unwrap();
    fs::write(dir.join("a.jsonl"),line.replace("original","fork")+
        "{\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"id\":\"empty\",\"usage\":{\"input_tokens\":0}}}\n").unwrap();
    let answer = scan(&mut CallCache::default(), temp.path());
    assert_eq!(answer.calls.len(), 1);
    assert_eq!(answer.calls[0].conversation, "original");
}

#[test]
fn irrelevant_long_lines_do_not_hide_completeness_but_oversized_usage_does() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let line = "x".repeat(5 * 1024 * 1024);
    let file = dir.join("a.jsonl");
    fs::write(
        &file,
        format!(
            "{{\"type\":\"user\",\"text\":\"{line}\"}}\n{}",
            claude("good", 4)
        ),
    )
    .unwrap();
    let mut cache = CallCache::default();
    let result = scan(&mut cache, temp.path());
    assert!(result.complete);
    assert_eq!(result.calls.len(), 1);
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(format!("{{\"text\":\"{line}\",\"usage\":{{}}}}\n").as_bytes())
        .unwrap();
    assert!(!scan(&mut cache, temp.path()).complete);
}

#[test]
#[ignore = "writes 3.9 GB of disposable provider logs for scan measurements"]
fn measure_six_thousand_four_hundred_logs() {
    use std::time::{Duration, UNIX_EPOCH};
    const DAY: i64 = 86_400_000;
    let temp = tempfile::tempdir().unwrap();
    let end = FROM + 42 * DAY;
    let dirs = [
        temp.path().join(".claude/projects/fixture"),
        temp.path().join(".codex/sessions"),
    ];
    for d in &dirs {
        fs::create_dir_all(d).unwrap();
    }
    let padding = |size: usize| {
        format!(
            "{{\"type\":\"fixture\",\"text\":\"{}\"}}\n",
            "x".repeat(size - 29)
        )
    };
    let block = padding(65536);
    assert_eq!(block.len(), 65536);
    // 6,397 regular files and three 177+ MB files, one in each of the
    // 24-hour, 30-day and older groups. Mix both providers over 42 days.
    let mut sizes = [0u64; 2];
    let mut expected = [0usize; 2];
    let mut total = 0;
    for i in 0..6400 {
        let age = i as i64 * 42 * DAY / 6400;
        let time = end - age;
        let when = chrono::DateTime::from_timestamp_millis(time)
            .unwrap()
            .to_rfc3339();
        let body = if i % 2 == 0 {
            claude(&format!("m{i}"), 5).replace("2026-01-01T00:00:01Z", &when)
        } else {
            // This fixture measures complete in-window files. Date the
            // session header with the call so no header is out of range.
            thread_meta(&format!("t{i}"), &format!("t{i}"), None)
                .replace("2026-01-01T00:00:00.000Z", &when)
                + &token(1, 100, 100).replace("2026-01-01T00:00:01.123Z", &when)
        };
        let size = match i {
            1 | 3000 => 178_392_000,
            6001 => 178_394_000,
            _ => 526_000,
        };
        total += size;
        for (index, days) in [1, 30].into_iter().enumerate() {
            if age <= days * DAY {
                sizes[index] += size as u64;
                expected[index] += 1;
            }
        }
        let mut file = fs::File::create(dirs[i % 2].join(format!("{i}.jsonl"))).unwrap();
        let mut remaining = size - body.len();
        while remaining >= block.len() + 29 {
            file.write_all(block.as_bytes()).unwrap();
            remaining -= block.len();
        }
        file.write_all(padding(remaining).as_bytes()).unwrap();
        file.write_all(body.as_bytes()).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_millis(time as u64))
            .unwrap();
    }
    assert_eq!(total, 3_900_000_000);
    for (i, days) in [1, 30].into_iter().enumerate() {
        let mut cache = CallCache::default();
        let mut consumed = 0;
        for turn in 1..=30 {
            let start = Instant::now();
            let result = cache.scan(temp.path(), None, end - days * DAY, end);
            let elapsed = start.elapsed();
            consumed += result.bytes;
            println!(
                "{days}d request {turn} {elapsed:?} {} bytes {} calls complete={}",
                result.bytes,
                result.calls.len(),
                result.complete
            );
            if result.complete {
                assert_eq!(result.calls.len(), expected[i]);
                assert_eq!(consumed, sizes[i]);
                let start = Instant::now();
                let warm = cache.scan(temp.path(), None, end - days * DAY, end);
                println!(
                    "{days}d warm {:?} {} bytes {} calls",
                    start.elapsed(),
                    warm.bytes,
                    warm.calls.len()
                );
                assert!(warm.complete);
                assert_eq!(warm.bytes, 0);
                assert_eq!(warm.calls.len(), expected[i]);
                break;
            }
            assert!(turn < 30);
        }
    }
}

fn old_lines(file: &mut fs::File, mib: usize) {
    let line = format!(
        "{{\"type\":\"user\",\"timestamp\":\"2026-01-01T00:00:00.500Z\",\"text\":\"{}\"}}\n",
        "x".repeat(65536)
    );
    for _ in 0..mib * 16 {
        file.write_all(line.as_bytes()).unwrap();
    }
}

#[test]
fn seek_preserves_codex_identity_and_the_running_total_before_the_window() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    let mut file = fs::File::create(dir.join("log.jsonl")).unwrap();
    file.write_all((thread_meta("thread", "root", None) + &token(0, 100, 100)).as_bytes())
        .unwrap();
    old_lines(&mut file, 8);
    file.write_all(token(1, 160, 5).as_bytes()).unwrap();
    let mut cache = CallCache::default();
    let result = scan(&mut cache, temp.path());
    assert!(result.complete);
    assert_eq!(result.calls.len(), 1);
    assert_eq!(result.calls[0].conversation, "root");
    assert_eq!(result.calls[0].input + result.calls[0].cached, 60);
    assert!(result.bytes < 1024 * 1024);
    let wide = cache.scan(temp.path(), None, FROM, FROM + 60000);
    assert_eq!(wide.calls.len(), 2);
    assert_eq!(
        wide.calls.iter().map(|c| c.input + c.cached).sum::<u64>(),
        160
    );
}

#[test]
fn a_small_recent_tail_of_a_log_larger_than_the_old_byte_limit_finishes_at_once() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let mut file = fs::File::create(dir.join("huge.jsonl")).unwrap();
    old_lines(&mut file, 520);
    file.write_all((claude("last", 1) + &claude("last", 7)).as_bytes())
        .unwrap();
    let mut cache = CallCache::default();
    let result = scan(&mut cache, temp.path());
    assert!(result.complete);
    assert!(result.bytes < 1024 * 1024);
    assert_eq!(result.calls.len(), 1);
    assert_eq!(result.calls[0].output, 7);
    assert_eq!(scan(&mut cache, temp.path()).bytes, 0);
}

#[test]
#[ignore = "creates 24.8 GiB of logical logs with sparse historical padding"]
fn measure_a_day_of_212000_messages_in_577_changed_logs() -> std::io::Result<()> {
    use std::io::{BufWriter, Seek, SeekFrom};
    const FILES: u64 = 577;
    const CALLS: u64 = 212_000;
    const GIB: u64 = 1 << 30;
    const TODAY: u64 = 44 * GIB / 10;
    const LARGEST: u64 = 32 * GIB / 10;
    const TOTAL: u64 = 248 * GIB / 10;
    const DAY: i64 = 86_400_000;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let part = |size: u64, n: u64, i: u64| size * (i + 1) / n - size * i / n;
    #[cfg(unix)]
    let mut physical = 0u64;
    #[cfg(not(unix))]
    let physical = 0u64;
    let mut messages = 0;
    let padding = "x".repeat((TODAY / CALLS + 1) as usize);
    for i in 0..FILES {
        let size = if i == 0 {
            LARGEST
        } else {
            part(TOTAL - LARGEST, FILES - 1, i - 1)
        };
        let mut file = BufWriter::new(fs::File::create(dir.join(format!("{i}.jsonl"))).unwrap());
        let calls = part(CALLS, FILES, i);
        let recent = TODAY * (messages + calls) / CALLS - TODAY * messages / CALLS;
        // Sparse gaps stand in for old content between dated records.
        // All 4.4 GiB in the window are complete, distinct Claude messages.
        let old = size - recent;
        let mut cursor = 0;
        while cursor + 256 * 1024 < old {
            file.seek(SeekFrom::Start(cursor))?;
            file.write_all(b"\n{\"type\":\"user\",\"timestamp\":\"2025-12-31T23:00:00.000Z\"}\n")?;
            cursor += 256 * 1024;
        }
        file.seek(SeekFrom::Start(old - 1))?;
        file.write_all(b"\n")?;
        for j in messages..messages + calls {
            let at = chrono::DateTime::from_timestamp_millis(FROM + j as i64 * DAY / CALLS as i64)
                .unwrap()
                .to_rfc3339();
            let record = format!(
                "{{\"type\":\"assistant\",\"sessionId\":\"s{i}\",\"timestamp\":\"{at}\",\"message\":{{\"id\":\"m{j}\",\"usage\":{{\"input_tokens\":9,\"output_tokens\":3}},\"content\":\""
            );
            let count = part(TODAY, CALLS, j) as usize;
            writeln!(
                file,
                "{record}{}\"}}}}",
                &padding[..count - record.len() - 4]
            )?;
        }
        messages += calls;
        file.flush()?;
        let meta = file.get_ref().metadata()?;
        assert_eq!(meta.len(), size);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            physical += meta.blocks() * 512;
        }
    }
    println!("Logical {TOTAL} bytes, allocated {physical} bytes, in window {TODAY} bytes");
    let mut cache = CallCache::default();
    let mut streamed = 0;
    let mut previous = 0;
    for turn in 1..=60 {
        let start = Instant::now();
        let result = cache.scan(temp.path(), None, FROM, FROM + DAY);
        println!(
            "request {turn} {:?}, {} streamed, {} calls, complete={}, resumable={}",
            start.elapsed(),
            result.bytes,
            result.calls.len(),
            result.complete,
            result.resumable
        );
        streamed += result.bytes;
        assert!(result.calls.len() >= previous);
        previous = result.calls.len();
        if result.complete {
            assert!(!result.resumable);
            assert_eq!(result.calls.len(), CALLS as usize);
            assert_eq!(
                result.calls.iter().map(|c| c.input + c.output).sum::<u64>(),
                CALLS * 12
            );
            assert!(streamed < TODAY + FILES * 1024 * 1024);
            let start = Instant::now();
            let warm = cache.scan(temp.path(), None, FROM, FROM + DAY);
            println!(
                "warm {:?}, {} streamed, {} calls",
                start.elapsed(),
                warm.bytes,
                warm.calls.len()
            );
            assert!(warm.complete);
            assert_eq!(warm.bytes, 0);
            assert_eq!(warm.calls.len(), CALLS as usize);
            return Ok(());
        }
        assert!(result.resumable);
    }
    panic!("Scan did not finish");
}

#[test]
fn cold_fork_reads_an_old_parent_total_without_reporting_its_calls() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions/2025/12/31");
    fs::create_dir_all(&dir).unwrap();
    let parent = "019fa9ad-38dd-7263-9554-7faf5ca228c1";
    let path = dir.join(format!("rollout-2025-12-31T22-00-00-{parent}.jsonl"));
    let old = (thread_meta(parent, parent, None) + &token(1, 100, 100) + &token(2, 240, 140))
        .replace("2026-01-01", "2025-12-31");
    fs::write(&path, old).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(FROM as u64 - 1))
        .unwrap();
    fs::write(
        dir.join("child.jsonl"),
        thread_meta("child", "child", Some(parent))
            + &token(5, 100, 100)
            + &token(5, 240, 140)
            + &token(6, 300, 60),
    )
    .unwrap();
    let mut cache = CallCache::default();
    for turn in 0..3 {
        if turn == 2 {
            fs::rename(&path, dir.join("renamed.jsonl")).unwrap();
        }
        let result = scan(&mut cache, temp.path());
        assert!(result.complete);
        assert_eq!(result.calls.len(), 1);
        let call = &result.calls[0];
        assert_eq!(
            (
                &*call.conversation,
                call.input + call.cached,
                call.uncertain
            ),
            ("child", 60, false)
        );
    }
}

#[test]
fn a_total_repeated_across_the_window_start_keeps_a_copied_fork_aligned() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("a.jsonl"),
        thread_meta("a", "a", None)
            + &token(1, 100, 100)
            + &token(2, 240, 140)
            + &token(4, 240, 140)
            + &token(5, 300, 60)
            + &token(6, 400, 100),
    )
    .unwrap();
    fs::write(
        dir.join("b.jsonl"),
        thread_meta("b", "b", Some("a"))
            + &token(7, 100, 100)
            + &token(7, 240, 140)
            + &token(7, 240, 140)
            + &token(7, 300, 60)
            + &token(7, 400, 100)
            + &token(8, 450, 50),
    )
    .unwrap();
    let result = CallCache::default().scan(temp.path(), None, FROM + 3000, FROM + 60000);
    let tokens = |name: &str| {
        result
            .calls
            .iter()
            .filter(|c| c.conversation == name)
            .map(|c| (c.input + c.cached, c.uncertain))
            .collect::<Vec<_>>()
    };
    assert_eq!(tokens("a"), [(60, false), (100, false)]);
    assert_eq!(tokens("b"), [(50, false)]);
}

#[test]
fn a_fork_before_the_parents_retained_baseline_cannot_claim_certain_usage() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("a.jsonl"),
        thread_meta("a", "a", None)
            + &token(1, 100, 100)
            + &token(2, 240, 140)
            + &token(4, 300, 60),
    )
    .unwrap();
    fs::write(
        dir.join("b.jsonl"),
        thread_meta("b", "b", Some("a")) + &token(5, 100, 100) + &token(6, 150, 50),
    )
    .unwrap();
    let result = CallCache::default().scan(temp.path(), None, FROM + 3000, FROM + 60000);
    let child: Vec<_> = result
        .calls
        .iter()
        .filter(|c| c.conversation == "b")
        .collect();
    assert!(!child.is_empty());
    assert!(child.iter().all(|call| call.uncertain));
}

#[test]
fn oversized_markers_survive_split_utf8_and_split_ascii() {
    const CHUNK: usize = 4 * 1024 * 1024;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    for (head, tail) in [
        ("{\"usage\":{},\"text\":\"", "한\"}"),
        ("{\"text\":\"", "\",\"usage\":{}}"),
    ] {
        let overlap = if tail.starts_with('한') { 1 } else { 6 };
        let record = format!("{head}{}{tail}\n", "a".repeat(CHUNK - head.len() - overlap));
        fs::write(dir.join("a.jsonl"), record + &claude("valid", 3)).unwrap();
        let result = scan(&mut CallCache::default(), temp.path());
        assert_eq!(result.calls.len(), 1);
        assert!(!result.complete);
        assert!(!result.resumable);
    }
}

#[test]
fn a_copied_prefix_straddling_the_window_still_matches_the_old_parent_tail() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("a.jsonl"),
        thread_meta("a", "a", None) + &token(1, 100, 100) + &token(2, 240, 140),
    )
    .unwrap();
    fs::write(
        dir.join("b.jsonl"),
        thread_meta("b", "b", Some("a"))
            + &token(3, 100, 100)
            + &token(4, 240, 140)
            + &token(5, 260, 20),
    )
    .unwrap();
    let answer = CallCache::default().scan(temp.path(), None, FROM + 4000, FROM + 60000);
    assert_eq!(answer.calls.len(), 1);
    let call = &answer.calls[0];
    assert_eq!((call.input + call.cached, call.uncertain), (20, false));
}

#[test]
fn a_tail_read_keeps_only_the_model_observed_for_that_call() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("switch.jsonl");
    let context = |model: &str| {
        format!(
            "{}\n",
            json!({"type":"turn_context","payload":{"model":model}})
        )
    };
    let initial = meta("switch") + &codex(1, 10, 2, 4) + &context("model-a");
    fs::write(&path, &initial).unwrap();
    let mut cache = CallCache::default();
    let first = scan(&mut cache, temp.path());
    assert_eq!(first.calls.len(), 1);
    assert_eq!(first.calls[0].model.as_deref(), None);

    let rest = codex(2, 20, 3, 5)
        + &context("model-b")
        + &codex(3, 30, 4, 6)
        + &context("not\na-model")
        + &codex(4, 40, 5, 7);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(rest.as_bytes())
        .unwrap();
    let appended = scan(&mut cache, temp.path());
    assert_eq!(appended.bytes, rest.len() as u64);
    for result in [appended, scan(&mut CallCache::default(), temp.path())] {
        let mut calls = result.calls;
        calls.sort_by_key(|c| c.at);
        let observed: Vec<_> = calls
            .iter()
            .map(|c| (c.input, c.model.as_deref()))
            .collect();
        assert_eq!(
            observed,
            [
                (8, None),
                (9, Some("model-a")),
                (9, Some("model-b")),
                (9, None)
            ]
        );
    }
}

#[test]
fn a_streamed_message_keeps_its_model_without_counting_the_update_again() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".claude/projects/project");
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join("original.jsonl");
    let first = claude("one", 2).replace("\"id\":", "\"model\":\"model-a\",\"id\":");
    fs::write(&log, first + &claude("one", 5) + &claude("two", 7)).unwrap();
    let scan = scan(&mut CallCache::default(), temp.path());
    let mut observed: Vec<_> = scan
        .calls
        .iter()
        .map(|c| (c.output, c.model.as_deref()))
        .collect();
    observed.sort();
    assert_eq!(observed, [(5, Some("model-a")), (7, None)]);
}
