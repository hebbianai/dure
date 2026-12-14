//! An answer to an approval goes into Claude Code's dialog only while that
//! takes it. Each recording is what the real program drew and reported to ask
//! for one tool call, and the hook event beside it, read here by the adapter
//! and the Host's own terminal (`scripts/qa/claude-approval-dialogs.py`
//! records them, and checks any other version of Claude Code the same way).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use hmux_host::local_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeStateSource, AgentStateReport,
    AgentStateReportCausality, SessionFence,
};
use hmux_host::terminal_replay::{
    AgentRuntimeObservation, AgentStateReportObservation, AttentionResponse, ProgramStatusRead,
    TerminalReplay, TerminalReplayLimits,
};
use serde_json::{Map, Value};

const KEPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/claude_approval_dialogs");

/// The recordings by their case.
fn recordings(directory: &Path) -> HashMap<String, Value> {
    let recordings: HashMap<_, _> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let recording: Value = serde_json::from_str(&text).unwrap();
            (recording["case"].as_str().unwrap().into(), recording)
        })
        .collect();
    assert!(!recordings.is_empty(), "{}", directory.display());
    recordings
}

fn reported(report: &AgentStateReport, sequence: u64) -> AgentStateReportObservation {
    AgentStateReportObservation {
        activity: report.activity,
        attention: report.attention,
        turn_completed: false,
        turn_completion_id: None,
        causality: Some(AgentStateReportCausality {
            sequence,
            work_id: Some("turn-1".into()),
        }),
        working_ttl_ms: None,
        expected_observation: None,
        progress: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        resolved_startup_gate: None,
        approval_request: report.approval_request.clone(),
        turn_failure: None,
    }
}

/// What Claude said of `event`, as its adapter reads it.
fn report(event: &Map<String, Value>) -> AgentStateReport {
    let event = Value::Object(event.clone());
    dure_provider_hooks::claude::claude_hook_report(&event, None)
        .unwrap()
        .expect("the event says something of the agent")
        .report
}

/// The Host after it read `recording` and the request of `event`.
fn host_after(recording: &Value, event: &Map<String, Value>) -> TerminalReplay {
    let size = |field: &str| u16::try_from(recording[field].as_u64().unwrap()).unwrap();
    let fence = SessionFence {
        workspace_id: "workspace".into(),
        session_id: "session".into(),
        runner_principal: "runner".into(),
        runner_instance: "instance".into(),
        channel_epoch: 1,
        host_instance_id: "host".into(),
        terminal_epoch: "terminal".into(),
    };
    let limits = TerminalReplayLimits::default();
    let mut replay = TerminalReplay::new(fence, size("rows"), size("columns"), limits).unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    let mut working = event.clone();
    working.insert("hook_event_name".into(), "PreToolUse".into());
    replay
        .apply_agent_state_report(reported(&report(&working), 1))
        .unwrap();
    for read in recording["output"]
        .as_str()
        .unwrap()
        .as_bytes()
        .chunks(4096)
    {
        replay.ingest_output(read).unwrap();
    }
    replay
        .apply_agent_state_report(reported(&report(event), 2))
        .unwrap();
    replay
}

/// The keys the Host would write as the answer to the approval that waits.
fn admitted_keys(replay: &TerminalReplay) -> Vec<&'static str> {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.attention),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired
        )
    );
    let attention_id = state.attention_id.clone().unwrap();
    ["1", "2", "3", "Enter", "Escape"]
        .into_iter()
        .filter(|key| {
            let response = AttentionResponse {
                expected_attention_id: attention_id.clone(),
                key: Some((*key).into()),
            };
            replay.attention_response_admitted(
                &response,
                ProgramStatusRead::Settled,
                Instant::now(),
            )
        })
        .collect()
}

#[test]
fn claudes_dialogs_take_an_answer_where_they_have_the_keys() {
    let fresh = std::env::var_os("DURE_CLAUDE_DIALOG_RECORDINGS").map(PathBuf::from);
    let mut wrong = Vec::new();
    for directory in [Some(PathBuf::from(KEPT)), fresh].into_iter().flatten() {
        for (case, recording) in recordings(&directory) {
            let event = recording["event"].as_object().unwrap();
            let keys = admitted_keys(&host_after(&recording, event));
            let expected: &[&str] = if recording["takesKeys"].as_bool().unwrap() {
                &["1", "Escape"]
            } else {
                &[]
            };
            if keys != expected {
                wrong.push(format!(
                    "{case} of Claude Code {}: {keys:?}, not {expected:?}",
                    recording["claude"]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An answer is for a command as its dialog shows it, line by line.
#[test]
fn a_dialog_takes_no_answer_for_another_command() {
    let recordings = recordings(Path::new(KEPT));
    let long = "word".repeat(20);
    let cases = [
        ("long-word", format!("echo\n {long} end")),
        ("long-word-on-its-line", format!("echo {long} end")),
    ];
    let cases = cases.iter().map(|(case, other)| (*case, &**other));
    for (case, other) in cases.chain([
        ("lines", "set -e for n in 1 2; do echo \"$n\" done"),
        ("lines", "set -e\n\nfor n in 1 2; do\necho \"$n\"\ndone"),
        ("command", "npm run\nbuild"),
        ("command", "npm  run build"),
        ("command", "npm run build --all"),
    ]) {
        let recording = &recordings[case];
        let mut event = recording["event"].as_object().unwrap().clone();
        event["tool_input"]["command"] = other.into();
        let keys = admitted_keys(&host_after(recording, &event));
        assert!(keys.is_empty(), "{case}: {other:?} takes {keys:?}");
    }
}
