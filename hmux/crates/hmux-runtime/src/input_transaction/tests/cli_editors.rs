use super::*;
use std::time::Duration;

fn session(provider: &str) -> SessionHost {
    let mut host = host(provider != "continue");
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

#[test]
fn unknown_editors_refuse_even_short_messages_without_writing_or_holding_a_person() {
    for provider in ["cline", "continue", "command-code"] {
        let mut host = session(provider);
        for input in [draft_guarded(b"hello", true), over_draft(b"hello", true)] {
            let mut writer = PreparedInput::new(
                &mut host,
                &fence(),
                PtyInput::Structured(&input),
                ControllerInputEffect::DraftCapable,
                guarded_admission(&input),
            )
            .unwrap();
            let step = writer
                .advance(
                    &mut host,
                    &fence(),
                    &mut SubmitScanner::default(),
                    ProgramStatusRead::Settled,
                    |_| panic!("unreadable {provider} received input"),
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
            assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
            assert!(
                host.input_reserved_within(
                    &fence(),
                    hmux_host::terminal_replay::DraftGuardScope::Whole
                )
                .unwrap()
            );
        }
    }
}

#[test]
fn continue_plain_text_preserves_inner_returns_and_defers_only_the_last_byte() {
    let mut host = session("continue");
    let rule = "─".repeat(78);
    let draw = |host: &mut SessionHost, rows: &[&str]| {
        let mut body = String::new();
        for (i, line) in rows.iter().enumerate() {
            let marker = if i == 0 { "●" } else { " " };
            let color = if line.starts_with('▋') {
                "\x1b[3;90m"
            } else {
                ""
            };
            if color.is_empty() && i + 1 == rows.len() {
                body.push_str(&format!(
                    "│ {marker} {line}\x1b[7m \x1b[0m{}│\r\n",
                    " ".repeat(74 - line.len())
                ));
            } else {
                body.push_str(&format!("│ {marker} {color}{line:74}\x1b[0m │\r\n"));
            }
        }
        host.ingest_output(
            &fence(),
            format!("\x1b[H\x1b[2J\x1b[?25l╭{rule}╮\r\n{body}╰{rule}╯\r\n  ◉ Continue CLI\r\n")
                .as_bytes(),
        )
        .unwrap();
    };
    let hint = ["▋Ask anything, @ for context, / for slash commands, ! for shell mode"];
    draw(&mut host, &hint);
    let input = draft_guarded(b"one\ntwo\nthree", true);
    let mut writer = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        guarded_admission(&input),
    )
    .unwrap();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    let mut advance = |host: &mut SessionHost, read| {
        writer
            .advance(host, &fence(), &mut scanner, read, |bytes| {
                writes.push(bytes.to_vec());
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            })
            .unwrap()
    };
    assert!(matches!(
        advance(&mut host, ProgramStatusRead::Settled),
        InputStep::Pending(None)
    ));
    draw(&mut host, &["one", "two", "three"]);
    std::thread::sleep(Duration::from_millis(165));
    assert!(matches!(
        advance(&mut host, ProgramStatusRead::Unsettled),
        InputStep::Pending(None)
    ));
    assert!(matches!(
        advance(&mut host, ProgramStatusRead::Settled),
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Written,
            ..
        })
    ));
    assert_eq!(writes, [b"one\rtwo\rthree".to_vec(), b"\r".to_vec()]);
    assert!(
        host.input_reserved_within(
            &fence(),
            hmux_host::terminal_replay::DraftGuardScope::OverDraft
        )
        .unwrap()
    );
    draw(&mut host, &hint);
    assert!(
        !host
            .claim_resubmit(&fence(), Instant::now() + Duration::from_secs(5))
            .unwrap()
    );
}

#[test]
fn a_managed_editor_must_be_identified_before_the_first_byte() {
    let mut other = session("cline");
    let bar = "─".repeat(80);
    other.ingest_output(&fence(), format!(
        "\x1b[H\x1b[2J\x1b[?25h{bar}\r\n❯ \x1b[38;2;131;137;140mAsk anything...\x1b[0m\r\n{bar}\r\n  ○ Plan ● Act (Tab)\x1b[2;3H"
    ).as_bytes()).unwrap();
    for (provider, mut host) in [
        ("cline", host(false)),
        ("continue", host(false)),
        ("command-code", host(false)),
        // Even a readable frame must belong to the intended CLI.
        ("command-code", other),
    ] {
        host.observe_provider_start(
            &fence(),
            hmux_host::local_protocol::AgentProvider::from_id(provider),
            None,
        )
        .unwrap();
        let input = draft_guarded(b"hello", true);
        let admission = InputAdmission::from_validated_structured(
            input.intent.as_ref().unwrap(),
            None,
            false,
            false,
            provider,
            FencedInputGrants {
                draft_guarded: DraftGuardedInput::Granted(
                    hmux_runtime_contract::DraftGuardExtensions {
                        keys: true,
                        over_draft: true,
                    },
                ),
                ..FencedInputGrants::default()
            },
        )
        .unwrap();
        let mut writer = PreparedInput::new(
            &mut host,
            &fence(),
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            admission,
        )
        .unwrap();
        let result = writer
            .advance(
                &mut host,
                &fence(),
                &mut SubmitScanner::default(),
                ProgramStatusRead::Settled,
                |_| panic!("unidentified {provider} received input"),
            )
            .unwrap();
        assert!(matches!(
            result,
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
fn autocomplete_padding_is_written_once_even_when_a_write_would_block() {
    let path = format!("See src/{}", "a".repeat(96));
    let wrapped = format!("\x1b[200~{path}\x1b[201~");
    let limit = "word ".repeat(59) + "limit";
    let unpadded = format!("\x1b[200~{limit}\x1b[201~");
    let at_limit = format!("{} @", "x".repeat(298));
    let after = format!("\x1b[200~{at_limit}\x1b[201~ ");
    let slash = format!("{:<50}", "/clear");
    let indented = format!("{:<50}", "  /clear");
    let file = "/Users/x/log.txt shows an error";
    let literal = format!("{file:<50}");
    for (provider, text, body) in [
        ("command-code", path.as_str(), Some(wrapped.as_str())),
        ("command-code", limit.as_str(), Some(unpadded.as_str())),
        ("command-code", at_limit.as_str(), Some(after.as_str())),
        (
            "cline",
            "Tell me what happens after /clear",
            Some("\x1b[200~Tell me what happens after /clear \x1b[201~"),
        ),
        (
            "cline",
            "Tell me what happens after /quit",
            Some("\x1b[200~Tell me what happens after /quit \x1b[201~"),
        ),
        (
            "cline",
            "review @src/app",
            Some("\x1b[200~review @src/app \x1b[201~"),
        ),
        ("continue", "ask @bob", Some("ask @bob ")),
        ("continue", "ask @bob ", Some("ask @bob ")),
        ("continue", "/clear", Some(slash.as_str())),
        ("continue", "  /clear", Some(indented.as_str())),
        ("continue", file, Some(literal.as_str())),
        ("cline", "/quit", Some("\x1b[200~/quit \x1b[201~")),
        (
            "cline",
            file,
            Some("\x1b[200~/Users/x/log.txt shows an error\x1b[201~"),
        ),
        (
            "cline",
            "@src/app.py\n고쳐줘",
            Some("\x1b[200~@src/app.py\n고쳐줘 \x1b[201~"),
        ),
        (
            "cline",
            "@src/app.py\t고쳐줘",
            Some("\x1b[200~@src/app.py\t고쳐줘 \x1b[201~"),
        ),
        (
            "cline",
            "review @src/app done",
            Some("\x1b[200~review @src/app done\x1b[201~"),
        ),
        ("command-code", "/clear", Some("\x1b[200~/clear \x1b[201~")),
        (
            "command-code",
            file,
            Some("\x1b[200~/Users/x/log.txt shows an error\x1b[201~"),
        ),
        (
            "command-code",
            "review @",
            Some("\x1b[200~review @ \x1b[201~"),
        ),
        (
            "command-code",
            "review @ ",
            Some("\x1b[200~review @ \x1b[201~"),
        ),
        ("command-code", "  ", None),
        (
            "command-code",
            "review @src/app",
            Some("\x1b[200~review @src/app\x1b[201~"),
        ),
    ] {
        let mut host = session(provider);
        let bar = "─".repeat(80);
        let edge = "─".repeat(78);
        let screen = match provider {
            "continue" => format!(
                "\x1b[?25l╭{edge}╮\r\n│ ● \x1b[90m▋{:74}\x1b[0m│\r\n╰{edge}╯\r\n  ◉ Continue CLI\r\n",
                "Ask"
            ),
            "cline" => {
                format!("\x1b[?25h{bar}\r\n❯ \x1b[2mAsk\x1b[0m\r\n{bar}\r\n ○ Plan ● Act\x1b[2;3H")
            }
            _ => format!("\x1b[?25l{bar}\r\n❯ \x1b[7mA\x1b[27;2msk\x1b[0m\r\n{bar}\x1b[8;1H"),
        };
        host.ingest_output(&fence(), screen.as_bytes()).unwrap();
        let input = draft_guarded(text.as_bytes(), true);
        let mut writer = PreparedInput::new(
            &mut host,
            &fence(),
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            guarded_admission(&input),
        )
        .unwrap();
        let mut scanner = SubmitScanner::default();
        #[cfg(unix)]
        if let Some(expected) = body {
            for _ in 0..2 {
                let step = writer
                    .advance(
                        &mut host,
                        &fence(),
                        &mut scanner,
                        ProgramStatusRead::Settled,
                        |chunk| {
                            assert_eq!(chunk, expected.as_bytes(), "{provider} {text}");
                            PtyWriteOutcome::nonblocking(
                                chunk.len(),
                                Err(io::ErrorKind::WouldBlock.into()),
                            )
                        },
                    )
                    .unwrap();
                assert!(matches!(step, InputStep::Pending(None)));
                assert_eq!(writer.bytes_written(), 0);
            }
        }
        let mut bytes = Vec::new();
        let result = writer
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |chunk| {
                    bytes.extend_from_slice(chunk);
                    PtyWriteOutcome::from_progress(chunk.len(), chunk.len(), Ok(()))
                },
            )
            .unwrap();
        if let Some(expected) = body {
            assert!(matches!(result, InputStep::Pending(_)), "{provider} {text}");
            assert!(writer.awaiting_editor());
            assert_eq!(bytes, expected.as_bytes(), "{provider} {text}");
        } else {
            assert!(bytes.is_empty(), "{provider} {text}");
            assert!(matches!(
                result,
                InputStep::Complete(InputTransaction {
                    outcome: InputTransactionOutcome::NotWritten(
                        OperationReceiptReason::UnsubmittedDraft
                    ),
                    ..
                })
            ));
        }
    }
}

#[test]
fn kimi_without_a_model_refuses_the_sender_and_still_takes_personal_input() {
    let mut host = session("kimi");
    let rule = "─".repeat(76);
    let screen = format!(
        "\x1b[?25l ╭{rule}╮\r\n │ >{}│\r\n ╰{rule}╯\r\n ~/project\r\n{:>79}\x1b[2;6H",
        " ".repeat(74),
        "context: 0%"
    );
    host.ingest_output(&fence(), screen.as_bytes()).unwrap();
    host.expire_agent_runtime_state(&fence(), Instant::now() + Duration::from_secs(60))
        .unwrap();
    let input = draft_guarded(b"hello", true);
    let mut scanner = SubmitScanner::default();
    let mut writer = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        guarded_admission(&input),
    )
    .unwrap();
    let step = writer
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |_| panic!("sent before a model was set"),
        )
        .unwrap();
    assert!(matches!(
        step,
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft),
            ..
        })
    ));
    let mut writer = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Bytes(b"/login"),
        ControllerInputEffect::DraftCapable,
        InputAdmission::Ordinary,
    )
    .unwrap();
    let step = writer
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                assert_eq!(bytes, b"/login");
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            },
        )
        .unwrap();
    assert!(matches!(
        step,
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Written,
            ..
        })
    ));
}

#[test]
fn omp_segments_count_utf16_and_preserve_newlines() {
    use crate::controller_input::WrittenPrefix;
    let first = "x".repeat(999);
    for next in ["🦀", "\r\n"] {
        let text = format!("{first}{next}last");
        assert_eq!(
            WrittenPrefix::omp_paste(&text).unwrap(),
            format!("\x1b[200~{first}\x1b[201~\x1b[200~{next}last\x1b[201~\r").as_bytes()
        );
    }
    let ten = "a\n".repeat(9) + "a";
    assert!(WrittenPrefix::omp_paste(&ten).is_none());
    assert_eq!(
        WrittenPrefix::omp_paste(&format!("{ten}\nlast")).unwrap(),
        format!("\x1b[200~{ten}\x1b[201~\x1b[200~\nlast\x1b[201~\r").as_bytes()
    );
}

#[test]
fn omp_first_long_message_avoids_the_chips_extra_space_in_one_write() {
    let mut host = session("oh-my-pi");
    let text = "x".repeat(3000);
    let input = draft_guarded(text.as_bytes(), true);
    let mut writer = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        guarded_admission(&input),
    )
    .unwrap();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    let mut advance = |host: &mut SessionHost, read| {
        writer
            .advance(host, &fence(), &mut scanner, read, |bytes| {
                writes.push(bytes.to_vec());
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            })
            .unwrap()
    };
    assert!(matches!(
        advance(&mut host, ProgramStatusRead::Settled),
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::NotWritten(_),
            ..
        })
    ));
    host.ingest_output(&fence()," π > ⦸ model-a > 📁 ~/project ▶────8%───────────────────────────╎───┃──────128K─\r\n╰─   \x1b[4G".as_bytes()).unwrap();
    host.expire_agent_runtime_state(&fence(), Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert!(matches!(
        advance(&mut host, ProgramStatusRead::Unsettled),
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::NotWritten(_),
            ..
        })
    ));
    assert!(matches!(
        advance(&mut host, ProgramStatusRead::Settled),
        InputStep::Complete(InputTransaction {
            outcome: InputTransactionOutcome::Written,
            ..
        })
    ));
    let segment = format!("\x1b[200~{}\x1b[201~", "x".repeat(1000));
    assert_eq!(writes, [(segment.repeat(3) + "\r").into_bytes()]);
    assert!(host.sender_editor().is_none());
}
