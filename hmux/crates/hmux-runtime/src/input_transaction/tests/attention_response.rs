use super::*;
use hmux_host::local_protocol::{
    AgentApprovalChoice, AgentApprovalDialog, AgentApprovalDialogDrawing, AgentApprovalRequest,
    AgentStateReportCausality,
};
use hmux_host::terminal_replay::AgentStateReportFold;
use terminal_state_protocol::{AttentionResponseInputIntent, KeyInputIntent};

mod question_answers;

/// What the program draws and reports to ask for `cargo test`, the approval
/// `awaiting_approval` raises.
fn its_dialog() -> Vec<u8> {
    let (top, request) = ("─".repeat(80), "╌".repeat(80));
    let rows = [
        &*top,
        " Bash command",
        &*request,
        " cargo test",
        &*request,
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " esc to cancel",
    ];
    format!(
        "\x1b[2J\x1b[H{}\x1b[7;2H\
         \x1b]7501;state=blocked:kind=permission:msg=YXBwcm92ZSBCYXNoOiBjYXJnbyB0ZXN0\x07",
        rows.join("\r\n")
    )
    .into_bytes()
}
/// The name of another dialog, `approve Bash: cargo publish`.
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
    host.ingest_output(&fence(), &its_dialog()).unwrap();
    let fold = host
        .apply_agent_state_report(
            &fence(),
            AgentStateReportObservation {
                approval_request: Some(AgentApprovalRequest {
                    tool_name: "Bash".into(),
                    summary: "cargo test".into(),
                    choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
                    whole: true,
                    dialog: Some(AgentApprovalDialog {
                        name: "approve Bash: cargo test".into(),
                        drawing: Some(Box::new(AgentApprovalDialogDrawing {
                            titles: vec!["Bash command".into()],
                            subjects: vec![],
                            lines: vec!["cargo test".into()],
                            more_lines: false,
                            questions: vec!["Do you want to proceed?".into()],
                            first_option: "1. Yes".into(),
                            hint: "esc to cancel".into(),
                            keys: vec!["1".into(), "Escape".into()],
                            always: None,
                        })),
                        terminal_only: false,
                    }),
                    dialog_name: None,
                    always: None,
                    reason: None,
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
                answers: Vec::new(),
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
            attention_response: hmux_runtime_contract::AttentionResponseInput {
                keys: true,
                answers: false,
            },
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
    // As the Unix Host writes it, on a settled read.
    let read = ProgramStatusRead::Settled;
    let mut prepared = PreparedInput::new(host, &fence(), input, effect, admission).unwrap();
    let step = prepared.advance(host, &fence(), scanner, read, |bytes| {
        writes.push(bytes.to_vec());
        PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
    });
    match step.unwrap() {
        InputStep::Complete(transaction) => transaction.outcome,
        InputStep::Pending(_) => panic!("a whole write is complete"),
    }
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
        !host.unsent_text_holds_prompts(&fence()).unwrap(),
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

/// Where the Host can not apply the program's output first, as on Windows, an
/// answer is written only after the program was quiet.
#[test]
fn an_unsettled_answer_is_written_once_the_program_is_quiet() {
    let (mut host, attention_id) = awaiting_approval();
    host.ingest_output(&fence(), b"\x1b[0m").unwrap();
    let intent = answer(&attention_id, "1");
    let effect =
        ControllerInputEffect::from_non_resize_structured(intent.intent.as_ref().unwrap()).unwrap();
    let mut outcome = || {
        apply_input_transaction(
            &mut host,
            &fence(),
            &mut SubmitScanner::default(),
            PtyInput::Structured(&intent),
            effect,
            answer_admission(&intent),
            |bytes| PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(())),
        )
        .unwrap()
        .outcome
    };
    assert_eq!(
        outcome(),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged)
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(outcome(), InputTransactionOutcome::Written);
}

#[test]
fn the_second_option_cannot_encode_another_key() {
    let mut intent = answer("attention-1", "2");
    for (code, expected) in [("Digit2", Some("2")), ("Digit3", None), ("Enter", None)] {
        let Some(input_intent::Intent::AttentionResponse(response)) = &mut intent.intent else {
            unreachable!()
        };
        response.keys[0].code = code.into();
        let InputAdmission::AttentionResponse(answer) = answer_admission(&intent) else {
            unreachable!()
        };
        assert_eq!(answer.key.as_deref(), expected);
    }
}

/// An answer is one key the dialog takes, pressed alone, and none of it goes
/// into a paste that is still open.
#[test]
fn an_answer_is_one_key_of_the_dialog() {
    let refused = InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged);
    let (mut host, attention_id) = awaiting_approval();
    let mut writes = Vec::new();
    let mut scanner = SubmitScanner::default();
    let mut twice = answer(&attention_id, "1");
    let mut chord = twice.clone();
    for (intent, change) in [
        (
            &mut twice,
            (|keys| keys.push(keys[0].clone())) as fn(&mut Vec<KeyInputIntent>),
        ),
        (&mut chord, |keys| keys[0].modifiers = 1),
    ] {
        let Some(input_intent::Intent::AttentionResponse(response)) = &mut intent.intent else {
            unreachable!()
        };
        change(&mut response.keys);
    }
    for (case, intent) in [
        ("two keys", twice),
        ("a chord", chord),
        ("another option", answer(&attention_id, "2")),
        ("Enter", answer(&attention_id, "Enter")),
    ] {
        let outcome = apply_answer(&mut host, &mut scanner, &intent, &mut writes);
        assert_eq!(outcome, refused, "{case}");
    }
    // A paste that began before the approval was raised.
    let paste = PtyInput::Bytes(b"\x1b[200~half");
    let effect = ControllerInputEffect::DraftCapable;
    let mut elsewhere = ready_host(true);
    let admission = InputAdmission::Ordinary;
    apply(
        &mut elsewhere,
        &mut scanner,
        paste,
        effect,
        admission,
        &mut Vec::new(),
    );
    let deny = answer(&attention_id, "Escape");
    assert_eq!(
        apply_answer(&mut host, &mut scanner, &deny, &mut writes),
        refused
    );
    scanner.reset();
    assert_eq!(
        apply_answer(&mut host, &mut scanner, &deny, &mut writes),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, vec![b"\x1b".to_vec()]);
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
        // The program still reports it, under something else it drew.
        b"\x1b[2J\x1b[HSelect model",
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
                draft_guarded: DraftGuardedInput::Granted(
                    hmux_runtime_contract::DraftGuardExtensions {
                        keys: true,
                        over_draft: true,
                    }
                ),
                ..FencedInputGrants::default()
            },
        ),
        Err(hmux_runtime_contract::TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY)
    );
}

/// Claude Code drops a key typed into a dialog it drew moments before. An
/// answer that comes then waits, within its budget, until the dialog has
/// taken answers for `APPROVAL_ANSWER_DELAY`, and is decided again under the
/// writer. One whose wait ran out was not written for that dialog.
#[cfg(unix)]
#[test]
fn an_answer_to_a_dialog_drawn_a_moment_ago_waits_for_it() {
    use crate::agent_prompt_admission::AgentPromptWaitOutcome;
    use hmux_host::terminal_replay::APPROVAL_ANSWER_DELAY;

    let before = std::time::Instant::now();
    let (mut host, attention_id) = awaiting_approval();
    let admission = answer_admission(&answer(&attention_id, "1"));
    assert_eq!(admission.host_wait(), Some(2 * APPROVAL_ANSWER_DELAY));
    let ready_at = admission.answer_ready_at(&host, &fence()).unwrap();
    assert!(before + APPROVAL_ANSWER_DELAY <= ready_at);
    let response = hmux_host::terminal_replay::AttentionResponse {
        expected_attention_id: attention_id,
        key: Some("1".into()),
        arrived_at: before,
    };
    assert!(
        host.attention_response_waits(&fence(), &response, before)
            .unwrap()
    );
    assert!(
        !host
            .attention_response_waits(&fence(), &response, ready_at)
            .unwrap()
    );
    let (reason, _) =
        admission.wait_refusal(&mut host, &fence(), AgentPromptWaitOutcome::TimedOut, false);
    assert_eq!(reason, OperationReceiptReason::AttentionChanged);
}
