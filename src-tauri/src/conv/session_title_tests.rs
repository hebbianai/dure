use super::*;
use std::io::Write;

fn user(cwd: &Path, text: &str) -> Value {
    serde_json::json!({
        "type": "user", "uuid": "first-user", "cwd": cwd,
        "message": { "content": text }
    })
}

#[test]
fn recent_codex_app_conversations_keep_their_identity_title_and_preview_after_history_fills() {
    let temporary = tempfile::tempdir().unwrap();
    let cwd = temporary.path().join("workspace");
    let provider_root = temporary.path().join("codex");
    let sessions = provider_root.join("sessions");
    fs::create_dir_all(&cwd).unwrap();
    let write = |relative: &str, id: &str, updated: u64, subagent: bool| {
        let path = sessions.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let records = [
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": id, "cwd": cwd, "originator": "codex-tui", "source": "vscode",
                    "thread_source": if subagent { "subagent" } else { "user" }
                }
            }),
            serde_json::json!({
                "type": "response_item", "payload": {
                    "type": "message", "role": "user",
                    "content": [{"type": "input_text", "text": "Continue from the Codex app"}]
                }
            }),
        ];
        fs::write(&path, records.map(|value| value.to_string()).join("\n")).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(updated))
            .unwrap();
    };
    for index in 0..300 {
        write(
            &format!("2026/07/01/old-{index:03}.jsonl"),
            &format!("old-{index}"),
            100,
            false,
        );
    }
    write("2026/09/15/app.jsonl", "app-conversation", 300, false);
    write(
        "2026/04/01/resumed.jsonl",
        "resumed-conversation",
        400,
        false,
    );
    write("2026/09/15/subagent.jsonl", "app-subagent", 500, true);
    fs::write(
        provider_root.join("session_index.jsonl"),
        serde_json::json!({"id": "app-conversation", "thread_name": "My Codex app work"})
            .to_string(),
    )
    .unwrap();

    let mut candidates = Vec::new();
    collect_codex(&sessions, &mut candidates);
    let records = finalize(candidates);
    assert_eq!(records[0].id, "resumed-conversation");
    let app = records
        .iter()
        .find(|record| record.id == "app-conversation")
        .unwrap();
    assert_eq!(app.title, "My Codex app work");
    assert_eq!(app.provider, "codex");
    // The reader canonicalizes the working directory; macOS temp dirs live
    // under /private/var while the fixture path says /var.
    assert_eq!(app.cwd, dunce::canonicalize(&cwd).unwrap().to_str().unwrap());
    assert!(app.working_directory_available);
    assert_eq!(
        serde_json::to_value(app).unwrap()["resumeCapability"],
        "exact"
    );
    assert_eq!(
        app.recent_turns.last().unwrap().text,
        "Continue from the Codex app"
    );
    assert!(!records.iter().any(|record| record.id == "app-subagent"));
}

#[test]
fn claude_saved_session_names_survive_later_prompts_and_rescans() {
    let temporary = tempfile::tempdir().unwrap();
    let cwd = temporary.path().join("workspace");
    let root = temporary.path().join("claude");
    let projects = root.join("projects");
    let project = projects.join(super::super::claude_project_key(&cwd.to_string_lossy()));
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&project).unwrap();
    let path = project.join("named-session.jsonl");
    let prefix = [
        user(&cwd, "Initial prompt"),
        serde_json::json!({"type": "custom-title", "customTitle": "Saved session name", "sessionId": "named-session"}),
    ].map(|value| value.to_string()).join("\n");
    // The name exists only in the prefix; newer conversation text is in the suffix.
    fs::write(
        &path,
        format!(
            "{prefix}\n{}\n{}\n",
            " ".repeat(MAX_SESSION_BYTES as usize + 1),
            user(&cwd, "Please continue")
        ),
    )
    .unwrap();
    let discover = || {
        let mut candidates = Vec::new();
        collect_claude(&projects, &mut candidates);
        assert_eq!(candidates.len(), 1);
        let candidate = candidates.pop().unwrap();
        assert_eq!(candidate.record.id, "named-session");
        assert_eq!(candidate.logical_identity, "first-user");
        candidate.record.title
    };
    assert_eq!(discover(), "Saved session name");
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{}", serde_json::json!({"type": "custom-title", "customTitle": "Renamed session", "sessionId": "named-session"})).unwrap();
    writeln!(file, "{}", user(&cwd, "Another follow-up")).unwrap();
    assert_eq!(discover(), "Renamed session");
    let picker = super::super::list_claude_from_root(&cwd.to_string_lossy(), &root);
    assert_eq!(picker[0].title, "Renamed session");
}

#[test]
fn claude_generated_session_name_is_used_until_the_user_names_it() {
    let temporary = tempfile::tempdir().unwrap();
    let cwd = temporary.path().join("workspace");
    let projects = temporary.path().join("projects");
    let project = projects.join("workspace");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&project).unwrap();
    let path = project.join("generated-session.jsonl");
    let lines = [
        user(&cwd, "Initial prompt"),
        serde_json::json!({"type": "ai-title", "aiTitle": "Generated session name", "sessionId": "generated-session"}),
        user(&cwd, "Please continue"),
    ].map(|value| value.to_string()).join("\n");
    fs::write(&path, format!("{lines}\n")).unwrap();
    let discover = || {
        let mut candidates = Vec::new();
        collect_claude(&projects, &mut candidates);
        candidates.pop().unwrap().record.title
    };
    assert_eq!(discover(), "Generated session name");
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{}", serde_json::json!({"type": "custom-title", "customTitle": "My session name", "sessionId": "generated-session"})).unwrap();
    writeln!(file, "{}", serde_json::json!({"type": "ai-title", "aiTitle": "Later generated title", "sessionId": "generated-session"})).unwrap();
    assert_eq!(discover(), "My session name");
}

/// `dure_provider_profile::transcript::inbox_wake` owns these words.
const WAKE: &str = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";

/// The titles of one conversation of `messages`, as Claude and Codex record it.
fn titles(messages: &[&str]) -> [Option<String>; 2] {
    let jsonl = |record: fn(&str) -> Value| {
        messages
            .iter()
            .map(|text| record(text).to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let claude = jsonl(|text| serde_json::json!({"type": "user", "message": {"content": text}}));
    let codex = jsonl(|text| {
        serde_json::json!({"type": "event_msg", "payload": {"type": "user_message", "message": text}})
    });
    [
        last_message_title_from_windows(Some(&claude), None, claude_message),
        last_message_title_from_windows(Some(&codex), None, codex_turn),
    ]
}

fn pasted(text: &str) -> String {
    format!("\n\n<pasted_content id=\"49de\">\n{text}\n</pasted_content id=\"49de\">\n")
}

#[test]
fn an_inbox_wake_leaves_the_message_before_it_as_the_title() {
    let asked = Some("Fix the flaky test".to_owned());
    assert_eq!(titles(&["Fix the flaky test", WAKE]), [asked.clone(), asked.clone()]);
    assert_eq!(titles(&["Fix the flaky test", &pasted(WAKE)])[0], asked);
    assert_eq!(titles(&[WAKE]), [None, None]);
}

#[test]
fn what_claude_writes_into_the_persons_records_is_no_title() {
    // A wake has the agent load a skill, and Claude Code records its text as
    // the person's; so it does where they stopped a turn.
    let records = [
        serde_json::json!({"type": "user", "message": {"content": "Fix the flaky test"}}),
        serde_json::json!({"type": "user", "isMeta": true,
            "message": {"content": [{"type": "text", "text": "Base directory for this skill: /skills/x"}]}}),
        serde_json::json!({"type": "user",
            "message": {"content": [{"type": "text", "text": "[Request interrupted by user]"}]}}),
    ]
    .map(|record| record.to_string())
    .join("\n");
    assert_eq!(
        last_message_title_from_windows(Some(&records), None, claude_message).as_deref(),
        Some("Fix the flaky test")
    );
}

#[test]
fn a_command_the_person_ran_is_no_title() {
    let asked = Some("Fix the flaky test".to_owned());
    for (after, record) in [
        ("/exit", serde_json::json!({"content": "<command-name>/exit</command-name>\n            <command-message>exit</command-message>\n            <command-args></command-args>"})),
        ("a shell command", serde_json::json!({"content": "<bash-input>git log</bash-input>"})),
        ("a background task", serde_json::json!({"content": "<task-notification>\n<task-id>1</task-id>\n</task-notification>"})),
    ] {
        let records = [
            serde_json::json!({"type": "user", "message": {"content": "Fix the flaky test"}}),
            serde_json::json!({"type": "user", "message": record}),
        ]
        .map(|record| record.to_string())
        .join("\n");
        assert_eq!(
            last_message_title_from_windows(Some(&records), None, claude_message),
            asked,
            "{after}"
        );
    }
    let compacted = [
        serde_json::json!({"type": "user", "message": {"content": "Fix the flaky test"}}),
        serde_json::json!({"type": "user", "isCompactSummary": true,
            "message": {"content": "This session is being continued from a previous conversation."}}),
    ]
    .map(|record| record.to_string())
    .join("\n");
    assert_eq!(
        last_message_title_from_windows(Some(&compacted), None, claude_message),
        asked
    );
}

#[test]
fn a_title_arrives_as_the_message_was_sent() {
    // The app takes off the header and the files below the words
    // (`withReadableTitles`), which needs both whole and the lines apart.
    let sent = format!(
        "[dure send · from {} · label {}] Check the changelog links.\n\nRead the attached image 1 before starting: /Users/me/.dure/chat-attachments/Screenshot.png",
        "a".repeat(64),
        "b".repeat(64)
    );
    assert_eq!(titles(&[&sent]), [Some(sent.clone()), Some(sent.clone())]);
    assert_eq!(titles(&[&pasted(&sent)])[0], Some(sent));
}

#[test]
fn the_newest_window_with_a_message_titles_a_long_conversation() {
    let says = |text: &str| serde_json::json!({"type": "user", "message": {"content": text}}).to_string();
    let first = says("Fix the flaky test");
    let title = |suffix: &str| {
        last_message_title_from_windows(Some(&first), Some(suffix), claude_message)
    };
    assert_eq!(title(&says("Now the docs")).as_deref(), Some("Now the docs"));
    assert_eq!(title(&says(WAKE)).as_deref(), Some("Fix the flaky test"));
}

#[test]
fn the_turns_below_a_title_are_those_someone_took_as_they_wrote_them() {
    let says = |text: &str| serde_json::json!({"type": "user", "message": {"content": text}});
    let answers = |text: &str| {
        serde_json::json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
    };
    let sent = "[dure send · from lead] Check the links.\n\nThen the images.";
    let records = [says(&pasted(sent)), answers("All fine.\n\n- links"), says(WAKE), says(&pasted(WAKE))]
        .map(|record| record.to_string())
        .join("\n");
    assert_eq!(
        serde_json::to_value(latest_recent_turns(&records, claude_turn)).unwrap(),
        serde_json::json!([
            {"role": "user", "text": sent},
            {"role": "agent", "text": "All fine.\n\n- links"}
        ])
    );
}
