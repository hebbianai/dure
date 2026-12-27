//! An answer to an approval or a question goes into Claude Code's dialog only
//! while that takes it, and a question shows only while its own dialog is
//! open. Each
//! recording is what the real program drew and reported to ask for one tool
//! call, and the hook event beside it, read here by the adapter and the Host's
//! own terminal (`scripts/qa/claude-approval-dialogs.py` records them, and
//! checks any other version of Claude Code the same way).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use hmux_host::local_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeStateSource, AgentStateReport,
    AgentStateReportCausality, SessionFence,
};
use hmux_host::terminal_replay::{
    ALWAYS_RULE_SETTLE, AgentRuntimeObservation, AgentStateReportObservation, AttentionResponse,
    ProgramStatusRead, TerminalReplay, TerminalReplayLimits,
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
        compacting: None,
        compaction_pending: false,
        approval_request: report.approval_request.clone(),
        question_request: report.question_request.clone(),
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

/// A Host the size of `recording`'s terminal, its provider in the turn that
/// calls the tool of `event`.
fn host_in_the_turn_of(recording: &Value, event: &Map<String, Value>) -> TerminalReplay {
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
    replay
}

/// The Host after it read `recording` and the request of `event`.
fn host_after(recording: &Value, event: &Map<String, Value>) -> TerminalReplay {
    let mut replay = host_in_the_turn_of(recording, event);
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
    // What other agents asked meanwhile, whose hooks ran before the dialog
    // opened.
    let others = recording["otherEvents"].as_array().into_iter().flatten();
    for (sequence, other) in (3..).zip(others) {
        replay
            .apply_agent_state_report(reported(&report(other.as_object().unwrap()), sequence))
            .unwrap();
    }
    replay
}

/// Whether the recording asks one of Claude's own questions.
fn asks_a_question(recording: &Value) -> bool {
    recording["event"]["tool_name"] == "AskUserQuestion"
}

/// The keys the Host would write as the answer to the approval that waits.
fn admitted_keys(replay: &TerminalReplay) -> Vec<&'static str> {
    admitted_keys_at(
        replay,
        AgentRuntimeAttention::ApprovalRequired,
        Instant::now(),
    )
}

/// The keys it would write at `now` as the answer to what waits for the
/// person, `attention`.
fn admitted_keys_at(
    replay: &TerminalReplay,
    attention: AgentRuntimeAttention,
    now: Instant,
) -> Vec<&'static str> {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.attention),
        (AgentRuntimeActivity::Waiting, attention)
    );
    let attention_id = state.attention_id.clone().unwrap();
    ["1", "2", "3", "4", "Enter", "Escape"]
        .into_iter()
        .filter(|key| {
            let response = AttentionResponse {
                expected_attention_id: attention_id.clone(),
                key: Some((*key).into()),
                arrived_at: now,
            };
            replay.attention_response_admitted(&response, ProgramStatusRead::Settled, now)
        })
        .collect()
}

/// Why Claude says it asks in `recording`'s dialog, under the request: its
/// safety check's finding, or else, for a command, the rule that says to ask,
/// which every case but those without one (`savedRules`) has.
fn reason_given(case: &str, recording: &Value) -> Option<&'static str> {
    if case.starts_with("safety-check") {
        return Some(
            "Dangerous rm operation on '*': Claude Code can't follow the directory changes \
             in this command, so it can't tell what that would remove",
        );
    }
    if case == "lines" {
        return Some("A variable in this command can't be checked before it runs");
    }
    (recording["event"]["tool_name"] == "Bash" && recording.get("savedRules").is_none())
        .then_some("Rule Bash from user settings says to ask.")
}

#[test]
fn claudes_dialogs_take_an_answer_where_they_have_the_keys() {
    let fresh = std::env::var_os("DURE_CLAUDE_DIALOG_RECORDINGS").map(PathBuf::from);
    let mut wrong = Vec::new();
    for directory in [Some(PathBuf::from(KEPT)), fresh].into_iter().flatten() {
        for (case, recording) in recordings(&directory) {
            if asks_a_question(&recording) {
                continue;
            }
            let event = recording["event"].as_object().unwrap();
            let mut replay = host_after(&recording, event);
            // Once a rule its option saves has stood long enough to be
            // offered (#2078).
            let later = Instant::now() + ALWAYS_RULE_SETTLE;
            replay.expire_agent_runtime_state(later).unwrap();
            let keys = admitted_keys_at(&replay, AgentRuntimeAttention::ApprovalRequired, later);
            let takes = recording["takesKeys"].as_bool().unwrap();
            // What pressing `2` saved, where the Host offers it: one rule its
            // option shows on one row.
            let saved = recording["savedRules"]
                .as_array()
                .and_then(|rules| match &rules[..] {
                    [rule] if recording["offersAlways"] == true && takes => rule.as_str(),
                    _ => None,
                });
            let expected: &[&str] = match (takes, saved) {
                (false, _) => &[],
                (true, None) => &["1", "Escape"],
                (true, Some(_)) => &["1", "2", "Escape"],
            };
            if keys != expected {
                wrong.push(format!(
                    "{case} of Claude Code {}: {keys:?}, not {expected:?}",
                    recording["claude"]
                ));
            }
            // Surfaces offer the answers over the dialog the approval names,
            // so it names one exactly where an answer is taken (#1664).
            let named = replay
                .agent_runtime_state()
                .and_then(|state| state.approval_request.as_ref()?.dialog_name.clone());
            if named.is_some() != takes {
                wrong.push(format!(
                    "{case} of Claude Code {}: names {named:?}, takes keys {takes}",
                    recording["claude"]
                ));
            }
            let always = replay.agent_runtime_state().and_then(|state| {
                Some(
                    state
                        .approval_request
                        .as_ref()?
                        .always
                        .as_ref()?
                        .rule
                        .clone(),
                )
            });
            if always.as_deref() != saved {
                wrong.push(format!(
                    "{case} of Claude Code {}: always allows {always:?}, but saves {:?}",
                    recording["claude"], recording["savedRules"]
                ));
            }
            // Why Claude asks goes with the dialog's name (#2704).
            let reason = replay
                .agent_runtime_state()
                .and_then(|state| state.approval_request.as_ref()?.reason.clone());
            let given = reason_given(&case, &recording).filter(|_| takes);
            if reason.as_deref() != given {
                wrong.push(format!(
                    "{case} of Claude Code {}: says {reason:?} asks, not {given:?}",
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
        // Under the same name: a line break where Claude wrapped the line,
        // and another blank, above Claude's reason (#2704).
        (
            "safety-check-wrapped-agent-bypass",
            "cd build && rm -f * && scp -q release-host:/srv/releases/latest/artifacts.tar.gz . && tar -xzf\nartifacts.tar.gz && ls -la",
        ),
        ("safety-check-bypass", "cd build &&  rm -f *"),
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

/// Another agent's approval waits as Claude asks for its plan: the plan is
/// raised as the program opens the plan's dialog, by the name Claude gives it,
/// and shows nothing of itself (#1664).
#[test]
fn a_plan_asked_behind_another_approval_is_raised_as_its_dialog_opens() {
    let recordings = recordings(Path::new(KEPT));
    let recording = &recordings["plan"];
    let plan = recording["event"].as_object().unwrap();
    let output = recording["output"].as_str().unwrap();
    let (before, opens) = output.split_at(output.find("\x1b]7501;state=blocked").unwrap());
    let mut replay = host_in_the_turn_of(recording, plan);
    replay.ingest_output(before.as_bytes()).unwrap();
    // The other agent's dialog, `approve Bash: npm run build`.
    replay
        .ingest_output(
            b"\x1b]7501;state=blocked:kind=permission:msg=YXBwcm92ZSBCYXNoOiBucG0gcnVuIGJ1aWxk\x07",
        )
        .unwrap();
    let mut other = plan.clone();
    other.insert("tool_name".into(), "Bash".into());
    other.insert(
        "tool_input".into(),
        serde_json::json!({ "command": "npm run build" }),
    );
    replay
        .apply_agent_state_report(reported(&report(&other), 2))
        .unwrap();
    let approval = |replay: &TerminalReplay| {
        let state = replay.agent_runtime_state().unwrap().clone();
        assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
        state
    };
    let waits = approval(&replay);
    assert_eq!(waits.approval_request.as_ref().unwrap().tool_name, "Bash");
    replay
        .apply_agent_state_report(reported(&report(plan), 3))
        .unwrap();
    assert_eq!(approval(&replay).attention_id, waits.attention_id);
    // The other is answered, and the program shows the plan.
    replay.ingest_output(opens.as_bytes()).unwrap();
    let raised = approval(&replay);
    assert_ne!(raised.attention_id, waits.attention_id);
    assert_eq!(raised.approval_request, None);
}

/// `text` in standard base64, as the program reports a dialog's name.
fn base64(text: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let byte = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let bits = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for index in 0..4 {
            encoded.push(if index <= chunk.len() {
                char::from(ALPHABET[((bits >> (18 - 6 * index)) & 63) as usize])
            } else {
                '='
            });
        }
    }
    encoded
}

/// The adapter names the plan's dialog as Claude does, so the Host follows it
/// and does not take the plan for the notice of another approval.
#[test]
fn the_plan_is_named_as_claude_names_its_dialog() {
    let fresh = std::env::var_os("DURE_CLAUDE_DIALOG_RECORDINGS").map(PathBuf::from);
    let mut plans = 0;
    for directory in [Some(PathBuf::from(KEPT)), fresh].into_iter().flatten() {
        for (case, recording) in recordings(&directory) {
            if recording["event"]["tool_name"] != "ExitPlanMode" {
                continue;
            }
            plans += 1;
            let event = recording["event"].as_object().unwrap();
            let request = report(event).approval_request.unwrap();
            let name = &request.dialog.as_ref().unwrap().name;
            let reported = format!("kind=permission:msg={}", base64(name));
            assert!(
                recording["output"].as_str().unwrap().contains(&reported),
                "{case} of Claude Code {}: {name:?} is not the dialog's name",
                recording["claude"]
            );
        }
    }
    assert!(plans > 0, "no recording asks for a plan");
}

/// A question shows what it asks while the program names its dialog as the
/// adapter does, and nothing over a dialog that asks something else. Where
/// the dialog takes an option's number, its options are offered, and the Host
/// writes each option's key and no other (#1730).
#[test]
fn claudes_questions_show_while_their_dialog_is_open() {
    let fresh = std::env::var_os("DURE_CLAUDE_DIALOG_RECORDINGS").map(PathBuf::from);
    let mut questions = 0;
    for directory in [Some(PathBuf::from(KEPT)), fresh].into_iter().flatten() {
        for (case, recording) in recordings(&directory) {
            if !asks_a_question(&recording) {
                continue;
            }
            questions += 1;
            let event = recording["event"].as_object().unwrap();
            let mut asked = report(event)
                .question_request
                .unwrap_or_else(|| panic!("{case}: the adapter reads the question"));
            asked.dialog = None;
            asked.drawing = None;
            let shown = |event: &Map<String, Value>| {
                let state = host_after(&recording, event)
                    .agent_runtime_state()
                    .unwrap()
                    .clone();
                assert_eq!(
                    state.attention,
                    AgentRuntimeAttention::InputRequired,
                    "{case}"
                );
                state.question_request.map(|request| *request)
            };
            let mut projected = shown(event).unwrap_or_else(|| panic!("{case}: not shown"));
            let named = projected.dialog_name.take();
            assert_eq!(
                projected, asked,
                "{case} of Claude Code {}",
                recording["claude"]
            );
            let takes = recording["takesKeys"].as_bool().unwrap();
            let replay = host_after(&recording, event);
            let keys = admitted_keys_at(
                &replay,
                AgentRuntimeAttention::InputRequired,
                Instant::now(),
            );
            let options = asked.questions[0].options.len();
            let expected = if takes {
                &["1", "2", "3", "4"][..options]
            } else {
                &[]
            };
            assert_eq!(
                (keys.as_slice(), named.is_some()),
                (expected, takes),
                "{case} of Claude Code {}",
                recording["claude"]
            );
            let mut another = event.clone();
            another["tool_input"]["questions"][0]["question"] = "Which other?".into();
            assert_eq!(shown(&another), None, "{case}: another question");
        }
    }
    assert!(questions > 0, "no recording asks a question");
}
