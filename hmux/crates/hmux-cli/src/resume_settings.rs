//! `hmux internal-resume-settings`: the model and effort a conversation on
//! this box last ran on, for the app that restarts its agent over SSH (#4526).

use clap::Args;
use dure_provider_transcript::{CONVERSATION_NOT_FOUND, read_session_settings};
use hmux_client::resume_launch::{ResumeSettings, ResumedSession, TurnSettings, recorded_launch};
use std::path::Path;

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
    discovery_root: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let launch = recorded_launch(
        discovery_root,
        ResumedSession {
            workspace_id: &args.workspace,
            session_id: &args.session,
            provider_id: &args.provider,
            conversation_id: &args.conversation,
        },
    )?;
    let transcript =
        match crate::mobile_gateway::this_users_transcript(&args.provider, &args.conversation) {
            Ok(path) => Some(path),
            // A conversation without a turn yet has no file.
            Err(error) if error == CONVERSATION_NOT_FOUND => None,
            Err(error) => return Err(error.into()),
        };
    let turn = |since: Option<u64>| -> Result<TurnSettings, String> {
        let Some(path) = transcript.as_deref() else {
            return Ok(TurnSettings::default());
        };
        let turn = read_session_settings(path, &args.provider, since)?;
        Ok(TurnSettings {
            model: turn.model,
            effort: turn.effort,
        })
    };
    let answer = ResumeSettings {
        since_launch: turn(launch.as_ref().map(|launch| launch.created_unix_ms))?,
        latest: turn(None)?,
        launch,
    };
    cli_println!("{}", serde_json::to_string(&answer)?)?;
    Ok(())
}
