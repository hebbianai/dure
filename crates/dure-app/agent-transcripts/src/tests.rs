use super::*;
use dure_provider_profile::transcript::ActivityPage;
use serde_json::Value;

/// The default roots and the Dure account root of a home made for one test.
fn locations(temporary: &tempfile::TempDir) -> TranscriptLocations {
    TranscriptLocations {
        roots: TranscriptRoots::resolve(temporary.path(), |_| None),
        home: Some(temporary.path().to_path_buf()),
    }
}

/// The same roots, without the home's account profiles.
fn default_roots_only(locations: &TranscriptLocations) -> TranscriptLocations {
    TranscriptLocations {
        home: None,
        ..locations.clone()
    }
}

fn write_claude_conversation(path: &Path, prompt: &str, answer: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let records = [
        serde_json::json!({ "type": "user", "message": { "role": "user", "content": prompt } }),
        serde_json::json!({ "type": "assistant", "message": { "role": "assistant", "stop_reason": "end_turn", "content": [{ "type": "text", "text": answer }] } }),
    ];
    fs::write(
        path,
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}

fn set_modified(path: &Path, seconds_ago: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds_ago))
        .unwrap();
}

/// A pane launched under another account writes its transcript in that
/// account's profile, not under the desktop's own `HOME` state root. A
/// legacy profile keeps a profile-local `projects` directory rather than
/// the shared overlay link, which is the case the default roots miss.
#[test]
fn a_conversation_written_under_an_account_profile_is_found() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    fs::create_dir_all(&locations.roots.claude_projects).unwrap();
    let profile = temporary.path().join(".dure/accounts/claude-work");
    let conversation_id = "conversation-in-profile";
    write_claude_conversation(
        &profile.join(format!("projects/-repo/{conversation_id}.jsonl")),
        "Fix the menu",
        "Done under the work account",
    );
    // Another provider's profile is not this provider's state root.
    write_claude_conversation(
        &temporary.path().join(format!(
            ".dure/accounts/codex-work/projects/-repo/{conversation_id}.jsonl"
        )),
        "Wrong provider",
        "Wrong provider",
    );

    assert!(
        default_roots_only(&locations)
            .transcript("claude", conversation_id)
            .is_err(),
        "the default state root alone misses the profile"
    );
    assert_eq!(
        locations.account_profiles("claude"),
        [profile.canonicalize().unwrap()]
    );
    let transcript = locations.transcript("claude", conversation_id).unwrap();
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("Done under the work account")
    );
    assert_eq!(transcript.entries.len(), 2);
}

/// The desktop's conversation view reads the activity form of the same
/// transcript; an Agent launched under a Dure account keeps it in that
/// account's profile, and the view showed an empty conversation.
#[test]
fn the_conversation_view_finds_a_transcript_under_an_account_profile() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    fs::create_dir_all(&locations.roots.claude_projects).unwrap();
    let profile = temporary.path().join(".dure/accounts/claude-work");
    let conversation_id = "conversation-view-in-profile";
    write_claude_conversation(
        &profile.join(format!("projects/-repo/{conversation_id}.jsonl")),
        "Earlier request",
        "Earlier answer",
    );

    assert!(
        default_roots_only(&locations)
            .activity("claude", conversation_id, ActivityPage::Newest)
            .is_err(),
        "the default state root alone misses the profile"
    );
    let activity = locations
        .activity("claude", conversation_id, ActivityPage::Newest)
        .unwrap();
    assert_eq!(activity.transcript.entries.len(), 2);
    assert_eq!(
        activity.transcript.final_response.as_deref(),
        Some("Earlier answer")
    );
    assert!(
        locations
            .activity("claude", "../escape", ActivityPage::Newest)
            .is_err()
    );
    // An older page reads the same profile copy up to the cursor a newer
    // read named; the whole small transcript names none.
    assert_eq!(activity.older_cursor, None);
    let source =
        fs::read_to_string(profile.join(format!("projects/-repo/{conversation_id}.jsonl")))
            .unwrap();
    let second_record = source.find('\n').unwrap() as u64 + 1;
    let older = locations
        .activity(
            "claude",
            conversation_id,
            ActivityPage::Before(second_record),
        )
        .unwrap();
    assert_eq!(older.transcript.entries.len(), 1);
    assert_eq!(older.transcript.entries[0].text, "Earlier request");
    assert_eq!(older.older_cursor, None);
    // A live view reads what was appended to the same copy since then.
    // The fixture's last record has no line break, so only a whole read
    // follows it until the provider writes one.
    assert_eq!(activity.newer_cursor, None);
    let path = profile.join(format!("projects/-repo/{conversation_id}.jsonl"));
    fs::write(&path, format!("{source}\n")).unwrap();
    let activity = locations
        .activity("claude", conversation_id, ActivityPage::Newest)
        .unwrap();
    let newer = locations
        .activity(
            "claude",
            conversation_id,
            ActivityPage::After(activity.newer_cursor.clone().unwrap()),
        )
        .unwrap();
    assert!(newer.transcript.entries.is_empty());
    assert_eq!(newer.newer_cursor, activity.newer_cursor);
}

/// A Pi Terminal Agent's conversation view reads Pi's own session file
/// under its sessions directory: the conversation's branch only, not a
/// prompt the person left with `/tree`.
#[test]
fn the_conversation_view_reads_a_pi_session() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    let conversation_id = "01a08472-815b-781e-b56a-89b2a12f7771";
    let path = locations
        .roots
        .pi_sessions
        .join("--repo--")
        .join(format!("2026-11-27T00-00-00-000Z_{conversation_id}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let message = |id: &str, parent: Option<&str>, role: &str, text: &str| {
        serde_json::json!({
            "type": "message", "id": id, "parentId": parent,
            "message": {
                "role": role, "content": [{"type": "text", "text": text}],
                "stopReason": "stop", "timestamp": 1,
            },
        })
    };
    let records = [
        serde_json::json!({"type": "session", "version": 3, "id": conversation_id, "cwd": "/repo"}),
        message("u1", None, "user", "Earlier request"),
        message("a1", Some("u1"), "assistant", "Earlier answer"),
        message(
            "u2",
            Some("a1"),
            "user",
            "A prompt the person left with /tree",
        ),
        message("u3", Some("a1"), "user", "Latest request"),
        message("a3", Some("u3"), "assistant", "Latest answer"),
    ];
    fs::write(
        &path,
        records
            .iter()
            .map(|record| format!("{record}\n"))
            .collect::<String>(),
    )
    .unwrap();

    let activity = default_roots_only(&locations)
        .activity("pi", conversation_id, ActivityPage::Newest)
        .unwrap();
    assert_eq!(
        activity
            .transcript
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        [
            "Earlier request",
            "Earlier answer",
            "Latest request",
            "Latest answer"
        ]
    );
    assert_eq!(
        activity.transcript.final_response.as_deref(),
        Some("Latest answer")
    );
    assert_eq!(activity.older_cursor, None);
    let transcript = locations.transcript("pi", conversation_id).unwrap();
    assert_eq!(transcript.entries, activity.transcript.entries);
    assert!(
        default_roots_only(&locations)
            .activity("pi", "missing", ActivityPage::Newest)
            .is_err()
    );
}

/// A conversation moved between accounts can leave an older copy behind;
/// the one still being written is the live one.
#[test]
fn the_most_recently_written_copy_of_a_conversation_wins() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    let conversation_id = "conversation-moved";
    let stale = locations
        .roots
        .claude_projects
        .join(format!("-repo/{conversation_id}.jsonl"));
    write_claude_conversation(&stale, "Fix the menu", "Old account");
    set_modified(&stale, 3_600);
    let profile = temporary.path().join(".dure/accounts/claude-spare");
    write_claude_conversation(
        &profile.join(format!("projects/-repo/{conversation_id}.jsonl")),
        "Fix the menu",
        "Current account",
    );

    let transcript = locations.transcript("claude", conversation_id).unwrap();
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("Current account")
    );
}

/// Codex keeps its rollouts under `<CODEX_HOME>/sessions`; a profile is a
/// `CODEX_HOME` of its own.
#[test]
fn a_codex_rollout_is_found_in_the_default_directory_and_under_an_account_profile() {
    assert_codex_rollout_is_found(".codex/sessions/2026/11/02");
    assert_codex_rollout_is_found(".dure/accounts/codex-work/sessions/2026/11/02");
}

fn assert_codex_rollout_is_found(directory: &str) {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    let conversation_id = "rollout";
    let directory = temporary.path().join(directory);
    fs::create_dir_all(&directory).unwrap();
    let records = [
        serde_json::json!({ "type": "session_meta", "payload": { "id": conversation_id, "cwd": "/repo" } }),
        serde_json::json!({ "type": "response_item", "payload": { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Run the tests" }] } }),
        serde_json::json!({ "type": "response_item", "payload": { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "All green" }] } }),
    ];
    fs::write(
        directory.join(format!("rollout-{conversation_id}.jsonl")),
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();

    let transcript = locations.transcript("codex", conversation_id).unwrap();
    assert_eq!(
        transcript.entries.last().map(|entry| entry.text.as_str()),
        Some("All green")
    );
}

/// An Antigravity account keeps its conversations in its own `.gemini` folder
/// until it shares the person's.
#[test]
fn an_antigravity_conversation_under_an_account_profile_is_found() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    let conversation_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let directory = temporary
        .path()
        .join(".dure/accounts/antigravity-work/.gemini/antigravity-cli/brain")
        .join(conversation_id)
        .join(".system_generated/logs");
    fs::create_dir_all(&directory).unwrap();
    let steps = [
        serde_json::json!({ "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE", "content": "<USER_REQUEST>\nRun the tests\n</USER_REQUEST>" }),
        serde_json::json!({ "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "content": "All green" }),
    ];
    fs::write(
        directory.join("transcript_full.jsonl"),
        steps
            .iter()
            .map(|step| format!("{step}\n"))
            .collect::<String>(),
    )
    .unwrap();

    assert!(
        default_roots_only(&locations)
            .transcript("antigravity", conversation_id)
            .is_err(),
        "the default state root alone misses the profile"
    );
    let transcript = locations
        .transcript("antigravity", conversation_id)
        .unwrap();
    assert_eq!(
        transcript
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["Run the tests", "All green"]
    );
    let activity = locations
        .activity("antigravity", conversation_id, ActivityPage::Newest)
        .unwrap();
    assert_eq!(activity.transcript, transcript);
}

/// A profile whose `projects` is the shared overlay link resolves to the
/// default directory; it is searched once, and the conversation is found.
#[cfg(unix)]
#[test]
fn a_shared_overlay_link_reads_the_default_directory() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    let conversation_id = "conversation-shared";
    write_claude_conversation(
        &locations
            .roots
            .claude_projects
            .join(format!("-repo/{conversation_id}.jsonl")),
        "Fix the menu",
        "Shared",
    );
    let profile = temporary.path().join(".dure/accounts/claude-linked");
    fs::create_dir_all(&profile).unwrap();
    std::os::unix::fs::symlink(&locations.roots.claude_projects, profile.join("projects")).unwrap();

    assert_eq!(locations.account_profiles("claude").len(), 1);
    let transcript = locations.transcript("claude", conversation_id).unwrap();
    assert_eq!(transcript.final_response.as_deref(), Some("Shared"));
}

#[test]
fn an_unsafe_conversation_id_is_refused_before_any_search() {
    let temporary = tempfile::tempdir().unwrap();
    let locations = locations(&temporary);
    assert!(
        default_roots_only(&locations)
            .transcript("claude", "../escape")
            .is_err()
    );
}
