//! `hmux session route-files`: staged files routed into the exact session's
//! foreground SSH filesystem.

use crate::CliError;
use clap::Args;
use hmux_client::{LocalSessionCatalog, SessionSelector};

#[derive(Args, Debug)]
pub(crate) struct RouteFilesArgs {
    session_id: String,
    #[arg(long)]
    workspace: String,
    #[arg(long)]
    terminal_epoch: String,
    #[arg(long)]
    paths_json: String,
}

pub(crate) fn execute(
    args: RouteFilesArgs,
    catalog: &LocalSessionCatalog,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = serde_json::from_str(&args.paths_json)?;
    let paths = hmux_client::session_files::route_files(
        catalog,
        &SessionSelector::new(args.session_id, Some(args.workspace)),
        &args.terminal_epoch,
        paths,
    )
    .map_err(CliError)?;
    cli_println!("{}", serde_json::to_string(&paths)?)?;
    Ok(())
}
