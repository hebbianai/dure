use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

mod broker;
mod guidance;
mod http;

#[test]
fn source_sequence_shares_the_direct_python_hook_clock() {
    let before = source_sequence().unwrap();
    let output = std::process::Command::new("python3")
        .args([
            "-c",
            "import time; print(time.clock_gettime_ns(time.CLOCK_MONOTONIC))",
        ])
        .output()
        .unwrap();
    let after = source_sequence().unwrap();
    assert!(output.status.success());
    let python = std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .parse::<u64>()
        .unwrap();
    assert!(
        before <= python && python <= after,
        "{before} <= {python} <= {after}"
    );
}

pub(super) fn environment() -> BTreeMap<String, String> {
    FENCE_HEADERS
        .iter()
        .map(|(_, key)| {
            (
                (*key).into(),
                if *key == "HMUX_CHANNEL_EPOCH" {
                    "1"
                } else {
                    "fixture-id"
                }
                .into(),
            )
        })
        .collect()
}

#[test]
fn requires_all_exact_fence_fields_before_reporting() {
    let original = environment();
    assert_eq!(fence_headers(&original).unwrap().len(), 7);
    for (_, variable) in FENCE_HEADERS {
        let mut missing = original.clone();
        missing.remove(variable);
        assert_eq!(fence_headers(&missing), Err(HookFailure::InvalidFence));
    }
    for epoch in ["0", "-1", "+1", "18446744073709551616"] {
        let mut invalid = original.clone();
        invalid.insert("HMUX_CHANNEL_EPOCH".into(), epoch.into());
        assert_eq!(fence_headers(&invalid), Err(HookFailure::InvalidFence));
    }
}

#[test]
fn names_the_process_that_ran_the_hook_next_to_its_fence_and_order() {
    // Claude starts each hook as its own child and the shim `exec`s this
    // companion, so its parent is the Claude process the event belongs to.
    assert_eq!(
        hook_parent_process(),
        Some(std::os::unix::process::parent_id()).filter(|process| *process > 1)
    );
    let named = report_headers(&environment(), 42, Some(4242)).unwrap();
    assert_eq!(named[PARENT_PROCESS_HEADER], "4242");
    assert_eq!(named[SOURCE_SEQUENCE_HEADER], "42");
    assert_eq!(named.len(), FENCE_HEADERS.len() + 2);
    let unnamed = report_headers(&environment(), 42, None).unwrap();
    assert!(unnamed.get(PARENT_PROCESS_HEADER).is_none());
    assert_eq!(unnamed.len(), FENCE_HEADERS.len() + 1);
    let mut missing = environment();
    missing.remove("HMUX_SESSION_ID");
    assert_eq!(
        report_headers(&missing, 42, Some(4242)),
        Err(HookFailure::InvalidFence)
    );
}

#[test]
fn an_oversized_session_start_keeps_how_its_conversation_started() {
    let oversized = serde_json::json!({
        "hook_event_name": "SessionStart", "session_id": "fixture", "source": "resume",
        "transcript_path": "/fixture/conversation.jsonl", "model": "x".repeat(MAX_BODY_BYTES),
    });
    let body = bounded_body(serde_json::to_vec(&oversized).unwrap()).unwrap();
    let body: Value = serde_json::from_slice(&body.body).unwrap();
    assert_eq!(body["source"], "resume");
    assert_eq!(body["session_id"], "fixture");
    assert!(body.get("model").is_none());
}

#[test]
fn subagent_tool_calls_keep_their_identity_and_coalesce_apart() {
    let call = |agent: Option<&str>| {
        let mut input = serde_json::json!({
            "hook_event_name": "PreToolUse", "session_id": "fixture",
            "tool_name": "Write", "tool_input": { "content": "x".repeat(MAX_BODY_BYTES) },
        });
        if let Some(agent) = agent {
            input["agent_id"] = agent.into();
        }
        bounded_body(serde_json::to_vec(&input).unwrap()).unwrap()
    };
    let (parent, subagent) = (call(None), call(Some("agent-1")));
    let body: Value = serde_json::from_slice(&subagent.body).unwrap();
    assert_eq!(body["agent_id"], "agent-1");
    assert_eq!(
        parent.coalescing,
        Some(Coalescing::ToolCall("fixture".into()))
    );
    assert_eq!(
        subagent.coalescing,
        Some(Coalescing::ToolCall("fixture/subagent".into()))
    );
}

#[test]
fn anything_else_the_main_thread_reports_ends_its_coalescing() {
    let event = |name: &str, agent: Option<&str>| {
        let mut input = serde_json::json!({ "hook_event_name": name, "session_id": "fixture" });
        if let Some(agent) = agent {
            input["agent_id"] = agent.into();
        }
        bounded_body(serde_json::to_vec(&input).unwrap())
            .unwrap()
            .coalescing
    };
    for name in [
        "SessionStart",
        "UserPromptSubmit",
        "Stop",
        "StopFailure",
        "Notification",
        "PermissionRequest",
    ] {
        assert_eq!(
            event(name, None),
            Some(Coalescing::Ends("fixture".into())),
            "{name}"
        );
        // A subagent's own events say nothing of the parent's turn.
        assert_eq!(event(name, Some("agent-1")), None, "{name}");
    }
}

#[test]
fn carries_normal_input_exactly_and_bounds_large_tool_payloads() {
    let ordinary = br#"{ "hook_event_name": "SessionStart", "session_id": "fixture" }"#.to_vec();
    assert_eq!(bounded_body(ordinary.clone()).unwrap().body, ordinary);
    let oversized = serde_json::json!({
        "hook_event_name": "PreToolUse", "session_id": "fixture", "prompt_id": "prompt-id",
        "tool_name": "Write", "tool_input": { "content": "x".repeat(MAX_BODY_BYTES) },
        "prompt": "x".repeat(5_000),
        "transcript_path": "/fixture/conversation.jsonl",
    });
    let body = bounded_body(serde_json::to_vec(&oversized).unwrap()).unwrap();
    let body: Value = serde_json::from_slice(&body.body).unwrap();
    assert_eq!(body["hook_event_name"], "PreToolUse");
    assert_eq!(body["prompt_id"], "prompt-id");
    assert_eq!(body["prompt"].as_str().unwrap().len(), 4_096);
    assert!(body.get("tool_input").is_none());
    assert_eq!(body["transcript_path"], "/fixture/conversation.jsonl");
    for invalid in [
        Vec::new(),
        b"[1]".to_vec(),
        b"{".to_vec(),
        vec![b' '; MAX_INPUT_BYTES + 1],
    ] {
        assert_eq!(bounded_body(invalid), Err(HookFailure::InvalidInput));
    }
}

#[test]
fn oversized_stop_failure_keeps_the_error_that_names_a_failed_sign_in() {
    let oversized = serde_json::json!({
        "hook_event_name": "StopFailure", "session_id": "fixture", "prompt_id": "prompt-id",
        "error": "authentication_failed",
        "last_assistant_message": "x".repeat(MAX_BODY_BYTES),
    });
    let body = bounded_body(serde_json::to_vec(&oversized).unwrap()).unwrap();
    let body: Value = serde_json::from_slice(&body.body).unwrap();
    assert_eq!(body["hook_event_name"], "StopFailure");
    assert_eq!(body["error"], "authentication_failed");
    assert!(body.get("last_assistant_message").is_none());
}

#[test]
fn an_oversized_permission_prompt_keeps_what_it_asks() {
    let oversized = serde_json::json!({
        "hook_event_name": "PermissionRequest", "session_id": "fixture",
        "tool_name": "Write",
        "tool_input": { "file_path": "/fixture/notes.md", "content": "x".repeat(MAX_BODY_BYTES) },
        "cwd": "/fixture",
    });
    let body = bounded_body(serde_json::to_vec(&oversized).unwrap()).unwrap();
    let body: Value = serde_json::from_slice(&body.body).unwrap();
    assert_eq!(body["tool_name"], "Write");
    assert_eq!(
        body["tool_input"],
        serde_json::json!({ "file_path": "/fixture/notes.md" })
    );
    assert_eq!(body["tool_input_slimmed"], true);
    assert_eq!(body["cwd"], "/fixture");

    // A subagent's, which asks to leave the sandbox.
    let oversized = serde_json::json!({
        "hook_event_name": "PermissionRequest", "session_id": "fixture",
        "agent_id": "agent-1", "agent_type": "Explore", "tool_name": "Bash",
        "tool_input": {
            "command": "ls", "description": "x".repeat(MAX_BODY_BYTES),
            "dangerouslyDisableSandbox": true,
        },
    });
    let body = bounded_body(serde_json::to_vec(&oversized).unwrap()).unwrap();
    let body: Value = serde_json::from_slice(&body.body).unwrap();
    assert_eq!(body["agent_type"], "Explore");
    assert_eq!(
        body["tool_input"],
        serde_json::json!({ "command": "ls", "dangerouslyDisableSandbox": true })
    );
}

#[test]
fn oversized_stop_keeps_empty_registry_proof_but_never_invents_it() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../../scripts/qa/fixtures/claude-background-work.json"
    ))
    .unwrap();
    for case in cases {
        let mut input = case["input"].clone();
        input["last_assistant_message"] = "x".repeat(MAX_BODY_BYTES).into();
        let result = bounded_body(serde_json::to_vec(&input).unwrap()).unwrap();
        let result: Value = serde_json::from_slice(&result.body).unwrap();
        for field in ["background_tasks", "session_crons"] {
            let was_empty = input
                .get(field)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
            let is_empty = result
                .get(field)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
            assert_eq!(is_empty, was_empty, "{}: {field}", case["name"]);
        }
        assert!(result.get("last_assistant_message").is_none());
    }
}

#[test]
fn refuses_unsafe_or_misrouted_descriptors_without_contacting_them() {
    let root = tempfile::tempdir().unwrap();
    let descriptor_path = root.path().join("server.json");
    let valid = serde_json::json!({
        "channel": "stable", "port": 12345, "processId": 1,
        "generation": "fixture-generation", "reportToken": "fixture-token",
    });
    std::fs::write(&descriptor_path, serde_json::to_vec(&valid).unwrap()).unwrap();
    std::fs::set_permissions(&descriptor_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(descriptor::read(root.path(), &descriptor_path).is_some());
    std::fs::set_permissions(&descriptor_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(descriptor::read(root.path(), &descriptor_path).is_none());
    std::fs::set_permissions(&descriptor_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = root.path().join("alias.json");
    symlink(&descriptor_path, &link).unwrap();
    assert!(descriptor::read(root.path(), &link).is_none());
    let mut misrouted = valid;
    misrouted["channel"] = "another-channel".into();
    std::fs::write(&descriptor_path, serde_json::to_vec(&misrouted).unwrap()).unwrap();
    assert!(descriptor::read(root.path(), &descriptor_path).is_none());
}
