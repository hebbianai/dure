use std::path::{Path, PathBuf};

use crate::managed_rehost_identity::ManagedRehostSourceArgs;
use clap::Args;
use hmux_client::{
    ClientError, LocalSessionCatalog, MANAGED_REHOST_SCHEMA, MANAGED_REHOST_SCHEMA_VERSION,
    ManagedRehostReceipt, ManagedSessionRehoster, SessionFence, SessionSelector,
};
use hmux_runtime_contract::{
    ManagedRehostReconcileRequest, ManagedRehostReplacement, ManagedRehostRequest,
    RuntimeContractError,
};

pub(crate) const RECONCILE_CAPABILITY: &str = "managed_rehost_operation_reconcile_v1";
pub(crate) const START_CAPABILITY: &str = "managed_rehost_operation_start_v1";
pub(crate) const HOST_ABSENT_START_CAPABILITY: &str = "managed_rehost_host_absent_start_v1";
pub(crate) const REPLACEMENT_START_CAPABILITY: &str = "managed_rehost_replacement_start_v1";

#[derive(Args, Debug)]
pub(crate) struct ManagedRehostArgs {
    /// Exact managed source session id.
    #[arg(long)]
    pub(crate) session: String,
    /// Exact source workspace id.
    #[arg(long)]
    pub(crate) workspace: String,
    /// Complete runner + Host + terminal source generation.
    #[arg(long, value_name = "JSON")]
    pub(crate) expected_fence_json: String,
    /// Stable operation identity reused for every retry.
    #[arg(long)]
    pub(crate) operation_id: String,
    /// Explicitly confirm retiring the exact live source provider.
    #[arg(long)]
    pub(crate) confirm_restart: bool,
    /// Optional equality assertion; never a replacement recipe.
    #[arg(long)]
    pub(crate) expected_provider: Option<String>,
    /// Optional exact Host conversation equality assertion.
    #[arg(long)]
    pub(crate) expected_conversation: Option<String>,
    /// Optional non-secret launch-reference equality assertion.
    #[arg(long)]
    pub(crate) expected_launch_reference: Option<String>,
    /// Runtime executable; defaults to HMUX_RUNTIME or a bundled/sibling binary.
    #[arg(long, value_name = "PATH")]
    pub(crate) runtime: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub(crate) struct ManagedRehostOperationArgs {
    #[command(flatten)]
    source: ManagedRehostSourceArgs,
    /// Stable operation identity; an existing journal owns every replacement input.
    #[arg(long)]
    operation_id: String,
    /// Explicitly allow source retirement and exact conversation replacement.
    #[arg(long)]
    confirm_restart: bool,
    /// Runtime executable; defaults to HMUX_RUNTIME or a bundled/sibling binary.
    #[arg(long, value_name = "PATH")]
    runtime: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub(crate) struct ManagedRehostStartArgs {
    #[command(flatten)]
    operation: ManagedRehostOperationArgs,
    /// Refuse unless the OS proves the exact source Host is gone, so a running
    /// or hung Host is never replaced.
    #[arg(long, requires = "expected_conversation")]
    require_host_absent: bool,
    /// Exact provider conversation to continue. A Host that is gone can no
    /// longer report its own.
    #[arg(long, value_name = "ID")]
    expected_conversation: Option<String>,
    /// Complete exact-resume replacement launch, journaled with the operation
    /// in place of the source's recorded one. The runtime still requires its
    /// provider to match the source.
    #[arg(long, value_name = "JSON")]
    replacement_json: Option<String>,
}

pub(crate) fn rehost(
    args: ManagedRehostArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let expected = crate::session_resolution::parse_expected_fence(&args.expected_fence_json)?;
    let mut request = ManagedRehostRequest::new(
        args.operation_id,
        args.session,
        args.workspace,
        expected.runner_principal,
        expected.runner_instance,
        expected.channel_epoch,
        expected.host_instance_id,
        expected.terminal_epoch,
        args.confirm_restart,
    )?;
    if let Some(provider) = args.expected_provider {
        request = request.with_expected_provider_id(provider)?;
    }
    if let Some(conversation) = args.expected_conversation {
        request = request.with_expected_conversation_id(conversation)?;
    }
    if let Some(reference) = args.expected_launch_reference {
        request = request.with_expected_launch_reference(reference)?;
    }
    render(
        broker(catalog.discovery_root(), args.runtime)?.rehost(request),
        json,
    )
}

pub(crate) fn reconcile(
    args: ManagedRehostOperationArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let root = catalog.discovery_root();
    args.confirmation()?;
    let request = args.source.resolve(root, &args.operation_id)?;
    render(broker(root, args.runtime)?.reconcile(request), json)
}

pub(crate) fn start(
    args: ManagedRehostStartArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let ManagedRehostStartArgs {
        operation: args,
        require_host_absent,
        expected_conversation,
        replacement_json,
    } = args;
    args.confirmation()?;
    let replacement = replacement_json
        .as_deref()
        .map(exact_resume_replacement)
        .transpose()?;
    let (session, workspace) = args.source.required()?;
    let identity = ManagedRehostReconcileRequest::by_operation_identity(
        &args.operation_id,
        session,
        workspace,
    )?;
    let broker = broker(catalog.discovery_root(), args.runtime)?;
    // Only authoritative absence permits new admission for an explicit start.
    // All other outcomes belong to the original operation, even without a source manifest.
    match broker.reconcile(identity) {
        Err(error) if error.code() == "hmux_managed_rehost_intent_not_found" => {}
        result => return render(result, json),
    }
    let source = catalog
        .managed_rehost_source(&SessionSelector::new(session, Some(workspace.to_string())))?;
    let request = start_request(
        args.operation_id,
        &source.descriptor().fence()?,
        expected_conversation,
        replacement,
        require_host_absent,
    )?;
    // The broker rechecks/reserves atomically; this handle cannot authorize a later generation.
    render(broker.with_source(source).rehost(request), json)
}

/// The admission a start sends for the exact `source` generation: the
/// conversation to continue, the replacement launch when one is given, and
/// the Host-absence guard last, as its schema requires.
fn start_request(
    operation_id: String,
    source: &SessionFence,
    expected_conversation: Option<String>,
    replacement: Option<ManagedRehostReplacement>,
    require_host_absent: bool,
) -> Result<ManagedRehostRequest, RuntimeContractError> {
    let mut request = ManagedRehostRequest::new(
        operation_id,
        &source.session_id,
        &source.workspace_id,
        &source.runner_principal,
        &source.runner_instance,
        source.channel_epoch,
        &source.host_instance_id,
        &source.terminal_epoch,
        true,
    )?;
    if let Some(conversation) = expected_conversation {
        request = request.with_expected_conversation_id(conversation)?;
    }
    if let Some(replacement) = replacement {
        request = request.with_replacement(replacement)?;
    }
    if require_host_absent {
        // The broker repeats this OS-backed check at its destructive boundary.
        request = request.requiring_socket_owner_absence()?;
    }
    Ok(request)
}

/// A start continues the source's conversation, so its replacement can only
/// change how that exact conversation is resumed.
fn exact_resume_replacement(
    json: &str,
) -> Result<ManagedRehostReplacement, Box<dyn std::error::Error>> {
    let replacement: ManagedRehostReplacement = serde_json::from_str(json).map_err(|error| {
        crate::CliError(format!(
            "hmux_managed_rehost_request_invalid: replacement is not a managed rehost replacement: {error}"
        ))
    })?;
    if !replacement.launch().is_exact_resume() {
        return Err(crate::CliError(
            "hmux_managed_rehost_request_invalid: a rehost start resumes the exact conversation; its replacement cannot be a fresh launch".into(),
        )
        .into());
    }
    Ok(replacement)
}

impl ManagedRehostOperationArgs {
    fn confirmation(&self) -> Result<(), Box<dyn std::error::Error>> {
        if !self.confirm_restart {
            return Err(crate::CliError("hmux_managed_rehost_confirmation_required: source retirement requires --confirm-restart".into()).into());
        }
        Ok(())
    }
}

fn broker(
    root: &Path,
    runtime: Option<PathBuf>,
) -> Result<ManagedSessionRehoster, Box<dyn std::error::Error>> {
    let runtime = crate::resolve_runtime_executable(runtime)?;
    let working_directory = std::env::current_dir()?.canonicalize()?;
    Ok(ManagedSessionRehoster::new(runtime, working_directory).with_discovery_root(root))
}

fn render(
    result: Result<ManagedRehostReceipt, ClientError>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let receipt = result.inspect_err(|error| {
        if json {
            let _ = cli_println!("{}", managed_rehost_error_json(error));
        }
    })?;
    let rendered = if json {
        serde_json::to_string_pretty(&receipt)?
    } else {
        format!(
            "Rehosted managed session {} -> {} (operation {}, replayed={})",
            receipt.source_stop_receipt().session_id(),
            receipt.replacement_receipt().session_id(),
            receipt.operation_id(),
            receipt.replayed()
        )
    };
    cli_println!("{rendered}")?;
    Ok(())
}

fn managed_rehost_error_json(error: &ClientError) -> serde_json::Value {
    serde_json::json!({
        "schema": MANAGED_REHOST_SCHEMA,
        "schemaVersion": MANAGED_REHOST_SCHEMA_VERSION,
        "state": "refused",
        "error": {
            "code": error.code(),
            "message": error.to_string(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    use hmux_runtime_contract::{
        MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostRecipe, PermissionMode,
        ProviderStateEnvironment, TerminalEnvironment,
    };
    use serde_json::Value;

    #[test]
    fn parses_daemon_independent_managed_rehost_without_a_launch_recipe_hint() {
        let fence = serde_json::json!({
            "runnerPrincipal": "principal-1",
            "runnerInstance": "runner-1",
            "channelEpoch": 7,
            "hostInstanceId": "host-1",
            "terminalEpoch": "terminal-1"
        })
        .to_string();
        let cli = Cli::try_parse_from([
            "hmux",
            "--json",
            "managed-rehost",
            "--session",
            "source-1",
            "--workspace",
            "workspace-1",
            "--expected-fence-json",
            &fence,
            "--operation-id",
            "operation-1",
            "--confirm-restart",
            "--expected-provider",
            "codex",
            "--expected-conversation",
            "conversation-1",
            "--expected-launch-reference",
            "credential-reference-1",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::ManagedRehost(args) = cli.command else {
            panic!("expected managed rehost")
        };
        assert_eq!(args.session, "source-1");
        assert_eq!(args.workspace, "workspace-1");
        assert_eq!(args.operation_id, "operation-1");
        assert!(args.confirm_restart);
        assert_eq!(args.expected_provider.as_deref(), Some("codex"));
        assert_eq!(
            args.expected_conversation.as_deref(),
            Some("conversation-1")
        );
        assert_eq!(
            args.expected_launch_reference.as_deref(),
            Some("credential-reference-1")
        );
    }

    #[test]
    fn managed_rehost_json_error_spelling_is_stable() {
        let payload = managed_rehost_error_json(&ClientError::InvalidDiscoveryRoot);
        assert_eq!(payload["schema"], "hmux-managed-rehost-v1");
        assert_eq!(payload["schemaVersion"], 1);
        assert_eq!(payload["state"], "refused");
        assert_eq!(payload["error"]["code"], "hmux_discovery_root_invalid");
        assert!(payload["error"]["message"].is_string());
    }

    fn source() -> SessionFence {
        SessionFence {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            runner_principal: "local-user".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 1,
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
        }
    }

    fn replacement() -> ManagedRehostReplacement {
        ManagedRehostReplacement::new(
            "provider",
            PermissionMode::Default,
            "/tmp",
            24,
            80,
            TerminalEnvironment::default(),
            None,
            ProviderStateEnvironment::default(),
            ManagedRehostRecipe::new(
                vec![
                    "/bin/sh".into(),
                    "refreshed-wrapper-argument".into(),
                    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                ],
                None,
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn wire(request: &ManagedRehostRequest) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn a_start_carries_its_replacement_launch_to_the_broker() {
        let replacement = replacement();
        let request = start_request(
            "operation-1".into(),
            &source(),
            Some("conversation-1".into()),
            Some(replacement.clone()),
            false,
        )
        .unwrap();
        assert_eq!(request.replacement(), Some(&replacement));
        assert_eq!(request.expected_conversation_id(), Some("conversation-1"));
        assert_eq!(wire(&request)["schemaVersion"], 2);

        // Behind the Host-absence guard the same replacement is journaled.
        let guarded = start_request(
            "operation-1".into(),
            &source(),
            Some("conversation-1".into()),
            Some(replacement.clone()),
            true,
        )
        .unwrap();
        assert_eq!(guarded.replacement(), Some(&replacement));
        assert!(guarded.requires_socket_owner_absent());
        assert_eq!(wire(&guarded)["schemaVersion"], 6);
        assert_eq!(
            wire(&guarded)["replacement"]["rehost"]["commandTemplate"][1],
            "refreshed-wrapper-argument"
        );
    }

    #[test]
    fn a_start_without_a_replacement_replays_the_recorded_launch() {
        let request = start_request(
            "operation-1".into(),
            &source(),
            Some("conversation-1".into()),
            None,
            true,
        )
        .unwrap();
        assert_eq!(request.replacement(), None);
        assert_eq!(request.source().session_id(), "session-1");
        assert_eq!(wire(&request)["schemaVersion"], 6);
        assert!(wire(&request).get("replacement").is_none());
    }
}
