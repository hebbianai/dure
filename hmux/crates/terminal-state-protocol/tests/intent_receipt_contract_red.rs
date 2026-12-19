use prost::Message;
use terminal_state_protocol::{
    AgentPromptInputIntent, DraftGuardedInputIntent, ExistingConversationPromptTarget,
    FreshAgentPromptTarget, InputFailed, InputFailureReason, InputIntent, InputReceipt,
    InputWrittenToPty, KeyInputIntent, MAX_DRAFT_GUARDED_KEYS, MAX_HELD_MESSAGE_SENDER_BYTES,
    MAX_HELD_MESSAGE_SENDERS, ProcessObservedFreshAgentPromptTarget, ResizeAppliedToTerminal,
    ResizeReceipt, TerminalStateRecord, TextInputIntent, WheelAppliedToViewport, WheelReceipt,
    WheelWrittenToPty, agent_prompt_input_intent, decode_record, encode_record,
    encode_record_for_minor, input_intent, input_receipt, resize_receipt, terminal_state_record,
    validate_input_intent, validate_input_receipt, validate_record, validate_resize_receipt,
    validate_wheel_receipt, wheel_receipt,
};

const INPUT_RECEIPT_KIND: u8 = 10;
const RESIZE_RECEIPT_KIND: u8 = 11;

#[derive(Clone, PartialEq, Message)]
struct LegacyAgentPromptInputIntent {
    #[prost(bytes = "vec", tag = "1")]
    utf8: Vec<u8>,
    #[prost(uint32, tag = "2")]
    admission_wait_ms: u32,
}

/// `AgentPromptInputIntent` as every Host from v0.2.29 through v0.2.129
/// decodes it: fields 1-5, before `hold_until_admitted`. The target oneof is
/// one field on the wire, so its three cases read as three optional fields.
#[derive(Clone, PartialEq, Message)]
#[prost(skip_debug)]
struct PreviousAgentPromptInputIntent {
    #[prost(bytes = "vec", tag = "1")]
    utf8: Vec<u8>,
    #[prost(uint32, tag = "2")]
    admission_wait_ms: u32,
    #[prost(message, optional, tag = "3")]
    fresh_agent: Option<FreshAgentPromptTarget>,
    #[prost(message, optional, tag = "4")]
    existing_conversation: Option<ExistingConversationPromptTarget>,
    #[prost(message, optional, tag = "5")]
    process_observed_fresh_agent: Option<ProcessObservedFreshAgentPromptTarget>,
}

/// `ExistingConversationPromptTarget` as every Host before
/// `own_enter_wait_ms` decodes it: fields 1-5.
#[derive(Clone, PartialEq, Message)]
#[prost(skip_debug)]
struct PreviousExistingConversationPromptTarget {
    #[prost(string, tag = "1")]
    expected_provider_id: String,
    #[prost(string, tag = "2")]
    expected_conversation_id: String,
    #[prost(bool, tag = "3")]
    accepts_input_while_working: bool,
    #[prost(uint64, tag = "4")]
    limit_hold_until_unix_ms: u64,
    #[prost(message, optional, tag = "5")]
    held_messages: Option<terminal_state_protocol::HeldMessages>,
}

#[derive(Clone, PartialEq, Message)]
struct FutureInputWrittenToPty {
    #[prost(uint64, optional, tag = "1")]
    input_baseline_output_sequence: Option<u64>,
}

#[derive(Clone, PartialEq, Message)]
struct FutureInputReceipt {
    #[prost(uint64, tag = "1")]
    in_reply_to_record_id: u64,
    #[prost(message, optional, tag = "10")]
    written_to_pty: Option<FutureInputWrittenToPty>,
}

#[derive(Clone, PartialEq, Message)]
struct FutureResizeAppliedToTerminal {
    #[prost(uint32, tag = "1")]
    columns: u32,
    #[prost(uint32, tag = "2")]
    rows: u32,
}

#[derive(Clone, PartialEq, Message)]
struct FutureResizeReceipt {
    #[prost(uint64, tag = "1")]
    in_reply_to_record_id: u64,
    #[prost(message, optional, tag = "10")]
    applied_to_terminal: Option<FutureResizeAppliedToTerminal>,
}

#[derive(Clone, PartialEq, Message)]
struct FutureReceiptRecord {
    #[prost(uint32, tag = "1")]
    schema_minor: u32,
    #[prost(string, tag = "2")]
    terminal_epoch: String,
    #[prost(uint64, tag = "3")]
    through_output_seq: u64,
    #[prost(uint64, tag = "4")]
    state_revision: u64,
    #[prost(message, optional, tag = "19")]
    input_receipt: Option<FutureInputReceipt>,
    #[prost(message, optional, tag = "20")]
    resize_receipt: Option<FutureResizeReceipt>,
}

fn envelope(kind: u8, payload: Vec<u8>) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(20 + payload.len());
    bytes.extend_from_slice(b"TSPB");
    bytes.push(1);
    bytes.push(4);
    bytes.push(kind);
    bytes.push(0);
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&41_u64.to_le_bytes());
    bytes.extend_from_slice(&payload);
    bytes
}

#[test]
fn input_receipt_is_a_correlated_binary_final_outcome() {
    let encoded = envelope(
        INPUT_RECEIPT_KIND,
        FutureReceiptRecord {
            schema_minor: 4,
            terminal_epoch: "terminal-receipt-red".into(),
            through_output_seq: 9,
            state_revision: 7,
            input_receipt: Some(FutureInputReceipt {
                in_reply_to_record_id: 17,
                written_to_pty: Some(FutureInputWrittenToPty {
                    input_baseline_output_sequence: Some(0),
                }),
            }),
            resize_receipt: None,
        }
        .encode_to_vec(),
    );

    let decoded = decode_record(&encoded).expect("binary input receipts must decode");
    let reencoded = encode_record(42, &decoded.record).expect("binary input receipts must encode");
    let future = FutureReceiptRecord::decode(&reencoded[20..]).unwrap();
    let future_receipt = future.input_receipt.unwrap();
    assert_eq!(future_receipt.in_reply_to_record_id, 17);
    assert_eq!(
        future_receipt
            .written_to_pty
            .unwrap()
            .input_baseline_output_sequence,
        Some(0),
    );
}

#[test]
fn input_receipt_baseline_is_optional_and_bounded_by_its_record_high_water() {
    let receipt_record = |input_baseline_output_sequence, through_output_seq| TerminalStateRecord {
        schema_minor: 4,
        terminal_epoch: "terminal-input-baseline".into(),
        through_output_seq,
        state_revision: 1,
        body: Some(terminal_state_record::Body::InputReceipt(InputReceipt {
            in_reply_to_record_id: 17,
            outcome: Some(input_receipt::Outcome::WrittenToPty(InputWrittenToPty {
                input_baseline_output_sequence,
                agent_runtime_revision: None,
            })),
        })),
    };

    validate_record(&receipt_record(None, 0)).expect("older Host receipt remains valid");
    validate_record(&receipt_record(Some(0), 0)).expect("zero baseline is present and valid");
    validate_record(&receipt_record(Some(u64::MAX), u64::MAX))
        .expect("baseline equal to the outer high-water is valid");
    assert!(matches!(
        validate_record(&receipt_record(Some(2), 1)),
        Err(terminal_state_protocol::ProtocolError::InvalidRecord(
            "input receipt write baseline exceeds its output high-water"
        ))
    ));
}

#[test]
fn agent_prompt_receipt_requires_one_complete_nonzero_host_proof() {
    let receipt = |input_baseline_output_sequence, agent_runtime_revision| InputReceipt {
        in_reply_to_record_id: 17,
        outcome: Some(input_receipt::Outcome::WrittenToPty(InputWrittenToPty {
            input_baseline_output_sequence,
            agent_runtime_revision,
        })),
    };

    assert!(validate_input_receipt(&receipt(Some(0), Some(1))).is_ok());
    assert!(validate_input_receipt(&receipt(None, Some(1))).is_err());
    assert!(validate_input_receipt(&receipt(Some(0), Some(0))).is_err());
}

#[test]
fn resize_receipt_carries_the_applied_geometry_without_a_controller_generation() {
    let encoded = envelope(
        RESIZE_RECEIPT_KIND,
        FutureReceiptRecord {
            schema_minor: 4,
            terminal_epoch: "terminal-receipt-red".into(),
            through_output_seq: 9,
            state_revision: 7,
            input_receipt: None,
            resize_receipt: Some(FutureResizeReceipt {
                in_reply_to_record_id: 18,
                applied_to_terminal: Some(FutureResizeAppliedToTerminal {
                    columns: 132,
                    rows: 43,
                }),
            }),
        }
        .encode_to_vec(),
    );

    let decoded = decode_record(&encoded).expect("binary resize receipts must decode");
    let reencoded = encode_record(43, &decoded.record).expect("binary resize receipts must encode");
    let future = FutureReceiptRecord::decode(&reencoded[20..]).unwrap();
    let applied = future.resize_receipt.unwrap().applied_to_terminal.unwrap();
    assert_eq!((applied.columns, applied.rows), (132, 43));
}

#[test]
fn wheel_receipt_names_exactly_one_final_sink_and_intent_sequence() {
    for outcome in [
        wheel_receipt::Outcome::WrittenToPty(WheelWrittenToPty {
            applied_intent_seq: 3,
        }),
        wheel_receipt::Outcome::AppliedToViewport(WheelAppliedToViewport {
            applied_intent_seq: 3,
        }),
    ] {
        let receipt = WheelReceipt {
            in_reply_to_record_id: 19,
            outcome: Some(outcome),
        };
        validate_wheel_receipt(&receipt).unwrap();
        let encoded = encode_record_for_minor(
            5,
            44,
            &TerminalStateRecord {
                schema_minor: 5,
                terminal_epoch: "terminal-wheel-receipt".into(),
                through_output_seq: 9,
                state_revision: 7,
                body: Some(terminal_state_record::Body::WheelReceipt(receipt)),
            },
        )
        .unwrap();
        let decoded = decode_record(&encoded).unwrap();
        let Some(terminal_state_record::Body::WheelReceipt(receipt)) = decoded.record.body else {
            panic!("wheel receipt did not preserve its typed outcome");
        };
        assert_eq!(receipt.in_reply_to_record_id, 19);
        assert!(matches!(
            receipt.outcome,
            Some(
                wheel_receipt::Outcome::WrittenToPty(WheelWrittenToPty {
                    applied_intent_seq: 3,
                }) | wheel_receipt::Outcome::AppliedToViewport(WheelAppliedToViewport {
                    applied_intent_seq: 3,
                })
            )
        ));
    }
}

#[test]
fn receipts_reject_missing_correlation_non_final_states_and_invalid_geometry() {
    assert!(
        validate_input_receipt(&InputReceipt {
            in_reply_to_record_id: 0,
            outcome: Some(input_receipt::Outcome::WrittenToPty(
                terminal_state_protocol::InputWrittenToPty::default(),
            )),
        })
        .is_err()
    );
    assert!(
        validate_input_receipt(&InputReceipt {
            in_reply_to_record_id: 1,
            outcome: None,
        })
        .is_err()
    );
    assert!(
        validate_input_receipt(&InputReceipt {
            in_reply_to_record_id: 1,
            outcome: Some(input_receipt::Outcome::Failed(InputFailed {
                reason: InputFailureReason::Unspecified as i32,
                detail: None,
            })),
        })
        .is_err()
    );
    assert!(
        validate_resize_receipt(&ResizeReceipt {
            in_reply_to_record_id: 1,
            outcome: Some(resize_receipt::Outcome::AppliedToTerminal(
                ResizeAppliedToTerminal {
                    columns: 0,
                    rows: 24,
                },
            )),
        })
        .is_err()
    );
}

#[test]
fn semantic_text_is_utf8_and_key_modifiers_are_bounded_before_transport() {
    assert!(
        validate_input_intent(&InputIntent {
            intent: Some(input_intent::Intent::Text(TextInputIntent {
                utf8: vec![0xff],
            })),
        })
        .is_err()
    );
    assert!(
        validate_input_intent(&InputIntent {
            intent: Some(input_intent::Intent::Key(KeyInputIntent {
                key: "Enter".into(),
                code: "Enter".into(),
                modifiers: 1 << 12,
                repeat: false,
            })),
        })
        .is_err()
    );
}

#[test]
fn fresh_agent_prompt_admission_wait_is_bounded_before_transport() {
    let prompt = |admission_wait_ms, target| InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"ship it".to_vec(),
            admission_wait_ms,
            hold_until_admitted: false,
            target: Some(target),
        })),
    };

    for target in [
        agent_prompt_input_intent::Target::FreshAgent(FreshAgentPromptTarget {}),
        agent_prompt_input_intent::Target::ProcessObservedFreshAgent(
            ProcessObservedFreshAgentPromptTarget {},
        ),
    ] {
        validate_input_intent(&prompt(10_000, target.clone())).unwrap();
        assert!(validate_input_intent(&prompt(10_001, target)).is_err());
    }
}

#[test]
fn fresh_agent_prompt_is_explicit_and_legacy_remains_decodable() {
    let current = AgentPromptInputIntent {
        utf8: b"ship it".to_vec(),
        admission_wait_ms: 0,
        hold_until_admitted: false,
        target: Some(agent_prompt_input_intent::Target::FreshAgent(
            FreshAgentPromptTarget {},
        )),
    };
    let legacy = LegacyAgentPromptInputIntent::decode(current.encode_to_vec().as_slice())
        .expect("an old Host ignores the additive target field");
    assert_eq!(legacy.utf8, current.utf8);
    assert_eq!(legacy.admission_wait_ms, current.admission_wait_ms);
    let process_observed = AgentPromptInputIntent {
        target: Some(
            agent_prompt_input_intent::Target::ProcessObservedFreshAgent(
                ProcessObservedFreshAgentPromptTarget {},
            ),
        ),
        ..current.clone()
    };
    let legacy = LegacyAgentPromptInputIntent::decode(process_observed.encode_to_vec().as_slice())
        .expect("an old Host ignores the additive process-observed target field");
    assert_eq!(legacy.utf8, process_observed.utf8);
    assert_eq!(legacy.admission_wait_ms, process_observed.admission_wait_ms);
    validate_input_intent(&InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"ship it".to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: None,
        })),
    })
    .expect("the legacy capability boundary owns target-less normalization");
}

#[test]
fn a_held_fresh_prompt_decodes_on_hosts_that_predate_the_hold() {
    for target in [
        agent_prompt_input_intent::Target::FreshAgent(FreshAgentPromptTarget {}),
        agent_prompt_input_intent::Target::ProcessObservedFreshAgent(
            ProcessObservedFreshAgentPromptTarget {},
        ),
    ] {
        let held = AgentPromptInputIntent {
            utf8: b"ship it".to_vec(),
            admission_wait_ms: 10_000,
            hold_until_admitted: true,
            target: Some(target.clone()),
        };
        let previous = PreviousAgentPromptInputIntent::decode(held.encode_to_vec().as_slice())
            .expect("an older Host ignores the additive hold field");
        assert_eq!(previous.utf8, held.utf8);
        assert_eq!(previous.admission_wait_ms, held.admission_wait_ms);
        // The older Host reads the same fresh target and waits its bounded wait.
        let process_observed = matches!(
            target,
            agent_prompt_input_intent::Target::ProcessObservedFreshAgent(_)
        );
        assert_eq!(previous.fresh_agent.is_some(), !process_observed);
        assert_eq!(
            previous.process_observed_fresh_agent.is_some(),
            process_observed
        );
        assert!(previous.existing_conversation.is_none());
        // Re-encoded by that Host, nothing of the hold is left.
        let unheld = AgentPromptInputIntent {
            hold_until_admitted: false,
            ..held.clone()
        };
        assert_eq!(previous.encode_to_vec(), unheld.encode_to_vec());
    }
}

#[test]
fn only_a_fresh_prompt_may_be_held_for_its_start() {
    let prompt = |target| InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"ship it".to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: true,
            target,
        })),
    };
    validate_input_intent(&prompt(Some(
        agent_prompt_input_intent::Target::FreshAgent(FreshAgentPromptTarget {}),
    )))
    .unwrap();
    validate_input_intent(&prompt(Some(
        agent_prompt_input_intent::Target::ProcessObservedFreshAgent(
            ProcessObservedFreshAgentPromptTarget {},
        ),
    )))
    .unwrap();
    assert!(
        validate_input_intent(&prompt(Some(
            agent_prompt_input_intent::Target::ExistingConversation(
                ExistingConversationPromptTarget {
                    expected_provider_id: "claude".into(),
                    expected_conversation_id: "conversation-1".into(),
                    ..ExistingConversationPromptTarget::default()
                },
            ),
        )))
        .is_err()
    );
}

#[test]
fn existing_conversation_prompt_requires_an_exact_non_waiting_target() {
    let prompt = |admission_wait_ms, provider: &str, conversation: &str| InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"continue".to_vec(),
            admission_wait_ms,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(
                ExistingConversationPromptTarget {
                    expected_provider_id: provider.into(),
                    expected_conversation_id: conversation.into(),
                    accepts_input_while_working: false,
                    limit_hold_until_unix_ms: 0,
                    held_messages: None,
                    own_enter_wait_ms: 0,
                },
            )),
        })),
    };

    validate_input_intent(&prompt(0, "codex", "conversation-1")).unwrap();
    validate_input_intent(&prompt(0, &"p".repeat(256), "conversation-1")).unwrap();
    assert!(validate_input_intent(&prompt(0, &"p".repeat(257), "conversation-1")).is_err());
    assert!(validate_input_intent(&prompt(1, "codex", "conversation-1")).is_err());
    assert!(validate_input_intent(&prompt(0, "", "conversation-1")).is_err());
    assert!(validate_input_intent(&prompt(0, "codex", "")).is_err());
}

#[test]
fn a_wait_for_the_persons_enter_is_bounded_like_any_admission_wait() {
    let prompt = |own_enter_wait_ms| InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"continue".to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(
                ExistingConversationPromptTarget {
                    expected_provider_id: "claude".into(),
                    expected_conversation_id: "conversation-1".into(),
                    own_enter_wait_ms,
                    ..ExistingConversationPromptTarget::default()
                },
            )),
        })),
    };

    validate_input_intent(&prompt(0)).unwrap();
    validate_input_intent(&prompt(10_000)).unwrap();
    assert!(validate_input_intent(&prompt(10_001)).is_err());
}

#[test]
fn a_host_before_the_wait_for_the_persons_enter_reads_the_prompt_as_one_that_waits_for_nothing() {
    let target = ExistingConversationPromptTarget {
        expected_provider_id: "claude".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
        own_enter_wait_ms: 6_000,
        ..ExistingConversationPromptTarget::default()
    };
    let previous =
        PreviousExistingConversationPromptTarget::decode(target.encode_to_vec().as_slice())
            .expect("an older Host ignores the additive wait field");
    assert_eq!(previous.expected_provider_id, target.expected_provider_id);
    assert_eq!(
        previous.expected_conversation_id,
        target.expected_conversation_id
    );
    assert!(previous.accepts_input_while_working);
    // Re-encoded by that Host, nothing of the wait is left: it admits or
    // refuses the prompt at once, as before.
    let waits_for_nothing = ExistingConversationPromptTarget {
        own_enter_wait_ms: 0,
        ..target.clone()
    };
    assert_eq!(previous.encode_to_vec(), waits_for_nothing.encode_to_vec());
    // The wait goes in the target, so the prompt itself still waits for
    // nothing before admission, which an older Host requires of it.
    let intent = InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"continue".to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(
                target,
            )),
        })),
    };
    validate_input_intent(&intent).unwrap();
}

#[test]
fn held_messages_name_a_few_bounded_senders_within_their_count() {
    use terminal_state_protocol::{HeldMessages, HeldMessagesSender, held_messages_sender::Sender};
    let sender = |sender, messages| HeldMessagesSender { sender, messages };
    let prompt = |held: HeldMessages| InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: b"Dure inbox message".to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(
                ExistingConversationPromptTarget {
                    expected_provider_id: "claude".into(),
                    expected_conversation_id: "conversation-1".into(),
                    held_messages: Some(held),
                    ..ExistingConversationPromptTarget::default()
                },
            )),
        })),
    };
    let lead = || sender(Some(Sender::AgentId("agent-lead".into())), 3);
    let nightly = || sender(Some(Sender::Label("nightly".into())), 1);

    validate_input_intent(&prompt(HeldMessages {
        count: 6,
        senders: vec![
            lead(),
            nightly(),
            sender(None, 1),
            sender(
                Some(Sender::DecisionAnswer(
                    terminal_state_protocol::HeldDecisionAnswer {},
                )),
                1,
            ),
        ],
    }))
    .unwrap();
    validate_input_intent(&prompt(HeldMessages {
        count: 9,
        senders: vec![lead(); MAX_HELD_MESSAGE_SENDERS],
    }))
    .expect_err("five senders of three each are more than nine");
    validate_input_intent(&prompt(HeldMessages {
        count: 15,
        senders: vec![lead(); MAX_HELD_MESSAGE_SENDERS],
    }))
    .unwrap();
    for invalid in [
        HeldMessages {
            count: 18,
            senders: vec![lead(); MAX_HELD_MESSAGE_SENDERS + 1],
        },
        HeldMessages {
            count: 0,
            senders: Vec::new(),
        },
        HeldMessages {
            count: 2,
            senders: vec![sender(None, 0)],
        },
        HeldMessages {
            count: 1,
            senders: vec![sender(Some(Sender::Label(String::new())), 1)],
        },
        HeldMessages {
            count: 1,
            senders: vec![sender(
                Some(Sender::Label("x".repeat(MAX_HELD_MESSAGE_SENDER_BYTES + 1))),
                1,
            )],
        },
        HeldMessages {
            count: 1,
            senders: vec![sender(Some(Sender::Label("night\x1b[31m".into())), 1)],
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            validate_input_intent(&prompt(invalid.1)).is_err(),
            "invalid case {}",
            invalid.0
        );
    }
}

#[test]
fn draft_guarded_keys_are_bounded_valid_keys_and_stand_in_for_text() {
    let key = |name: &str, modifiers| KeyInputIntent {
        key: name.into(),
        code: name.into(),
        modifiers,
        repeat: false,
    };
    let guarded = |keys: Vec<KeyInputIntent>| InputIntent {
        intent: Some(input_intent::Intent::DraftGuarded(
            DraftGuardedInputIntent {
                utf8: Vec::new(),
                submit: false,
                admission_wait_ms: 1_000,
                keys,
                over_draft: false,
            },
        )),
    };

    validate_input_intent(&guarded(vec![key("ArrowDown", 0), key("Enter", 0)])).unwrap();
    validate_input_intent(&guarded(vec![key("Enter", 0); MAX_DRAFT_GUARDED_KEYS])).unwrap();
    // A write over the person's draft is text and a submit, never keys that
    // would erase or replace their draft.
    let over_draft = |keys: Vec<KeyInputIntent>| InputIntent {
        intent: Some(input_intent::Intent::DraftGuarded(
            DraftGuardedInputIntent {
                utf8: b"report".to_vec(),
                submit: true,
                admission_wait_ms: 1_000,
                keys,
                over_draft: true,
            },
        )),
    };
    validate_input_intent(&over_draft(Vec::new())).unwrap();
    assert!(validate_input_intent(&over_draft(vec![key("ArrowUp", 0)])).is_err());
    for invalid in [
        Vec::new(),
        vec![key("Enter", 0); MAX_DRAFT_GUARDED_KEYS + 1],
        vec![key("Enter", 1 << 12)],
        vec![key("", 0)],
    ] {
        assert!(validate_input_intent(&guarded(invalid)).is_err());
    }
}

#[test]
fn a_draft_guarded_lone_escape_never_runs_into_the_next_key() {
    let key = |name: &str, code: &str, modifiers| KeyInputIntent {
        key: name.into(),
        code: code.into(),
        modifiers,
        repeat: false,
    };
    let guarded = |keys: Vec<KeyInputIntent>, submit| InputIntent {
        intent: Some(input_intent::Intent::DraftGuarded(
            DraftGuardedInputIntent {
                utf8: b"draft".to_vec(),
                submit,
                admission_wait_ms: 0,
                keys,
                over_draft: false,
            },
        )),
    };
    let escape = key("Escape", "Escape", 0);
    let enter = key("Enter", "Enter", 0);

    // A lone ESC that ends the write is read as Escape.
    validate_input_intent(&guarded(vec![escape.clone()], false)).unwrap();
    validate_input_intent(&guarded(vec![enter.clone(), escape.clone()], false)).unwrap();
    // A digit or bracket without Ctrl is itself.
    validate_input_intent(&guarded(vec![key("3", "Digit3", 0)], true)).unwrap();
    // Followed by anything in the same write it would read as Alt plus that
    // key: Escape then Enter is Alt+Enter, a newline rather than a submit.
    for (case, keys, submit) in [
        ("Escape Enter", vec![escape.clone(), enter.clone()], false),
        ("Escape, submit", vec![escape.clone()], true),
        (
            "Escape by key name, ArrowUp",
            vec![key("Escape", "", 0), key("ArrowUp", "ArrowUp", 0)],
            false,
        ),
        (
            "Alt+Escape Enter",
            vec![key("Escape", "Escape", 2), enter.clone()],
            false,
        ),
        ("Ctrl+3, submit", vec![key("3", "Digit3", 4)], true),
        (
            "Ctrl+[ Enter",
            vec![key("[", "BracketLeft", 4), enter],
            false,
        ),
    ] {
        assert!(
            validate_input_intent(&guarded(keys, submit)).is_err(),
            "accepted {case}"
        );
    }
}
