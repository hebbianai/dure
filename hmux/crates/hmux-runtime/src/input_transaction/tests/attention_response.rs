use super::*;
use hmux_host::local_protocol::{
    AgentApprovalChoice, AgentApprovalRequest, AgentStateReportCausality,
};
use hmux_host::terminal_replay::AgentStateReportFold;
use terminal_state_protocol::{AttentionResponseInputIntent, KeyInputIntent};

/// The dialog of the approval `awaiting_approval` raises, `approve Bash:
/// cargo test`, and one for `approve Bash: cargo publish`.
const ITS_DIALOG: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:msg=YXBwcm92ZSBCYXNoOiBjYXJnbyB0ZXN0\x07";
const ANOTHER_DIALOG: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:msg=YXBwcm92ZSBCYXNoOiBjYXJnbyBwdWJsaXNo\x07";

/// A provider that asked to run one command and waits for the answer, with
/// its dialog on the terminal.
fn awaiting_approval() -> (SessionHost, String) {
    let mut host = ready_host(false);
    let working = AgentStateReportObservation {
        activity: AgentRuntimeActivity::Working,
        causality: Some(AgentStateReportCausality {
            sequence: 1,
            work_id: Some("turn-1".into()),
        }),
        ..waiting_report(AgentRuntimeAttention::None, false)
    };
    host.apply_agent_state_report(&fence(), working).unwrap();
    host.ingest_output(&fence(), ITS_DIALOG).unwrap();
    let fold = host
        .apply_agent_state_report(
            &fence(),
            AgentStateReportObservation {
                approval_request: Some(AgentApprovalRequest {
                    tool_name: "Bash".into(),
                    summary: "cargo test".into(),
                    choices: vec![
                        AgentApprovalChoice::Approve,
                        AgentApprovalChoice::ApproveAlways,
                        AgentApprovalChoice::Deny,
                    ],
                    dialog_name: Some("approve Bash: cargo test".into()),
                }),
                causality: Some(AgentStateReportCausality {
                    sequence: 2,
                    work_id: Some("turn-1".into()),
                }),
                ..waiting_report(AgentRuntimeAttention::ApprovalRequired, false)
            },
        )
        .unwrap();
    let AgentStateReportFold::Applied(projection) = fold else {
        panic!("the approval should apply, got {fold:?}");
    };
    (host, projection.attention_id.expect("an approval is named"))
}

fn answer(attention_id: &str, key: &str) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AttentionResponse(
            AttentionResponseInputIntent {
                expected_attention_id: attention_id.into(),
                keys: vec![KeyInputIntent {
                    key: key.into(),
                    code: String::new(),
                    modifiers: 0,
                    repeat: false,
                }],
            },
        )),
    }
}

fn answer_admission(input: &InputIntent) -> InputAdmission {
    InputAdmission::from_validated_structured(
        input.intent.as_ref().unwrap(),
        None,
        false,
        false,
        "claude",
        FencedInputGrants {
            attention_response: true,
            ..FencedInputGrants::default()
        },
    )
    .unwrap()
}

fn apply(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    effect: ControllerInputEffect,
    admission: InputAdmission,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    apply_input_transaction(host, &fence(), scanner, input, effect, admission, |bytes| {
        writes.push(bytes.to_vec());
        PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
    })
    .unwrap()
    .outcome
}

fn apply_answer(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    intent: &InputIntent,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    let effect =
        ControllerInputEffect::from_non_resize_structured(intent.intent.as_ref().unwrap()).unwrap();
    apply(
        host,
        scanner,
        PtyInput::Structured(intent),
        effect,
        answer_admission(intent),
        writes,
    )
}

#[test]
fn an_answer_lands_once_and_leaves_no_draft_behind() {
    let (mut host, attention_id) = awaiting_approval();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    let approve = answer(&attention_id, "1");

    assert_eq!(
        apply_answer(&mut host, &mut scanner, &approve, &mut writes),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, vec![b"1".to_vec()]);
    assert!(
        !host.has_unsubmitted_controller_draft(&fence()).unwrap(),
        "choosing an option types nothing into the prompt"
    );
    // The same card pressed twice, or from a second device, answers nothing.
    assert_eq!(
        apply_answer(&mut host, &mut scanner, &approve, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged)
    );
    assert_eq!(writes.len(), 1);
}

#[test]
fn an_approval_answered_in_the_terminal_refuses_a_stale_card() {
    let (mut host, attention_id) = awaiting_approval();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    assert_eq!(
        apply(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b"\r"),
            ControllerInputEffect::DraftCapable,
            InputAdmission::Ordinary,
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(
        apply_answer(
            &mut host,
            &mut scanner,
            &answer(&attention_id, "1"),
            &mut writes
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged)
    );
    assert_eq!(
        writes,
        vec![b"\r".to_vec()],
        "nothing after the person's answer"
    );
}

/// Every answer is keys for the dialog the request names: none of them is
/// written once the terminal no longer shows it.
#[test]
fn an_answer_is_written_only_over_the_dialog_it_names() {
    for on_the_terminal in [
        ANOTHER_DIALOG,
        b"\x1b]7501;state=blocked:kind=permission\x07",
        b"\x1b]7501;state=working\x07",
        b"\x1b]7501;state=idle\x07",
        b"\x1b]7501;state=clear\x07",
    ] {
        for key in ["1", "2", "Escape"] {
            let (mut host, attention_id) = awaiting_approval();
            host.ingest_output(&fence(), on_the_terminal).unwrap();
            let mut writes = Vec::new();
            assert_eq!(
                apply_answer(
                    &mut host,
                    &mut SubmitScanner::default(),
                    &answer(&attention_id, key),
                    &mut writes
                ),
                InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged),
                "{key} over {on_the_terminal:?}"
            );
            assert!(writes.is_empty());
        }
    }
}

/// The program's readable output is applied before an answer is decided, so a
/// dialog it already replaced takes none.
#[cfg(unix)]
#[test]
fn an_answer_is_decided_on_the_settled_terminal() {
    let admission = answer_admission(&answer("attention-1", "1"));
    assert!(admission.settles_before_write(true, || false));
    assert!(!admission.settles_before_write(false, || true));
}

#[test]
fn focus_reports_do_not_count_as_an_answer() {
    let (mut host, attention_id) = awaiting_approval();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    assert_eq!(
        apply(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b"\x1b[O"),
            ControllerInputEffect::ControlOnly,
            InputAdmission::Ordinary,
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(
        apply_answer(
            &mut host,
            &mut scanner,
            &answer(&attention_id, "1"),
            &mut writes
        ),
        InputTransactionOutcome::Written
    );
}

#[test]
fn an_answer_for_another_attention_or_none_refuses_without_a_byte() {
    let (mut host, _) = awaiting_approval();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    assert_eq!(
        apply_answer(
            &mut host,
            &mut scanner,
            &answer("attention-elsewhere", "1"),
            &mut writes
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged)
    );
    let mut idle = ready_host(false);
    assert_eq!(
        apply_answer(
            &mut idle,
            &mut scanner,
            &answer("attention-1", "1"),
            &mut writes
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged)
    );
    assert!(writes.is_empty());
}

#[test]
fn an_answer_requires_its_negotiated_capability() {
    let intent = answer("attention-1", "1");
    assert_eq!(
        InputAdmission::from_validated_structured(
            intent.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::Targeted),
            true,
            false,
            "claude",
            FencedInputGrants {
                draft_guarded: DraftGuardedInput::TextAndKeys,
                ..FencedInputGrants::default()
            },
        ),
        Err(hmux_runtime_contract::TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY)
    );
}
