//! A guarded write over the person's draft (`--ignore-draft`, #2361): it goes
//! over text they typed but have not submitted, and still waits for all else
//! that keeps the keys theirs: an open question or approval prompt, a dialog
//! the program reports, a first-run question and a brief on its way.
use super::*;
use crate::local_protocol::FreshPromptLetGoReason;

const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07";

fn types_a_draft(replay: &mut TerminalReplay) {
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("half a thought"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
}

fn waits(replay: &TerminalReplay) -> (bool, bool) {
    (
        replay.input_reserved_within(DraftGuardScope::Whole),
        replay.input_reserved_within(DraftGuardScope::OverDraft),
    )
}

#[test]
fn a_write_over_the_draft_goes_over_the_persons_text() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    assert_eq!(waits(&replay), (false, false));
    types_a_draft(&mut replay);
    assert!(replay.has_unsubmitted_controller_draft());
    assert_eq!(
        waits(&replay),
        (true, false),
        "a guarded write waits for the draft, one over the draft does not"
    );
    // Text the Host cannot count is a draft too.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert_eq!(waits(&replay), (true, false));
}

#[test]
fn a_write_over_the_draft_waits_for_what_holds_the_keys() {
    // The provider reports an approval prompt it has not moved past.
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            false,
        ))
        .unwrap();
    types_a_draft(&mut replay);
    assert!(replay.has_open_provider_prompt());
    assert_eq!(waits(&replay), (true, true), "an open approval prompt");

    // The program reports a dialog open.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    types_a_draft(&mut replay);
    replay.ingest_output(PERMISSION).unwrap();
    assert!(replay.terminal_dialog_open());
    assert_eq!(waits(&replay), (true, true), "a reported dialog");

    // A first-run question the runtime expects, which the provider shows
    // before it reports anything.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.expect_start(
        Instant::now(),
        super::start_hold::start_behind(
            super::super::start_hold::StartObstacle::FirstRunPrompt,
            super::super::start_hold::StartEnd::ProgramStatus,
        ),
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert_eq!(waits(&replay), (true, true), "the first-run question");

    // A brief on its way.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    assert_eq!(
        replay.hold_fresh_prompt(AgentPromptKey::of(b"the brief")),
        FreshPromptHold::Started
    );
    assert_eq!(waits(&replay), (true, true), "the held brief");
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
    assert_eq!(waits(&replay), (false, false));
}

#[test]
fn an_override_can_join_a_draft_only_when_the_paste_takes_its_own_enter() {
    use super::line_steps::draws;
    use super::paste_submit::{openclaude, qwen, ready};

    for (provider, over_waits) in [("gemini", true), ("openclaude", true), ("qwen-code", false)] {
        let mut replay = ready(provider, 100, false);
        types_a_draft(&mut replay);
        assert_eq!(waits(&replay), (true, over_waits), "{provider} before echo");
    }

    for (provider, frame, over_waits) in [
        ("openclaude", openclaude(100, &["mine"], false, false), true),
        ("qwen-code", qwen(100, true, "mine", false, false), false),
    ] {
        let mut replay = ready(provider, 100, false);
        draws(&mut replay, &frame);
        assert_eq!(
            waits(&replay),
            (true, over_waits),
            "{provider} visible draft"
        );
        if provider == "qwen-code" {
            assert!(replay.deferred_paste("short").is_none());
            for text in ["x".repeat(1001), "x\n".repeat(10)] {
                let paste = replay.deferred_paste(&text).unwrap();
                assert!(replay.record_deferred_paste(paste).is_none());
            }
        }
        replay.ingest_output(PERMISSION).unwrap();
        assert_eq!(waits(&replay), (true, true), "{provider} dialog");
    }
}
