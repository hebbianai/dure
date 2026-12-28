use super::*;
use crate::local_protocol::{AgentApprovalChoice, AgentApprovalRequest};

fn request(summary: &str) -> AgentApprovalRequest {
    AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: summary.into(),
        choices: vec![
            AgentApprovalChoice::Approve,
            AgentApprovalChoice::ApproveAlways,
            AgentApprovalChoice::Deny,
        ],
        dialog: None,
        dialog_name: None,
        whole: true,
        always: None,
        reason: None,
    }
}

fn asks(summary: &str) -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    report.approval_request = Some(request(summary));
    report
}

fn blocked() -> AgentStateReportObservation {
    state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    )
}

fn working() -> AgentStateReportObservation {
    state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    )
}

#[test]
fn the_request_rides_with_its_approval_and_ends_with_it() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let asked = applied(replay.apply_agent_state_report(asks("ls")).unwrap());
    assert_eq!(asked.approval_request.as_deref(), Some(&request("ls")));
    let attention_id = asked.attention_id.clone().expect("approval is named");

    // The provider's own notice of the same prompt carries no content; it
    // neither erases the request nor renames the approval.
    assert_eq!(
        replay.apply_agent_state_report(blocked()).unwrap(),
        AgentStateReportFold::NoOp
    );
    let current = replay.agent_runtime_state.clone().unwrap();
    assert_eq!(current.attention_id.as_deref(), Some(attention_id.as_str()));
    assert_eq!(current.approval_request.as_deref(), Some(&request("ls")));

    let resumed = applied(replay.apply_agent_state_report(working()).unwrap());
    assert_eq!(resumed.approval_request, None);
    assert_eq!(resumed.attention_id, None);
}

#[test]
fn a_notice_that_arrives_first_is_completed_by_the_request_without_a_new_name() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let notice = applied(replay.apply_agent_state_report(blocked()).unwrap());
    assert_eq!(notice.approval_request, None);
    let completed = applied(replay.apply_agent_state_report(asks("ls")).unwrap());
    assert_eq!(completed.attention_id, notice.attention_id);
    assert_eq!(completed.approval_request.as_deref(), Some(&request("ls")));
}

#[test]
fn every_reported_request_is_its_own_approval() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let first = applied(replay.apply_agent_state_report(asks("ls")).unwrap());
    let second = applied(
        replay
            .apply_agent_state_report(asks("rm -rf build"))
            .unwrap(),
    );
    assert_ne!(first.attention_id, second.attention_id);

    // The same command asked again is a second prompt: an answer given to
    // the first cannot answer this one.
    let again = applied(
        replay
            .apply_agent_state_report(asks("rm -rf build"))
            .unwrap(),
    );
    assert_ne!(again.attention_id, second.attention_id);
}

#[test]
fn each_request_says_when_it_began_and_keeps_that_until_it_ends() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let before = unix_ms_now();
    let noticed = applied(replay.apply_agent_state_report(blocked()).unwrap());
    let began = noticed.attention_since_unix_ms.expect("a request is dated");
    assert!((before..=unix_ms_now()).contains(&began));

    // What the provider adds to the same request later doesn't restart it.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let completed = applied(replay.apply_agent_state_report(asks("ls")).unwrap());
    assert_eq!(completed.attention_id, noticed.attention_id);
    assert_eq!(completed.attention_since_unix_ms, Some(began));

    let next = applied(replay.apply_agent_state_report(asks("pwd")).unwrap());
    assert_ne!(next.attention_id, noticed.attention_id);
    assert!(next.attention_since_unix_ms.unwrap() > began);

    let resumed = applied(replay.apply_agent_state_report(working()).unwrap());
    assert_eq!(resumed.attention_since_unix_ms, None);
}

#[test]
fn qwen_work_resumes_when_its_program_leaves_the_answered_approval() {
    for (provider, answer) in [("qwen-code", true), ("qwen-code", false), ("codex", true)] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay.observe_direct_agent_launch();
        let identity = ProviderConversationIdentityObservation::new(
            provider,
            "first",
            ProviderConversationIdentitySource::ProviderEvent,
        );
        replay
            .apply_agent_state_report_with_identity(working(), Some(identity))
            .unwrap();
        replay
            .ingest_output(b"\x1b]7501;state=blocked:kind=permission:app=qwen-code\x07")
            .unwrap();
        replay.apply_agent_state_report(blocked()).unwrap();
        if answer {
            replay.record_controller_key_input();
            replay
                .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
                .unwrap();
        }
        assert_eq!(
            replay.agent_runtime_state().unwrap().attention,
            AgentRuntimeAttention::ApprovalRequired
        );
        replay
            .ingest_output(b"\x1b]7501;state=working:app=qwen-code\x07")
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        if provider == "qwen-code" && answer {
            assert_eq!(state.activity, AgentRuntimeActivity::Working);
            assert_eq!(state.attention, AgentRuntimeAttention::None);
            assert_eq!(state.turn_completed_count, 0);
        } else {
            assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
        }
    }
}
