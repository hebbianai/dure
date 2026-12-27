//! `hmux internal-resume-settings`: the model and effort a conversation on
//! this box last ran on, for the app that restarts its agent over SSH (#4526).

use crate::SESSION_INSPECTION_WORKERS;
use clap::Args;
use dure_provider_transcript::read_session_settings;
use hmux_client::resume_launch::{ResumeSettings, ResumedSession, TurnSettings, recorded_launch};
use hmux_client::{CatalogCensusWorker, LocalSessionCatalog};
use std::time::Duration;

/// For the sessions here, where the asked one was never launched.
const EARLIER_SESSIONS_BUDGET: Duration = Duration::from_secs(5);

#[derive(Args, Debug)]
pub(crate) struct ResumeSettingsArgs {
    #[arg(long)]
    workspace: String,
    /// The session to start or restart.
    #[arg(long)]
    session: String,
    #[arg(long)]
    provider: String,
    /// The provider's own ID of the conversation it goes on with.
    #[arg(long)]
    conversation: String,
}

pub(crate) fn execute(
    args: &ResumeSettingsArgs,
    catalog: &LocalSessionCatalog,
) -> Result<(), Box<dyn std::error::Error>> {
    let launch = recorded_launch(
        catalog,
        &CatalogCensusWorker::new(crate::current_hmux_executable()?),
        ResumedSession {
            workspace_id: &args.workspace,
            session_id: &args.session,
            provider_id: &args.provider,
            conversation_id: &args.conversation,
        },
        SESSION_INSPECTION_WORKERS,
        EARLIER_SESSIONS_BUDGET,
    )?;
    // A conversation without a turn yet has no file, or one that names none.
    let transcript =
        crate::mobile_gateway::this_users_transcript(&args.provider, &args.conversation).ok();
    let turn = |since: Option<u64>| {
        transcript
            .as_deref()
            .and_then(|path| read_session_settings(path, &args.provider, since).ok())
            .map(|turn| TurnSettings {
                model: turn.model,
                effort: turn.effort,
            })
            .unwrap_or_default()
    };
    let answer = ResumeSettings {
        since_launch: turn(launch.as_ref().and_then(|launch| launch.created_unix_ms)),
        latest: turn(None),
        launch,
    };
    cli_println!("{}", serde_json::to_string(&answer)?)?;
    Ok(())
}
