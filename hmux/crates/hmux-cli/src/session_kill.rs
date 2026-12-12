//! `hmux kill`: terminate one exact session's provider, fenced to its
//! generation and authorized by the runtime for a managed session.

use crate::session_resolution::{
    ensure_expected_fence, parse_expected_fence, resolve_readable_session,
};
use crate::{CliError, resolve_runtime_executable};
use clap::Args;
use hmux_client::{LocalSessionCatalog, ManagedSessionStopper, ManagedStopRequest, SessionClass};
use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

#[derive(Args, Debug)]
pub(crate) struct KillArgs {
    /// Session name, exact id, or unique printed id prefix.
    pub(crate) session: String,

    /// Exact workspace id when the same session id exists in several workspaces.
    #[arg(long)]
    pub(crate) workspace: Option<String>,

    /// Time to wait for the Host to publish the exited lifecycle.
    #[arg(long, default_value_t = 2000, value_parser = clap::value_parser!(u64).range(100..=30_000))]
    pub(crate) timeout_ms: u64,

    /// Refuse unless the resolved session still has this complete generation.
    #[arg(long, value_name = "JSON")]
    pub(crate) expected_fence_json: Option<String>,

    /// Runtime executable used to authorize a managed provider stop.
    #[arg(long, value_name = "PATH")]
    pub(crate) runtime: Option<PathBuf>,
}

pub(crate) fn execute(
    args: KillArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = resolve_readable_session(catalog, &args.session, args.workspace.clone())?;
    let expected_fence = args
        .expected_fence_json
        .as_deref()
        .map(parse_expected_fence)
        .transpose()?;
    if let Some(expected_fence) = expected_fence.as_ref() {
        ensure_expected_fence(session.descriptor(), expected_fence)?;
    }
    match session.descriptor().session_class {
        SessionClass::Standalone => {
            session.terminate_standalone(catalog, Duration::from_millis(args.timeout_ms))?;
        }
        SessionClass::Managed => {
            let expected_fence = expected_fence.as_ref().ok_or_else(|| {
                CliError(
                    "hmux_expected_generation_required: managed termination requires --expected-fence-json"
                        .into(),
                )
            })?;
            let runtime = resolve_runtime_executable(args.runtime)?;
            let working_directory = std::env::current_dir()?.canonicalize()?;
            let request = ManagedStopRequest::new(
                format!("cli_stop_{}", Uuid::new_v4().simple()),
                session.descriptor().session_id.clone(),
                session.descriptor().workspace_id.clone(),
            )?
            .with_expected_fence(
                expected_fence.runner_principal.clone(),
                expected_fence.runner_instance.clone(),
                expected_fence.channel_epoch,
                expected_fence.host_instance_id.clone(),
                expected_fence.terminal_epoch.clone(),
            )?;
            ManagedSessionStopper::new(runtime, working_directory)
                .with_discovery_root(catalog.discovery_root())
                .stop(request)?;
        }
    }
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "sessionName": session.descriptor().session_name,
                "sessionId": session.descriptor().session_id,
                "sessionClass": session.descriptor().session_class,
            }))?
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::descriptor;
    use crate::{Cli, Command};
    use clap::Parser;
    use hmux_host::local_protocol::SessionFence;

    #[test]
    fn parses_and_enforces_a_generation_fenced_kill() {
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
            "kill",
            "dev",
            "--workspace",
            "workspace-1",
            "--expected-fence-json",
            expected_json.as_str(),
            "--runtime",
            "/tmp/hmux-runtime",
        ])
        .unwrap();
        let Command::Kill(args) = cli.command else {
            panic!("expected kill")
        };
        assert_eq!(args.workspace.as_deref(), Some("workspace-1"));
        assert_eq!(args.runtime, Some(PathBuf::from("/tmp/hmux-runtime")));
        let parsed = parse_expected_fence(args.expected_fence_json.as_deref().unwrap()).unwrap();
        ensure_expected_fence(&descriptor, &parsed).unwrap();

        let replacement = SessionFence {
            terminal_epoch: "terminal-replacement".into(),
            ..expected
        };
        assert!(
            ensure_expected_fence(&descriptor, &replacement)
                .unwrap_err()
                .0
                .starts_with("hmux_expected_generation_mismatch:")
        );
    }
}
