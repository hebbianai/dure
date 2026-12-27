use dure_app::{
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1, ProviderPermissionModeV1,
};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_launch_plan_with_initial_prompt,
};

fn plan(
    permission: ProviderPermissionModeV1,
    conversation: NativeProviderConversationReference<'_>,
) -> Vec<String> {
    native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("antigravity").unwrap(),
        &permission,
        Some(&AgentSpawnModelSelectionV1::parse("gemini-4-neon").unwrap()),
        Some(&AgentSpawnEffortSelectionV1::parse("high").unwrap()),
        conversation,
        Some("Review 'quoted'\n한글"),
    )
    .unwrap()
    .unwrap()
    .arguments
}

/// agy 1.5.30 `--help`: `--mode` (accept-edits, auto, plan),
/// `--dangerously-skip-permissions`, `--model`, `--effort`
/// (none|low|medium|high|xhigh|max), `--conversation`, `--prompt-interactive`.
/// Without a mode it starts in Auto, which approves on its own, so Default
/// selects the mode that asks first through the session-only settings.
#[test]
fn antigravity_runs_the_selected_permission_model_and_effort() {
    let selection = [
        "--model",
        "gemini-4-neon",
        "--effort",
        "high",
        "--prompt-interactive",
        "Review 'quoted'\n한글",
    ];
    for (permission, flags) in [
        (
            ProviderPermissionModeV1::Default,
            &["--settings", "{\"agentMode\":\"\"}"][..],
        ),
        (
            ProviderPermissionModeV1::AutoEdit,
            &["--mode", "accept-edits"][..],
        ),
        (ProviderPermissionModeV1::Plan, &["--mode", "plan"][..]),
        (
            ProviderPermissionModeV1::SkipPermissions,
            &["--dangerously-skip-permissions"][..],
        ),
    ] {
        assert_eq!(
            plan(permission, NativeProviderConversationReference::Fresh),
            [flags, &selection[..]].concat(),
        );
    }
}

#[test]
fn antigravity_resumes_the_exact_conversation_with_its_selection() {
    assert_eq!(
        plan(
            ProviderPermissionModeV1::AutoEdit,
            NativeProviderConversationReference::Exact("conversation-1"),
        ),
        [
            "--mode",
            "accept-edits",
            "--model",
            "gemini-4-neon",
            "--effort",
            "high",
            "--conversation",
            "conversation-1",
            "--prompt-interactive",
            "Review 'quoted'\n한글",
        ]
    );
}

/// Every wire frame the embedded Antigravity hook sends through
/// `managed-hook-report.mjs` must pass `hmux-runtime-contract`'s framed
/// request reader verbatim — including `Stop { fullyIdle: false }`, which
/// carries `background_work: true` and therefore requires `schemaVersion: 3`.
#[cfg(unix)]
#[test]
fn antigravity_hook_wire_reports_pass_hmux_runtime_contract() {
    use dure_app::managed_hook_integration_v1;
    use hmux_runtime_contract::{
        ManagedAgentStateObservation, ManagedAgentStateReportBrokerResponse,
        read_managed_agent_state_report_request, write_managed_agent_state_report_response,
    };
    use hmux_session_protocol::{
        AGENT_STATE_REPORT_MAX_WORKING_TTL_MS, AgentRuntimeActivity, AgentRuntimeAttention,
        AgentStateReportOutcome,
    };
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let temp = tempfile::tempdir().unwrap();
    let hooks_dir = temp.path().join("hooks");
    std::fs::create_dir(&hooks_dir).unwrap();
    let capture_path = temp.path().join("captured.frame");
    let reply_path = temp.path().join("reply.frame");
    let runtime_path = temp.path().join("fake-hmux-runtime");
    let transcript_path = temp.path().join("transcript.jsonl");
    std::fs::write(&transcript_path, "").unwrap();

    let mut reply_bytes = Vec::new();
    write_managed_agent_state_report_response(
        &mut reply_bytes,
        &ManagedAgentStateReportBrokerResponse::completed(AgentStateReportOutcome::Applied, None),
    )
    .unwrap();
    std::fs::write(&reply_path, &reply_bytes).unwrap();

    let runtime_script = format!(
        "#!/bin/sh\ncat > '{}'\ncat '{}'\n",
        capture_path.display(),
        reply_path.display()
    );
    std::fs::write(&runtime_path, runtime_script).unwrap();
    std::fs::set_permissions(&runtime_path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let rendered = managed_hook_integration_v1("antigravity", &hooks_dir, &runtime_path)
        .unwrap()
        .unwrap();
    for file in rendered.files {
        let dest = hooks_dir.join(file.name);
        std::fs::write(&dest, file.contents).unwrap();
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(file.mode)).unwrap();
    }

    let hook_script = hooks_dir.join("managed-antigravity-hook.mjs");
    let conversation_id = "549a466f-1b1a-4923-93fb-2d0ab52d9a51";
    let run_hook = |payload: serde_json::Value| {
        let _ = std::fs::remove_file(&capture_path);
        let mut child = Command::new("node")
            .arg(&hook_script)
            .env("HMUX_WORKSPACE_ID", "workspace-fixture")
            .env("HMUX_SESSION_ID", "session-fixture")
            .env("HMUX_RUNNER_PRINCIPAL", "runner-fixture")
            .env("HMUX_RUNNER_INSTANCE", "instance-fixture")
            .env("HMUX_CHANNEL_EPOCH", "1")
            .env("HMUX_HOST_INSTANCE_ID", "host-fixture")
            .env("HMUX_TERMINAL_EPOCH", "terminal-fixture")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "hook exited non-zero: {output:?}");
        assert_eq!(output.stdout, b"{}");
        assert!(
            output.stderr.is_empty(),
            "hook wrote unexpected stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let frame = std::fs::read(&capture_path).unwrap();
        let request = read_managed_agent_state_report_request(&mut frame.as_slice())
            .expect("hook wire frame must satisfy hmux-runtime-contract");
        let (_, observation, _) = request.into_parts();
        match observation {
            ManagedAgentStateObservation::Report(report) => *report,
            ManagedAgentStateObservation::ClaudeHook(_) => {
                panic!("antigravity hook must emit neutral Report observation")
            }
        }
    };

    let base_event = |name: &str, extra: serde_json::Value| {
        let mut obj = serde_json::json!({
            "conversationId": conversation_id,
            "rootConversationId": conversation_id,
            "hookEventName": name,
            "transcriptPath": transcript_path.display().to_string(),
            "artifactDirectoryPath": temp.path().join("brain").join(conversation_id).display().to_string(),
        });
        if let Some(map) = extra.as_object() {
            for (k, v) in map {
                obj[k] = v.clone();
            }
        }
        obj
    };

    for working_event in ["PreInvocation", "PostToolUse"] {
        let report = run_hook(base_event(working_event, serde_json::json!({})));
        assert_eq!(report.activity, AgentRuntimeActivity::Working);
        assert_eq!(report.attention, AgentRuntimeAttention::None);
        assert!(!report.background_work);
        assert!(!report.turn_completed);
        assert_eq!(
            report.working_ttl_ms,
            Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS)
        );
    }

    let background = run_hook(base_event(
        "Stop",
        serde_json::json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": false }),
    ));
    assert_eq!(background.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(background.attention, AgentRuntimeAttention::None);
    assert!(background.background_work);
    assert!(!background.turn_completed);
    assert_eq!(
        background.working_ttl_ms,
        Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS)
    );

    let idle = run_hook(base_event(
        "Stop",
        serde_json::json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": true }),
    ));
    assert_eq!(idle.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(idle.attention, AgentRuntimeAttention::None);
    assert!(!idle.background_work);
    assert!(idle.turn_completed);
    assert_eq!(idle.working_ttl_ms, None);

    let error_stop = run_hook(base_event(
        "Stop",
        serde_json::json!({ "terminationReason": "ERROR", "fullyIdle": false }),
    ));
    assert_eq!(error_stop.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(error_stop.attention, AgentRuntimeAttention::Error);
    assert!(!error_stop.background_work);
    assert!(!error_stop.turn_completed);
    assert_eq!(error_stop.working_ttl_ms, None);
}
