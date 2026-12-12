use crate::managed_rehost_identity::ManagedRehostSourceArgs;
use clap::Args;
use hmux_client::recovery_journal::{
    ManagedRehostResolutionLookup, observe_managed_rehost_operation, resolve_managed_rehost_current,
};
use hmux_client::{LocalSessionCatalog, ManagedRehostResolutionResponse};

pub(crate) const CAPABILITY: &str = "managed_rehost_operation_observation_v1";

#[derive(Args, Debug)]
pub(crate) struct ManagedRehostResolveArgs {
    #[command(flatten)]
    pub(crate) source: ManagedRehostSourceArgs,

    /// Observe only this operation's direct result; never resume it or follow later successors.
    #[arg(long)]
    pub(crate) operation_id: Option<String>,
}

pub(crate) fn execute(
    args: ManagedRehostResolveArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let root = catalog.discovery_root();
    let (lookup, session, workspace) = match args.operation_id {
        Some(operation_id) => {
            let request = args.source.resolve(root, &operation_id)?;
            (
                observe_managed_rehost_operation(root, &request)?,
                request.source_session_id().to_string(),
                request.source_workspace_id().to_string(),
            )
        }
        None => {
            let (session, workspace) = args.source.required()?;
            (
                resolve_managed_rehost_current(root, workspace, session)?,
                session.into(),
                workspace.into(),
            )
        }
    };
    let rendered = if json {
        serde_json::to_string_pretty(&ManagedRehostResolutionResponse::from_lookup(
            lookup, &session, &workspace,
        ))?
    } else {
        match lookup {
            ManagedRehostResolutionLookup::Resolved(resolution) => format!(
                "{} -> {} ({} durable operation(s))",
                resolution.source_generation().session_id(),
                resolution.current_generation().session_id(),
                resolution.operation_ids().len(),
            ),
            ManagedRehostResolutionLookup::NotFound => {
                "No durable managed rehost successor was found.".into()
            }
            ManagedRehostResolutionLookup::RetryRequired { operation_id } => {
                format!("Managed rehost operation {operation_id} requires an exact retry.")
            }
        }
    };
    cli_println!("{rendered}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_backend_owned_managed_rehost_resolution() {
        let cli = Cli::try_parse_from([
            "hmux",
            "--json",
            "managed-rehost-resolve",
            "--session",
            "source-1",
            "--workspace",
            "workspace-1",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::ManagedRehostResolve(args) = cli.command else {
            panic!("expected managed rehost resolution")
        };
        assert_eq!(args.source.session.as_deref(), Some("source-1"));
        assert_eq!(args.source.workspace.as_deref(), Some("workspace-1"));
    }
}
