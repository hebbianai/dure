//! What a session that goes on with a provider conversation needs to know of
//! the launch before it, asked on the box that keeps the conversation (#4526).

use crate::recovery_journal::managed_create_ledger::{
    conversation_recorded_launch, session_recorded_launch,
};
use hmux_runtime_contract::ProviderConversationIdentitySeed;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The `hmux` subcommand that prints a [`ResumeSettings`]. An app asks only
/// the `hmux` of its own build, which it installs on a server first.
pub const RESUME_SETTINGS_SUBCOMMAND: &str = "internal-resume-settings";

/// The model and effort of a conversation's turn, as its provider wrote them.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct TurnSettings {
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeSettings {
    /// The launch the conversation goes on from, where one is recorded.
    pub launch: Option<RecordedLaunch>,
    /// The latest turn since that launch; any turn where there is none.
    pub since_launch: TurnSettings,
    /// The latest turn of all.
    pub latest: TurnSettings,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedLaunch {
    /// Whether a create of the asked session reaches it, and it may still run.
    pub may_run: bool,
    /// The resume command recorded with it; empty where none is.
    pub command: Vec<String>,
    /// When Hmux recorded it.
    #[serde(skip)]
    pub created_unix_ms: u64,
}

/// The session a caller starts or restarts, and the conversation it runs.
#[derive(Clone, Copy, Debug)]
pub struct ResumedSession<'a> {
    pub workspace_id: &'a str,
    pub session_id: &'a str,
    pub provider_id: &'a str,
    pub conversation_id: &'a str,
}

/// The launch a create of `resumed` reaches while that one may still run, else
/// the latest of it and the one that wrote the conversation last.
pub fn recorded_launch(
    discovery_root: &Path,
    resumed: ResumedSession<'_>,
) -> Result<Option<RecordedLaunch>, String> {
    let own = session_recorded_launch(discovery_root, resumed.workspace_id, resumed.session_id)?;
    let may_run = own.as_ref().is_some_and(|own| own.may_run);
    let last = if may_run {
        None
    } else {
        let conversation =
            ProviderConversationIdentitySeed::new(resumed.provider_id, resumed.conversation_id)
                .map_err(|error| error.to_string())?;
        conversation_recorded_launch(discovery_root, &conversation)?
    };
    Ok([own, last]
        .into_iter()
        .flatten()
        .max_by_key(|launch| launch.created_unix_ms)
        .map(|launch| RecordedLaunch {
            may_run,
            command: launch
                .recipe
                .map(|recipe| recipe.rehost().command_template().to_vec())
                .unwrap_or_default(),
            created_unix_ms: launch.created_unix_ms,
        }))
}
