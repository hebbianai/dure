use crate::session_resolution::{parse_expected_fence, resolve_readable_session};
use crate::terminal_mutation::managed_mutation_failure;
use crate::{CliError, semantic_keys};
use clap::Args;
use hmux_client::{
    ClientError, FreshAgentPromptDelivery, LocalSessionCatalog, SessionClass, SessionSelector,
    TerminalCommandInputReceipt, TerminalSurfaceAccess, TerminalSurfaceAttachment,
};
use hmux_client::{
    FreshPromptProjection, FreshPromptState, LocalSessionObserver, ObserverAttachOptions,
    ObserverEvent,
};
use serde_json::{Value, json};
use std::time::Duration;

/// `command-input --draft-guard-wait-ms` is available. The guard itself is
/// negotiated with each target Host when the writer attaches.
pub(super) const DRAFT_GUARDED_COMMAND_INPUT_CAPABILITY: &str = "draft_guarded_command_input_v1";
/// `command-input --draft-guard-wait-ms … --over-draft` is available. Writes
/// over the draft are negotiated with each target Host when the writer
/// attaches.
pub(super) const DRAFT_GUARDED_OVER_DRAFT_COMMAND_INPUT_CAPABILITY: &str =
    "draft_guarded_over_draft_command_input_v1";

#[derive(Args, Debug)]
pub(super) struct CommandInputArgs {
    /// Session name, exact id, or unique printed id prefix.
    #[arg(short = 't', long = "target")]
    pub(super) session: String,

    /// Exact workspace id when the same session id exists in several workspaces.
    #[arg(long)]
    pub(super) workspace: Option<String>,

    /// Refuse unless the resolved managed session still has this complete generation.
    #[arg(long, value_name = "JSON")]
    pub(super) expected_fence_json: Option<String>,

    /// Semantic text. Embedded newlines remain text and never imply submit.
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub(super) text: String,

    /// Send one semantic Enter key after the text receipt is written to the PTY.
    #[arg(long)]
    pub(super) submit: bool,

    /// Write text and submit as one Host transaction admitted only while the
    /// terminal is not the person's (no unsubmitted draft, open prompt,
    /// program-reported dialog or anything their last Enter opened), waiting
    /// up to MS (0-60000) for that to clear, and refusing with nothing
    /// written when it does not. With
    /// `--key`, each submitting key (Enter, Ctrl+M, Ctrl+J) and the keys
    /// before it are one such transaction, and so are the keys after the
    /// last one through the last digit, which picks an option on its own;
    /// keys after those are typed, and a refusal stops the batch after the
    /// writes before it. A Host without the guard gets ordinary input, and
    /// the receipt reports `draftGuarded: false`.
    #[arg(
        long,
        value_name = "MS",
        value_parser = clap::value_parser!(u32).range(..=i64::from(terminal_state_protocol::MAX_DRAFT_GUARD_ADMISSION_WAIT_MS))
    )]
    pub(super) draft_guard_wait_ms: Option<u32>,

    /// With `--draft-guard-wait-ms`, write over the person's unsubmitted
    /// draft: the text joins it and the submit sends both. An open question
    /// or approval prompt, a program-reported dialog, a first-run question, the
    /// person's Enter or a brief on its way still holds the write, which waits and refuses as
    /// above. A Host without it gets ordinary input, and the receipt reports
    /// `draftGuarded: false`.
    #[arg(long, requires = "draft_guard_wait_ms", conflicts_with = "keys")]
    pub(super) over_draft: bool,

    /// Named key (repeat for an ordered batch of up to 64). Host chooses the encoding.
    #[arg(long = "key", conflicts_with_all = ["text", "submit"])]
    pub(super) keys: Vec<String>,

    /// Send `--text` as a fresh agent's one-shot brief through the
    /// Host's agent-prompt admission as the app's spawn does. After MS
    /// less the receipt margin the Host may hold it until startup finishes.
    #[arg(
        long,
        value_name = "MS",
        requires = "expected_fence_json",
        conflicts_with_all = ["keys", "submit", "draft_guard_wait_ms", "over_draft"],
        value_parser = clap::value_parser!(u32).range(1..=60_000)
    )]
    pub(super) fresh_agent_prompt_ms: Option<u32>,

    /// Wait for the Host's answer. A lost first prompt exits with an error.
    #[arg(long, requires = "fresh_agent_prompt_ms")]
    pub(super) wait: bool,
}

pub(super) fn execute(
    args: CommandInputArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if args.keys.len() > semantic_keys::MAX_KEYS {
        return managed_mutation_failure(
            json,
            "hmux_key_batch_limit",
            "At most 64 keys may be sent at once".into(),
            "not_written",
        );
    }
    let keys = match args
        .keys
        .iter()
        .map(|key| key.parse())
        .collect::<Result<Vec<semantic_keys::NamedKey>, _>>()
    {
        Ok(keys) => keys,
        Err(message) => {
            return managed_mutation_failure(json, "hmux_key_name_invalid", message, "not_written");
        }
    };
    if let Some(timeout_ms) = args.fresh_agent_prompt_ms {
        return send_fresh_agent_prompt(args, catalog, json, timeout_ms);
    }
    let prepared = (|| -> Result<_, Box<dyn std::error::Error>> {
        let expected_fence = args
            .expected_fence_json
            .as_deref()
            .map(parse_expected_fence)
            .transpose()?;
        let session = match expected_fence.as_ref() {
            Some(expected) => {
                if args
                    .workspace
                    .as_deref()
                    .is_some_and(|workspace| workspace != expected.workspace_id)
                {
                    return Err(Box::new(ClientError::Transport {
                        code: "hmux_expected_generation_mismatch",
                        message: "--workspace does not match the expected command-input fence"
                            .into(),
                    }));
                }
                catalog.open_current_managed_for_mutation(
                    &SessionSelector::new(&args.session, Some(expected.workspace_id.clone())),
                    expected,
                )?
            }
            None => match args.workspace.as_ref() {
                Some(workspace) => catalog.open(&SessionSelector::new(
                    &args.session,
                    Some(workspace.clone()),
                ))?,
                None => resolve_readable_session(catalog, &args.session, None)?,
            },
        };
        if session.descriptor().session_class == SessionClass::Managed && expected_fence.is_none() {
            return Err(Box::new(ClientError::Transport {
                code: "hmux_expected_generation_required",
                message: "managed command input requires --expected-fence-json".into(),
            }));
        }
        let connection = session.connect_with_options(
            TerminalSurfaceAttachment::connection_options(TerminalSurfaceAccess::Writer, None)
                .with_automated_input(true),
        )?;
        let surface = TerminalSurfaceAttachment::from_connection(connection)?;
        Ok((session, surface))
    })();
    let (session, mut surface) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            let code = error
                .downcast_ref::<hmux_client::ClientError>()
                .map_or("hmux_command_input_not_started", |error| error.code());
            return managed_mutation_failure(json, code, error.to_string(), "not_written");
        }
    };
    let draft_guard = args
        .draft_guard_wait_ms
        .map(|wait_ms| Duration::from_millis(u64::from(wait_ms)));
    if !keys.is_empty() {
        let mut report = semantic_keys::send_batch(&mut surface, keys, draft_guard);
        let _ = surface.detach();
        report["sessionId"] = session.descriptor().session_id.clone().into();
        report["workspaceId"] = session.descriptor().workspace_id.clone().into();
        if json {
            cli_println!("{}", serde_json::to_string(&report)?)?;
        }
        if report["ok"] != true {
            return Err(Box::new(CliError(format!(
                "{}: {}",
                report["error"]["code"], report["error"]["message"]
            ))));
        }
        return Ok(());
    }
    let sent = match draft_guard {
        Some(draft_wait) if args.over_draft => surface.send_over_draft_command_input_confirmed(
            args.text,
            args.submit,
            draft_wait,
            draft_wait + Duration::from_secs(10),
        ),
        Some(draft_wait) => surface.send_draft_guarded_command_input_confirmed(
            args.text,
            args.submit,
            draft_wait,
            draft_wait + Duration::from_secs(10),
        ),
        None => {
            surface.send_command_input_confirmed(args.text, args.submit, Duration::from_secs(10))
        }
    };
    let receipt = match sent {
        Ok(receipt) => receipt,
        Err(error) => {
            return managed_mutation_failure(
                json,
                error.code(),
                error.to_string(),
                error.delivery_state(),
            );
        }
    };
    let _ = surface.detach();
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "ok": true,
                "sessionName": session.descriptor().session_name,
                "sessionId": session.descriptor().session_id,
                "workspaceId": session.descriptor().workspace_id,
                "receipt": command_input_receipt_json(&receipt, draft_guard.is_some()),
            }))?
        )?;
    }
    Ok(())
}

/// Sends `--text` as a fresh agent's brief to the exact managed generation
/// the fence names, through the same client call as the app's spawn.
fn send_fresh_agent_prompt(
    args: CommandInputArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
    timeout_ms: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let connected = (|| -> Result<_, Box<dyn std::error::Error>> {
        let expected =
            parse_expected_fence(args.expected_fence_json.as_deref().unwrap_or_default())?;
        if args.session != expected.session_id
            || args
                .workspace
                .as_deref()
                .is_some_and(|workspace| workspace != expected.workspace_id)
        {
            return Err(Box::new(ClientError::Transport {
                code: "hmux_expected_generation_mismatch",
                message: "--target and --workspace must name the expected fence's exact session"
                    .into(),
            }));
        }
        Ok((
            TerminalSurfaceAttachment::connect_local_agent_prompt(catalog, &expected)?,
            expected.workspace_id,
        ))
    })();
    let (mut surface, workspace) = match connected {
        Ok(surface) => surface,
        Err(error) => {
            let code = error
                .downcast_ref::<ClientError>()
                .map_or("hmux_command_input_not_started", |error| error.code());
            return managed_mutation_failure(json, code, error.to_string(), "not_written");
        }
    };
    let sent = surface.send_or_hold_fresh_agent_prompt_confirmed(
        args.text,
        Duration::from_millis(u64::from(timeout_ms)),
    );
    let _ = surface.detach();
    match sent {
        Ok(FreshAgentPromptDelivery::Held(held)) => report_prompt(
            catalog,
            &args.session,
            &workspace,
            held.terminal_epoch(),
            Some(args.wait),
            json,
        ),
        Ok(FreshAgentPromptDelivery::Written(receipt)) => {
            if json {
                let receipt = json!({
                    "state": "written_to_pty",
                    "agentRuntimeRevision": receipt.admitted_agent_runtime_revision(),
                });
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schemaVersion": 1,
                        "ok": true,
                        "receipt": receipt,
                    }))?
                )?;
            }
            Ok(())
        }
        Err(error) => managed_mutation_failure(
            json,
            error.code(),
            error.to_string(),
            error.delivery_state(),
        ),
    }
}

fn follow_prompt(
    epoch: &str,
    wait: bool,
    mut read: impl FnMut() -> Option<(String, Option<FreshPromptProjection>)>,
) -> Value {
    while let Some((terminal, prompt)) = read() {
        if terminal != epoch {
            break;
        }
        let Some(prompt) = prompt else {
            return Value::Null;
        };
        match prompt.state {
            FreshPromptState::Held if wait => continue,
            FreshPromptState::Held | FreshPromptState::Written => return json!(prompt),
            _ if prompt.let_go_reason().is_some() => return json!(prompt),
            _ => return Value::Null,
        }
    }
    json!({"state":"unknown"})
}

fn prompt_host_gone(error: &ClientError) -> bool {
    error.is_session_absent() || error.code() == "hmux_session_exited"
}

fn observe_prompt(
    catalog: &LocalSessionCatalog,
    session: &str,
    workspace: &str,
    epoch: &str,
    wait: bool,
) -> Option<Value> {
    let selector = SessionSelector::new(session, Some(workspace.to_owned()));
    let mut observer =
        match LocalSessionObserver::connect(catalog, &selector, ObserverAttachOptions::default()) {
            Ok(observer) => observer,
            Err(error) if prompt_host_gone(&error) => return Some(json!({"state":"unknown"})),
            Err(_) => return None,
        };
    // An older Host may never send a state frame.
    let Some(state) = observer
        .attachment()
        .initial_snapshot
        .agent_runtime_state
        .as_deref()
    else {
        let _ = observer.detach();
        return Some(Value::Null);
    };
    let mut initial = Some((state.terminal_epoch.clone(), state.fresh_prompt));
    let mut unread = false;
    let answer = follow_prompt(epoch, wait, || {
        initial.take().or_else(|| {
            loop {
                match observer.read_event() {
                    Ok(Some(ObserverEvent::AgentRuntimeState(state))) => {
                        return Some((state.terminal_epoch, state.fresh_prompt));
                    }
                    Ok(Some(ObserverEvent::Exit(_))) => return None,
                    Err(error) if prompt_host_gone(&error) => return None,
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        unread = true;
                        return None;
                    }
                }
            }
        })
    });
    let _ = observer.detach();
    (!unread).then_some(answer)
}

/// A send keeps its original receipt. A later show reads only the answer.
pub(super) fn report_prompt(
    catalog: &LocalSessionCatalog,
    session: &str,
    workspace: &str,
    epoch: &str,
    send: Option<bool>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let answer = if send == Some(false) {
        Some(json!({"state":"held"}))
    } else {
        observe_prompt(catalog, session, workspace, epoch, send == Some(true))
    };
    print_prompt(session, workspace, epoch, send, json, answer)
}

#[path = "first_prompt_words.rs"]
mod first_prompt_words;
use first_prompt_words::prompt_words;

fn print_prompt(
    session: &str,
    workspace: &str,
    epoch: &str,
    send: Option<bool>,
    json: bool,
    reading: Option<Value>,
) -> Result<(), Box<dyn std::error::Error>> {
    let answer = reading.as_ref().unwrap_or(&Value::Null);
    let failure = match (send, answer["state"].as_str()) {
        (Some(true), Some("let_go")) => Some("hmux_first_prompt_lost"),
        (Some(true), None | Some("unknown")) => Some("hmux_first_prompt_unconfirmed"),
        _ => None,
    };
    let mut report = json!({"schemaVersion":1,"ok":failure.is_none()});
    if send.is_some() {
        report["receipt"] = json!({"state":"held"});
    }
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let target = format!("{} --workspace {}", quote(session), quote(workspace));
    let (line, resend) = prompt_words(reading.as_ref(), session, &target);
    let follow = match answer["state"].as_str() {
        Some("held") => Some(format!(
            "hmux session show {target} --first-prompt {}",
            quote(epoch)
        )),
        _ => resend,
    };
    if !json {
        cli_println!("{line}")?;
        if let Some(line) = &follow {
            cli_println!("{line}")?;
        }
    }
    if answer.is_null() {
        report["diagnostic"] = json!({"message":line});
    } else {
        report["firstPrompt"] = reading.unwrap_or_default();
        if let Some(line) = follow {
            report["diagnostic"] = json!({"follow":line});
        }
    }
    if json {
        cli_println!("{}", serde_json::to_string_pretty(&report)?)?;
    }
    if let Some(code) = failure {
        return Err(Box::new(CliError(code.into())));
    }
    Ok(())
}

fn command_input_receipt_json(
    receipt: &TerminalCommandInputReceipt,
    draft_guard_requested: bool,
) -> serde_json::Value {
    let record = |receipt: Option<&terminal_state_protocol::InputReceipt>| {
        receipt.map(|receipt| {
            serde_json::json!({
                "recordId": receipt.in_reply_to_record_id.to_string(),
                "state": "written_to_pty",
            })
        })
    };
    let mut projected = serde_json::json!({
        "terminalEpoch": receipt.terminal_epoch(),
        "text": record(receipt.text()),
        "submit": record(receipt.submit()),
    });
    if receipt.atomic() {
        // Text and submit share one draft-guarded Host record.
        projected["atomic"] = true.into();
    }
    if draft_guard_requested {
        // False when a Host or relay without the guard took ordinary input.
        projected["draftGuarded"] = receipt.draft_guarded().into();
    }
    projected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_resolution::ensure_expected_fence;
    use crate::test_support::descriptor;
    use crate::{Cli, Command};
    use clap::Parser;
    use hmux_host::local_protocol::SessionFence;

    #[test]
    fn parses_semantic_named_key_batch() {
        let parsed = Cli::try_parse_from([
            "hmux",
            "command-input",
            "--target",
            "session-1",
            "--key",
            "C-c",
            "--key",
            "Up",
            "--key",
            "Enter",
        ]);
        assert!(
            parsed.is_ok(),
            "semantic named keys were rejected: {parsed:?}"
        );
        for text_option in ["--text", "--submit"] {
            let mut args = vec![
                "hmux",
                "command-input",
                "--target",
                "session-1",
                "--key",
                "Enter",
                text_option,
            ];
            if text_option == "--text" {
                args.push("literal");
            }
            assert!(
                Cli::try_parse_from(args).is_err(),
                "mixed text/key input was accepted"
            );
        }
    }

    #[test]
    fn parses_a_bounded_draft_guard_for_command_input() {
        let cli = Cli::try_parse_from([
            "hmux",
            "command-input",
            "--target",
            "session-1",
            "--text",
            "lane report",
            "--submit",
            "--draft-guard-wait-ms",
            "30000",
        ])
        .unwrap();
        let Command::AutomationInput(args) = cli.command else {
            panic!("expected command-input")
        };
        assert_eq!(args.draft_guard_wait_ms, Some(30_000));
        // A key batch takes the same guard.
        let cli = Cli::try_parse_from([
            "hmux",
            "command-input",
            "--target",
            "session-1",
            "--key",
            "Down",
            "--key",
            "Enter",
            "--draft-guard-wait-ms",
            "0",
        ])
        .unwrap();
        let Command::AutomationInput(args) = cli.command else {
            panic!("expected command-input")
        };
        assert_eq!((args.keys.len(), args.draft_guard_wait_ms), (2, Some(0)));
        for rejected in [
            vec!["--draft-guard-wait-ms", "60001"],
            vec!["--draft-guard-wait-ms", "-1"],
            // A write over the draft is a guarded write of text.
            vec!["--over-draft"],
            vec![
                "--draft-guard-wait-ms",
                "0",
                "--over-draft",
                "--key",
                "Enter",
            ],
        ] {
            let mut arguments = vec!["hmux", "command-input", "--target", "session-1"];
            arguments.extend(rejected);
            assert!(
                Cli::try_parse_from(&arguments).is_err(),
                "accepted {arguments:?}"
            );
        }
        let cli = Cli::try_parse_from([
            "hmux",
            "command-input",
            "--target",
            "session-1",
            "--text",
            "lane report",
            "--submit",
            "--draft-guard-wait-ms",
            "30000",
            "--over-draft",
        ])
        .unwrap();
        let Command::AutomationInput(args) = cli.command else {
            panic!("expected command-input")
        };
        assert_eq!(
            (args.draft_guard_wait_ms, args.over_draft),
            (Some(30_000), true)
        );
    }

    #[test]
    fn a_held_first_prompt_wait_ends_on_its_own_answer_or_a_lost_host() {
        use hmux_client::{FreshPromptLetGoReason, FreshPromptProjection as Prompt};
        use serde_json::json;
        let held = Some(("one".to_string(), Some(Prompt::HELD)));
        for (last, answer) in [
            (
                Some(("one", Some(Prompt::WRITTEN))),
                json!({"state":"written"}),
            ),
            (
                Some((
                    "one",
                    Some(Prompt::let_go(FreshPromptLetGoReason::AgentExited)),
                )),
                json!({"state":"let_go", "reason":"agent_exited"}),
            ),
            (
                Some(("two", Some(Prompt::WRITTEN))),
                json!({"state":"unknown"}),
            ),
            (None, json!({"state":"unknown"})),
            (Some(("one", None)), serde_json::Value::Null),
        ] {
            let mut reports = [
                held.clone(),
                last.map(|(key, prompt)| (key.to_string(), prompt)),
            ]
            .into_iter();
            let read = || reports.next().expect("the wait must end");
            assert_eq!(follow_prompt("one", true, read), answer);
        }
        let mut reports = [held].into_iter();
        assert_eq!(
            follow_prompt("one", false, || reports.next().unwrap()),
            json!({"state":"held"})
        );
    }

    #[test]
    fn a_lost_first_prompt_fails_the_wait_but_not_a_show() {
        let answer = json!({"state":"let_go", "reason":"write_failed"});
        for json in [true, false] {
            assert!(
                print_prompt(
                    "agent",
                    "project",
                    "epoch",
                    Some(true),
                    json,
                    Some(answer.clone())
                )
                .is_err()
            );
            assert!(
                print_prompt(
                    "agent",
                    "project",
                    "epoch",
                    None,
                    json,
                    Some(answer.clone())
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn a_first_prompt_observer_can_be_refused_because_the_session_exited() {
        assert!(prompt_host_gone(&ClientError::HostRefused {
            code: hmux_client::HostErrorCode::SessionExited,
            message: "ended".into(),
            retry: hmux_client::RetryDirective::Never,
        }));
    }

    #[test]
    fn a_first_prompt_connect_error_says_to_check_again_without_resending() {
        let root = tempfile::NamedTempFile::new().unwrap();
        let catalog = LocalSessionCatalog::new(root.path());
        let answer = observe_prompt(&catalog, "worker", "project", "epoch", true);
        let (line, send) = prompt_words(answer.as_ref(), "worker", "worker");
        assert!(line.contains("check again"), "{line}");
        assert_eq!(send, None);
        assert!(print_prompt("worker", "project", "epoch", Some(true), true, answer).is_err());
    }

    #[test]
    fn a_first_prompt_wait_fails_without_a_definite_answer() {
        for answer in [Some(json!({"state":"unknown"})), Some(Value::Null), None] {
            assert!(print_prompt("worker", "project", "epoch", Some(true), true, answer).is_err());
        }
    }

    #[test]
    fn an_older_host_has_a_one_line_first_prompt_answer() {
        let (text, follow) = prompt_words(Some(&Value::Null), "worker", "worker");
        assert_eq!(follow, None);
        assert_eq!(text.lines().count(), 1);
        assert_eq!(text, "This Host can't say what became of the first prompt.");
    }

    #[test]
    fn a_held_prompt_can_be_followed_only_with_the_fresh_send() {
        let mut args = vec!["hmux", "command-input", "-t", "session", "--wait"];
        assert!(Cli::try_parse_from(&args).is_err());
        args.extend([
            "--fresh-agent-prompt-ms",
            "2000",
            "--expected-fence-json",
            "{}",
            "--text",
            "hello",
        ]);
        Cli::try_parse_from(args).unwrap();
    }

    #[test]
    fn parses_a_bounded_fresh_agent_prompt_only_with_its_fence() {
        let fence = r#"{"workspace_id":"w"}"#;
        let cli = Cli::try_parse_from([
            "hmux",
            "command-input",
            "--target",
            "session-1",
            "--expected-fence-json",
            fence,
            "--text",
            "the brief",
            "--fresh-agent-prompt-ms",
            "20000",
        ])
        .unwrap();
        let Command::AutomationInput(args) = cli.command else {
            panic!("expected command-input")
        };
        assert_eq!(args.fresh_agent_prompt_ms, Some(20_000));
        for rejected in [
            vec!["--fresh-agent-prompt-ms", "20000"],
            vec![
                "--expected-fence-json",
                fence,
                "--fresh-agent-prompt-ms",
                "0",
            ],
            vec![
                "--expected-fence-json",
                fence,
                "--fresh-agent-prompt-ms",
                "60001",
            ],
            vec![
                "--expected-fence-json",
                fence,
                "--fresh-agent-prompt-ms",
                "20000",
                "--submit",
            ],
            vec![
                "--expected-fence-json",
                fence,
                "--fresh-agent-prompt-ms",
                "20000",
                "--draft-guard-wait-ms",
                "100",
            ],
            vec![
                "--expected-fence-json",
                fence,
                "--fresh-agent-prompt-ms",
                "20000",
                "--key",
                "Enter",
            ],
        ] {
            let mut arguments = vec!["hmux", "command-input", "--target", "session-1"];
            arguments.extend(rejected);
            assert!(
                Cli::try_parse_from(&arguments).is_err(),
                "accepted {arguments:?}"
            );
        }
    }

    #[test]
    fn parses_generation_fenced_semantic_command_input() {
        let descriptor = descriptor();
        let expected = SessionFence {
            workspace_id: descriptor.workspace_id.clone(),
            session_id: descriptor.session_id.clone(),
            runner_principal: descriptor.runner_principal.clone(),
            runner_instance: descriptor.runner_instance.clone(),
            channel_epoch: descriptor.channel_epoch.parse().unwrap(),
            host_instance_id: descriptor.host_instance_id.clone(),
            terminal_epoch: descriptor.terminal_epoch.clone(),
        };
        let expected_json = serde_json::to_string(&expected).unwrap();
        let cli = Cli::try_parse_from([
            "hmux",
            "--json",
            "command-input",
            "--target",
            descriptor.session_id.as_str(),
            "--workspace",
            descriptor.workspace_id.as_str(),
            "--expected-fence-json",
            expected_json.as_str(),
            "--text",
            "first\nsecond",
            "--submit",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::AutomationInput(args) = cli.command else {
            panic!("expected command-input")
        };
        assert_eq!(args.text, "first\nsecond");
        assert!(args.submit);
        assert_eq!(args.workspace.as_deref(), Some("workspace-1"));
        let parsed = parse_expected_fence(args.expected_fence_json.as_deref().unwrap()).unwrap();
        ensure_expected_fence(&descriptor, &parsed).unwrap();
    }

    #[test]
    fn invalid_batches_fail_before_resolving_any_session() {
        let root = tempfile::tempdir().unwrap();
        let catalog = LocalSessionCatalog::new(root.path());
        for (keys, code) in [
            (
                vec!["Up".into(), "InvalidKey".into()],
                "hmux_key_name_invalid",
            ),
            (vec!["Enter".into(); 65], "hmux_key_batch_limit"),
        ] {
            let args = CommandInputArgs {
                session: "absent".into(),
                workspace: None,
                expected_fence_json: None,
                text: String::new(),
                submit: false,
                draft_guard_wait_ms: None,
                over_draft: false,
                keys,
                fresh_agent_prompt_ms: None,
                wait: false,
            };
            assert!(
                execute(args, &catalog, false)
                    .unwrap_err()
                    .to_string()
                    .starts_with(code)
            );
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        }
    }
}
