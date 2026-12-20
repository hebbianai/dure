//! Claude Code's plan review is asked with options of its own, and its
//! adapter names only the dialog it is asked in (`approve plan`). That tells it
//! from the provider's notice of an approval it already described, so a plan
//! asked while another approval waits is raised as soon as its dialog opens
//! (#1664). Surfaces see the approval as before, with nothing of it to show or
//! answer.
use super::offered::counted_dialog_of_2;
use super::*;

const PLAN: &str = "approve plan";

/// The plan review as event `sequence`.
fn plan_event(sequence: u64) -> AgentStateReportObservation {
    let mut asks = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    asks.approval_request = Some(AgentApprovalRequest {
        tool_name: "ExitPlanMode".into(),
        summary: String::new(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        whole: false,
        dialog: Some(AgentApprovalDialog {
            name: PLAN.into(),
            drawing: None,
            terminal_only: true,
        }),
        dialog_name: None,
        always: None,
        reason: None,
    });
    event(sequence, asks)
}

/// The provider's own notice of an approval, as event `sequence`.
fn notice(sequence: u64) -> AgentStateReportObservation {
    event(
        sequence,
        state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            false,
        ),
    )
}

/// The plan waits for the person, and no answer to it is taken from outside
/// the terminal. Its attention's name.
fn assert_plan(replay: &TerminalReplay, case: &str) -> String {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (
            state.activity,
            state.attention,
            state.approval_request.as_deref()
        ),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            None
        ),
        "{case}"
    );
    assert!(replay.has_open_provider_prompt(), "{case}");
    assert_eq!(admission(replay), AgentPromptAdmission::Refused, "{case}");
    let attention_id = state.attention_id.clone().unwrap();
    for key in ["1", "Escape", "Enter"] {
        assert!(!admits(replay, &attention_id, key), "{case}: {key}");
    }
    attention_id
}

#[test]
fn a_plan_asked_while_an_approval_waits_is_raised_as_its_dialog_opens() {
    for (case, between) in [
        ("at once", &[][..]),
        ("after the tool runs", &[WORKING][..]),
    ] {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask(&mut replay, 2);
        let approval = assert_asks(&replay, 2);
        for report in [plan_event(3), notice(4)] {
            replay.apply_agent_state_report(report).unwrap();
            assert_eq!(assert_asks(&replay, 2), approval, "{case}");
        }
        // The approval is answered, and the program shows the plan.
        for output in between {
            replay.ingest_output(output).unwrap();
        }
        replay.ingest_output(&dialog(PLAN)).unwrap();
        assert_ne!(assert_plan(&replay, case), approval, "{case}");
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
    }
}

#[test]
fn a_plan_is_raised_by_its_dialog_and_its_notice_changes_nothing() {
    for (case, dialog_first) in [("dialog first", true), ("report first", false)] {
        let mut replay = in_a_turn();
        if dialog_first {
            replay.ingest_output(&dialog(PLAN)).unwrap();
        }
        replay.apply_agent_state_report(plan_event(2)).unwrap();
        if !dialog_first {
            replay.ingest_output(&dialog(PLAN)).unwrap();
        }
        let plan = assert_plan(&replay, case);
        replay.apply_agent_state_report(notice(3)).unwrap();
        assert_eq!(assert_plan(&replay, case), plan, "{case}");
        replay.ingest_output(IDLE).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Waiting, case);
    }
}

/// Where the program reports no status, nothing says the dialog is on the
/// terminal, and the plan still shows nothing of itself.
#[test]
fn a_plan_shows_nothing_of_itself_where_the_program_reports_no_status() {
    let (mut replay, _) = provider_at_its_prompt();
    replay
        .apply_agent_state_report(event(1, working()))
        .unwrap();
    replay.apply_agent_state_report(plan_event(2)).unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.attention, state.approval_request.as_deref()),
        (AgentRuntimeAttention::ApprovalRequired, None)
    );
}

/// The plan is one of the requests the program counts in the dialog of the
/// approval it waits behind.
#[test]
fn an_approval_whose_dialog_counts_a_plan_behind_it_keeps_its_answers() {
    let mut replay = in_a_turn();
    replay.ingest_output(&counted_dialog_of_2(2)).unwrap();
    ask(&mut replay, 2);
    replay.apply_agent_state_report(plan_event(3)).unwrap();
    replay.ingest_output(&counted_dialog_of_2(2)).unwrap();
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    assert_asks(&replay, 2);
}
