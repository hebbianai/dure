use super::*;
use hmux_host::terminal_replay::AgentPromptKey;
use std::time::Instant;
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
    assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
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
    assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());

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
    assert!(host.unsent_text_holds_prompts(&fence()).unwrap());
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
                draft_guarded: DraftGuardedInput::Granted(
                    hmux_runtime_contract::DraftGuardExtensions {
                        keys: true,
                        over_draft: true,
                    }
                ),
                attention_response: hmux_runtime_contract::AttentionResponseInput {
                    keys: true,
                    answers: false,
                },
                ..FencedInputGrants::default()
            },
        ),
        Err(hmux_runtime_contract::TERMINAL_DRAFT_RESOLUTION_INPUT_CAPABILITY)
    );
}

/// What the Host publishes beside the held message for the text typed as
/// legacy bytes: the draft, when it offers one.
fn published_draft(bytes: &[u8]) -> (SessionHost, SubmitScanner, Option<u64>) {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    type_bytes(&mut host, &mut scanner, bytes, &mut Vec::new());
    let held = host
        .hold_agent_prompt(&fence(), AgentPromptKey::of(b"Dure inbox message: 0123"))
        .unwrap()
        .expect("the held message is published")
        .held_prompts
        .expect("the held count is published");
    (host, scanner, held.draft.map(|draft| draft.revision))
}

#[test]
fn a_key_that_inserts_nothing_retires_the_draft_until_the_person_edits() {
    // Ctrl+C, Escape (a vim-mode line editor's normal mode, where Backspace
    // only moves the cursor) and Delete, each its own legacy frame.
    for key in [b"\x03".as_slice(), b"\x1b", b"\x1b[3~"] {
        let (mut host, mut scanner, revision) = held_behind(b"ship it");
        let mut writes = Vec::new();
        type_bytes(&mut host, &mut scanner, key, &mut writes);
        for resolution in [DraftResolution::Clear, DraftResolution::Submit] {
            let refused = decide(
                &mut host,
                &mut scanner,
                &decision(revision, resolution),
                &mut writes,
            );
            assert_eq!(
                refused.outcome,
                InputTransactionOutcome::NotWritten(OperationReceiptReason::DraftChanged),
                "{key:?} {}",
                resolution.as_str_name()
            );
        }
        assert_eq!(writes, vec![key.to_vec()], "nothing after the key");
        assert!(host.unsent_text_holds_prompts(&fence()).unwrap());

        // Typing again offers the edited draft under a new revision.
        let edited = write(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b"!"),
            ControllerInputEffect::DraftCapable,
            InputAdmission::Ordinary,
            &mut writes,
        );
        let draft = edited
            .runtime_state
            .and_then(|state| state.held_prompts)
            .and_then(|held| held.draft)
            .expect("an edit offers the draft again");
        assert_eq!(draft.preview, "ship it!");
        assert_ne!(draft.revision, revision);
    }
}

#[test]
fn a_draft_send_would_not_submit_or_clear_would_not_bound_is_not_offered() {
    let (mut host, mut scanner, revision) = published_draft(b"on the next line \\");
    assert_eq!(revision, None, "backslash and Enter insert a newline");
    let mut writes = Vec::new();
    let refused = decide(
        &mut host,
        &mut scanner,
        &decision(1, DraftResolution::Submit),
        &mut writes,
    );
    assert_eq!(
        refused.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::DraftChanged)
    );
    assert!(writes.is_empty());

    let limit = hmux_host::terminal_replay::MAX_RESOLVABLE_DRAFT_CHARS;
    let (_, _, revision) = published_draft("x".repeat(limit + 1).as_bytes());
    assert_eq!(
        revision, None,
        "past the bound, Clear would be a huge write"
    );
    let (_, _, revision) = published_draft("x".repeat(limit).as_bytes());
    assert!(revision.is_some());
}

/// An empty prompt whose line editor draws a suggestion faint after the
/// cursor, and the same line once a key accepted it.
const SUGGESTION_SHOWN: &[u8] = b"\x1b[H\x1b[2J> \x1b[2mrun the release checks\x1b[0m\x1b[1;3H";
const SUGGESTION_ACCEPTED: &[u8] = b"\x1b[H\x1b[2J> run the release checks";
/// An empty prompt with a placeholder drawn just like a suggestion, which no
/// key accepts.
const PLACEHOLDER_SHOWN: &[u8] =
    b"\x1b[H\x1b[2J> \x1b[2mTry \"fix the flaky test\"\x1b[0m\x1b[1;3H";

/// The Host's periodic tick, once the program had time to draw the last
/// key and the Host reads the line.
fn settle(host: &mut SessionHost) -> Option<AgentRuntimeStateProjection> {
    host.expire_agent_runtime_state(&fence(), Instant::now() + Duration::from_secs(2))
        .unwrap()
}

fn structured_key(name: &str) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::Key(
            terminal_state_protocol::KeyInputIntent {
                key: name.into(),
                code: name.into(),
                modifiers: 0,
                repeat: false,
            },
        )),
    }
}

/// `key` pressed at a prompt showing `screen`, as a person's ordinary input.
fn press_over(screen: &[u8], key: PtyInput<'_>) -> (SessionHost, SubmitScanner) {
    let effect = match &key {
        PtyInput::Structured(intent) => {
            ControllerInputEffect::from_non_resize_structured(intent.intent.as_ref().unwrap())
                .unwrap()
        }
        PtyInput::Bytes(_) => ControllerInputEffect::DraftCapable,
    };
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    host.ingest_output(&fence(), screen).unwrap();
    let pressed = write(
        &mut host,
        &mut scanner,
        key,
        effect,
        InputAdmission::Ordinary,
        &mut Vec::new(),
    );
    assert_eq!(pressed.outcome, InputTransactionOutcome::Written);
    (host, scanner)
}

#[test]
fn a_suggestion_accepted_in_the_terminal_is_cleared_as_the_screen_shows_it() {
    let tab = structured_key("Tab");
    let right = structured_key("ArrowRight");
    let keys = [
        ("typed Tab", PtyInput::Bytes(b"\t")),
        ("typed Right", PtyInput::Bytes(b"\x1b[C")),
        ("typed application-mode Right", PtyInput::Bytes(b"\x1bOC")),
        ("Tab", PtyInput::Structured(&tab)),
        ("ArrowRight", PtyInput::Structured(&right)),
    ];
    for (label, key) in keys {
        let (mut host, mut scanner) = press_over(SUGGESTION_SHOWN, key);
        assert!(
            host.unsent_text_holds_prompts(&fence()).unwrap(),
            "{label}: the accepted text holds automation back"
        );
        host.hold_agent_prompt(&fence(), AgentPromptKey::of(b"Dure inbox message: 0123"))
            .unwrap();
        host.ingest_output(&fence(), SUGGESTION_ACCEPTED).unwrap();
        let revision = settle(&mut host)
            .and_then(|state| state.held_prompts?.draft)
            .expect("the accepted text is offered once drawn")
            .revision;

        let mut writes = Vec::new();
        let cleared = decide(
            &mut host,
            &mut scanner,
            &decision(revision, DraftResolution::Clear),
            &mut writes,
        );
        assert_eq!(cleared.outcome, InputTransactionOutcome::Written, "{label}");
        assert_eq!(
            writes,
            vec![b"\x7f".repeat("run the release checks".len())],
            "{label}: one Backspace a character it showed"
        );
        assert_eq!(
            cleared
                .runtime_state
                .expect("the release is published")
                .held_prompts,
            None,
            "{label}"
        );
        assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
    }
}

#[test]
fn a_key_that_leaves_faint_text_unaccepted_holds_nothing_once_drawn() {
    // Right over a placeholder, and Tab over one, put nothing on the line:
    // once the program had time to draw the key, the line reads empty.
    let tab = structured_key("Tab");
    let right = structured_key("ArrowRight");
    let keys = [
        ("typed Right", PtyInput::Bytes(b"\x1b[C")),
        ("ArrowRight", PtyInput::Structured(&right)),
        ("typed Tab", PtyInput::Bytes(b"\t")),
        ("Tab", PtyInput::Structured(&tab)),
    ];
    for (label, key) in keys {
        let (mut host, _) = press_over(PLACEHOLDER_SHOWN, key);
        host.hold_agent_prompt(&fence(), AgentPromptKey::of(b"Dure inbox message: 0123"))
            .unwrap();
        let settled = settle(&mut host).expect("the release is published");
        assert_eq!(settled.held_prompts, None, "{label}");
        assert!(
            !host.unsent_text_holds_prompts(&fence()).unwrap(),
            "{label}"
        );
    }
}

#[test]
fn end_and_right_with_nothing_to_accept_insert_nothing() {
    let end = structured_key("End");
    let keys = [
        // No line editor accepts a suggestion with End.
        ("typed End", SUGGESTION_SHOWN, PtyInput::Bytes(b"\x1b[F")),
        (
            "typed application-mode End",
            SUGGESTION_SHOWN,
            PtyInput::Bytes(b"\x1bOF"),
        ),
        ("End", SUGGESTION_SHOWN, PtyInput::Structured(&end)),
        // Nothing faint after the cursor.
        (
            "typed Right at a bare prompt",
            b"\x1b[H\x1b[2J> ".as_slice(),
            PtyInput::Bytes(b"\x1b[C"),
        ),
    ];
    for (label, screen, key) in keys {
        let (host, _) = press_over(screen, key);
        assert!(
            !host.unsent_text_holds_prompts(&fence()).unwrap(),
            "{label}"
        );
    }
}
