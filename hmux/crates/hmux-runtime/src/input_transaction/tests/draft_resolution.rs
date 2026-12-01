use super::*;
use hmux_host::terminal_replay::AgentPromptKey;
use terminal_state_protocol::{DraftResolution, DraftResolutionInputIntent};

fn write(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    effect: ControllerInputEffect,
    admission: InputAdmission,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransaction {
    apply_input_transaction(host, &fence(), scanner, input, effect, admission, |bytes| {
        writes.push(bytes.to_vec());
        PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
    })
    .unwrap()
}

/// The person's keys typed into the terminal as legacy bytes.
fn type_bytes(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    bytes: &[u8],
    writes: &mut Vec<Vec<u8>>,
) {
    let typed = write(
        host,
        scanner,
        PtyInput::Bytes(bytes),
        ControllerInputEffect::DraftCapable,
        InputAdmission::Ordinary,
        writes,
    );
    assert_eq!(typed.outcome, InputTransactionOutcome::Written);
}

/// A provider waiting at its prompt with `text` its person typed and left
/// unsent, holding one inbox message, and the draft revision shown for it.
fn held_behind(text: &[u8]) -> (SessionHost, SubmitScanner, u64) {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    type_bytes(&mut host, &mut scanner, text, &mut Vec::new());
    let held = host
        .hold_agent_prompt(&fence(), AgentPromptKey::of(b"Dure inbox message: 0123"))
        .unwrap()
        .expect("the held message is published");
    let revision = held
        .held_prompts
        .and_then(|held| held.draft)
        .expect("the counted draft is shown")
        .revision;
    (host, scanner, revision)
}

fn decision(revision: u64, resolution: DraftResolution) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::DraftResolution(
            DraftResolutionInputIntent {
                expected_draft_revision: revision,
                resolution: resolution as i32,
            },
        )),
    }
}

fn decide(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    intent: &InputIntent,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransaction {
    let inner = intent.intent.as_ref().unwrap();
    let admission = InputAdmission::from_validated_structured(
        inner,
        None,
        false,
        false,
        "claude",
        FencedInputGrants {
            draft_resolution: true,
            ..FencedInputGrants::default()
        },
    )
    .unwrap();
    write(
        host,
        scanner,
        PtyInput::Structured(intent),
        ControllerInputEffect::from_non_resize_structured(inner).unwrap(),
        admission,
        writes,
    )
}

#[test]
fn clear_erases_exactly_the_counted_draft_and_releases_what_it_held() {
    let (mut host, mut scanner, revision) = held_behind("fix 사가".as_bytes());
    let mut writes = Vec::new();
    let cleared = decide(
        &mut host,
        &mut scanner,
        &decision(revision, DraftResolution::Clear),
        &mut writes,
    );
    assert_eq!(cleared.outcome, InputTransactionOutcome::Written);
    assert_eq!(writes, vec![b"\x7f".repeat(6)], "one Backspace a character");
    let state = cleared.runtime_state.expect("the release is published");
    assert_eq!(state.held_prompts, None);
    assert!(!host.has_unsubmitted_controller_draft(&fence()).unwrap());
}

#[test]
fn send_submits_the_counted_draft_once_and_releases_what_it_held() {
    let (mut host, mut scanner, revision) = held_behind(b"ship it");
    let mut writes = Vec::new();
    let send = decision(revision, DraftResolution::Submit);
    let sent = decide(&mut host, &mut scanner, &send, &mut writes);
    assert_eq!(sent.outcome, InputTransactionOutcome::Written);
    assert_eq!(writes, vec![b"\r".to_vec()]);
    assert_eq!(
        sent.runtime_state.and_then(|state| state.held_prompts),
        None
    );
    assert!(!host.has_unsubmitted_controller_draft(&fence()).unwrap());

    // The same decision again, from a second window, finds no draft.
    let again = decide(&mut host, &mut scanner, &send, &mut writes);
    assert_eq!(
        again.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::DraftChanged)
    );
    assert_eq!(writes.len(), 1);
}

#[test]
fn a_decision_about_a_draft_the_person_changed_writes_nothing() {
    let (mut host, mut scanner, revision) = held_behind(b"ship it");
    let mut writes = Vec::new();
    type_bytes(&mut host, &mut scanner, b" now", &mut writes);
    for resolution in [DraftResolution::Submit, DraftResolution::Clear] {
        let refused = decide(
            &mut host,
            &mut scanner,
            &decision(revision, resolution),
            &mut writes,
        );
        assert_eq!(
            refused.outcome,
            InputTransactionOutcome::NotWritten(OperationReceiptReason::DraftChanged),
            "{}",
            resolution.as_str_name()
        );
    }
    assert_eq!(writes, vec![b" now".to_vec()]);
    assert!(host.has_unsubmitted_controller_draft(&fence()).unwrap());
}

#[test]
fn a_draft_the_host_cannot_follow_takes_no_decision() {
    let (mut host, mut scanner, revision) = held_behind(b"ship it");
    let mut writes = Vec::new();
    // Left moves the cursor into the line: the Host no longer counts it.
    type_bytes(&mut host, &mut scanner, b"\x1b[D", &mut writes);
    for resolution in [DraftResolution::Submit, DraftResolution::Clear] {
        let refused = decide(
            &mut host,
            &mut scanner,
            &decision(revision, resolution),
            &mut writes,
        );
        assert_eq!(
            refused.outcome,
            InputTransactionOutcome::NotWritten(OperationReceiptReason::DraftChanged),
            "{}",
            resolution.as_str_name()
        );
    }
    assert_eq!(writes, vec![b"\x1b[D".to_vec()]);
}

#[test]
fn a_dialog_the_program_reports_open_takes_no_decision() {
    let (mut host, mut scanner, revision) = held_behind(b"ship it");
    host.ingest_output(&fence(), PROGRAM_BLOCKED).unwrap();
    let mut writes = Vec::new();
    for resolution in [DraftResolution::Submit, DraftResolution::Clear] {
        let refused = decide(
            &mut host,
            &mut scanner,
            &decision(revision, resolution),
            &mut writes,
        );
        assert_eq!(
            refused.outcome,
            InputTransactionOutcome::NotWritten(OperationReceiptReason::DraftChanged),
            "{}",
            resolution.as_str_name()
        );
    }
    assert!(writes.is_empty());

    host.ingest_output(&fence(), PROGRAM_IDLE).unwrap();
    let sent = decide(
        &mut host,
        &mut scanner,
        &decision(revision, DraftResolution::Submit),
        &mut writes,
    );
    assert_eq!(sent.outcome, InputTransactionOutcome::Written);
}

#[test]
fn a_decision_requires_its_negotiated_capability() {
    let intent = decision(1, DraftResolution::Submit);
    assert_eq!(
        InputAdmission::from_validated_structured(
            intent.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::Targeted),
            true,
            true,
            "claude",
            FencedInputGrants {
                draft_guarded: DraftGuardedInput::TextAndKeys,
                attention_response: true,
                ..FencedInputGrants::default()
            },
        ),
        Err(hmux_runtime_contract::TERMINAL_DRAFT_RESOLUTION_INPUT_CAPABILITY)
    );
}
