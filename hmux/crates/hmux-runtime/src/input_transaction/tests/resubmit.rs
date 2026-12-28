//! The Host's own Enter for a sender whose Enter the program never read, a
//! fresh brief's (#2360) or that of a message left on the line (#4487): one
//! Enter and never the text, written only while the text still waits on that
//! Enter alone.
use super::*;
use std::time::{Duration, Instant};

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
/// Past any wait the Host makes before it claims the brief's Enter.
const LATER: Duration = Duration::from_secs(30);

fn write(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    admission: InputAdmission,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    apply_input_transaction(
        host,
        &fence(),
        scanner,
        input,
        ControllerInputEffect::DraftCapable,
        admission,
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap()
    .outcome
}

fn writes_the_hosts_enter(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    let enter = crate::resubmit::enter();
    write(
        host,
        scanner,
        PtyInput::Structured(&enter),
        InputAdmission::Resubmit,
        writes,
    )
}

/// The brief reached a provider that reported itself ready before its
/// prompt took keys; the prompt then came up at rest.
fn brief_before_the_prompt() -> (SessionHost, SubmitScanner) {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let brief = fresh_prompt(b"ship it");
    let mut writes = Vec::new();
    assert_eq!(
        write(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&brief),
            admission(&brief),
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, [b"ship it\r".to_vec()]);
    host.ingest_output(&fence(), IDLE).unwrap();
    (host, scanner)
}

#[test]
fn the_hosts_enter_for_a_brief_is_one_enter_written_once() {
    let (mut host, mut scanner) = brief_before_the_prompt();
    let mut writes = Vec::new();
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged),
        "nothing is written before the Host claims it"
    );
    assert!(
        host.claim_resubmit(&fence(), Instant::now() + LATER)
            .unwrap()
    );
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, [b"\r".to_vec()]);
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert!(
        !host
            .claim_resubmit(&fence(), Instant::now() + 2 * LATER)
            .unwrap()
    );
    assert_eq!(
        writes,
        [b"\r".to_vec()],
        "the brief's Enter is written once"
    );
}

#[test]
fn the_persons_key_after_the_claim_keeps_the_hosts_enter_out() {
    let (mut host, mut scanner) = brief_before_the_prompt();
    assert!(
        host.claim_resubmit(&fence(), Instant::now() + LATER)
            .unwrap()
    );
    let mut writes = Vec::new();
    assert_eq!(
        write(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b" now"),
            InputAdmission::Ordinary,
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(
        writes_the_hosts_enter(&mut host, &mut scanner, &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert_eq!(writes, [b" now".to_vec()]);
}

fn qwen_host() -> SessionHost {
    let mut host = host(true);
    host.observe_provider_conversation_identity(
        &fence(),
        ProviderConversationIdentityObservation::new(
            "qwen-code",
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ),
    )
    .unwrap();
    host.observe_agent_runtime_state(
        &fence(),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    )
    .unwrap();
    let rule = "─".repeat(80);
    host.ingest_output(
        &fence(),
        format!("\x1b[?25h{rule}\r\n>   Type your message or @path/to/file\r\n{rule}\x1b[2;3H")
            .as_bytes(),
    )
    .unwrap();
    host
}

#[test]
fn a_collapsed_paste_is_not_a_written_submit() {
    for (text, collapsed) in [
        ("😀".repeat(1000), false),
        ("😀".repeat(1001), true),
        ("a\n".repeat(9), false),
        ("a\n".repeat(10), true),
    ] {
        let mut host = qwen_host();
        let mut scanner = SubmitScanner::default();
        let input = draft_guarded(text.as_bytes(), true);
        let mut prepared = PreparedInput::new(
            &mut host,
            &fence(),
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            guarded_admission(&input),
        )
        .unwrap();
        let step = prepared
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |bytes| {
                    let end = if collapsed { "" } else { "\r" };
                    assert_eq!(
                        std::str::from_utf8(bytes).unwrap(),
                        format!("\x1b[200~{text}\x1b[201~{end}")
                    );
                    PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
                },
            )
            .unwrap();
        if !collapsed {
            assert!(matches!(
                step,
                InputStep::Complete(InputTransaction {
                    outcome: InputTransactionOutcome::Written,
                    ..
                })
            ));
            continue;
        }
        assert!(matches!(step, InputStep::Pending(None)));
        assert!(
            host.input_reserved_within(
                &fence(),
                hmux_host::terminal_replay::DraftGuardScope::Whole
            )
            .unwrap()
        );
        host.record_controller_key_input(&fence()).unwrap();
        let step = prepared
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |_| panic!("a person's key cancelled the Enter"),
            )
            .unwrap();
        assert!(matches!(
            step,
            InputStep::Complete(InputTransaction {
                outcome: InputTransactionOutcome::Failed(OperationReceiptReason::PtyWriteFailed),
                ..
            })
        ));
    }
}

#[test]
fn a_qwen_prompt_completes_only_after_its_enter_is_written() {
    let mut host = qwen_host();
    let mut scanner = SubmitScanner::default();
    let text = "x".repeat(3000);
    let mut input = existing_prompt(text.as_bytes(), "conversation-1");
    let Some(input_intent::Intent::AgentPrompt(prompt)) = &mut input.intent else {
        unreachable!()
    };
    let Some(agent_prompt_input_intent::Target::ExistingConversation(target)) = &mut prompt.target
    else {
        unreachable!()
    };
    target.expected_provider_id = "qwen-code".into();
    let mut prepared = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
    )
    .unwrap();
    let mut writes = Vec::new();
    let mut step = |host: &mut SessionHost| {
        prepared
            .advance(
                host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |bytes| {
                    writes.push(bytes.to_vec());
                    PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
                },
            )
            .unwrap()
    };
    assert!(matches!(step(&mut host), InputStep::Pending(None)));
    let rule = "─".repeat(80);
    host.ingest_output(
        &fence(),
        format!("\x1b[H{rule}\r\n\x1b[2K> [Pasted Content 3000 chars]\r\n{rule}\x1b[2;30H")
            .as_bytes(),
    )
    .unwrap();
    assert!(matches!(step(&mut host), InputStep::Pending(None)));
    std::thread::sleep(Duration::from_millis(120));
    assert!(matches!(
        step(&mut host),
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Written,
            admitted_agent_runtime_revision: Some(_),
            ..
        })
    ));
    assert_eq!(
        writes,
        [
            format!("\x1b[200~{text}\x1b[201~").into_bytes(),
            b"\r".to_vec()
        ]
    );
    assert!(
        !host
            .claim_resubmit(&fence(), Instant::now() + LATER)
            .unwrap()
    );
}

#[test]
fn an_unrecognised_qwen_editor_gets_only_the_paste_and_no_reservation() {
    let mut host = qwen_host();
    host.ingest_output(&fence(), b"\x1b[2J\x1b[Hunknown")
        .unwrap();
    let text = "x".repeat(1001);
    let input = draft_guarded(text.as_bytes(), true);
    let mut prepared = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        guarded_admission(&input),
    )
    .unwrap();
    let mut scanner = SubmitScanner::default();
    let mut bytes = Vec::new();
    let mut step = || {
        prepared
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |slice| {
                    bytes.extend_from_slice(slice);
                    PtyWriteOutcome::from_progress(slice.len(), slice.len(), Ok(()))
                },
            )
            .unwrap()
    };
    assert!(matches!(step(), InputStep::Pending(None)));
    assert!(matches!(
        step(),
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Failed(OperationReceiptReason::PtyWriteFailed),
            ..
        })
    ));
    assert_eq!(bytes, format!("\x1b[200~{text}\x1b[201~").as_bytes());
    assert!(
        !host
            .input_reserved_within(&fence(), hmux_host::terminal_replay::DraftGuardScope::Whole)
            .unwrap()
    );
    assert!(
        !host
            .claim_resubmit(&fence(), Instant::now() + LATER)
            .unwrap()
    );
}
