//! `hmux session conversation`: which sessions here run, or last ran, one
//! exact provider conversation.

use crate::session_list::print_incomplete_census;
use crate::{CliError, SESSION_INSPECTION_WORKERS};
use clap::Args;
use hmux_client::{
    CatalogCensusWorker, LocalSessionCatalog, list_local_sessions_isolated,
    sessions_of_conversation,
};
use std::time::{Duration, Instant};

pub(crate) const CAPABILITY: &str = "conversation_sessions_v1";

#[derive(Args, Debug)]
pub(crate) struct ConversationSessionsArgs {
    /// The provider's own ID of the conversation.
    pub(crate) conversation_id: String,
    #[arg(long)]
    pub(crate) provider: String,
    /// Total wall-clock budget shared by the census, the live Hosts and the
    /// records of exited ones. What it does not reach is reported as `unknown`.
    #[arg(long, default_value_t = 5_000, value_parser = clap::value_parser!(u64).range(0..=60_000))]
    pub(crate) probe_budget_ms: u64,
}

/// Answers for every session of the provider: `this` conversation,
/// `another` one, or `unknown`, with its health.
pub(crate) fn execute(
    args: ConversationSessionsArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if !json {
        return Err(Box::new(CliError(
            "session conversation requires --json".into(),
        )));
    }
    let budget = Duration::from_millis(args.probe_budget_ms);
    let started = Instant::now();
    let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
    let descriptors = match list_local_sessions_isolated(catalog, &worker, budget) {
        Ok(descriptors) => descriptors,
        Err(error) => {
            print_incomplete_census(&error)?;
            return Err(Box::new(error));
        }
    };
    let sessions = sessions_of_conversation(
        catalog,
        descriptors,
        &args.provider,
        &args.conversation_id,
        SESSION_INSPECTION_WORKERS,
        budget.saturating_sub(started.elapsed()),
    );
    cli_println!(
        "{}",
        serde_json::to_string(&serde_json::json!({
            "schema": "hmux-conversation-sessions-v1",
            "schemaVersion": 1,
            "complete": true,
            "sessions": sessions,
        }))?
    )?;
    Ok(())
}
