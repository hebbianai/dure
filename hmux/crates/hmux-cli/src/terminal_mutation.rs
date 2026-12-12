//! `hmux send-keys` and `hmux resize`: one terminal write without an
//! interactive client, refused for a managed session unless it carries the
//! session's exact generation.

use crate::CliError;
use crate::session_resolution::{
    ensure_expected_fence, parse_expected_fence, resolve_readable_session,
};
use clap::Args;
use hmux_client::{LocalSession, LocalSessionCatalog, SessionClass, SessionSelector};
use hmux_host::local_protocol::SessionFence;

#[derive(Args, Debug)]
pub(crate) struct SendKeysArgs {
    /// Session name, exact id, or unique printed id prefix.
    #[arg(short = 't', long = "target")]
    pub(crate) session: String,

    /// Exact workspace id when the same session id exists in several workspaces.
    #[arg(long)]
    pub(crate) workspace: Option<String>,

    /// Refuse unless the resolved managed session still has this complete generation.
    #[arg(long, value_name = "JSON")]
    pub(crate) expected_fence_json: Option<String>,

    /// Treat all arguments as literal text.
    #[arg(short = 'l', long)]
    pub(crate) literal: bool,

    /// Text and key names, concatenated in order.
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    pub(crate) keys: Vec<String>,
}

#[derive(Args, Debug)]
pub(crate) struct ResizeArgs {
    /// Session name, exact id, or unique printed id prefix.
    #[arg(short = 't', long = "target")]
    pub(crate) session: String,

    /// Exact workspace id when the same session id exists in several workspaces.
    #[arg(long)]
    pub(crate) workspace: Option<String>,

    /// Refuse unless this is the current generation or its exact durable rehost source.
    #[arg(long, value_name = "JSON")]
    pub(crate) expected_fence_json: Option<String>,

    /// Terminal columns to apply.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=1024))]
    pub(crate) columns: u16,

    /// Terminal rows to apply.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=512))]
    pub(crate) rows: u16,
}

pub(crate) fn send_keys(
    args: SendKeysArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = FencedTarget::open(
        catalog,
        &args.session,
        args.workspace.as_deref(),
        args.expected_fence_json.as_deref(),
    )?;
    let bytes = encode_send_keys(&args.keys, args.literal)?;
    target.authorize(json, "input", "not_written")?;
    let session = &target.session;
    match session.descriptor().session_class {
        SessionClass::Standalone => {
            let receipt = session.send_input(bytes)?;
            if json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "sessionName": session.descriptor().session_name,
                        "requestId": receipt.request_id,
                        "controllerGeneration": receipt.controller_generation.to_string(),
                        "state": format!("{:?}", receipt.state),
                        "reason": receipt.reason.map(|reason| format!("{reason:?}")),
                    }))?
                )?;
            }
        }
        SessionClass::Managed => {
            let receipt = match session.send_input(bytes) {
                Ok(receipt) => receipt,
                Err(error) => {
                    return managed_mutation_failure(
                        json,
                        error.code(),
                        error.to_string(),
                        "unknown",
                    );
                }
            };
            if json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schemaVersion": 1,
                        "ok": true,
                        "sessionName": session.descriptor().session_name,
                        "sessionId": session.descriptor().session_id,
                        "workspaceId": session.descriptor().workspace_id,
                        "receipt": {
                            "requestId": receipt.request_id,
                            "controllerGeneration": receipt.controller_generation.to_string(),
                            "state": "written_to_pty",
                            "reason": receipt.reason.map(|reason| format!("{reason:?}")),
                            "detail": receipt.detail,
                        },
                    }))?
                )?;
            }
        }
    }
    Ok(())
}

pub(crate) fn resize(
    args: ResizeArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = FencedTarget::open(
        catalog,
        &args.session,
        args.workspace.as_deref(),
        args.expected_fence_json.as_deref(),
    )?;
    target.authorize(json, "resize", "not_applied")?;
    let session = &target.session;
    let receipt = match session.send_resize(args.rows, args.columns) {
        Ok(receipt) => receipt,
        Err(error) => {
            return managed_mutation_failure(json, error.code(), error.to_string(), "unknown");
        }
    };
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "ok": true,
                "sessionName": session.descriptor().session_name,
                "sessionId": session.descriptor().session_id,
                "workspaceId": session.descriptor().workspace_id,
                "receipt": {
                    "requestId": receipt.request_id,
                    "attachmentGeneration": receipt.controller_generation.to_string(),
                    "state": "applied_to_terminal",
                    "rows": receipt.rows,
                    "columns": receipt.columns,
                    "reason": receipt.reason.map(|reason| format!("{reason:?}")),
                },
            }))?
        )?;
    } else {
        cli_println!("{}x{}", args.columns, args.rows)?;
    }
    Ok(())
}

/// The session one fenced terminal write targets, with the generation the
/// caller expects it to have.
struct FencedTarget {
    session: LocalSession,
    expected_fence: Option<SessionFence>,
}

impl FencedTarget {
    /// With both a workspace and an expected fence only the current managed
    /// generation is opened; otherwise the readable session the identifier
    /// names.
    fn open(
        catalog: &LocalSessionCatalog,
        identifier: &str,
        workspace: Option<&str>,
        expected_fence_json: Option<&str>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let expected_fence = expected_fence_json.map(parse_expected_fence).transpose()?;
        let session = match (workspace, expected_fence.as_ref()) {
            (Some(workspace_id), Some(expected)) => catalog.open_current_managed_for_mutation(
                &SessionSelector::new(identifier, Some(workspace_id.to_string())),
                expected,
            )?,
            _ => resolve_readable_session(catalog, identifier, workspace.map(str::to_string))?,
        };
        Ok(Self {
            session,
            expected_fence,
        })
    }

    /// A standalone target honours a supplied fence; a managed target is
    /// refused without one, before anything is delivered.
    fn authorize(
        &self,
        json: bool,
        operation: &str,
        delivery_state: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let descriptor = self.session.descriptor();
        match (descriptor.session_class, self.expected_fence.as_ref()) {
            (SessionClass::Standalone, Some(expected)) => {
                Ok(ensure_expected_fence(descriptor, expected)?)
            }
            (SessionClass::Managed, None) => managed_mutation_failure(
                json,
                "hmux_expected_generation_required",
                format!("managed {operation} requires --expected-fence-json"),
                delivery_state,
            ),
            _ => Ok(()),
        }
    }
}

pub(crate) fn managed_mutation_failure(
    json: bool,
    code: &str,
    message: String,
    delivery_state: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "ok": false,
                "error": {
                    "code": code,
                    "message": &message,
                    "deliveryState": delivery_state,
                },
            }))?
        )?;
    }
    Err(Box::new(CliError(format!("{code}: {message}"))))
}

fn encode_send_keys(keys: &[String], literal: bool) -> Result<Vec<u8>, CliError> {
    let mut bytes = Vec::new();
    for key in keys {
        if literal {
            bytes.extend_from_slice(key.as_bytes());
            continue;
        }
        match key.as_str() {
            "Enter" | "Return" => bytes.push(b'\r'),
            "Tab" => bytes.push(b'\t'),
            "Space" => bytes.push(b' '),
            "Escape" | "Esc" => bytes.push(0x1b),
            "BSpace" | "Backspace" => bytes.push(0x7f),
            "Up" | "ArrowUp" => bytes.extend_from_slice(b"\x1b[A"),
            "Down" | "ArrowDown" => bytes.extend_from_slice(b"\x1b[B"),
            "Right" | "ArrowRight" => bytes.extend_from_slice(b"\x1b[C"),
            "Left" | "ArrowLeft" => bytes.extend_from_slice(b"\x1b[D"),
            "Home" => bytes.extend_from_slice(b"\x1b[H"),
            "End" => bytes.extend_from_slice(b"\x1b[F"),
            "PageUp" | "PgUp" => bytes.extend_from_slice(b"\x1b[5~"),
            "PageDown" | "PgDn" => bytes.extend_from_slice(b"\x1b[6~"),
            "Delete" | "DC" => bytes.extend_from_slice(b"\x1b[3~"),
            "Insert" | "IC" => bytes.extend_from_slice(b"\x1b[2~"),
            "F1" => bytes.extend_from_slice(b"\x1bOP"),
            "F2" => bytes.extend_from_slice(b"\x1bOQ"),
            "F3" => bytes.extend_from_slice(b"\x1bOR"),
            "F4" => bytes.extend_from_slice(b"\x1bOS"),
            "F5" => bytes.extend_from_slice(b"\x1b[15~"),
            "F6" => bytes.extend_from_slice(b"\x1b[17~"),
            "F7" => bytes.extend_from_slice(b"\x1b[18~"),
            "F8" => bytes.extend_from_slice(b"\x1b[19~"),
            "F9" => bytes.extend_from_slice(b"\x1b[20~"),
            "F10" => bytes.extend_from_slice(b"\x1b[21~"),
            "F11" => bytes.extend_from_slice(b"\x1b[23~"),
            "F12" => bytes.extend_from_slice(b"\x1b[24~"),
            value if value.len() == 3 && value.starts_with("C-") => {
                let byte = value.as_bytes()[2];
                if !byte.is_ascii() {
                    return Err(CliError(format!("unsupported control key `{value}`")));
                }
                bytes.push(if byte == b'?' {
                    0x7f
                } else {
                    byte.to_ascii_uppercase() & 0x1f
                });
            }
            value => bytes.extend_from_slice(value.as_bytes()),
        }
    }
    if bytes.is_empty() {
        return Err(CliError(
            "send-keys requires at least one non-empty key".into(),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::descriptor;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_generation_fenced_managed_send_keys() {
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
            "send-keys",
            "--target",
            descriptor.session_id.as_str(),
            "--workspace",
            descriptor.workspace_id.as_str(),
            "--expected-fence-json",
            expected_json.as_str(),
            "--literal",
            "status\r",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::SendKeys(args) = cli.command else {
            panic!("expected send-keys")
        };
        assert_eq!(args.workspace.as_deref(), Some("workspace-1"));
        assert_eq!(args.keys, vec!["status\r"]);
        let parsed = parse_expected_fence(args.expected_fence_json.as_deref().unwrap()).unwrap();
        ensure_expected_fence(&descriptor, &parsed).unwrap();
    }

    #[test]
    fn parses_generation_fenced_managed_resize() {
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
            "resize",
            "--target",
            descriptor.session_id.as_str(),
            "--workspace",
            descriptor.workspace_id.as_str(),
            "--expected-fence-json",
            expected_json.as_str(),
            "--columns",
            "132",
            "--rows",
            "41",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::Resize(args) = cli.command else {
            panic!("expected resize")
        };
        assert_eq!(args.workspace.as_deref(), Some("workspace-1"));
        assert_eq!((args.columns, args.rows), (132, 41));
        let parsed = parse_expected_fence(args.expected_fence_json.as_deref().unwrap()).unwrap();
        ensure_expected_fence(&descriptor, &parsed).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn send_keys_supports_navigation_and_function_keys() {
        assert_eq!(
            encode_send_keys(
                &["Up".into(), "Home".into(), "F5".into(), "Enter".into()],
                false
            )
            .unwrap(),
            b"\x1b[A\x1b[H\x1b[15~\r"
        );
    }
}
