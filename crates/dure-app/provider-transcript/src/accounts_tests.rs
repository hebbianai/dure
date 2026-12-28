use super::*;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

fn claude_record(text: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type":"assistant","message":{"content":text}})
    )
}

fn write_at(path: &Path, content: &str, modified_secs: u64) {
    write_at_time(path, content, Duration::from_secs(modified_secs));
}

fn write_at_time(path: &Path, content: &str, modified: Duration) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + modified)
        .unwrap();
}

fn owned(_: &fs::Metadata) -> bool {
    true
}

fn no_environment(_: &str) -> Option<OsString> {
    None
}

#[test]
fn default_roots_follow_each_provider_override_and_ignore_an_empty_one() {
    let home = Path::new("/home/person");
    let defaults = TranscriptRoots::resolve(home, no_environment);
    assert_eq!(
        defaults,
        TranscriptRoots {
            claude_projects: home.join(".claude/projects"),
            codex_sessions: home.join(".codex/sessions"),
            pi_sessions: home.join(".pi/agent/sessions"),
            antigravity_brain: home.join(".gemini/antigravity-cli/brain"),
        }
    );

    let environment = |values: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            values
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    };
    let overridden = TranscriptRoots::resolve(
        home,
        environment(&[
            ("CLAUDE_CONFIG_DIR", "/state/claude"),
            ("CODEX_HOME", "/state/codex"),
            ("PI_CODING_AGENT_DIR", "/state/pi"),
            ("DURE_ANTIGRAVITY_CONFIG_DIR", "/state/agy-account"),
        ]),
    );
    assert_eq!(
        overridden,
        TranscriptRoots {
            claude_projects: Path::new("/state/claude/projects").into(),
            codex_sessions: Path::new("/state/codex/sessions").into(),
            pi_sessions: Path::new("/state/pi/sessions").into(),
            antigravity_brain: Path::new("/state/agy-account/.gemini/antigravity-cli/brain").into(),
        }
    );
    // Pi's own sessions directory outranks its agent directory.
    let sessions = TranscriptRoots::resolve(
        home,
        environment(&[
            ("PI_CODING_AGENT_DIR", "/state/pi"),
            ("PI_CODING_AGENT_SESSION_DIR", "/state/pi-sessions"),
        ]),
    );
    assert_eq!(sessions.pi_sessions, Path::new("/state/pi-sessions"));

    let empty = TranscriptRoots::resolve(home, |_| Some(OsString::new()));
    assert_eq!(empty, defaults);
}

#[cfg(unix)]
#[test]
fn account_profiles_are_owned_real_directories_named_for_the_provider() {
    let home = tempfile::tempdir().unwrap();
    let accounts = home.path().join(".dure").join("accounts");
    for name in [
        "claude-work",
        "claude-other",
        "codex-work",
        "claude-unowned",
    ] {
        fs::create_dir_all(accounts.join(name)).unwrap();
    }
    fs::write(accounts.join("claude-file"), "not a directory").unwrap();
    std::os::unix::fs::symlink(accounts.join("claude-work"), accounts.join("claude-link")).unwrap();
    let unowned = fs::canonicalize(accounts.join("claude-unowned")).unwrap();
    let not_unowned = |metadata: &fs::Metadata| {
        use std::os::unix::fs::MetadataExt;
        let unowned = fs::metadata(&unowned).unwrap();
        (metadata.dev(), metadata.ino()) != (unowned.dev(), unowned.ino())
    };

    let mut found = account_profile_directories(home.path(), "claude", not_unowned);
    found.sort();
    let canonical = fs::canonicalize(&accounts).unwrap();
    assert_eq!(
        found,
        [
            canonical.join("claude-other"),
            canonical.join("claude-work")
        ]
    );
    assert_eq!(
        account_profile_directories(home.path(), "codex", owned),
        [canonical.join("codex-work")]
    );
    assert!(account_profile_directories(home.path(), "gemini", owned).is_empty());
}

#[cfg(unix)]
#[test]
fn account_profiles_need_an_owned_real_account_root() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    fs::create_dir_all(elsewhere.path().join("accounts").join("claude-work")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), home.path().join(".dure")).unwrap();
    assert!(account_profile_directories(home.path(), "claude", owned).is_empty());

    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".dure/accounts/claude-work")).unwrap();
    assert!(account_profile_directories(home.path(), "claude", |_| false).is_empty());
    assert!(
        account_profile_directories(Path::new("/nonexistent-home"), "claude", owned).is_empty()
    );
}

#[test]
fn the_newest_copy_across_the_default_root_and_profiles_is_read() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::resolve(home.path(), no_environment);
    let profile = home.path().join(".dure/accounts/claude-work");
    write_at(
        &roots.claude_projects.join("-project/conversation-1.jsonl"),
        &claude_record("from the default root"),
        1_000,
    );
    write_at(
        &profile.join("projects/-project/conversation-1.jsonl"),
        &claude_record("from the account profile"),
        2_000,
    );
    let read = read_newest(
        &roots,
        std::slice::from_ref(&profile),
        "claude",
        "conversation-1",
    )
    .unwrap();
    assert_eq!(read.entries[0].text, "from the account profile");

    write_at(
        &roots.claude_projects.join("-project/conversation-1.jsonl"),
        &claude_record("newer in the default root"),
        3_000,
    );
    let read = read_newest(&roots, &[profile], "claude", "conversation-1").unwrap();
    assert_eq!(read.entries[0].text, "newer in the default root");
}

#[test]
fn a_profile_copy_updated_in_the_same_second_holds_the_latest_reply() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::resolve(home.path(), no_environment);
    let profile = home.path().join(".dure/accounts/claude-work");
    let original = roots.claude_projects.join("-project/chat.jsonl");
    let continued = profile.join("projects/-project/chat.jsonl");
    let first = claude_record("First answer");
    write_at(&original, &first, 1_000);
    let updated = first + &claude_record("Latest answer");
    write_at_time(&continued, &updated, Duration::from_millis(1_000_500));

    let read = read_newest(&roots, &[profile], "claude", "chat").unwrap();
    assert_eq!(read.entries.last().unwrap().text, "Latest answer");
}

#[test]
fn a_codex_rollout_updated_in_the_same_second_beats_its_archive() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::in_state_directory(home.path());
    let archive = home.path().join("archived_sessions/rollout-chat.jsonl");
    let active = roots.codex_sessions.join("rollout-chat.jsonl");
    let header = r#"{"type":"session_meta","payload":{"id":"chat"}}"#;
    let answer = r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Latest answer"}}"#;
    write_at(&archive, header, 1_000);
    write_at_time(
        &active,
        &format!("{header}\n{answer}\n"),
        Duration::from_millis(1_000_500),
    );

    let read = crate::read_roots(&roots, "codex", "chat").unwrap();
    assert_eq!(read.final_response.as_deref(), Some("Latest answer"));
}

#[test]
fn a_codex_rollout_is_found_in_a_profile_and_its_archive() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::resolve(home.path(), no_environment);
    let profile = home.path().join(".dure/accounts/codex-work");
    let id = "019a0000-0000-7000-8000-000000000001";
    let rollout = |text: &str| {
        format!(
            "{}\n{}\n",
            serde_json::json!({"type":"session_meta","payload":{"id":id}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}})
        )
    };
    write_at(
        &profile.join(format!(
            "sessions/2026/11/03/rollout-2026-11-03T00-00-00-{id}.jsonl"
        )),
        &rollout("active rollout"),
        1_000,
    );
    let read = read_newest(&roots, std::slice::from_ref(&profile), "codex", id).unwrap();
    assert_eq!(read.entries[0].text, "active rollout");

    write_at(
        &profile.join(format!(
            "archived_sessions/rollout-2026-11-03T00-00-00-{id}.jsonl"
        )),
        &rollout("archived later"),
        2_000,
    );
    let read = read_newest(&roots, &[profile], "codex", id).unwrap();
    assert_eq!(read.entries[0].text, "archived later");
}

#[test]
fn a_conversation_nobody_holds_is_not_found_and_an_unsafe_id_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::resolve(home.path(), no_environment);
    assert_eq!(
        read_newest(&roots, &[], "claude", "absent").unwrap_err(),
        "provider conversation was not found"
    );
    assert_eq!(
        read_newest(&roots, &[], "claude", "../escape").unwrap_err(),
        "provider conversation id is invalid"
    );
    assert_eq!(
        read_newest(&roots, &[], "gemini", "conversation").unwrap_err(),
        "provider transcript export is unsupported"
    );
    assert_eq!(
        newest_conversation_file(&roots, &[], "gemini", "../escape").unwrap_err(),
        "provider transcript export is unsupported",
        "an unsupported provider is refused before its id is looked at"
    );
}

#[test]
fn a_pi_session_is_read_where_pi_keeps_it_and_never_in_a_profile() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::resolve(home.path(), no_environment);
    let id = "01a08472-815b-781e-b56a-89b2a12f7771";
    let session = |text: &str| {
        [
            serde_json::json!({"type": "session", "version": 3, "id": id, "cwd": "/repo"}),
            serde_json::json!({"type": "message", "id": "u1", "parentId": null,
                "message": {"role": "user", "content": [{"type": "text", "text": text}]}}),
        ]
        .map(|record| format!("{record}\n"))
        .concat()
    };
    let profile = home.path().join(".dure/accounts/pi-work");
    write_at(
        &profile.join(format!(
            "sessions/--repo--/2026-11-27T00-00-00-000Z_{id}.jsonl"
        )),
        &session("in a profile"),
        2_000,
    );
    assert_eq!(
        newest_conversation_file(&roots, std::slice::from_ref(&profile), "pi", id).unwrap_err(),
        "provider conversation was not found"
    );

    let path = roots
        .pi_sessions
        .join(format!("--repo--/2026-11-27T00-00-00-000Z_{id}.jsonl"));
    write_at(&path, &session("where Pi keeps it"), 1_000);
    assert_eq!(
        newest_conversation_file(&roots, std::slice::from_ref(&profile), "pi", id).unwrap(),
        fs::canonicalize(&path).unwrap()
    );
    let read = read_newest(&roots, &[profile], "pi", id).unwrap();
    assert_eq!(read.entries[0].text, "where Pi keeps it");
}

#[test]
fn an_antigravity_conversation_reads_the_newest_copy_across_default_and_account_profiles() {
    let home = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::resolve(home.path(), no_environment);
    let profile = home.path().join(".dure/accounts/antigravity-work");
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let log = |text: &str| {
        format!(
            "{}\n{}\n",
            serde_json::json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-21T18:14:01Z","content":"<USER_REQUEST>\nCheck status\n</USER_REQUEST>"}),
            serde_json::json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-21T18:14:10Z","content":text})
        )
    };
    write_at(
        &roots
            .antigravity_brain
            .join(id)
            .join(".system_generated/logs/transcript_full.jsonl"),
        &log("from default gemini home"),
        1_000,
    );
    write_at(
        &profile
            .join(".gemini/antigravity-cli/brain")
            .join(id)
            .join(".system_generated/logs/transcript_full.jsonl"),
        &log("from antigravity account profile"),
        2_000,
    );
    let read = read_newest(&roots, &[profile], "antigravity", id).unwrap();
    assert_eq!(
        read.final_response.as_deref(),
        Some("from antigravity account profile")
    );
}
