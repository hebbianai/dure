//! What a session that goes on with a provider conversation needs to know of
//! the launch before it, asked on the box that keeps the conversation (#4526).

use crate::recovery_journal::managed_create_ledger::managed_rehost_recipe;
use crate::{
    CatalogCensusWorker, LocalProcessGenerationStatus, LocalSessionCatalog,
    SessionConversationMatch, SessionDescriptor, SessionLifecycle, SessionSelector,
    list_local_sessions_isolated, probe_local_process_generation, sessions_of_conversation,
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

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
    /// The latest turn since that launch; any turn where its time is unknown.
    pub since_launch: TurnSettings,
    /// The latest turn of all.
    pub latest: TurnSettings,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedLaunch {
    /// Whether it is the asked session's own, and that session may still run.
    pub may_run: bool,
    /// The resume command recorded with it.
    pub command: Vec<String>,
    /// When Hmux created its session.
    pub created_unix_ms: Option<u64>,
}

/// The session a caller starts or restarts, and the conversation it runs.
#[derive(Clone, Copy, Debug)]
pub struct ResumedSession<'a> {
    pub workspace_id: &'a str,
    pub session_id: &'a str,
    pub provider_id: &'a str,
    pub conversation_id: &'a str,
}

/// Whether `session` runs no more, also when its Host was killed with its
/// provider, as a restart of the box does, and recorded no exit.
fn ended(session: &SessionDescriptor) -> bool {
    session.lifecycle == SessionLifecycle::Exited
        || matches!(
            probe_local_process_generation(&session.provider_process),
            Ok(LocalProcessGenerationStatus::Absent)
        )
}

/// The launch recorded for `resumed` itself, else for the session that ran its
/// conversation last. An error only when its own record can't be read: whether
/// it was launched before is then unknown.
pub fn recorded_launch(
    catalog: &LocalSessionCatalog,
    worker: &CatalogCensusWorker,
    resumed: ResumedSession<'_>,
    maximum_workers: usize,
    budget: Duration,
) -> Result<Option<RecordedLaunch>, String> {
    let recipe = |workspace_id: &str, session_id: &str| {
        managed_rehost_recipe(catalog.discovery_root(), workspace_id, session_id)
    };
    let launch = |may_run, command: &[String], created: Option<String>| RecordedLaunch {
        may_run,
        command: command.to_vec(),
        created_unix_ms: created.and_then(|at| at.parse().ok()),
    };
    if let Some(own) = recipe(resumed.workspace_id, resumed.session_id)? {
        let selector =
            SessionSelector::new(resumed.session_id, Some(resumed.workspace_id.to_owned()));
        let command = own.rehost().command_template();
        return Ok(Some(match catalog.find(&selector) {
            Ok(session) => launch(!ended(&session), command, Some(session.created_unix_ms)),
            Err(error) => launch(error.code() != "hmux_session_not_found", command, None),
        }));
    }
    let started = Instant::now();
    let Ok(mut sessions) = list_local_sessions_isolated(catalog, worker, budget) else {
        return Ok(None);
    };
    let ran = sessions_of_conversation(
        catalog,
        sessions.clone(),
        resumed.provider_id,
        resumed.conversation_id,
        maximum_workers,
        budget.saturating_sub(started.elapsed()),
    );
    sessions.retain(|session| {
        ran.iter().any(|ran| {
            ran.conversation == SessionConversationMatch::This
                && ran.session_id == session.session_id
                && ran.workspace_id == session.workspace_id
        })
    });
    let last = sessions
        .into_iter()
        .max_by_key(|session| session.created_unix_ms.parse::<u64>().unwrap_or_default());
    Ok(last.and_then(|last| {
        let recorded = recipe(&last.workspace_id, &last.session_id).ok()??;
        let command = recorded.rehost().command_template();
        Some(launch(false, command, Some(last.created_unix_ms)))
    }))
}
