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

fn editor_host(provider: &str, bracketed: bool) -> SessionHost {
    let mut host = host(bracketed);
    host.observe_provider_conversation_identity(
        &fence(),
        ProviderConversationIdentityObservation::new(
            provider,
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
    host
}

fn qwen_host() -> SessionHost {
    let mut host = editor_host("qwen-code", true);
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

fn existing_qwen_prompt(text: &[u8]) -> InputIntent {
    editor_prompt("qwen-code", text)
}

fn editor_prompt(provider: &str, text: &[u8]) -> InputIntent {
    let mut input = existing_prompt(text, "conversation-1");
    let Some(input_intent::Intent::AgentPrompt(prompt)) = &mut input.intent else {
        unreachable!()
    };
    let Some(agent_prompt_input_intent::Target::ExistingConversation(target)) = &mut prompt.target
    else {
        unreachable!()
    };
    target.expected_provider_id = provider.into();
    input
}

#[test]
fn a_qwen_prompt_completes_only_after_its_enter_is_written() {
    for (person, limit) in [(false, false), (true, false), (true, true)] {
        let mut host = qwen_host();
        if limit {
            host.apply_agent_state_report(
                &fence(),
                AgentStateReportObservation {
                    turn_failure: Some(AgentTurnFailure::RateLimit),
                    ..waiting_report(AgentRuntimeAttention::Error, false)
                },
            )
            .unwrap();
        }
        let mut scanner = SubmitScanner::default();
        let text = "x".repeat(3000);
        let input = existing_qwen_prompt(text.as_bytes());
        let mut prepared = PreparedInput::new(
            &mut host,
            &fence(),
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            admission(&input),
        )
        .unwrap()
        .with_input_actor(person.then_some(hmux_host::local_protocol::InputActor::Person));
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
        host.apply_agent_state_report(
            &fence(),
            AgentStateReportObservation {
                activity: AgentRuntimeActivity::Working,
                ..waiting_report(AgentRuntimeAttention::None, false)
            },
        )
        .unwrap();
        host.apply_agent_state_report(&fence(), waiting_report(AgentRuntimeAttention::None, true))
            .unwrap();
        let state = host
            .current_snapshot(hmux_host::local_protocol::ScreenSnapshotProfile::Full)
            .unwrap()
            .agent_runtime_state
            .unwrap();
        assert_eq!(state.last_turn_by_person, person);
    }
}

#[test]
fn an_unrecognised_qwen_editor_refuses_a_large_message_before_the_first_byte() {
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
    let step = prepared
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |_| panic!("a refused paste must write nothing"),
        )
        .unwrap();
    assert!(matches!(
        step,
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft),
            admitted_agent_runtime_revision: None,
            ..
        })
    ));
    assert!(!scanner.is_in_paste());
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
    let short = draft_guarded(b"short", true);
    assert_eq!(
        write(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&short),
            guarded_admission(&short),
            &mut bytes
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(bytes, [b"\x1b[200~short\x1b[201~\r".to_vec()]);
}

#[test]
fn an_unreadable_qwen_editor_refuses_the_prompt_without_publishing_a_hold() {
    let mut host = qwen_host();
    host.ingest_output(&fence(), b"\x1b[2J\x1b[Hunknown")
        .unwrap();
    let mut scanner = SubmitScanner::default();
    let input = existing_qwen_prompt(&vec![b'x'; 3000]);
    for _ in 0..2 {
        let result = apply_input_transaction_with_actor(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            admission(&input),
            Some(hmux_host::local_protocol::InputActor::Person),
            |_| panic!("the entire prompt must remain retryable"),
        )
        .unwrap();
        assert_eq!(
            result.outcome,
            InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
        );
        assert_eq!(result.admitted_agent_runtime_revision, None);
        let current = host
            .current_snapshot(hmux_host::local_protocol::ScreenSnapshotProfile::Full)
            .unwrap()
            .agent_runtime_state
            .unwrap();
        assert_eq!(current.held_prompts, None);
        assert!(result.runtime_state.is_none());
        assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
    }
    let rule = "─".repeat(80);
    host.ingest_output(
        &fence(),
        format!("\x1b[H\x1b[2J{rule}\r\n>   Message\r\n{rule}\x1b[2;3H").as_bytes(),
    )
    .unwrap();
    host.expire_agent_runtime_state(&fence(), Instant::now() + LATER)
        .unwrap();
    assert!(
        host.current_snapshot(hmux_host::local_protocol::ScreenSnapshotProfile::Full)
            .unwrap()
            .agent_runtime_state
            .unwrap()
            .held_prompts
            .is_none()
    );
}

#[test]
fn a_real_qwen_draft_still_publishes_the_large_prompt_it_holds() {
    let mut host = qwen_host();
    let mut scanner = SubmitScanner::default();
    assert_eq!(
        write(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b"mine"),
            InputAdmission::Ordinary,
            &mut Vec::new(),
        ),
        InputTransactionOutcome::Written
    );
    let input = existing_qwen_prompt(&vec![b'x'; 3000]);
    let result = apply_input_transaction_with_actor(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        Some(hmux_host::local_protocol::InputActor::Person),
        |_| panic!("a prompt must not overwrite a draft"),
    )
    .unwrap();
    assert_eq!(
        result.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
    );
    let held = result.runtime_state.unwrap().held_prompts.unwrap();
    assert_eq!(held.count, 1);
    assert!(!held.opened_by_enter);
    assert_eq!(held.draft.unwrap().preview, "mine");
}

#[test]
fn an_override_over_a_qwen_draft_writes_only_a_message_that_takes_its_own_enter() {
    for (text, allowed) in [
        ("short".into(), true),
        ("x".repeat(1001), false),
        ("a\n".repeat(10), false),
    ] {
        let mut host = qwen_host();
        host.ingest_output(&fence(), b"\x1b[2;1H\x1b[2K> mine\x1b[2;7H")
            .unwrap();
        let mut scanner = SubmitScanner::default();
        let input = over_draft(text.as_bytes(), true);
        let mut writes = vec![];
        let outcome = write(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&input),
            guarded_admission(&input),
            &mut writes,
        );
        if allowed {
            assert_eq!(outcome, InputTransactionOutcome::Written);
            assert_eq!(writes, [b"\x1b[200~short\x1b[201~\r".to_vec()]);
        } else {
            assert_eq!(
                outcome,
                InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
            );
            assert!(writes.is_empty());
        }
    }
}

/// Exercise the Windows writer and publication locks with a controlled reader.
/// A read waiting to publish must win even after the label has settled.
#[cfg(windows)]
#[test]
fn windows_waits_for_the_reader_before_enter_and_rechecks_the_restored_editor() {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    let fence = fence();
    let host = Mutex::new(qwen_host());
    let publication = Mutex::new(());
    let pending = AtomicBool::new(false);
    let stopping = AtomicBool::new(false);
    let scanner = Mutex::new(SubmitScanner::default());
    let signal = crate::agent_prompt_admission::AgentPromptAdmissionSignal::default();
    let writer = crate::WindowsInput {
        host: &host,
        structured_publication: &publication,
        output_pending: &pending,
        stopping: &stopping,
        fence: &fence,
        controller_submit: &scanner,
        agent_prompt_admission: &signal,
    };
    let input = draft_guarded(&vec![b'x'; 3000], true);
    let rule = "─".repeat(80);
    let label = format!("\x1b[H{rule}\r\n\x1b[2K> [Pasted Content 3000 chars]\r\n{rule}\x1b[2;30H");
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let task = scope.spawn(|| {
            let mut publishing = Some(publication.lock().unwrap());
            let mut locked = host.lock().unwrap();
            let prepared = PreparedInput::new(
                &mut locked,
                &fence,
                PtyInput::Structured(&input),
                ControllerInputEffect::DraftCapable,
                guarded_admission(&input),
            )
            .unwrap();
            let (_host, result) = writer
                .apply(locked, &mut publishing, prepared, |bytes| {
                    tx.send(bytes.to_vec()).unwrap();
                    PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
                })
                .unwrap();
            assert_eq!(result.unwrap().outcome, InputTransactionOutcome::Written);
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            format!("\x1b[200~{}\x1b[201~", "x".repeat(3000)).as_bytes()
        );
        let draw = |bytes: &[u8]| {
            let _publishing = publication.lock().unwrap();
            host.lock().unwrap().ingest_output(&fence, bytes).unwrap();
        };
        pending.store(true, Ordering::Release);
        draw(label.as_bytes());
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
        draw(b"\x1b[H\x1b[2JWaiting for user confirmation...");
        pending.store(false, Ordering::Release);
        assert!(rx.recv_timeout(Duration::from_millis(350)).is_err());
        // A half-drawn frame may still become a dialog.
        draw(b"\x1b[?2026h");
        draw(label.as_bytes());
        assert!(rx.recv_timeout(Duration::from_millis(160)).is_err());
        draw(b"\x1b[H\x1b[2JWaiting for user confirmation...\x1b[?2026l");
        assert!(rx.recv_timeout(Duration::from_millis(160)).is_err());

        draw(label.as_bytes());
        // Both Qwen versions redraw their spinner about every 80 ms.
        let mut enter = None;
        for tick in 0..12 {
            draw(format!("\x1b[?2026h\x1b[4;1HWorking {tick}\x1b[2;30H\x1b[?2026l").as_bytes());
            if let Ok(bytes) = rx.recv_timeout(Duration::from_millis(80)) {
                enter = Some(bytes);
                break;
            }
        }
        assert_eq!(enter.unwrap(), b"\r");
        task.join().unwrap();
        assert!(rx.try_recv().is_err());
    });
}

const GOOSE: &str =
    "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌ 0% 22/128k\r\n> \x1b[2mEnter to send · Ctrl+J newline\x1b[0m\r\x1b[2C";
const HERMES: &str = "\x1b[23;1H ─ ready │ gpt 4o │ 1s │ voice off\r\n ❯ ";

#[test]
fn goose_and_hermes_refuse_before_any_byte_without_an_open_empty_editor() {
    for (provider, screen, bracketed) in [
        ("goose", GOOSE, false),
        ("goose", "OK2", true),
        ("goose", "> ", true),
        ("hermes", HERMES, false),
        (
            "hermes",
            "\x1b[23;1H ─ summoning hermes… │  │ voice off\r\n ❯ ",
            true,
        ),
        ("hermes", "unknown", true),
    ] {
        let mut host = editor_host(provider, bracketed);
        host.ingest_output(&fence(), screen.as_bytes()).unwrap();
        for input in [
            draft_guarded(b"hello", true),
            over_draft(b"hello", true),
            editor_prompt(provider, b"hello"),
        ] {
            let prompt = matches!(input.intent, Some(input_intent::Intent::AgentPrompt(_)));
            let check = if prompt {
                admission(&input)
            } else {
                guarded_admission(&input)
            };
            let result = apply_input_transaction_with_actor(
                &mut host,
                &fence(),
                &mut SubmitScanner::default(),
                PtyInput::Structured(&input),
                ControllerInputEffect::DraftCapable,
                check,
                None,
                |_| panic!("no bytes before {provider} is ready"),
            )
            .unwrap();
            assert_eq!(
                result.outcome,
                InputTransactionOutcome::NotWritten(if prompt {
                    OperationReceiptReason::AgentRuntimeChanged
                } else {
                    OperationReceiptReason::UnsubmittedDraft
                })
            );
            assert!(result.admitted_agent_runtime_revision.is_none());
            assert!(result.runtime_state.is_none());
            assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
        }
    }
}

#[test]
fn goose_rechecks_paste_mode_at_the_first_byte_and_keeps_the_submit_together() {
    let mut host = editor_host("goose", true);
    host.ingest_output(&fence(), GOOSE.as_bytes()).unwrap();
    let input = draft_guarded(b"hello", true);
    let mut pending = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        guarded_admission(&input),
    )
    .unwrap();
    host.ingest_output(&fence(), b"\x1b[?2004l").unwrap();
    let mut scanner = SubmitScanner::default();
    let step = pending
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |_| panic!("Goose has left raw mode"),
        )
        .unwrap();
    assert!(matches!(
        step,
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft),
            ..
        })
    ));
    host.ingest_output(&fence(), b"\x1b[?2004h").unwrap();
    let mut bytes = vec![];
    let result = pending
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |b| {
                bytes.push(b.to_vec());
                PtyWriteOutcome::from_progress(b.len(), b.len(), Ok(()))
            },
        )
        .unwrap();
    assert!(matches!(
        result,
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Written,
            ..
        })
    ));
    assert_eq!(bytes, [b"\x1b[200~hello\x1b[201~\r".to_vec()]);
}

#[test]
fn hermes_keeps_one_transaction_across_the_body_and_the_settled_enter() {
    for input in [
        draft_guarded(b"hello", true),
        editor_prompt("hermes", b"hello"),
    ] {
        let mut host = editor_host("hermes", true);
        host.ingest_output(&fence(), HERMES.as_bytes()).unwrap();
        let check = if matches!(input.intent, Some(input_intent::Intent::AgentPrompt(_))) {
            admission(&input)
        } else {
            guarded_admission(&input)
        };
        let mut pending = PreparedInput::new(
            &mut host,
            &fence(),
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            check,
        )
        .unwrap();
        let mut scanner = SubmitScanner::default();
        let mut bytes = vec![];
        let mut write = |b: &[u8]| {
            bytes.push(b.to_vec());
            PtyWriteOutcome::from_progress(b.len(), b.len(), Ok(()))
        };
        let step = pending
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                &mut write,
            )
            .unwrap();
        assert!(matches!(step, InputStep::Pending(None)));
        host.ingest_output(&fence(), b"hello").unwrap();
        std::thread::sleep(Duration::from_millis(160));
        let step = pending
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Unsettled,
                |_| panic!("reader still publishing"),
            )
            .unwrap();
        assert!(matches!(step, InputStep::Pending(None)));
        let step = pending
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                &mut write,
            )
            .unwrap();
        assert!(matches!(
            step,
            InputStep::Complete(InputTransaction {
                outcome: InputTransactionOutcome::Written,
                ..
            })
        ));
        assert_eq!(bytes, [b"\x1b[200~hello\x1b[201~".to_vec(), b"\r".to_vec()]);
        assert!(
            !host
                .claim_resubmit(&fence(), Instant::now() + LATER)
                .unwrap()
        );
    }
}

#[test]
fn an_unpublished_frame_stops_the_first_byte_even_over_a_visible_empty_editor() {
    for (provider, screen) in [("goose", GOOSE), ("hermes", HERMES)] {
        let mut host = editor_host(provider, true);
        host.ingest_output(&fence(), screen.as_bytes()).unwrap();
        let input = draft_guarded(b"hello", true);
        let mut pending = PreparedInput::new(
            &mut host,
            &fence(),
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            guarded_admission(&input),
        )
        .unwrap();
        let step = pending
            .advance(
                &mut host,
                &fence(),
                &mut SubmitScanner::default(),
                ProgramStatusRead::Unsettled,
                |_| panic!("a pending redraw could be a dialog"),
            )
            .unwrap();
        assert!(matches!(
            step,
            InputStep::Complete(InputTransaction {
                outcome: InputTransactionOutcome::NotWritten(
                    OperationReceiptReason::UnsubmittedDraft
                ),
                ..
            })
        ));
    }
}

#[test]
fn a_python_hermes_launch_can_finish_a_guarded_paste_without_a_process_report() {
    let mut host = host(true);
    host.observe_provider_start(
        &fence(),
        Some(hmux_host::local_protocol::AgentProvider::Hermes),
        None,
    )
    .unwrap();
    assert!(
        host.input_reserved_within(&fence(), hmux_host::terminal_replay::DraftGuardScope::Whole)
            .unwrap()
    );
    assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
    host.ingest_output(&fence(), HERMES.as_bytes()).unwrap();
    let input = draft_guarded(b"hello", true);
    let mut pending = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        guarded_admission(&input),
    )
    .unwrap();
    let mut scanner = SubmitScanner::default();
    let step = pending
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                assert_eq!(bytes, b"\x1b[200~hello\x1b[201~");
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            },
        )
        .unwrap();
    assert!(matches!(step, InputStep::Pending(None)));
    host.ingest_output(&fence(), b"hello").unwrap();
    std::thread::sleep(Duration::from_millis(160));
    let step = pending
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                assert_eq!(bytes, b"\r");
                PtyWriteOutcome::from_progress(1, 1, Ok(()))
            },
        )
        .unwrap();
    assert!(matches!(
        step,
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Written,
            runtime_state: None,
            ..
        })
    ));
}
