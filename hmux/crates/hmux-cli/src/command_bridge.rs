//! `hmux command-bridge`: launch a provider in a managed Host from inside a
//! Dure remote shell and hold the shell until that provider exits. A command
//! line that is one of the provider's own commands (`claude auth login`,
//! `codex exec …`) opens no conversation, so it runs in the shell as typed.

use crate::{CliError, command_bridge_executable, resolve_runtime_executable};
use base64::Engine as _;
use clap::Args;
use hmux_client::{
    AgentProvider, HMUX_SESSION_ID_ENV, HMUX_WORKSPACE_ID_ENV, LocalSessionCatalog,
    ManagedCreateRequest, ManagedSessionCreator, PermissionMode, SessionClass, SessionDescriptor,
    SessionLifecycle, SessionSelector,
};
use hmux_host::local_discovery::workspace_id_for_path;
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

#[derive(Args, Debug)]
pub(crate) struct CommandBridgeArgs {
    /// Private directory containing the intercept script currently executing.
    #[arg(long, value_name = "PATH")]
    pub(crate) bridge_dir: PathBuf,

    /// Exact nonce injected into the source standalone session.
    #[arg(long)]
    pub(crate) bridge_nonce: String,

    /// Provider-neutral runtime identity selected by the Dure adapter.
    #[arg(long)]
    pub(crate) provider_id: String,

    /// Command name to resolve after removing the bridge directory from PATH.
    #[arg(long)]
    pub(crate) executable: String,

    /// Original user arguments passed to the intercepted executable.
    #[arg(last = true, allow_hyphen_values = true)]
    pub(crate) arguments: Vec<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandBridgeMarker<'a> {
    schema_version: u16,
    event: &'static str,
    bridge_nonce: &'a str,
    source_session_id: &'a str,
    source_workspace_id: &'a str,
    target: CommandBridgeTarget<'a>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandBridgeTarget<'a> {
    session_id: &'a str,
    workspace_id: &'a str,
    session_class: &'static str,
    lifecycle: &'static str,
    provider_id: &'a str,
    runner_principal: &'a str,
    runner_instance: &'a str,
    channel_epoch: &'a str,
    host_instance_id: &'a str,
    terminal_epoch: &'a str,
}

pub(crate) fn execute(
    args: CommandBridgeArgs,
    catalog: &LocalSessionCatalog,
) -> Result<(), Box<dyn std::error::Error>> {
    let resolved = command_bridge_executable::resolve(&args.bridge_dir, &args.executable)?;
    let mut command = resolved.command;
    command.extend(args.arguments.iter().cloned());
    if !opens_conversation(&args.provider_id, &args.arguments) {
        return run_in_place(command);
    }
    launch_in_managed_host(args, command, catalog)
}

/// An unknown provider id keeps the bridge's managed launch: only a reviewed
/// CLI's own commands are known to open no conversation.
fn opens_conversation(provider_id: &str, arguments: &[String]) -> bool {
    AgentProvider::from_id(provider_id)
        .is_none_or(|provider| provider.opens_conversation(arguments))
}

/// Replace this hidden bridge with the provider's own command, so a login or
/// a version print keeps the shell's terminal, signals and exit status.
fn run_in_place(command: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| CliError("command bridge resolved no executable".into()))?;
    let mut process = std::process::Command::new(program);
    process.args(arguments);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let error = process.exec();
        Err(Box::new(CliError(format!(
            "command bridge could not run `{program}`: {error}"
        ))))
    }
    #[cfg(not(unix))]
    {
        let status = process.status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

fn launch_in_managed_host(
    args: CommandBridgeArgs,
    command: Vec<String>,
    catalog: &LocalSessionCatalog,
) -> Result<(), Box<dyn std::error::Error>> {
    let expected_nonce = std::env::var("DURE_HMUX_COMMAND_BRIDGE_NONCE")
        .map_err(|_| CliError("command bridge is not inside a Dure remote shell".into()))?;
    if expected_nonce != args.bridge_nonce {
        return Err(Box::new(CliError(
            "command bridge nonce does not match its source session".into(),
        )));
    }
    let source_session_id = std::env::var(HMUX_SESSION_ID_ENV)
        .map_err(|_| CliError("command bridge source has no Hmux session identity".into()))?;
    let source_workspace_id = std::env::var(HMUX_WORKSPACE_ID_ENV)
        .map_err(|_| CliError("command bridge source has no Hmux workspace identity".into()))?;
    let source = catalog.open(&SessionSelector::new(
        &source_session_id,
        Some(source_workspace_id.clone()),
    ))?;
    if source.descriptor().session_class != SessionClass::Standalone
        || source.descriptor().lifecycle != SessionLifecycle::Ready
    {
        return Err(Box::new(CliError(
            "command bridge source is not a ready standalone session".into(),
        )));
    }
    let cwd = std::env::current_dir()?.canonicalize()?;
    let workspace_id = workspace_id_for_path(&cwd);
    let operation = Uuid::new_v4().simple().to_string();
    let idempotency_key = format!("command_bridge_{operation}");
    let session_id = format!("managed_{}", &operation[..24]);
    let (columns, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let request = ManagedCreateRequest::new(
        &idempotency_key,
        &session_id,
        &workspace_id,
        &args.provider_id,
        PermissionMode::Default,
        &cwd,
        command,
        rows.max(1),
        columns.max(1),
    )?
    .with_required_managed_stop_request_version(
        hmux_runtime_contract::MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
    )?;
    let runtime = resolve_runtime_executable(None)?;
    let created = ManagedSessionCreator::new(runtime)
        .with_discovery_root(catalog.discovery_root())
        .create(request)?;
    let target = created.session().descriptor().clone();
    emit_command_bridge_marker(
        &args.bridge_nonce,
        &source_session_id,
        &source_workspace_id,
        &target,
    )?;

    // The source shell remains blocked while its managed child owns the pane.
    // Once the provider exits, returning from this hidden command restores the
    // ordinary remote prompt that was underneath it.
    loop {
        match catalog.find(&SessionSelector::new(
            &target.session_id,
            Some(target.workspace_id.clone()),
        )) {
            Ok(current) if current.lifecycle == SessionLifecycle::Ready => {
                thread::sleep(Duration::from_millis(200));
            }
            Ok(_) => break,
            Err(error) if error.is_session_absent() => break,
            Err(error) => return Err(Box::new(error)),
        }
    }
    Ok(())
}

fn emit_command_bridge_marker(
    bridge_nonce: &str,
    source_session_id: &str,
    source_workspace_id: &str,
    target: &SessionDescriptor,
) -> Result<(), Box<dyn std::error::Error>> {
    cli_print!(
        "{}",
        encode_command_bridge_marker(bridge_nonce, source_session_id, source_workspace_id, target,)?
    )?;
    std::io::stdout().flush()?;
    Ok(())
}

fn encode_command_bridge_marker(
    bridge_nonce: &str,
    source_session_id: &str,
    source_workspace_id: &str,
    target: &SessionDescriptor,
) -> Result<String, serde_json::Error> {
    let marker = CommandBridgeMarker {
        schema_version: 1,
        event: "managed_started",
        bridge_nonce,
        source_session_id,
        source_workspace_id,
        target: CommandBridgeTarget {
            session_id: &target.session_id,
            workspace_id: &target.workspace_id,
            session_class: "managed",
            lifecycle: "ready",
            provider_id: &target.provider_id,
            runner_principal: &target.runner_principal,
            runner_instance: &target.runner_instance,
            channel_epoch: &target.channel_epoch,
            host_instance_id: &target.host_instance_id,
            terminal_epoch: &target.terminal_epoch,
        },
    };
    let payload = serde_json::to_vec(&marker)?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
    Ok(format!(
        "\u{1b}]778;dure-hmux-command-bridge-v1;{encoded}\u{7}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_the_hidden_provider_neutral_command_bridge() {
        let cli = Cli::try_parse_from([
            "hmux",
            "command-bridge",
            "--bridge-dir",
            "/tmp/private-bridge",
            "--bridge-nonce",
            "bridge-1",
            "--provider-id",
            "codex",
            "--executable",
            "codex",
            "--",
            "--version",
        ])
        .unwrap();
        let Command::ProviderBridge(args) = cli.command else {
            panic!("expected hidden command bridge")
        };
        assert_eq!(args.bridge_dir, PathBuf::from("/tmp/private-bridge"));
        assert_eq!(args.bridge_nonce, "bridge-1");
        assert_eq!(args.provider_id, "codex");
        assert_eq!(args.executable, "codex");
        assert_eq!(args.arguments, ["--version"]);
    }

    use crate::test_support::descriptor;

    #[test]
    fn command_bridge_marker_contains_only_the_exact_public_runtime_fence() {
        let mut target = descriptor();
        target.session_id = "managed-target".into();
        target.workspace_id = "managed-workspace".into();
        target.session_class = SessionClass::Managed;
        target.provider_id = "codex".into();
        let encoded = encode_command_bridge_marker(
            "bridge-1",
            "standalone-source",
            "standalone-workspace",
            &target,
        )
        .unwrap();
        let payload = encoded
            .strip_prefix("\u{1b}]778;dure-hmux-command-bridge-v1;")
            .and_then(|value| value.strip_suffix('\u{7}'))
            .unwrap();
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(value["event"], "managed_started");
        assert_eq!(value["sourceSessionId"], "standalone-source");
        assert_eq!(value["target"]["sessionId"], "managed-target");
        assert_eq!(value["target"]["sessionClass"], "managed");
        let serialized = value.to_string();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("credential"));
        assert!(!serialized.contains("proof"));
    }
}
