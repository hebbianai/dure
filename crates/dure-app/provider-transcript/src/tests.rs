use super::*;
use crate::transcript_file::BACKWARD_READ_BYTES;
use std::io::{Seek, SeekFrom, Write};

/// The roots of a Claude and a Codex fixture; Pi's are never looked in.
fn roots(claude_projects: &Path, codex_sessions: &Path) -> TranscriptRoots {
    TranscriptRoots {
        claude_projects: claude_projects.into(),
        codex_sessions: codex_sessions.into(),
        pi_sessions: claude_projects.join("no-pi-sessions"),
        antigravity_brain: claude_projects.join("no-antigravity-brain"),
    }
}

fn record(text: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type":"user","message":{"content":text}})
    )
}

#[test]
fn oversized_source_retains_recent_complete_records() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    // A sparse old tool record exercises the production byte limit without
    // allocating the entire source in the test or reading its old prefix.
    file.as_file()
        .set_len(MAX_TRANSCRIPT_SOURCE_BYTES + 128)
        .unwrap();
    file.seek(SeekFrom::End(0)).unwrap();
    writeln!(file).unwrap();
    write!(file, "{}{}", record("recent one"), record("recent two")).unwrap();
    let result = transcript_from_file(file.path(), "claude", "test", claude_turn).unwrap();
    assert!(!result.history_complete);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["recent one", "recent two"]
    );
}

#[test]
fn suffix_discards_split_utf8_and_keeps_record_on_exact_boundary() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let latest = record("latest 한글");
    write!(file, "{}{}", record("old 한글"), latest).unwrap();
    for extra in [0, 4] {
        let result = transcript_window(
            file.path(),
            "claude",
            "test",
            claude_turn,
            latest.len() as u64 + extra,
            1024,
            10,
        )
        .unwrap();
        assert!(!result.history_complete);
        assert_eq!(result.entries.len(), 1);
        assert_eq!(result.entries[0].text, "latest 한글");
    }
}

#[test]
fn output_budget_keeps_latest_entries_and_does_not_claim_full_history() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "{}{}{}", record("old"), record("new"), record("last")).unwrap();
    for (bytes, entries) in [(7, 10), (1024, 2)] {
        let result = transcript_window(
            file.path(),
            "claude",
            "test",
            claude_turn,
            1024,
            bytes,
            entries,
        )
        .unwrap();
        assert!(!result.history_complete);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["new", "last"]
        );
    }
}

#[test]
fn partial_append_is_incomplete_and_new_prompt_clears_previous_final() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(file, "{}", serde_json::json!({"type":"assistant","message":{"content":"done","stop_reason":"end_turn"}})).unwrap();
    let complete = transcript_from_file(file.path(), "claude", "test", claude_turn).unwrap();
    assert!(complete.history_complete);
    assert_eq!(complete.final_response.as_deref(), Some("done"));
    write!(file, "{}{{\"type\":", record("next")).unwrap();
    let partial = transcript_from_file(file.path(), "claude", "test", claude_turn).unwrap();
    assert!(!partial.history_complete);
    assert_eq!(partial.final_response, None);
    assert_eq!(partial.entries.last().unwrap().text, "next");
}

#[test]
fn project_move_claude_reads_exact_history_in_its_selected_account_without_mutation() {
    let root = tempfile::tempdir().unwrap();
    let account = root.path().join("account-a");
    let project = account.join("projects/old-project");
    fs::create_dir_all(&project).unwrap();
    let id = "019f0000-0000-7000-8000-000000000185";
    let history = project.join(format!("{id}.jsonl"));
    let bytes = format!(
        "{{\"type\":\"user\",\"sessionId\":\"{id}\",\"message\":{{\"content\":\"retain me\"}}}}\n"
    );
    fs::write(&history, &bytes).unwrap();
    assert_eq!(
        preflight_project_move_history("claude", Some(account.clone()), id),
        Ok(())
    );
    assert_eq!(fs::read_to_string(&history).unwrap(), bytes);
    assert_eq!(
        preflight_project_move_history("claude", Some(root.path().join("account-b")), id),
        Err("agent_project_move_history_unavailable")
    );
    fs::write(&history, "{\"type\":\"user\",\"sessionId\":\"other\"}\n").unwrap();
    assert_eq!(
        preflight_project_move_history("claude", Some(account), id),
        Err("agent_project_move_history_unavailable")
    );
}

#[test]
fn project_move_claude_refuses_ambiguous_history_and_non_regular_transcripts() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000185";
    for project in ["first", "second"] {
        let directory = root.path().join("projects").join(project);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(format!("{id}.jsonl")),
            format!("{{\"type\":\"user\",\"sessionId\":\"{id}\"}}\n"),
        )
        .unwrap();
    }
    assert_eq!(
        preflight_project_move_history("claude", Some(root.path().into()), id),
        Err("agent_project_move_history_ambiguous")
    );
    let second = root.path().join(format!("projects/second/{id}.jsonl"));
    fs::remove_file(&second).unwrap();
    fs::create_dir(second).unwrap();
    assert_eq!(
        preflight_project_move_history("claude", Some(root.path().into()), id),
        Err("agent_project_move_history_unavailable")
    );
}

#[test]
fn claude_session_settings_follow_the_latest_main_thread_turn() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000287";
    let project = root.path().join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let turn = |model: &str, effort: &str| {
        serde_json::json!({"type":"assistant","requestedModel":model,"effort":effort,
            "message":{"model":"claude-opus-5-5","content":"ok"}})
    };
    let lines = [
        turn("claude-opus-5-5[1m]", "xhigh"),
        // An in-session `/model` and `/effort` change is recorded on later turns.
        turn("claude-sonnet-5-5", "low"),
        serde_json::json!({"type":"user","message":{"content":"next"}}),
        serde_json::json!({"type":"assistant","isSidechain":true,"requestedModel":"claude-haiku-5-5",
            "effort":"medium","message":{"model":"claude-haiku-5-5","content":"subagent"}}),
        serde_json::json!({"type":"assistant","isApiErrorMessage":true,"effort":"max",
            "message":{"model":"<synthetic>","content":"rate limited"}}),
    ];
    let mut content = lines.map(|line| format!("{line}\n")).concat();
    // A record still being appended is not a turn yet.
    content.push_str("{\"type\":\"assistant\",\"requestedModel\":\"partial");
    fs::write(project.join(format!("{id}.jsonl")), content).unwrap();
    let empty = root.path().join("sessions");
    assert_eq!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None
        ),
        Ok(ProviderSessionSettings {
            model: Some("claude-sonnet-5-5".into()),
            effort: Some("low".into()),
        })
    );

    // Older CLIs name the model only on the answer. Neither the model nor
    // the effort of the preceding turn belongs to this one.
    fs::write(
        project.join(format!("{id}.jsonl")),
        format!(
            "{}\n{}\n",
            turn("claude-opus-5-5[1m]", "xhigh"),
            serde_json::json!({"type":"assistant","message":{"model":"claude-opus-5","content":"ok"}})
        ),
    )
    .unwrap();
    assert_eq!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None
        ),
        Ok(ProviderSessionSettings {
            model: Some("claude-opus-5".into()),
            effort: None,
        })
    );
    // A latest turn naming no model at all still drops the earlier turn's settings.
    fs::write(
        project.join(format!("{id}.jsonl")),
        format!(
            "{}\n{}\n",
            turn("claude-opus-5-5[1m]", "xhigh"),
            serde_json::json!({"type":"assistant","message":{"content":"ok"}})
        ),
    )
    .unwrap();
    assert_eq!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None
        ),
        Ok(ProviderSessionSettings::default())
    );
    assert!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            "missing",
            None
        )
        .is_err()
    );
}

fn latest_turn_run(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
    when_asked: bool,
) -> Result<Option<ProviderTurnRun>, String> {
    let path = newest_conversation_file(roots, &[], provider, conversation)?;
    read_latest_turn_run(&path, provider, |_| when_asked)
}

/// What a turn ran on is the model that answered, not the one asked for.
#[test]
fn the_latest_turn_run_names_the_model_that_answered() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000004181";
    let project = root.path().join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("{id}.jsonl"));
    let roots = roots(&root.path().join("projects"), &root.path().join("sessions"));
    let read = || latest_turn_run(&roots, "claude", id, true);
    let turn = serde_json::json!({"type":"assistant","timestamp":"2026-12-26T10:00:00.000Z",
        "requestedModel":"claude-fable-5-2[1m]","effort":"xhigh",
        "message":{"model":"claude-opus-5-6","content":"ok"}});
    // The turn is found behind more records than are read first.
    let later = serde_json::json!({"type":"user","message":{"content":"x".repeat(1024)}});
    let later = format!("{later}\n").repeat(300);
    let prompt = serde_json::json!({"type":"user","timestamp":"2026-12-26T09:59:00.000Z",
        "message":{"content":"go"}});
    let subagent = serde_json::json!({"type":"user","isSidechain":true,
        "timestamp":"2026-12-26T09:59:30.000Z","message":{"content":"look"}});
    fs::write(&file, format!("{prompt}\n{subagent}\n{turn}\n{later}")).unwrap();
    assert_eq!(
        read(),
        Ok(Some(ProviderTurnRun {
            model: Some("claude-opus-5-6".into()),
            effort: Some("xhigh".into()),
            recorded_at: Some("2026-12-26T10:00:00.000Z".into()),
            asked_at: Some("2026-12-26T09:59:00.000Z".into()),
        }))
    );
    fs::write(&file, later).unwrap();
    assert_eq!(read(), Ok(None));
    assert!(!records_turn_settings("opencode"));
}

/// The model a conversation runs is its latest turn's, until the person
/// runs `/model` in Claude Code: that change is recorded with the next turn
/// only, so the model is unknown until then (#2662).
#[test]
fn a_model_command_since_the_latest_turn_leaves_the_model_unknown() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000289";
    let project = root.path().join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let empty = root.path().join("sessions");
    let model = |lines: &[serde_json::Value]| {
        let content = lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        fs::write(project.join(format!("{id}.jsonl")), content).unwrap();
        read_session_model_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None,
        )
    };
    let turn = |model: &str| {
        serde_json::json!({"type":"assistant","requestedModel":model,
            "message":{"model":model,"content":"ok"}})
    };
    let user = |content: &str| serde_json::json!({"type":"user","message":{"content":content}});
    let model_command = user(
        "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>",
    );
    let picked = user(
        "<local-command-stdout>Set model to Opus 5.6 (claude-opus-5-6)</local-command-stdout>",
    );
    assert_eq!(model(&[user("start")]), Ok(SessionModel::Unrecorded));
    assert_eq!(
        model(&[turn("claude-fable-5-2"), user("next")]),
        Ok(SessionModel::Recorded("claude-fable-5-2".into()))
    );
    assert_eq!(
        model(&[
            turn("claude-fable-5-2"),
            model_command.clone(),
            picked.clone()
        ]),
        Ok(SessionModel::ChangedSince)
    );
    // A successor still launches with the turn's settings: it has no others.
    assert_eq!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None
        )
        .map(|settings| settings.model),
        Ok(Some("claude-fable-5-2".into()))
    );
    let with_args = user(
        "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>opus</command-args>",
    );
    assert_eq!(
        model(&[turn("claude-fable-5-2"), with_args]),
        Ok(SessionModel::ChangedSince)
    );
    // The next turn records the model the command picked.
    assert_eq!(
        model(&[
            turn("claude-fable-5-2"),
            model_command.clone(),
            picked,
            turn("claude-opus-5-6")
        ]),
        Ok(SessionModel::Recorded("claude-opus-5-6".into()))
    );
    // Another command, a subagent's or Claude's own reply, and the person
    // only naming the command, change nothing.
    let other = user(
        "<command-name>/effort</command-name>\n<command-message>effort</command-message>\n<command-args>max</command-args>",
    );
    assert_eq!(
        model(&[
            turn("claude-fable-5-2"),
            other,
            user("why did /model not change it?"),
            serde_json::json!({"type":"assistant","isSidechain":true,"requestedModel":"claude-haiku-5-5",
                "message":{"model":"claude-haiku-5-5","content":"subagent"}}),
            serde_json::json!({"type":"assistant","isApiErrorMessage":true,
                "message":{"model":"<synthetic>","content":"You've hit your limit"}}),
        ]),
        Ok(SessionModel::Recorded("claude-fable-5-2".into()))
    );
    // Older CLIs record the model only on the answer.
    assert_eq!(
        model(&[
            turn("claude-fable-5-2"),
            serde_json::json!({"type":"assistant","message":{"model":"claude-opus-5","content":"ok"}})
        ]),
        Ok(SessionModel::Recorded("claude-opus-5".into()))
    );
    // A latest turn that records no model at all says nothing of an earlier one.
    assert_eq!(
        model(&[
            turn("claude-fable-5-2"),
            serde_json::json!({"type":"assistant","message":{"content":"ok"}})
        ]),
        Ok(SessionModel::Unrecorded)
    );
    // A conversation without records reads as unreadable, not as unknown.
    assert!(
        read_session_model_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            "missing",
            None
        )
        .is_err()
    );
}

/// Where the window a turn ran out of is its model's own, Claude's limit
/// message names that model, as Claude shows it: "You've hit your Fable
/// limit". The model then is the one it names, even after a `/model` the
/// turn ran with. A limit over every model names none (#2662).
#[test]
fn claudes_limit_message_names_the_model_whose_window_the_turn_used_up() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000290";
    let project = root.path().join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let empty = root.path().join("sessions");
    let write = |lines: &[serde_json::Value]| {
        let content = lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        fs::write(project.join(format!("{id}.jsonl")), content).unwrap();
    };
    let model = |lines: &[serde_json::Value]| {
        write(lines);
        read_session_model_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None,
        )
    };
    let turn = |model: &str| {
        serde_json::json!({"type":"assistant","requestedModel":model,
            "message":{"model":model,"content":"ok"}})
    };
    let error = |error: &str, text: &str| {
        serde_json::json!({"type":"assistant","isApiErrorMessage":true,"error":error,
            "isSidechain":false,"message":{"model":"<synthetic>","role":"assistant",
                "content":[{"type":"text","text":text}]}})
    };
    let limit = |name: &str| {
        error(
            "rate_limit",
            &format!("You've hit your {name} limit · resets Dec 28 at 4pm (Asia/Seoul)"),
        )
    };
    let model_command = serde_json::json!({"type":"user","message":{"content":
        "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>"}});
    let prompt = serde_json::json!({"type":"user","message":{"content":"go on"}});
    assert_eq!(
        model(&[turn("claude-fable-5-2"), limit("Fable")]),
        Ok(SessionModel::Shown("Fable".into()))
    );
    // Another name is reported as Claude wrote it; the switch decides by the
    // account's windows whether it is a model.
    assert_eq!(
        model(&[turn("claude-fable-5-2"), limit("Extra usage")]),
        Ok(SessionModel::Shown("Extra usage".into()))
    );
    // The person moved to Opus, and the first turn on it ran out of Opus.
    assert_eq!(
        model(&[
            turn("claude-sonnet-5-5"),
            model_command.clone(),
            prompt.clone(),
            limit("Opus")
        ]),
        Ok(SessionModel::Shown("Opus".into()))
    );
    // A limit over every model, or another error, says nothing of the model.
    for other in [
        limit("weekly"),
        limit("session"),
        limit("5-hour"),
        limit("fast"),
        error("rate_limit", "You've hit your usage limit"),
        error(
            "server_error",
            "API Error: Can't reach the API server — check your internet or DNS (ENOTFOUND)",
        ),
        serde_json::json!({"type":"assistant","isSidechain":true,"isApiErrorMessage":true,
            "error":"rate_limit","message":{"model":"<synthetic>",
                "content":[{"type":"text","text":"You've hit your Haiku limit"}]}}),
    ] {
        assert_eq!(
            model(&[turn("claude-fable-5-2"), other.clone()]),
            Ok(SessionModel::Recorded("claude-fable-5-2".into())),
            "{other}"
        );
    }
    // What came after it counts instead: a `/model`, or a turn.
    assert_eq!(
        model(&[turn("claude-fable-5-2"), limit("Fable"), model_command]),
        Ok(SessionModel::ChangedSince)
    );
    assert_eq!(
        model(&[limit("Fable"), prompt, turn("claude-opus-5-6")]),
        Ok(SessionModel::Recorded("claude-opus-5-6".into()))
    );
    // A successor launches with the turn's settings: the message has none.
    write(&[turn("claude-fable-5-2"), limit("Fable")]);
    assert_eq!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &empty),
            "claude",
            id,
            None
        )
        .map(|settings| settings.model),
        Ok(Some("claude-fable-5-2".into()))
    );
}

/// Claude's limit message is the conversation's latest word while nothing
/// ran since its turn ran out of a window: it is read with its record's ID,
/// and with the model it names where the window is that model's own. A
/// turn, a prompt or a `/model` since leaves none, and a subagent's is not
/// the conversation's (#2662).
#[test]
fn claudes_limit_message_stands_until_something_runs_since() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000292";
    let project = root.path().join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let transcripts = roots(&root.path().join("projects"), &root.path().join("sessions"));
    let at = |second: u32| format!("2026-12-27T07:00:{second:02}.000Z");
    let message = |lines: &[serde_json::Value], since: Option<u32>| {
        let content = lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        fs::write(project.join(format!("{id}.jsonl")), content).unwrap();
        let since = since.map(|second| {
            u64::try_from(
                chrono::DateTime::parse_from_rfc3339(&at(second))
                    .unwrap()
                    .timestamp_millis(),
            )
            .unwrap()
        });
        read_limit_message_roots(&transcripts, "claude", id, since)
    };
    let turn = |second: u32| {
        serde_json::json!({"type":"assistant","timestamp":at(second),
            "requestedModel":"claude-fable-5-2",
            "message":{"model":"claude-fable-5-2","content":"ok"}})
    };
    let limit = |second: u32, name: &str| {
        serde_json::json!({"type":"assistant","timestamp":at(second),
            "uuid":format!("limit-{second}"),"isApiErrorMessage":true,"error":"rate_limit",
            "isSidechain":false,"message":{"model":"<synthetic>","role":"assistant",
                "content":[{"type":"text","text":
                    format!("You've hit your {name} limit · resets Dec 28 at 4pm (Asia/Seoul)")}]}})
    };
    let stands = |uuid: &str, model: Option<&str>| {
        Ok(Some(LimitMessage {
            uuid: uuid.into(),
            model: model.map(str::to_owned),
        }))
    };
    let prompt = |second: u32| serde_json::json!({"type":"user","timestamp":at(second),"message":{"content":"go on"}});
    let model_command = serde_json::json!({"type":"user","timestamp":at(9),"message":{"content":
        "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>"}});
    assert_eq!(
        message(&[turn(1), limit(2, "Fable")], None),
        stands("limit-2", Some("Fable"))
    );
    // A window over every model names no model.
    for name in ["weekly", "session", "5-hour"] {
        assert_eq!(
            message(&[turn(1), limit(2, name)], None),
            stands("limit-2", None),
            "{name}"
        );
    }
    // Claude answers a prompt it cannot run with the same message again.
    assert_eq!(
        message(
            &[turn(1), limit(2, "weekly"), prompt(3), limit(4, "weekly")],
            None
        ),
        stands("limit-4", None)
    );
    // A note Claude adds itself is no input.
    let mut note = prompt(3);
    note["isMeta"] = true.into();
    assert_eq!(
        message(&[turn(1), limit(2, "weekly"), note], None),
        stands("limit-2", None)
    );
    // Something may run since: a prompt, a turn, or a `/model`.
    for since in [prompt(3), turn(5), model_command] {
        assert_eq!(
            message(&[turn(1), limit(2, "Fable"), since.clone()], None),
            Ok(None),
            "{since}"
        );
    }
    // A subagent's message, a message with no ID, or one from before Dure
    // relaunched the conversation, is not the conversation's.
    let mut subagent = limit(2, "Fable");
    subagent["isSidechain"] = true.into();
    let mut unnamed = limit(2, "Fable");
    unnamed.as_object_mut().unwrap().remove("uuid");
    for lines in [vec![turn(1), subagent], vec![turn(1), unnamed]] {
        assert_eq!(message(&lines, None), Ok(None), "{lines:?}");
    }
    assert_eq!(message(&[turn(1), limit(2, "Fable")], Some(3)), Ok(None));
    assert_eq!(
        message(&[turn(1), limit(4, "Fable")], Some(3)),
        stands("limit-4", Some("Fable"))
    );
    // Any API error's message stands so too, with what Claude names of it.
    let api_error = |lines: &[serde_json::Value]| {
        message(lines, None).unwrap();
        read_api_error_roots(&transcripts, "claude", id, None).unwrap()
    };
    let mut lost = limit(2, "Fable");
    lost["error"] = "server_error".into();
    let named = |error: &str, status| ApiError {
        error: Some(error.into()),
        status,
        written_at_ms: unix_ms(&at(2)),
    };
    assert_eq!(
        api_error(&[turn(1), lost.clone()]),
        Some(named("server_error", None))
    );
    lost["apiErrorStatus"] = 529.into();
    assert_eq!(
        api_error(&[turn(1), lost.clone()]),
        Some(named("server_error", Some(529)))
    );
    for since in [prompt(3), turn(5)] {
        assert_eq!(api_error(&[turn(1), lost.clone(), since]), None);
    }
    lost["isSidechain"] = true.into();
    assert_eq!(api_error(&[turn(1), lost]), None);
    // Only Claude writes one.
    assert!(writes_api_errors("claude"));
    assert!(!writes_api_errors("codex"));
    assert_eq!(
        read_limit_message_roots(&transcripts, "codex", id, None),
        Ok(None)
    );
}

/// Records written before Dure relaunched the conversation with a selection
/// of its own are of what ran before, so neither reader counts them; what
/// it wrote since counts as before (#2662).
#[test]
fn records_from_before_a_relaunch_say_nothing_of_the_model() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000291";
    let project = root.path().join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let empty = root.path().join("sessions");
    let transcripts = roots(&root.path().join("projects"), &empty);
    let at = |second: u32| format!("2026-12-26T07:00:{second:02}.000Z");
    let turn = |second: u32, model: &str| {
        serde_json::json!({"type":"assistant","timestamp":at(second),"requestedModel":model,
            "message":{"model":model,"content":"ok"}})
    };
    let limit = |second: u32, name: &str| {
        serde_json::json!({"type":"assistant","timestamp":at(second),"isApiErrorMessage":true,
            "error":"rate_limit","isSidechain":false,"message":{"model":"<synthetic>",
                "role":"assistant","content":[{"type":"text","text":
                    format!("You've hit your {name} limit · resets Dec 28 at 4pm (Asia/Seoul)")}]}})
    };
    let model_command = |second: u32| {
        serde_json::json!({"type":"user","timestamp":at(second),"message":{"content":
            "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>"}})
    };
    let read = |lines: &[serde_json::Value], since: u32| {
        let content = lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        fs::write(project.join(format!("{id}.jsonl")), content).unwrap();
        let since = Some(
            u64::try_from(
                chrono::DateTime::parse_from_rfc3339(&at(since))
                    .unwrap()
                    .timestamp_millis(),
            )
            .unwrap(),
        );
        (
            read_session_model_roots(&transcripts, "claude", id, since),
            read_session_settings_roots(&transcripts, "claude", id, since)
                .map(|settings| settings.model),
        )
    };
    // Everything before the relaunch at 0:10 is of the earlier selection.
    for before in [
        vec![turn(1, "claude-fable-5-2")],
        vec![turn(1, "claude-fable-5-2"), limit(2, "Fable")],
        vec![turn(1, "claude-fable-5-2"), model_command(2)],
    ] {
        assert_eq!(
            read(&before, 10),
            (Ok(SessionModel::Unrecorded), Ok(None)),
            "{before:?}"
        );
    }
    // One that names no time counts by where it is.
    let mut untimed = turn(0, "claude-opus-5-6");
    untimed.as_object_mut().unwrap().remove("timestamp");
    assert_eq!(
        read(&[turn(1, "claude-fable-5-2"), untimed], 10).0,
        Ok(SessionModel::Recorded("claude-opus-5-6".into()))
    );
    // A record as late as the relaunch, or later, is of the new session.
    assert_eq!(
        read(
            &[turn(1, "claude-fable-5-2"), turn(10, "claude-opus-5-6")],
            10
        ),
        (
            Ok(SessionModel::Recorded("claude-opus-5-6".into())),
            Ok(Some("claude-opus-5-6".into()))
        )
    );
    assert_eq!(
        read(
            &[
                turn(1, "claude-opus-5-6"),
                turn(11, "claude-fable-5-2"),
                limit(12, "Fable")
            ],
            10
        )
        .0,
        Ok(SessionModel::Shown("Fable".into()))
    );
    assert_eq!(
        read(
            &[
                turn(1, "claude-fable-5-2"),
                turn(11, "claude-opus-5-6"),
                model_command(12)
            ],
            10
        )
        .0,
        Ok(SessionModel::ChangedSince)
    );
}

#[test]
fn codex_session_settings_follow_the_latest_default_mode_turn() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000000288";
    let day = root.path().join("sessions/2026/10/30");
    fs::create_dir_all(&day).unwrap();
    let context = |model: &str, effort: &str, mode: &str| {
        serde_json::json!({"type":"turn_context","payload":{"model":model,"effort":effort,
            "collaboration_mode":{"mode":mode}}})
    };
    let lines = [
        serde_json::json!({"type":"session_meta","payload":{"id":id}}),
        context("gpt-6-astra", "xhigh", "default"),
        context("gpt-6-astra", "low", "default"),
        // Plan mode runs at its own effort setting.
        context("gpt-6-astra", "high", "plan"),
    ];
    fs::write(
        day.join(format!("rollout-2026-10-30T00-00-00-{id}.jsonl")),
        lines.map(|line| format!("{line}\n")).concat(),
    )
    .unwrap();
    assert_eq!(
        read_session_settings_roots(
            &roots(&root.path().join("projects"), &root.path().join("sessions")),
            "codex",
            id,
            None
        ),
        Ok(ProviderSessionSettings {
            model: Some("gpt-6-astra".into()),
            effort: Some("low".into()),
        })
    );
}

/// When the model was asked decides whether a change of model came too late
/// for it, so it is when the turn or call began, however its records lie.
#[test]
fn the_latest_turn_run_was_asked_when_its_call_began() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000004183";
    let project = root.path().join("projects/project");
    let day = root.path().join("sessions/2026/12/26");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&day).unwrap();
    let roots = roots(&root.path().join("projects"), &root.path().join("sessions"));
    let at = |minute: u32| format!("2026-12-26T10:{minute:02}:00.000Z");
    let read = |provider: &str, lines: &[serde_json::Value], when_asked: bool| {
        let file = match provider {
            "claude" => project.join(format!("{id}.jsonl")),
            _ => day.join(format!("rollout-2026-12-26T00-00-00-{id}.jsonl")),
        };
        let content: String = lines.iter().map(|line| format!("{line}\n")).collect();
        fs::write(file, content).unwrap();
        latest_turn_run(&roots, provider, id, when_asked)
            .unwrap()
            .unwrap()
    };
    let asked = |provider: &str, lines: &[serde_json::Value]| read(provider, lines, true).asked_at;
    // More than is read first.
    let long = "x".repeat(300 * 1024);

    let user = |minute, content: &str| serde_json::json!({"type":"user","timestamp":at(minute),"message":{"content":content}});
    let part = |minute, reply: &str| {
        serde_json::json!({"type":"assistant","timestamp":at(minute),
            "requestedModel":"claude-opus-5-6",
            "message":{"id":reply,"model":"claude-opus-5-6","content":"ok"}})
    };
    for lines in [
        // A tool's result between two parts of one reply asked for neither.
        vec![user(1, "go"), part(2, "m1"), user(3, "ran"), part(4, "m1")],
        vec![
            part(0, "m0"),
            user(1, "go"),
            part(2, "m1"),
            user(3, &long),
            part(4, "m1"),
        ],
        vec![part(0, "m0"), user(1, &long), part(2, "m1")],
    ] {
        assert_eq!(asked("claude", &lines), Some(at(1)));
    }
    // The result of the tool that a finished reply called asked for the next.
    assert_eq!(
        asked(
            "claude",
            &[user(1, "go"), part(2, "m1"), user(3, "ran"), part(4, "m2")]
        ),
        Some(at(3))
    );

    // Where nobody needs to know, what the turn ran on is all that is read.
    let run = read("claude", &[user(1, "go"), part(2, "m1")], false);
    assert_eq!((run.model.is_some(), run.asked_at), (true, None));

    let meta = serde_json::json!({"type":"session_meta","payload":{"id":id}});
    let started = |minute, turn: &str| {
        serde_json::json!({"type":"event_msg","timestamp":at(minute),
            "payload":{"type":"task_started","turn_id":turn}})
    };
    let context = |minute, turn: &str| {
        serde_json::json!({"type":"turn_context","timestamp":at(minute),
            "payload":{"turn_id":turn,"model":"gpt-6-astra","effort":"high"}})
    };
    let output = serde_json::json!({"type":"response_item","payload":{"content":long}});
    for lines in [
        vec![
            meta.clone(),
            started(1, "t1"),
            context(2, "t1"),
            output.clone(),
        ],
        // Codex records the running turn's again when it compacts.
        vec![
            meta.clone(),
            started(0, "t0"),
            context(0, "t0"),
            started(1, "t1"),
            context(2, "t1"),
            output,
            context(5, "t1"),
        ],
    ] {
        assert_eq!(asked("codex", &lines), Some(at(1)));
        let run = read("codex", &lines, false);
        assert_eq!((run.model.is_some(), run.asked_at), (true, None));
        // A context repeated after a pick still describes the earlier turn.
        assert_eq!(
            read_session_settings_roots(&roots, "codex", id, unix_ms(&at(3))).unwrap(),
            ProviderSessionSettings::default()
        );
    }
    // A turn whose start was not recorded never stands for another's.
    let lines = [meta, started(1, "t1"), context(2, "t2")];
    assert_eq!(asked("codex", &lines), None);
}

/// A plan-mode turn ran too, though a relaunch doesn't carry its settings.
#[test]
fn the_latest_codex_turn_run_counts_a_plan_turn() {
    let root = tempfile::tempdir().unwrap();
    let id = "019f0000-0000-7000-8000-000000004182";
    let day = root.path().join("sessions/2026/12/26");
    fs::create_dir_all(&day).unwrap();
    let context = |effort: &str, mode: &str, at: &str| {
        serde_json::json!({"type":"turn_context","timestamp":at,"payload":{"model":"gpt-6-astra",
            "effort":effort,"collaboration_mode":{"mode":mode}}})
    };
    let lines = [
        serde_json::json!({"type":"session_meta","payload":{"id":id}}),
        context("low", "default", "2026-12-26T09:00:00.000Z"),
        context("high", "plan", "2026-12-26T10:00:00.000Z"),
    ];
    fs::write(
        day.join(format!("rollout-2026-12-26T00-00-00-{id}.jsonl")),
        lines.map(|line| format!("{line}\n")).concat(),
    )
    .unwrap();
    let at = Some("2026-12-26T10:00:00.000Z".to_owned());
    assert_eq!(
        latest_turn_run(
            &roots(&root.path().join("projects"), &root.path().join("sessions")),
            "codex",
            id,
            true
        ),
        Ok(Some(ProviderTurnRun {
            model: Some("gpt-6-astra".into()),
            effort: Some("high".into()),
            recorded_at: at.clone(),
            asked_at: at,
        }))
    );
}

#[test]
fn session_settings_read_only_a_bounded_suffix() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let latest = format!(
        "{}\n",
        serde_json::json!({"type":"assistant","requestedModel":"claude-opus-5-5","effort":"high",
            "message":{"model":"claude-opus-5-5","content":"ok"}})
    );
    write!(file, "{}{}", record("old"), latest).unwrap();
    for extra in [0, 4] {
        let suffix = bounded_suffix(file.path(), latest.len() as u64 + extra).unwrap();
        assert_eq!(suffix, latest);
    }
}

#[test]
fn a_bounded_suffix_reports_where_its_whole_records_start() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let (old, newest) = (record("old"), record("newest"));
    write!(file, "{old}{newest}").unwrap();
    let len = (old.len() + newest.len()) as u64;
    let handle = file.as_file_mut();
    // The newest record exactly, one byte more, and the whole file.
    for (max_bytes, start, expected) in [
        (newest.len() as u64, old.len() as u64, newest.clone()),
        (newest.len() as u64 + 1, old.len() as u64, newest.clone()),
        (len, 0, format!("{old}{newest}")),
    ] {
        let (offset, bytes) = bounded_suffix_records(handle, len, max_bytes).unwrap();
        assert_eq!(
            (offset, String::from_utf8(bytes).unwrap()),
            (start, expected)
        );
    }
    // A record appended after `len` was measured stays for a later read.
    write!(handle, "{}", record("later")).unwrap();
    let (_, bytes) = bounded_suffix_records(handle, len, newest.len() as u64).unwrap();
    assert_eq!(String::from_utf8(bytes).unwrap(), newest);
}

fn page(path: &Path, before: Option<u64>, limits: Limits) -> TranscriptWindow {
    read_window(
        path,
        "claude",
        "test",
        claude_turn,
        Some(claude_tool_events),
        limits,
        before,
        0,
    )
    .unwrap()
}

fn assistant_with_call(text: &str, call_id: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":text},
            {"type":"tool_use","id":call_id,"name":"Read","input":{"file_path":text}}
        ]}})
    )
}

fn texts(window: &TranscriptWindow) -> Vec<String> {
    window
        .transcript
        .entries
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

/// Paging back from the newest page reaches the transcript's start, and the
/// pages join where each stopped: every message and call appears once, and a
/// message is never split from the call its record makes.
#[test]
fn older_pages_join_exactly_where_the_newer_page_stopped() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut expected = Vec::new();
    for index in 0..40 {
        if index % 3 == 0 {
            write!(
                file,
                "{}",
                assistant_with_call(&format!("reply {index}"), &format!("call-{index}"))
            )
            .unwrap();
        } else {
            write!(file, "{}", record(&format!("prompt {index}"))).unwrap();
        }
        expected.push(if index % 3 == 0 {
            format!("reply {index}")
        } else {
            format!("prompt {index}")
        });
    }
    let limits = Limits {
        source: 1024 * 1024,
        output: 1024,
        entries: 7,
        ..Limits::PAGE
    };
    let newest = page(file.path(), None, limits);
    assert!(!newest.transcript.history_complete);
    let mut pages = vec![newest];
    while let Some(before) = pages.last().unwrap().older_cursor {
        let older = page(file.path(), Some(before), limits);
        if let Some(next) = older.older_cursor {
            assert!(next < before, "every page moves back");
        }
        pages.push(older);
    }
    let oldest = pages.last().unwrap();
    assert!(oldest.transcript.history_complete, "the start is reached");
    assert_eq!(pages.len(), 6);
    let joined = pages.iter().rev().flat_map(texts).collect::<Vec<_>>();
    assert_eq!(joined, expected);
    let calls = pages
        .iter()
        .rev()
        .flat_map(|window| window.tools.iter().map(|call| call.call_id.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        calls,
        (0..40)
            .filter(|index| index % 3 == 0)
            .map(|index| format!("call-{index}"))
            .collect::<Vec<_>>()
    );
    for window in &pages {
        // A call sits right after the message its own record carries.
        for call in &window.tools {
            let reply = &window.transcript.entries[call.after_entries - 1].text;
            assert_eq!(call.call_id.replace("call-", "reply "), *reply);
        }
    }
}

/// A byte-bounded page starts at a whole record; the next older page ends
/// exactly where it starts, including a record on the exact boundary.
#[test]
fn byte_bounded_pages_meet_on_record_boundaries() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    for index in 0..30 {
        write!(file, "{}", record(&format!("message {index:02} 한글"))).unwrap();
    }
    let line = record("message 00 한글").len() as u64;
    for source in [line * 4, line * 4 + 3] {
        let limits = Limits {
            source,
            output: 1024 * 1024,
            entries: 1000,
            ..Limits::PAGE
        };
        let mut before = None;
        let mut joined = Vec::new();
        loop {
            let window = page(file.path(), before, limits);
            joined.splice(0..0, texts(&window));
            match window.older_cursor {
                Some(cursor) => before = Some(cursor),
                None => break,
            }
        }
        assert_eq!(
            joined,
            (0..30)
                .map(|index| format!("message {index:02} 한글"))
                .collect::<Vec<_>>()
        );
    }
}

/// A record no page can hold is left out, the read says so, and paging still
/// moves past it.
#[test]
fn a_record_larger_than_a_page_is_skipped_and_reported() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "{}{}{}",
        record("before"),
        record(&"x".repeat(4096)),
        record("after")
    )
    .unwrap();
    let limits = Limits {
        source: 1024 * 1024,
        output: 1024,
        entries: 100,
        ..Limits::PAGE
    };
    let newest = page(file.path(), None, limits);
    assert_eq!(texts(&newest), ["after"]);
    assert!(
        !newest.transcript.history_complete,
        "the left-out record is reported"
    );
    let oldest = page(file.path(), newest.older_cursor, limits);
    assert_eq!(texts(&oldest), ["before"]);
    assert_eq!(oldest.older_cursor, None);
}

#[test]
fn the_whole_small_transcript_has_no_older_cursor_and_a_stale_one_fails() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "{}{}", record("one"), record("two")).unwrap();
    let read = activity_from_file(file.path(), "claude", "test").unwrap();
    assert!(read.transcript.history_complete);
    assert_eq!(read.older_cursor, None);
    assert!(
        serde_json::to_value(&read)
            .unwrap()
            .get("olderCursor")
            .is_none()
    );
    let length = std::fs::metadata(file.path()).unwrap().len();
    assert!(
        activity_page_from_file(
            file.path(),
            "claude",
            "test",
            ActivityPage::Before(length + 1)
        )
        .is_err()
    );
    let first = record("one").len() as u64;
    let older = activity_page_from_file(file.path(), "claude", "test", ActivityPage::Before(first))
        .unwrap();
    assert_eq!(older.transcript.entries.len(), 1);
    assert_eq!(older.transcript.entries[0].text, "one");
    assert_eq!(older.older_cursor, None);
}

fn tool_result(call_id: &str, is_error: bool) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":call_id,"is_error":is_error,"content":"output"}
        ]}})
    )
}

fn states(window: &TranscriptWindow) -> Vec<(String, ProviderToolState)> {
    window
        .tools
        .iter()
        .map(|call| (call.call_id.clone(), call.state))
        .collect()
}

/// Pages back from the newest read with `limits` and returns them oldest
/// first.
fn all_pages(path: &Path, limits: Limits) -> Vec<TranscriptWindow> {
    let mut pages = vec![page(path, None, limits)];
    while let Some(before) = pages.last().unwrap().older_cursor {
        pages.push(page(path, Some(before), limits));
    }
    pages.reverse();
    pages
}

/// A page that ends between a call and its result shows how the call ended:
/// the result sits in the newer page, which records no call to give it to.
#[test]
fn an_older_page_settles_a_call_whose_result_the_newer_page_holds() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "{}{}{}{}{}{}",
        record("prompt"),
        assistant_with_call("reading", "call-read"),
        tool_result("call-read", false),
        assistant_with_call("reading again", "call-failed"),
        tool_result("call-failed", true),
        assistant_with_call("done", "call-open"),
    )
    .unwrap();
    let limits = Limits {
        source: 1024 * 1024,
        output: 1024 * 1024,
        entries: 1,
        ..Limits::PAGE
    };
    let pages = all_pages(file.path(), limits);
    assert_eq!(
        pages.iter().map(texts).collect::<Vec<_>>(),
        [
            vec!["prompt"],
            vec!["reading"],
            vec!["reading again"],
            vec!["done"]
        ],
        "each page ends between a call and its result"
    );
    assert_eq!(
        pages.iter().flat_map(states).collect::<Vec<_>>(),
        [
            ("call-read".to_string(), ProviderToolState::Completed),
            ("call-failed".to_string(), ProviderToolState::Failed),
            // The newest call has no result yet: it is still running.
            ("call-open".to_string(), ProviderToolState::Running),
        ]
    );
}

/// An older page looks past its end for the calls its last turn left open,
/// past a message sent while one ran, but no further than one page's source
/// bound. It takes nothing else from there: those records are the newer
/// page's.
#[test]
fn an_older_page_settles_its_last_turn_from_past_its_end_within_its_bound() {
    let steered = assistant_with_call("steered", "call-steered");
    let sent_while_running = record("sent while it ran");
    let steered_result = tool_result("call-steered", false);
    let slow = assistant_with_call("slow", "call-slow");
    let filler = format!(
        "{}\n",
        serde_json::json!({"type":"progress","data":"x".repeat(2048)})
    );
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "{steered}{sent_while_running}{steered_result}{slow}{filler}{}{}{}",
        tool_result("call-slow", false),
        assistant_with_call("answer", "call-newest"),
        tool_result("call-newest", false),
    )
    .unwrap();
    let limits = Limits {
        source: 1024,
        output: 1024 * 1024,
        entries: 1,
        ..Limits::PAGE
    };
    let steered_page = page(file.path(), Some(steered.len() as u64), limits);
    assert_eq!(texts(&steered_page), ["steered"]);
    assert_eq!(
        states(&steered_page),
        [("call-steered".to_string(), ProviderToolState::Completed)]
    );
    // The slow call's result lies past a record longer than the bound; with
    // a larger bound the page sees it.
    let slow_end = [&steered, &sent_while_running, &steered_result, &slow]
        .iter()
        .map(|record| record.len() as u64)
        .sum::<u64>();
    let slow_page = page(file.path(), Some(slow_end), limits);
    assert_eq!(texts(&slow_page), ["slow"]);
    assert_eq!(
        states(&slow_page),
        [("call-slow".to_string(), ProviderToolState::Running)]
    );
    let wider = Limits {
        source: 4096,
        ..limits
    };
    assert_eq!(
        states(&page(file.path(), Some(slow_end), wider)),
        [("call-slow".to_string(), ProviderToolState::Completed)]
    );
    // The newest read records its own results and looks no further.
    let newest = page(file.path(), None, wider);
    assert_eq!(texts(&newest), ["answer"]);
    assert_eq!(
        states(&newest),
        [("call-newest".to_string(), ProviderToolState::Completed)]
    );
}

/// An older page read for a client across a backend connection fits one
/// backend response, however long the conversation's messages are, and its
/// pages still join exactly where each stopped.
#[test]
fn backend_pages_fit_one_response_and_join_where_each_stopped() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("-project");
    std::fs::create_dir(&project).unwrap();
    let path = project.join("conversation.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    // Quotes and line breaks grow when the page is encoded as JSON.
    let long = "\"quoted\" line\n".repeat(2048);
    let mut expected = Vec::new();
    for index in 0..120 {
        let message = format!("{index} {long}");
        write!(
            file,
            "{}",
            assistant_with_call(&message, &format!("call-{index}"))
        )
        .unwrap();
        expected.push(message);
    }
    drop(file);
    let codex = root.path().join("no-codex-sessions");
    let mut before = std::fs::metadata(&path).unwrap().len();
    let (mut joined, mut calls, mut pages) = (Vec::new(), Vec::new(), 0);
    loop {
        let page = read_roots_activity_page(
            &roots(root.path(), &codex),
            "claude",
            "conversation",
            before,
            0,
        )
        .unwrap();
        let encoded = serde_json::to_vec(&page).unwrap();
        assert!(
            encoded.len() <= 1024 * 1024,
            "a page of {} bytes does not fit one response",
            encoded.len()
        );
        joined.splice(
            0..0,
            page.transcript
                .entries
                .iter()
                .map(|entry| entry.text.clone()),
        );
        calls.splice(0..0, page.tools.iter().map(|call| call.call_id.clone()));
        pages += 1;
        match page.older_cursor {
            Some(cursor) => {
                assert!(cursor < before, "every page moves back");
                before = cursor;
            }
            None => {
                assert!(page.transcript.history_complete, "the start is reached");
                break;
            }
        }
    }
    assert!(pages > 1, "a long conversation takes several backend pages");
    assert_eq!(joined, expected);
    assert_eq!(
        calls,
        (0..120)
            .map(|index| format!("call-{index}"))
            .collect::<Vec<_>>()
    );
}

/// A Codex rollout under a sessions root with one turn per answer, each a
/// prompt and that answer, and the offset of each turn's `task_started` event.
fn codex_rollout_fixture(sessions: &Path, id: &str, answers: &[String]) -> Vec<u64> {
    let day = sessions.join("2026/11/25");
    fs::create_dir_all(&day).unwrap();
    let path = day.join(format!("rollout-2026-11-25T00-00-00-{id}.jsonl"));
    let mut source = format!(
        "{}\n",
        serde_json::json!({"type":"session_meta","payload":{"id":id}})
    );
    let mut starts = Vec::new();
    for (index, answer) in answers.iter().enumerate() {
        let turn = format!("turn-{index}");
        starts.push(source.len() as u64);
        let records = [
            serde_json::json!({"type":"event_msg","payload":{"type":"task_started","turn_id":turn}}),
            serde_json::json!({"type":"turn_context","payload":{"turn_id":turn}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":format!("prompt {index}")}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant",
                "content":[{"type":"output_text","text":answer}]}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":turn}}),
        ];
        for record in records {
            source.push_str(&format!("{record}\n"));
        }
    }
    fs::write(path, source).unwrap();
    starts
}

/// A turn starts at the `task_started` event that opens it, though other
/// records name it too, and the page before that cursor ends just before the
/// turn: its records are the newer history's, never shown twice.
#[test]
fn a_codex_turn_starts_at_its_task_started_event_where_the_page_before_it_ends() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let id = "019f0000-0000-7000-8000-000000000675";
    // Answers longer than one backward read put records across its steps.
    let long = "x".repeat(BACKWARD_READ_BYTES as usize * 5 / 2);
    let answers = [
        "answer 0".to_string(),
        long.clone(),
        long,
        "answer 3".into(),
    ];
    let starts = codex_rollout_fixture(&sessions, id, &answers);

    for (index, start) in starts.iter().enumerate() {
        assert_eq!(
            codex_turn_start_cursor(&sessions, id, &format!("turn-{index}")),
            Ok(Some(*start)),
            "turn {index}"
        );
    }
    let before = codex_turn_start_cursor(&sessions, id, "turn-1")
        .unwrap()
        .unwrap();
    let older = read_roots_activity_page(
        &roots(&root.path().join("projects"), &sessions),
        "codex",
        id,
        before,
        0,
    )
    .unwrap();
    assert_eq!(
        older
            .transcript
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["prompt 0", "answer 0"]
    );
    assert_eq!(older.older_cursor, None);
}

#[test]
fn a_codex_turn_the_rollout_does_not_name_has_no_start() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let id = "019f0000-0000-7000-8000-000000000676";
    codex_rollout_fixture(&sessions, id, &["answer".to_string()]);

    assert_eq!(codex_turn_start_cursor(&sessions, id, "turn-9"), Ok(None));
    assert!(
        codex_turn_start_cursor(&sessions, "019f0000-0000-7000-8000-000000000000", "turn-0")
            .is_err()
    );
    assert!(codex_turn_start_cursor(&sessions, id, "").is_err());
}

/// A turn's records end where the next turn the rollout opens starts, read
/// back from a later turn's start, however far back the turn lies.
#[test]
fn a_codex_turn_ends_where_the_next_turn_opens() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let id = "019f0000-0000-7000-8000-000000000785";
    // Answers longer than one backward read put records across its steps.
    let long = "x".repeat(BACKWARD_READ_BYTES as usize * 5 / 2);
    let answers = [
        "answer 0".to_string(),
        long.clone(),
        long,
        "answer 3".into(),
    ];
    let starts = codex_rollout_fixture(&sessions, id, &answers);

    for index in 0..3 {
        assert_eq!(
            codex_turn_end_cursor(&sessions, id, &format!("turn-{index}"), starts[3]),
            Ok(Some(starts[index + 1])),
            "turn {index}"
        );
    }
    // The last turn that opens before the cursor runs up to it.
    assert_eq!(
        codex_turn_end_cursor(&sessions, id, "turn-1", starts[2]),
        Ok(Some(starts[2]))
    );
    // A turn that opens at the cursor or after it is not before it.
    assert_eq!(
        codex_turn_end_cursor(&sessions, id, "turn-2", starts[2]),
        Ok(None)
    );
    assert_eq!(
        codex_turn_end_cursor(&sessions, id, "turn-9", starts[3]),
        Ok(None)
    );
    let end = starts[3] + 4096;
    assert!(codex_turn_end_cursor(&sessions, id, "turn-0", end).is_err());
    assert!(codex_turn_end_cursor(&sessions, id, "", starts[3]).is_err());
    assert!(
        codex_turn_end_cursor(
            &sessions,
            "019f0000-0000-7000-8000-000000000000",
            "turn-0",
            starts[3]
        )
        .is_err()
    );
}

/// A gap between a turn a timeline holds and a later turn it resumes at,
/// paged from where the held turn ends, holds exactly the turns between
/// them: records the provider writes for the held turn after it completes,
/// such as a command that finishes later, stay with it.
#[test]
fn a_gap_after_a_codex_turn_pages_only_the_turns_between() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let day = sessions.join("2026/11/26");
    std::fs::create_dir_all(&day).unwrap();
    let id = "019f0000-0000-7000-8000-000000000786";
    let mut source = format!(
        "{}\n",
        serde_json::json!({"type":"session_meta","payload":{"id":id}})
    );
    let mut starts = Vec::new();
    for index in 0..4 {
        let turn = format!("turn-{index}");
        starts.push(source.len() as u64);
        for record in [
            serde_json::json!({"type":"event_msg","payload":{"type":"task_started","turn_id":turn}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":format!("prompt {index}")}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant",
                "content":[{"type":"output_text","text":format!("answer {index}")}]}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":turn}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":turn,
                "item":{"type":"CommandExecution","id":format!("late-{index}"),
                    "command":"sleep 1","status":"completed"}}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"thread_settings_applied"}}),
        ] {
            source.push_str(&format!("{record}\n"));
        }
    }
    std::fs::write(
        day.join(format!("rollout-2026-11-26T00-00-00-{id}.jsonl")),
        source,
    )
    .unwrap();

    let held_end = codex_turn_end_cursor(&sessions, id, "turn-0", starts[3])
        .unwrap()
        .unwrap();
    assert_eq!(held_end, starts[1]);
    let gap = read_roots_activity_page(
        &roots(&root.path().join("projects"), &sessions),
        "codex",
        id,
        starts[3],
        held_end,
    )
    .unwrap();
    assert_eq!(
        gap.transcript
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["prompt 1", "answer 1", "prompt 2", "answer 2"]
    );
    assert_eq!(
        gap.tools
            .iter()
            .map(|call| call.call_id.as_str())
            .collect::<Vec<_>>(),
        ["late-1", "late-2"]
    );
    assert_eq!(gap.older_cursor, None, "the gap closes at the held turn");
}

/// Claude Code records some user entries itself: what its own view leaves out
/// (`isMeta`), a background task's notification, and the marker where the
/// person interrupted a turn. None of them is the person's message, on the
/// conversation view's read or on an older page, while the tool call an
/// interrupt ended still shows how it ended.
#[test]
fn records_claude_code_writes_on_the_person_side_are_not_their_messages() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let records = [
        serde_json::json!({"type":"user","origin":{"kind":"human"},"promptSource":"typed",
            "message":{"content":"typed prompt"}}),
        serde_json::json!({"type":"user","isMeta":true,
            "message":{"content":"Scheduled check (every 30 minutes): read the inbox"}}),
        serde_json::json!({"type":"user","isMeta":true,
            "message":{"content":[{"type":"text","text":"Base directory for this skill: /skills/x"}]}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"reading the file"},
            {"type":"tool_use","id":"call-1","name":"Read","input":{"file_path":"a"}}
        ]}}),
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"call-1","is_error":true,
                "content":"The user doesn't want to proceed with this tool use."},
            {"type":"text","text":"[Request interrupted by user for tool use]"}
        ]}}),
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"text","text":"[Request interrupted by user]"}
        ]}}),
        serde_json::json!({"type":"user","promptSource":"system",
            "origin":{"kind":"task-notification","producer":"session-task"},
            "message":{"content":"<task-notification>\n<task-id>a1</task-id>\n<status>completed</status>\n</task-notification>"}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"the review finished"}
        ],"stop_reason":"end_turn"}}),
        serde_json::json!({"type":"user","origin":{"kind":"human"},
            "message":{"content":"why did it say [Request interrupted by user]?"}}),
    ];
    for record in &records {
        writeln!(file, "{record}").unwrap();
    }
    let expected = [
        (ConversationTurnRole::User, "typed prompt"),
        (ConversationTurnRole::Agent, "reading the file"),
        (ConversationTurnRole::Agent, "the review finished"),
        (
            ConversationTurnRole::User,
            "why did it say [Request interrupted by user]?",
        ),
    ];
    let shown = |entries: &[ProviderTranscriptEntry]| {
        entries
            .iter()
            .map(|entry| (entry.role, entry.text.clone()))
            .collect::<Vec<_>>()
    };
    let expected = expected
        .map(|(role, text)| (role, text.to_string()))
        .to_vec();

    let read = transcript_from_file(file.path(), "claude", "test", claude_turn).unwrap();
    assert_eq!(shown(&read.entries), expected);

    let older = page(file.path(), None, Limits::PAGE);
    assert_eq!(shown(&older.transcript.entries), expected);
    assert_eq!(
        states(&older),
        [("call-1".to_string(), ProviderToolState::Failed)]
    );
}

/// A message the person typed while Claude Code worked is steered into the
/// running turn and recorded as a `queued_command` attachment. It reads as
/// their message where the turn took it up; queued task notifications and a
/// subagent's message do not, and the reply after it is the final response.
#[test]
fn a_message_typed_during_a_claude_turn_reads_where_the_turn_took_it_up() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let queued = |origin: serde_json::Value, mode: &str, prompt: serde_json::Value| {
        serde_json::json!({"type":"attachment","attachment":{
            "type":"queued_command","commandMode":mode,"origin":origin,"prompt":prompt}})
    };
    let records = [
        serde_json::json!({"type":"user","origin":{"kind":"human"},
            "message":{"content":"run the tests"}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"running them"},
            {"type":"tool_use","id":"call-1","name":"Bash","input":{"command":"make test"}}
        ]}}),
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"call-1","content":"ok"}
        ]}}),
        queued(
            serde_json::json!({"kind":"human"}),
            "prompt",
            serde_json::json!("also check the logs"),
        ),
        queued(
            serde_json::json!({"kind":"task-notification","producer":"session-task"}),
            "task-notification",
            serde_json::json!("<task-notification>\n<task-id>a1</task-id>\n</task-notification>"),
        ),
        queued(
            serde_json::json!({"kind":"peer","name":"general-purpose"}),
            "prompt",
            serde_json::json!("the review is ready"),
        ),
        queued(
            serde_json::json!({"kind":"human"}),
            "prompt",
            serde_json::json!([{"type":"text","text":"[Image #1] and this one"},
                {"type":"image","source":{"type":"base64","data":""}}]),
        ),
        serde_json::json!({"type":"attachment","attachment":{"type":"hook_success",
            "hookName":"PostToolUse:Bash","content":""}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"the logs are clean"}
        ],"stop_reason":"end_turn"}}),
    ];
    for record in &records {
        writeln!(file, "{record}").unwrap();
    }

    let read = transcript_from_file(file.path(), "claude", "test", claude_turn).unwrap();
    assert_eq!(
        read.entries
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (ConversationTurnRole::User, "run the tests"),
            (ConversationTurnRole::Agent, "running them"),
            (ConversationTurnRole::User, "also check the logs"),
            (ConversationTurnRole::User, "[Image #1] and this one"),
            (ConversationTurnRole::Agent, "the logs are clean"),
        ]
    );
    assert_eq!(read.final_response.as_deref(), Some("the logs are clean"));
}

#[test]
fn input_the_person_ran_in_claude_code_reads_as_the_command_line() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let records = [
        // Both tag orders Claude Code writes, with and without arguments.
        serde_json::json!({"type":"user","message":{"content":
            "<command-message>loop</command-message>\n<command-name>/loop</command-name>\n<command-args>check the open lanes\nthen report</command-args>"}}),
        serde_json::json!({"type":"user","isMeta":true,"message":{"content":
            "<local-command-caveat>The command below was run directly in Claude Code, not sent to you as a request.</local-command-caveat>"}}),
        serde_json::json!({"type":"user","message":{"content":
            "<command-name>/effort</command-name>\n            <command-message>effort</command-message>\n            <command-args>max</command-args>"}}),
        serde_json::json!({"type":"user","message":{"content":
            "<local-command-stdout>Set effort level to max</local-command-stdout>"}}),
        serde_json::json!({"type":"user","message":{"content":
            "<command-name>/clear</command-name>\n            <command-message>clear</command-message>\n            <command-args></command-args>"}}),
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"text","text":"<local-command-stderr>Unknown model</local-command-stderr>"}
        ]}}),
        serde_json::json!({"type":"user","message":{"content":"<bash-input>git status --short</bash-input>"}}),
        serde_json::json!({"type":"user","message":{"content":
            "<bash-stdout> M src/lib.rs</bash-stdout><bash-stderr></bash-stderr>"}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"lib.rs has changes"}
        ],"stop_reason":"end_turn"}}),
        // The person's own text that only mentions a tag stays as written.
        serde_json::json!({"type":"user","origin":{"kind":"human"},"message":{"content":
            "why is <command-name>/loop</command-name> in the history?"}}),
        serde_json::json!({"type":"user","origin":{"kind":"human"},"message":{"content":
            "<bash-stdout>pasted output</bash-stdout> what does this mean?"}}),
    ];
    for record in &records {
        writeln!(file, "{record}").unwrap();
    }
    let expected = [
        (
            ConversationTurnRole::User,
            "/loop check the open lanes\nthen report",
        ),
        (ConversationTurnRole::User, "/effort max"),
        (ConversationTurnRole::User, "/clear"),
        (ConversationTurnRole::User, "! git status --short"),
        (ConversationTurnRole::Agent, "lib.rs has changes"),
        (
            ConversationTurnRole::User,
            "why is <command-name>/loop</command-name> in the history?",
        ),
        (
            ConversationTurnRole::User,
            "<bash-stdout>pasted output</bash-stdout> what does this mean?",
        ),
    ]
    .map(|(role, text)| (role, text.to_string()))
    .to_vec();
    let shown = |entries: &[ProviderTranscriptEntry]| {
        entries
            .iter()
            .map(|entry| (entry.role, entry.text.clone()))
            .collect::<Vec<_>>()
    };

    let read = transcript_from_file(file.path(), "claude", "test", claude_turn).unwrap();
    assert_eq!(shown(&read.entries), expected);
    let older = page(file.path(), None, Limits::PAGE);
    assert_eq!(shown(&older.transcript.entries), expected);
}

/// A Claude conversation under a projects root: a person's message with its
/// `uuid` or a reply under its provider `message.id`, and where each starts.
fn claude_conversation_fixture(
    projects: &Path,
    records: &[(&str, &str, &str)],
) -> (PathBuf, Vec<u64>) {
    let project = projects.join("-project");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("conversation.jsonl");
    let mut source = String::new();
    let mut starts = Vec::new();
    for (index, (role, id, text)) in records.iter().enumerate() {
        starts.push(source.len() as u64);
        let record = if *role == "user" {
            serde_json::json!({"type":"user","uuid":id,"message":{"role":"user","content":text}})
        } else {
            serde_json::json!({"type":"assistant","uuid":format!("record-{index}"),
                "message":{"id":id,"role":"assistant","content":[{"type":"text","text":text}]}})
        };
        source.push_str(&format!("{record}\n"));
    }
    fs::write(&path, source).unwrap();
    (path, starts)
}

/// Pages read into a gap, between where the history above it ends and where
/// the history below it resumes, stop at the gap's floor: together they hold
/// exactly the records in between, each once, and the last names no older
/// cursor, so paging ends there.
#[test]
fn pages_into_a_gap_stop_at_its_floor_and_join_both_sides() {
    let root = tempfile::tempdir().unwrap();
    let mut records = Vec::new();
    let texts_of = |prefix: &str, count: usize| {
        (0..count)
            .map(|index| format!("{prefix} {index}"))
            .collect::<Vec<_>>()
    };
    let (above, gap, below) = (
        texts_of("above", 4),
        texts_of("gap", 23),
        texts_of("below", 3),
    );
    let ids = (0..above.len() + gap.len() + below.len())
        .map(|index| format!("id-{index}"))
        .collect::<Vec<_>>();
    for (index, text) in above.iter().chain(&gap).chain(&below).enumerate() {
        let role = if index % 2 == 0 { "user" } else { "assistant" };
        records.push((role, ids[index].as_str(), text.as_str()));
    }
    let (path, starts) = claude_conversation_fixture(root.path(), &records);
    let floor = starts[above.len()];
    let resume = starts[above.len() + gap.len()];
    let limits = Limits {
        source: 1024 * 1024,
        output: 1024,
        entries: 5,
        ..Limits::PAGE
    };
    let mut before = resume;
    let mut pages = Vec::new();
    loop {
        let window = read_window(
            &path,
            "claude",
            "test",
            claude_turn,
            Some(claude_tool_events),
            limits,
            Some(before),
            floor,
        )
        .unwrap();
        let older = window.older_cursor;
        pages.push(window);
        match older {
            Some(cursor) => {
                assert!(floor < cursor && cursor < before, "every page moves back");
                before = cursor;
            }
            None => break,
        }
    }
    assert_eq!(pages.len(), 5);
    assert!(pages.last().unwrap().transcript.history_complete);
    assert_eq!(pages.iter().rev().flat_map(texts).collect::<Vec<_>>(), gap);

    // A backend page holds the whole gap at once and stops at the floor too.
    let codex = root.path().join("no-codex-sessions");
    let whole = read_roots_activity_page(
        &roots(root.path(), &codex),
        "claude",
        "conversation",
        resume,
        floor,
    )
    .unwrap();
    assert_eq!(whole.older_cursor, None);
    assert_eq!(
        whole
            .transcript
            .entries
            .iter()
            .map(|entry| entry.text.clone())
            .collect::<Vec<_>>(),
        gap
    );
}

#[test]
fn an_oversized_first_record_in_a_gap_leaves_no_cursor_at_the_floor() {
    let root = tempfile::tempdir().unwrap();
    let large = "x".repeat(MAX_BACKEND_PAGE_OUTPUT_BYTES + 1);
    let (_, starts) = claude_conversation_fixture(
        root.path(),
        &[
            ("assistant", "above", "Earlier answer"),
            ("user", "large", &large),
            ("assistant", "reply", "Still readable"),
            ("user", "below", "Next prompt"),
        ],
    );
    let page = read_roots_activity_page(
        &roots(root.path(), &root.path().join("no-codex-sessions")),
        "claude",
        "conversation",
        starts[3],
        starts[1],
    )
    .unwrap();
    assert_eq!(page.transcript.entries.len(), 1);
    assert_eq!(page.transcript.entries[0].text, "Still readable");
    assert!(!page.transcript.history_complete);
    assert_eq!(page.older_cursor, None);
}

/// A floor is where a record starts. One inside a record, or past the page's
/// end, names a transcript that is not the one it was measured in.
#[test]
fn a_floor_off_a_record_start_or_past_the_page_fails() {
    let root = tempfile::tempdir().unwrap();
    let (_, starts) = claude_conversation_fixture(
        root.path(),
        &[
            ("user", "u-0", "first"),
            ("assistant", "msg_0", "second"),
            ("user", "u-1", "third"),
        ],
    );
    let codex = root.path().join("no-codex-sessions");
    let read = |before, after| {
        read_roots_activity_page(
            &roots(root.path(), &codex),
            "claude",
            "conversation",
            before,
            after,
        )
    };
    assert!(read(starts[2], starts[1] + 1).is_err());
    assert!(read(starts[1], starts[2]).is_err());
    let at_floor = read(starts[2], starts[1]).unwrap();
    assert_eq!(at_floor.transcript.entries.len(), 1);
    assert_eq!(at_floor.transcript.entries[0].text, "second");
    assert_eq!(at_floor.older_cursor, None);
    let empty = read(starts[1], starts[1]).unwrap();
    assert!(empty.transcript.entries.is_empty());
    assert_eq!(empty.older_cursor, None);
}

/// A message ends after the last record that carries it: a person's message
/// under its `uuid`, a reply under its `message.id` in each of its records.
/// Only records before the given cursor count.
#[test]
fn a_claude_message_ends_after_the_last_record_that_carries_it() {
    let root = tempfile::tempdir().unwrap();
    // A reply longer than one backward read puts its records across steps.
    let long = "x".repeat(BACKWARD_READ_BYTES as usize * 3 / 2);
    let (path, starts) = claude_conversation_fixture(
        root.path(),
        &[
            ("user", "u-0", "prompt"),
            ("assistant", "msg_01reply", "thinking it over"),
            ("assistant", "msg_01reply", &long),
            ("user", "u-1", "next prompt"),
            ("assistant", "msg_02reply", "answer"),
        ],
    );
    let length = fs::metadata(&path).unwrap().len();
    let end = |message: &str, before| {
        claude_message_end_cursor(root.path(), "conversation", message, before)
    };
    assert_eq!(end("msg_01reply", length), Ok(Some(starts[3])));
    assert_eq!(end("u-0", length), Ok(Some(starts[1])));
    assert_eq!(end("msg_02reply", length), Ok(Some(length)));
    assert_eq!(end("u-1", starts[3]), Ok(None));
    assert_eq!(end("msg_01reply", starts[2]), Ok(Some(starts[2])));
    assert_eq!(end("msg_unknown", length), Ok(None));
    assert!(end("msg_01reply", length + 1).is_err());
    assert!(end("", length).is_err());
    assert!(end("u\"-0", length).is_err());
    assert!(claude_message_end_cursor(root.path(), "missing", "u-0", 0).is_err());
}

#[test]
fn claude_assistant_message_texts_reads_all_text_blocks_of_a_reply_in_order() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("conversation.jsonl");
    let lines = [
        serde_json::json!({
            "type": "user",
            "uuid": "u-0",
            "message": { "role": "user", "content": "count" },
        }),
        serde_json::json!({
            "type": "assistant",
            "uuid": "r-1",
            "message": {
                "id": "msg_01full",
                "role": "assistant",
                "content": [{ "type": "text", "text": "w1 w2 w3 w4 w5" }],
            },
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": true,
            "uuid": "r-side",
            "message": {
                "id": "msg_01full",
                "role": "assistant",
                "content": [{ "type": "text", "text": "sidechain ignored" }],
            },
        }),
        serde_json::json!({
            "type": "assistant",
            "uuid": "r-2",
            "message": {
                "id": "msg_01full",
                "role": "assistant",
                "content": [{ "type": "text", "text": "second block" }],
            },
        }),
    ];
    let body = lines
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(&path, body).unwrap();

    assert_eq!(
        claude_assistant_message_texts(root.path(), "conversation", "msg_01full"),
        Ok(vec!["w1 w2 w3 w4 w5".to_owned(), "second block".to_owned()])
    );
    assert_eq!(
        claude_assistant_message_texts(root.path(), "conversation", "msg_missing"),
        Ok(Vec::new())
    );
    assert!(claude_assistant_message_texts(root.path(), "conversation", "").is_err());
}

fn offset(read: &ProviderConversationActivity) -> Option<u64> {
    read.newer_cursor.as_ref().map(|cursor| cursor.offset)
}

fn cursor_at(path: &Path, offset: u64) -> ActivityPage {
    ActivityPage::After(NewerCursor {
        offset,
        file: file_identity(path).unwrap(),
    })
}

/// A read to the end names where the next read of what the provider appends
/// starts, in which file, and what it holds; a record the provider is still
/// writing is left for that read.
#[test]
fn a_newest_read_names_where_newer_records_begin() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "{}{}", record("one"), record("two")).unwrap();
    let whole = std::fs::metadata(file.path()).unwrap().len();
    let read = activity_from_file(file.path(), "claude", "test").unwrap();
    assert_eq!(offset(&read), Some(whole));
    let encoded = serde_json::to_value(&read).unwrap();
    assert_eq!(encoded["newerCursor"]["offset"], serde_json::json!(whole));
    assert_eq!(
        encoded["newerCursor"]["file"],
        serde_json::json!(file_identity(file.path()).unwrap())
    );
    // A view hands the cursor back as it got it.
    let returned: NewerCursor = serde_json::from_value(encoded["newerCursor"].clone()).unwrap();
    assert_eq!(Some(returned), read.newer_cursor.clone());
    assert_eq!(
        read.size,
        Some(ActivitySize {
            text_bytes: "onetwo".len(),
            tool_bytes: 0
        })
    );

    let partial = record("three");
    write!(file, "{}", &partial[..partial.len() / 2]).unwrap();
    let read = activity_from_file(file.path(), "claude", "test").unwrap();
    assert_eq!(read.transcript.entries.len(), 2);
    assert_eq!(offset(&read), Some(whole), "the partial record is next");

    let first = record("one").len() as u64;
    let older = activity_page_from_file(file.path(), "claude", "test", ActivityPage::Before(first))
        .unwrap();
    assert_eq!(
        (older.newer_cursor, older.size),
        (None, None),
        "an older page ends inside the file"
    );

    // A last record whole without its line break is read, and only a whole
    // read can tell where it ends.
    write!(file, "{}", &partial[partial.len() / 2..partial.len() - 1]).unwrap();
    let read = activity_from_file(file.path(), "claude", "test").unwrap();
    assert_eq!(read.transcript.entries.len(), 3);
    assert_eq!(read.newer_cursor, None);
}

fn check_split_record(provider: &str, line: &str) {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_owned();
    let read = |page| activity_page_from_file(&path, provider, "test", page).unwrap();
    let start = read(ActivityPage::Newest).newer_cursor.unwrap();
    let split = line.find('한').unwrap() + 1;
    let bytes = line.as_bytes();
    // A whole record and the beginning of another in the same append.
    writeln!(file, "{line}").unwrap();
    file.write_all(&bytes[..split]).unwrap();
    let first = read(ActivityPage::After(start));
    assert_eq!(first.transcript.entries.len(), 1);
    assert_eq!(first.transcript.entries[0].text, "한");
    assert_eq!(first.size.unwrap().text_bytes, "한".len());
    let cursor = first.newer_cursor.unwrap();
    assert_eq!(cursor.offset, (line.len() + 1) as u64);

    file.write_all(&bytes[split..]).unwrap();
    let pending = read(ActivityPage::After(cursor.clone()));
    assert_eq!(pending.newer_cursor.as_ref(), Some(&cursor), "{pending:?}");
    assert!(pending.transcript.entries.is_empty());
    assert_eq!(pending.transcript.final_response, None);
    assert_eq!(pending.size, Some(ActivitySize::default()));
    // A whole read still shows the last message if the writer died here.
    assert_eq!(read(ActivityPage::Newest).transcript.entries.len(), 2);

    writeln!(file).unwrap();
    let next = read(ActivityPage::After(cursor));
    assert_eq!(next.transcript.entries.len(), 1);
    assert_eq!(next.transcript.entries[0].text, "한");
    assert_eq!(offset(&next), Some(2 * (line.len() + 1) as u64));
    let again = read(ActivityPage::After(next.newer_cursor.unwrap()));
    assert!(again.transcript.entries.is_empty());
}

#[test]
fn claude_split_record_waits_for_its_line_break() {
    check_split_record(
        "claude",
        r#"{"type":"assistant","message":{"content":"한","stop_reason":"end_turn"}}"#,
    );
}

#[test]
fn codex_split_record_waits_for_its_line_break() {
    check_split_record(
        "codex",
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"한"}]}}"#,
    );
}

#[test]
fn antigravity_split_record_waits_for_its_line_break() {
    check_split_record(
        "antigravity",
        r#"{"type":"PLANNER_RESPONSE","content":"한","status":"DONE"}"#,
    );
}

/// A read's size counts its text in UTF-8 bytes, the unit of its bound.
#[test]
fn a_read_counts_its_text_in_utf8_bytes() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "{}", record("한국어")).unwrap();
    let read = activity_from_file(file.path(), "claude", "test").unwrap();
    assert_eq!(read.size.unwrap().text_bytes, "한국어".len());
    assert_eq!("한국어".len(), 9);
}

/// An appended record no page can show isn't left out without a word: the
/// reader learns that it has to read the conversation whole.
#[test]
fn a_read_after_the_newer_cursor_says_that_it_left_out_an_oversized_record() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "{}", record("prompt")).unwrap();
    let earlier = activity_from_file(file.path(), "claude", "test").unwrap();
    let after = earlier.newer_cursor.unwrap();
    let large = "x".repeat(MAX_TRANSCRIPT_OUTPUT_BYTES + 1);
    write!(file, "{}", record(&large)).unwrap();

    let newer = activity_page_from_file(
        file.path(),
        "claude",
        "test",
        ActivityPage::After(after.clone()),
    )
    .unwrap();
    assert!(newer.transcript.entries.is_empty() && !newer.transcript.history_complete);
    assert_eq!(newer.older_cursor, Some(after.offset));
}

/// The records after an earlier read's newer cursor, and how the calls that
/// read holds ended; nothing the earlier read holds is read again.
#[test]
fn a_read_after_the_newer_cursor_holds_only_what_was_appended() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "{}{}",
        record("prompt"),
        assistant_with_call("reading", "call-earlier")
    )
    .unwrap();
    let earlier = activity_from_file(file.path(), "claude", "test").unwrap();
    assert_eq!(earlier.tools[0].state, ProviderToolState::Running);
    let after = earlier.newer_cursor.clone().unwrap();

    let nothing = activity_page_from_file(
        file.path(),
        "claude",
        "test",
        ActivityPage::After(after.clone()),
    )
    .unwrap();
    assert!(nothing.transcript.entries.is_empty() && nothing.tools.is_empty());
    assert_eq!(nothing.newer_cursor.as_ref(), Some(&after));
    assert_eq!(nothing.older_cursor, None);

    write!(
        file,
        "{}{}",
        tool_result("call-earlier", true),
        assistant_with_call("writing", "call-newer")
    )
    .unwrap();
    let newer =
        activity_page_from_file(file.path(), "claude", "test", ActivityPage::After(after)).unwrap();
    assert_eq!(
        newer
            .transcript
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["writing"]
    );
    assert_eq!(newer.tools.len(), 1);
    assert_eq!(newer.tools[0].call_id, "call-newer");
    assert_eq!(newer.tools[0].after_entries, 1);
    assert_eq!(
        newer.results,
        [ProviderToolResult {
            call_id: "call-earlier".into(),
            state: ProviderToolState::Failed,
        }]
    );
    assert_eq!(newer.older_cursor, None);
    assert_eq!(
        offset(&newer),
        Some(std::fs::metadata(file.path()).unwrap().len())
    );
    let encoded = serde_json::to_value(&newer).unwrap();
    assert_eq!(
        encoded["results"],
        serde_json::json!([{"callId": "call-earlier", "state": "failed"}])
    );
    assert!(
        serde_json::to_value(&earlier)
            .unwrap()
            .get("results")
            .is_none(),
        "a read from the start names no earlier calls"
    );
}

/// A transcript with no record starting at the cursor is not the one the
/// cursor was read in: it was cut or rewritten.
#[test]
fn a_read_after_a_cursor_the_transcript_no_longer_has_fails() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_path_buf();
    write!(file, "{}{}", record("one"), record("two")).unwrap();
    let length = std::fs::metadata(&path).unwrap().len();
    let read = |page| activity_page_from_file(&path, "claude", "test", page);
    assert!(read(cursor_at(&path, length + 1)).is_err());
    assert!(read(cursor_at(&path, 3)).is_err());

    file.as_file().set_len(0).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    write!(file, "{}", record("replaced")).unwrap();
    assert!(read(cursor_at(&path, length)).is_err());
}

/// Another file renamed over the transcript is never joined, even where its
/// records line up with the cursor.
#[test]
fn a_read_after_the_cursor_of_another_file_fails() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("conversation.jsonl");
    std::fs::write(&path, record("one")).unwrap();
    let earlier = activity_from_file(&path, "claude", "test").unwrap();
    let cursor = earlier.newer_cursor.unwrap();

    let replacement = directory.path().join("replacement.jsonl");
    std::fs::write(&replacement, format!("{}{}", record("one"), record("two"))).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert!(activity_page_from_file(&path, "claude", "test", ActivityPage::After(cursor)).is_err());
    let whole = activity_from_file(&path, "claude", "test").unwrap();
    assert_eq!(whole.transcript.entries.len(), 2);
}

/// A tree's newer records may extend any of its branches, so only a whole
/// read follows it.
#[test]
fn a_tree_transcript_names_no_newer_cursor() {
    assert!(reads_appended("claude") && reads_appended("codex") && reads_appended("antigravity"));
    assert!(!reads_appended("pi") && !reads_appended("unknown"));
    let cursor = ActivityPage::After(NewerCursor {
        offset: 1,
        file: "any".into(),
    });
    assert!(activity_page_from_file(Path::new("/nonexistent"), "pi", "test", cursor).is_err());
}

#[test]
fn every_context_injection_prefix_is_context_for_each_provider_and_the_caveat_only_for_claude() {
    let codex = context_injection_prefixes("codex").collect::<Vec<_>>();
    let claude = context_injection_prefixes("claude").collect::<Vec<_>>();
    assert_eq!(claude.len(), codex.len() + 1);
    assert_eq!(claude.last(), Some(&"Caveat:"));
    for prefix in &codex {
        let text = format!("\n  {prefix} written by the provider");
        assert!(provider_context_injection(&text), "{prefix}");
        assert!(claude_context_injection(&text), "{prefix}");
    }
    let caveat = "Caveat: The messages below were generated by the user";
    assert!(claude_context_injection(caveat));
    assert!(!provider_context_injection(caveat));
    for message in ["Fix the menu", "Run `<system-reminder>` again", ""] {
        assert!(!claude_context_injection(message), "{message}");
    }
}

#[test]
fn a_codex_user_record_reads_its_text_whether_or_not_codex_wrote_it() {
    let event = |message: Value| serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":message}});
    let item = |role: &str, content: Value| serde_json::json!({"type":"response_item","payload":{"type":"message","role":role,"content":content}});
    let parts = serde_json::json!([
        {"type": "input_text", "text": "Fix "},
        {"type": "output_text", "text": "the "},
        {"type": "text", "text": "menu"},
        {"type": "input_image", "image_url": "data:"},
    ]);
    assert_eq!(
        codex_user_text(&event("Fix the menu".into())).as_deref(),
        Some("Fix the menu")
    );
    assert_eq!(codex_user_text(&event("".into())).as_deref(), Some(""));
    assert_eq!(codex_user_text(&event(Value::Null)), None);
    assert_eq!(
        codex_user_text(&item("user", parts.clone())).as_deref(),
        Some("Fix the menu")
    );
    assert_eq!(codex_user_text(&item("user", "  ".into())), None);
    assert_eq!(codex_user_text(&item("developer", parts.clone())), None);
    assert_eq!(codex_user_text(&item("assistant", parts.clone())), None);
    let reminder = event("<system-reminder>context</system-reminder>".into());
    assert!(codex_user_text(&reminder).is_some());
    assert_eq!(codex_turn(&reminder), None);
    assert_eq!(
        codex_turn(&item("assistant", parts)),
        Some((ConversationTurnRole::Agent, "Fix the menu".to_string()))
    );
}

/// A prompt Dure writes to a native Claude Code agent arrives as a paste,
/// which Claude Code records inside its own envelope; the person's message
/// reads as it was sent, so a composer's file references still end it.
#[test]
fn a_pasted_claude_prompt_reads_as_it_was_sent() {
    let sent =
        "This is what CI shows.\n\nRead the attached image 1 before starting: /tmp/0-shot.png";
    let pasted =
        format!("\n\n<pasted_content id=\"49de\">\n{sent}\n</pasted_content id=\"49de\">\n");
    assert_eq!(
        claude_turn(&serde_json::json!({"type":"user","origin":{"kind":"human"},
            "message":{"content":pasted}})),
        Some((ConversationTurnRole::User, sent.to_string()))
    );
    assert_eq!(
        claude_turn(&serde_json::json!({"type":"attachment","attachment":{
            "type":"queued_command","commandMode":"prompt","origin":{"kind":"human"},
            "prompt":pasted}})),
        Some((ConversationTurnRole::User, sent.to_string()))
    );
}

/// Dure's inbox wake is recorded as the user's message, at an idle prompt,
/// during a turn or as a paste; the reader says which entries are wakes, and
/// the person's own message names no origin.
#[test]
fn an_inbox_wake_names_its_origin_and_a_persons_message_none() {
    let wake = InboxWake::for_message("02cd4ff143f1");
    let digest = InboxWake::digest(
        "0123456789ab",
        7,
        "2026-12-12 10:02 UTC",
        "unknown sender 7",
        inbox_wake::DigestReads::OldestFirst,
    );
    let pasted =
        format!("\n\n<pasted_content id=\"49de\">\n{digest}\n</pasted_content id=\"49de\">\n");
    let mut file = tempfile::NamedTempFile::new().unwrap();
    for record in [
        serde_json::json!({"type":"user","message":{"content":wake}}),
        serde_json::json!({"type":"attachment","attachment":{"type":"queued_command",
            "commandMode":"prompt","origin":{"kind":"human"},"prompt":wake}}),
        serde_json::json!({"type":"user","message":{"content":pasted}}),
        serde_json::json!({"type":"user","message":{"content":format!("What is this?\n{wake}")}}),
        serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":wake}]}}),
    ] {
        writeln!(file, "{record}").unwrap();
    }
    let woken = |reference: &str, messages| {
        Some(TranscriptEntryOrigin::InboxWake {
            reference: reference.into(),
            messages,
        })
    };
    let read = activity_from_file(file.path(), "claude", "test").unwrap();
    assert_eq!(
        read.transcript
            .entries
            .iter()
            .map(|entry| entry.origin.clone())
            .collect::<Vec<_>>(),
        [
            woken("02cd4ff143f1", 1),
            woken("02cd4ff143f1", 1),
            woken("0123456789ab", 7),
            None,
            None
        ]
    );
    let encoded = serde_json::to_value(&read.transcript.entries).unwrap();
    assert_eq!(
        encoded[0],
        serde_json::json!({"role":"user","text":wake,
            "origin":{"kind":"inbox_wake","reference":"02cd4ff143f1","messages":1}}),
        "older clients still read the user's message"
    );
    assert!(encoded[3].get("origin").is_none());

    let codex =
        serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":wake}});
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(file, "{codex}").unwrap();
    let read = activity_from_file(file.path(), "codex", "test").unwrap();
    assert_eq!(read.transcript.entries[0].origin, woken("02cd4ff143f1", 1));
}

/// What the agent was last asked, from the records Claude Code 2.1.346
/// writes: it puts its caveat before `/compact`, and none before `/plan` with
/// a task, which starts a turn.
#[test]
fn a_command_reads_as_typed_and_the_caveat_says_it_asks_for_nothing() {
    let command = |name: &str, args: &str| {
        format!(
            "<command-name>{name}</command-name>\n            <command-message>{}</command-message>\n            <command-args>{args}</command-args>",
            &name[1..]
        )
    };
    let asked =
        |text: &str| ProviderTranscriptEntry::asked(text.to_owned()).map(|entry| entry.text);
    assert_eq!(
        asked(&command("/plan", "Add touch support")).as_deref(),
        Some("/plan Add touch support")
    );
    for (whole, read) in [
        (command("/plan", &"step ".repeat(2_000)), "/plan step step"),
        (
            format!("<bash-input>cat {}</bash-input>", "a.txt ".repeat(1_000)),
            "! cat a.txt a.txt",
        ),
    ] {
        let cut: String = whole.chars().take(4_096).collect();
        assert!(asked(&cut).unwrap().starts_with(read), "{read}");
        assert!(claude_ran_command(&cut), "{read}");
    }
    assert_eq!(asked("[Request interrupted by user]"), None);
    let printed = "<bash-stdout>1\n2</bash-stdout><bash-stderr></bash-stderr>";
    assert_eq!(asked(printed), None);
    assert!(!claude_ran_command(printed));
    // The person's own text keeps the tags it mentions.
    for text in [
        "<local-command-caveat> shows up in the history menu, hide it",
        "<bash-stdout> leaks into the list. Fix it",
        "why is <command-name>/loop</command-name> here?",
    ] {
        assert_eq!(asked(text).as_deref(), Some(text));
        assert!(!claude_ran_command(text));
    }

    let caveat = serde_json::json!({"type": "user", "isMeta": true, "message": {"content":
        "<local-command-caveat>The command below was run directly in Claude Code, not sent to you as a request.</local-command-caveat>"}});
    assert!(claude_command_caveat(&caveat));
    for (mark, content) in [
        (true, "Base directory for this skill: /skills/ship"),
        (false, "Caveat: the menu also closes on a resize"),
    ] {
        let record =
            serde_json::json!({"type": "user", "isMeta": mark, "message": {"content": content}});
        assert!(!claude_command_caveat(&record), "{content}");
    }
}

#[test]
fn read_claude_message_turn_settings_scopes_to_given_ids() {
    let root = tempfile::tempdir().unwrap();
    let session = "claude-turn-settings-msg-scope";
    let project = root.path().join("projects/demo");
    fs::create_dir_all(&project).unwrap();
    let transcript = project.join(format!("{session}.jsonl"));
    let lines = [
        serde_json::json!({
            "type": "assistant",
            "isSidechain": false,
            "requestedModel": "claude-opus-5-5[1m]",
            "effort": "high",
            "message": { "id": "pm-prev", "model": "claude-opus-5-5" },
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": true,
            "requestedModel": "claude-haiku-5-5",
            "effort": "low",
            "message": { "id": "pm-side", "model": "claude-haiku-5-5" },
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": false,
            "requestedModel": "claude-sonnet-5-6",
            "effort": "xhigh",
            "message": { "id": "pm-step-1", "model": "claude-sonnet-5-6" },
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": false,
            "message": { "id": "pm-synth", "model": "<synthetic>" },
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": false,
            "requestedModel": "claude-fable-5-2[1m]",
            "effort": "medium",
            "message": { "id": "pm-step-2", "model": "claude-fable-5-2" },
        }),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(&transcript, body).unwrap();

    // Picks newest matching real main-thread assistant message id.
    assert_eq!(
        read_claude_message_turn_settings(
            root.path(),
            session,
            &["pm-step-1".into(), "pm-step-2".into()],
        ),
        Some(ProviderSessionSettings {
            model: Some("claude-fable-5-2[1m]".into()),
            effort: Some("medium".into()),
        })
    );
    // Synthetic, sidechain, missing ids, and unsafe session ids never fall back to pm-prev.
    assert_eq!(
        read_claude_message_turn_settings(root.path(), session, &["pm-synth".into()]),
        None
    );
    assert_eq!(
        read_claude_message_turn_settings(root.path(), session, &["pm-side".into()]),
        None
    );
    assert_eq!(
        read_claude_message_turn_settings(root.path(), session, &["pm-missing".into()]),
        None
    );
    assert_eq!(
        read_claude_message_turn_settings(root.path(), "../escape", &["pm-step-2".into()]),
        None
    );
}
