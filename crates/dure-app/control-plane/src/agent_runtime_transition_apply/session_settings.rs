//! A relaunch that inherits the launch selection keeps the conversation's own
//! model and effort.
//!
//! Claude saves `/model` and `/effort` only to the running account's settings,
//! and keeps `/effort max` in the session alone. Codex saves `/model` to the
//! running account's config, and agy both to its own settings. Dure syncs each account's settings from the
//! canonical ones before every launch, so a successor that inherits the
//! selection would otherwise run at the defaults instead of the settings the
//! conversation last used. All three record those settings on each turn.

use std::path::{Path, PathBuf};
use std::pin::Pin;

use dure_agent_transcripts::TranscriptLocations;
use dure_app::{
    AgentExecutionProfileV1, AgentInteractionProfileV1, AgentRuntimeLaunchSelectionV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1,
    AgentRuntimeTransitionStore as _, AgentSpawnModelSelectionV1, DomainStore as _, ProviderIdV1,
};
use dure_provider_profile::resume_settings::recorded_selection;
use dure_provider_profile::transcript::{
    ApiError, LimitMessage, ProviderSessionSettings, SessionModel, TranscriptRoots, bounded_prefix,
    read_api_error_roots, read_limit_message_roots, read_session_model_roots,
    read_session_settings_roots,
};

use super::ServiceState;

/// The selection a native successor launches with. A target selection with a
/// model or effort of its own is installed as requested; one that inherits
/// them, also where only the permission mode changes, adopts the settings of
/// the conversation's latest recorded turn, read from the history that the
/// successor resumes in `provider_home`: those written since Dure last
/// relaunched it with a selection of its own, when `relaunched_at_ms` names
/// that time ([`relaunched_at_ms`]).
pub(super) async fn successor_launch_selection(
    intent: &AgentRuntimeTransitionIntentV1,
    provider_home: Option<PathBuf>,
    relaunched_at_ms: Option<u64>,
) -> AgentRuntimeLaunchSelectionV1 {
    let inherited = intent.effective_launch_selection();
    let (true, Some(conversation), Some(home)) = (
        intent.inherits_model_and_effort(),
        intent.provider_conversation_ref.as_option(),
        provider_home,
    ) else {
        return inherited;
    };
    let provider = intent.source.provider_id.as_str().to_owned();
    let conversation = conversation.to_owned();
    // A provider without recorded settings, or unreadable history, leaves the
    // inherited selection unchanged.
    let observed = tokio::task::spawn_blocking(move || {
        read_session_settings_roots(
            &TranscriptRoots::in_state_directory(&home),
            &provider,
            &conversation,
            relaunched_at_ms,
        )
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();
    carry_session_settings(&intent.source.provider_id, inherited, observed)
}

/// The selection the terminal `intent` starts will launch with
/// ([`successor_launch_selection`]), read before its account is prepared.
pub(super) async fn inherited_launch_selection(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
) -> AgentRuntimeLaunchSelectionV1 {
    let source = &intent.source;
    let provider_id = intent.target_provider_id();
    if *provider_id != source.provider_id {
        return intent.effective_launch_selection();
    }
    let home = provider_home(state, provider_id, &intent.target_execution_profile).await;
    let relaunched_at_ms = relaunched_at_ms(state, source).await;
    successor_launch_selection(intent, home, relaunched_at_ms).await
}

/// `intent` with the selection its Chat starts with, where it moves a terminal
/// into Chat and inherits the model and effort: those the conversation last
/// ran on there. A Chat runs what its journal names, unlike a terminal, whose
/// start reads them itself ([`successor_launch_selection`]), so they are read
/// as the move is admitted.
///
/// Boxed here, in a frame of its own: an admission polls it deep in the stack,
/// and a future built there would keep room for a whole intent in its frame.
#[inline(never)]
pub(super) fn with_recorded_chat_selection(
    state: &ServiceState,
    intent: AgentRuntimeTransitionIntentV1,
) -> Pin<Box<dyn Future<Output = AgentRuntimeTransitionIntentV1> + Send + '_>> {
    Box::pin(async move {
        if !enters_chat(&intent) || intent.target_launch_selection.is_some() {
            return intent;
        }
        let source = &intent.source;
        let home = provider_home(state, &source.provider_id, &source.execution_profile).await;
        let relaunched_at_ms = relaunched_at_ms(state, source).await;
        recorded_chat_selection(intent, home, relaunched_at_ms).await
    })
}

async fn recorded_chat_selection(
    mut intent: AgentRuntimeTransitionIntentV1,
    provider_home: Option<PathBuf>,
    relaunched_at_ms: Option<u64>,
) -> AgentRuntimeTransitionIntentV1 {
    let recorded = successor_launch_selection(&intent, provider_home, relaunched_at_ms).await;
    if recorded != intent.effective_launch_selection() {
        intent.target_launch_selection = Some(recorded);
    }
    intent
}

/// Whether `intent` moves a terminal into Chat.
pub(super) fn enters_chat(intent: &AgentRuntimeTransitionIntentV1) -> bool {
    intent.source.interaction_profile == AgentInteractionProfileV1::NativeCli
        && intent.target_interaction_profile == AgentInteractionProfileV1::StructuredProtocol
}

/// Starts a Claude conversation that has no transcript under its own ID.
/// Claude names a conversation at its start and writes it with the first
/// message. Ended before that, or once Claude has deleted the old transcript,
/// `--resume` finds nothing and exits, every time (#4047). Claude refuses
/// `--session-id` for a conversation it does find, so a file missed here can't
/// be replaced. The new session is told when its messages are gone
/// ([`super::successor_prompt`]).
pub(super) async fn start_unwritten_conversation(
    transition: &AgentRuntimeTransitionRecordV1,
    provider_home: Option<PathBuf>,
    arguments: &mut [String],
) {
    let Some(flag) = transition
        .intent
        .provider_conversation_ref
        .as_option()
        .and_then(|conversation| {
            arguments
                .windows(2)
                .position(|pair| pair[0] == "--resume" && pair[1] == conversation)
        })
    else {
        return;
    };
    // The journal's last step before the start is the source's stop, or a
    // later wake. A later try of the same start may find what its first try
    // wrote, and must launch the same command: Hmux takes another one for a
    // new session.
    if unwritten_before(&transition.intent, provider_home, transition.updated_at_ms).await {
        tracing::info!(
            agent_id = %transition.intent.source.agent_id,
            "a Claude conversation without a transcript starts under its own ID"
        );
        arguments[flag] = "--session-id".to_owned();
    }
}

/// Whether `intent` starts a Claude conversation of which nothing written
/// before `at_ms` is left. A move to another account never does: there, a
/// missing file means the conversation didn't come along.
pub(super) async fn unwritten_before(
    intent: &AgentRuntimeTransitionIntentV1,
    provider_home: Option<PathBuf>,
    at_ms: i64,
) -> bool {
    let (Some(conversation), Some(provider_home)) =
        (intent.provider_conversation_ref.as_option(), provider_home)
    else {
        return false;
    };
    if intent.source.provider_id.as_str() != "claude" || intent.moves_account() {
        return false;
    }
    let conversation = conversation.to_owned();
    tokio::task::spawn_blocking(move || no_transcript_before(&provider_home, &conversation, at_ms))
        .await
        .unwrap_or(false)
}

fn no_transcript_before(provider_home: &Path, conversation: &str, at_ms: i64) -> bool {
    if [provider_home, &provider_home.join("projects")]
        .into_iter()
        .any(unreadable)
    {
        return false;
    }
    // Any account's copy counts, not only this one's.
    let own = TranscriptLocations {
        roots: TranscriptRoots::in_state_directory(provider_home),
        home: None,
    };
    [own, TranscriptLocations::from_environment()]
        .iter()
        .filter_map(|locations| locations.file("claude", conversation).ok())
        .all(|path| first_record_at_ms(&path).is_some_and(|at| at >= at_ms))
}

/// Whether `folder` is there but can't be listed, as one that isn't permitted
/// or a link to nowhere, such as a disk that isn't mounted.
fn unreadable(folder: &Path) -> bool {
    let missing = |error: std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
    std::fs::read_dir(folder).is_err_and(|error| {
        !(missing(error) && std::fs::symlink_metadata(folder).is_err_and(missing))
    })
}

fn first_record_at_ms(path: &std::path::Path) -> Option<i64> {
    bounded_prefix(path, 256 * 1024)?.lines().find_map(|line| {
        let record: serde_json::Value = serde_json::from_str(line).ok()?;
        let at = chrono::DateTime::parse_from_rfc3339(record.get("timestamp")?.as_str()?).ok()?;
        Some(at.timestamp_millis())
    })
}

fn carry_session_settings(
    provider_id: &ProviderIdV1,
    inherited: AgentRuntimeLaunchSelectionV1,
    observed: ProviderSessionSettings,
) -> AgentRuntimeLaunchSelectionV1 {
    let (observed_model, observed_effort) = recorded_selection(&observed);
    let model = observed_model.or(inherited.model);
    // A selection that already runs at the recorded level, such as Claude's
    // `ultracode` at `xhigh`, is kept with what it adds beyond that level.
    let effort = match (inherited.effort, observed_effort) {
        (Some(inherited), Some(observed))
            if dure_provider_adapter::native_provider_effort_level(provider_id, &inherited)
                == observed.as_str() =>
        {
            Some(inherited)
        }
        (inherited, observed) => observed.or(inherited),
    };
    AgentRuntimeLaunchSelectionV1 {
        model,
        effort,
        permission_mode: inherited.permission_mode,
    }
}

/// When Dure last relaunched the conversation with a selection of its own,
/// the person's pick or the one it moved back to (#2662): the change that
/// made `source`, or the latest before it, back through the changes that
/// carried their model and effort over from the records, as one that
/// changes only the permission mode does. The conversation runs that
/// selection since, whatever its records from before say. An initial launch
/// naming a model or effort counts too. Returns `None` if the walk reaches
/// an operation absent from the transition journal, such as a native rehost.
/// Each step goes one revision back, so the walk ends.
pub(super) async fn relaunched_at_ms(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
) -> Option<u64> {
    let mut selection = source.clone();
    loop {
        let Some(operation) = selection.selected_by_operation_id.as_ref() else {
            if selection.model.is_none() && selection.effort.is_none() {
                return None;
            }
            return u64::try_from(selection.updated_at_ms).ok();
        };
        let change = state
            .store
            .agent_runtime_transition(operation)
            .await
            .ok()
            .flatten()?;
        if !change.intent.inherits_model_and_effort() {
            return u64::try_from(selection.updated_at_ms).ok();
        }
        if change.intent.source.revision >= selection.revision {
            return None;
        }
        selection = change.intent.source;
    }
}

/// The folder in which the provider keeps the state of this account.
pub(crate) async fn provider_home(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    execution_profile: &AgentExecutionProfileV1,
) -> Option<PathBuf> {
    let resolved = state
        .credential_profiles
        .resolve_bound(provider_id, execution_profile)
        .await
        .ok()?;
    crate::provider_credential_profile::provider_state_directory(provider_id, resolved.as_ref())
}

/// The conversation `selection`'s terminal runs, by its binding, which the
/// Host pass keeps current. `None` for a Chat.
pub(crate) async fn terminal_conversation(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
) -> Option<String> {
    if selection.interaction_profile != AgentInteractionProfileV1::NativeCli {
        return None;
    }
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&selection.agent_id)
        .await;
    authority.ok()??.binding.provider_conversation_id
}

/// The model a successor of `selection` launches with when it inherits it, by
/// which the accounts it may move to are judged. Not always the one that runs
/// ([`running_model`]): a pick inside the terminal is carried over once a turn
/// ran on it ([`successor_launch_selection`]).
pub(crate) async fn successor_model(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
) -> Option<String> {
    let recorded = match terminal_conversation(state, selection).await {
        Some(conversation) => {
            recorded_since_relaunch(state, selection, &conversation, read_session_settings_roots)
                .await
        }
        None => None,
    };
    recorded
        .and_then(|settings| recorded_selection(&settings).0)
        .or_else(|| selection.model.clone())
        .map(|model| model.as_str().to_owned())
}

/// The model `conversation` runs on `source`'s account (#2662): the one
/// Claude's limit message since its latest turn names, as that turn ran out
/// of its window (it counts only through a window the account reports for
/// that name, so another name leaves the model unknown), or agy's prompt since
/// then names as picked, else that turn's,
/// which an inheriting successor launches with too, or else the selection's.
/// Only records since Dure last relaunched it with a selection of its own
/// count ([`relaunched_at_ms`]). `None` where none names one, and after a
/// `/model` since, until the next turn records the change: the successor
/// still launches with the earlier turn's model then, but a limit can't be
/// judged by a model the person has just moved off.
pub(crate) async fn running_model(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
) -> Option<String> {
    let selected = source.model.as_ref().map(|model| model.as_str().to_owned());
    let Some(conversation) = conversation else {
        return selected;
    };
    match recorded_since_relaunch(state, source, conversation, read_session_model_roots).await {
        Some(SessionModel::Recorded(model))
            if AgentSpawnModelSelectionV1::parse(&model).is_ok() =>
        {
            Some(model)
        }
        Some(SessionModel::Shown(model)) => Some(model),
        Some(SessionModel::ChangedSince) => None,
        _ => selected,
    }
}

/// Claude's message that a usage limit stopped `conversation`'s latest turn
/// on `source`'s account, where nothing ran since, by the records since Dure
/// last relaunched it, as [`running_model`] reads them (#2662).
pub(crate) async fn limit_message(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<LimitMessage> {
    recorded_since_relaunch(state, source, conversation, read_limit_message_roots)
        .await
        .flatten()
}

/// Claude's message that an API error ended `conversation`'s latest turn,
/// where nothing ran since, read as [`limit_message`] is (#4529).
pub(crate) async fn api_error(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<ApiError> {
    recorded_since_relaunch(state, source, conversation, read_api_error_roots)
        .await
        .flatten()
}

/// What `read` finds in `conversation`'s records on `source`'s account,
/// counting only those since Dure last relaunched it ([`relaunched_at_ms`]).
/// `None` where they cannot be read.
async fn recorded_since_relaunch<T: Send + 'static>(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
    read: fn(&TranscriptRoots, &str, &str, Option<u64>) -> Result<T, String>,
) -> Option<T> {
    let home = provider_home(state, &source.provider_id, &source.execution_profile).await?;
    let relaunched_at_ms = relaunched_at_ms(state, source).await;
    let provider = source.provider_id.as_str().to_owned();
    let conversation = conversation.to_owned();
    tokio::task::spawn_blocking(move || {
        read(
            &TranscriptRoots::in_state_directory(&home),
            &provider,
            &conversation,
            relaunched_at_ms,
        )
    })
    .await
    .ok()
    .and_then(Result::ok)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
        AgentProviderConversationPlanV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
        AgentRuntimeSourceStopPolicyV1, AgentSpawnEffortSelectionV1, OperationIdV1,
        ProviderPermissionModeV1, RuntimeKindIdV1, SessionBindingRecordV1,
    };

    const CONVERSATION: &str = "019f0000-0000-7000-8000-000000000287";

    fn selection(model: Option<&str>, effort: Option<&str>) -> AgentRuntimeLaunchSelectionV1 {
        AgentRuntimeLaunchSelectionV1 {
            model: model.map(|model| AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort: effort.map(|effort| AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            permission_mode: None,
        }
    }

    fn observed(model: Option<&str>, effort: Option<&str>) -> ProviderSessionSettings {
        ProviderSessionSettings {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        }
    }

    /// An account switch: the target profile changes and the selection is
    /// inherited from a source that was launched with `source` settings.
    fn account_switch(
        provider: &str,
        source: AgentRuntimeLaunchSelectionV1,
    ) -> AgentRuntimeTransitionIntentV1 {
        let agent_id = AgentIdV1::new("agent-1").unwrap();
        let intent = AgentRuntimeTransitionIntentV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new("runtime-transition-1").unwrap(),
            idempotency_key: "account-switch".into(),
            source: AgentRuntimeSelectionV1 {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                agent_id: agent_id.clone(),
                provider_id: ProviderIdV1::new(provider).unwrap(),
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: source.model,
                effort: source.effort,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            },
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: AgentCheckpointBindingAuthorityV1 {
                    schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                    binding: SessionBindingRecordV1 {
                        agent_id,
                        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                        session_id: "session-1".into(),
                        provider_conversation_id: Some(CONVERSATION.into()),
                        credential_reference_id: None,
                        binding_generation: 1,
                        bound_at_ms: 1,
                    },
                    runtime_workspace_id: "workspace-1".into(),
                    runner_principal: "runner-principal-1".into(),
                    runner_instance: "runner-instance-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host-instance-1".into(),
                    terminal_epoch: "terminal-epoch-1".into(),
                    updated_at_ms: 1,
                },
            },
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: AgentProviderConversationPlanV1::resume(CONVERSATION)
                .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "work".into(),
                credential_generation: Some("generation-1".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 2,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        };
        intent.validate().unwrap();
        intent
    }

    fn write_claude_turn(home: &std::path::Path, model: &str, effort: &str) {
        let project = home.join("projects/project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join(format!("{CONVERSATION}.jsonl")),
            format!(
                "{}\n",
                serde_json::json!({"type": "assistant", "requestedModel": model,
                    "effort": effort, "message": {"model": model, "content": "ok"}})
            ),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn account_switch_keeps_an_in_session_model_and_effort_change() {
        let home = tempfile::tempdir().unwrap();
        // Launched on the account's defaults, then `/model` and `/effort` in session.
        write_claude_turn(home.path(), "claude-sonnet-5-5", "low");
        for launched in [selection(None, None), selection(Some("opus"), Some("high"))] {
            let intent = account_switch("claude", launched);
            assert_eq!(
                successor_launch_selection(&intent, Some(home.path().into()), None).await,
                selection(Some("claude-sonnet-5-5"), Some("low"))
            );
        }
    }

    /// agy names the model and the level in one ID on each reply (#1925).
    #[tokio::test]
    async fn account_switch_keeps_the_model_and_level_picked_inside_antigravity() {
        let home = tempfile::tempdir().unwrap();
        let logs = home
            .path()
            .join("antigravity-cli/brain")
            .join(CONVERSATION)
            .join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("transcript_full.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({"type": "PLANNER_RESPONSE", "source": "MODEL",
                    "status": "DONE", "created_at": "2026-12-28T02:01:01Z",
                    "model": "gemini-4-carbon-xhigh", "content": "ok"})
            ),
        )
        .unwrap();
        for launched in [
            selection(None, None),
            selection(Some("gemini-4-neon"), Some("medium")),
        ] {
            let intent = account_switch("antigravity", launched);
            assert_eq!(
                successor_launch_selection(&intent, Some(home.path().into()), None).await,
                selection(Some("gemini-4-carbon"), Some("xhigh"))
            );
        }
    }

    /// A Chat starts with what the terminal's conversation last ran on, which
    /// its journal then names; a pick made with the move wins (#1925).
    #[tokio::test]
    async fn a_move_into_chat_takes_the_settings_of_the_latest_terminal_turn() {
        let home = tempfile::tempdir().unwrap();
        write_claude_turn(home.path(), "claude-sonnet-5-5", "low");
        let mut intent = account_switch("claude", selection(Some("opus"), Some("high")));
        intent.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        assert!(enters_chat(&intent));
        let moved = recorded_chat_selection(intent.clone(), Some(home.path().into()), None).await;
        moved.validate().unwrap();
        assert_eq!(
            moved.target_launch_selection,
            Some(selection(Some("claude-sonnet-5-5"), Some("low")))
        );
        // Without a recorded turn the move stays as it was asked.
        let unread = recorded_chat_selection(intent.clone(), None, None).await;
        assert_eq!(unread, intent);
        intent.target_launch_selection = Some(selection(Some("haiku"), Some("high")));
        let picked = recorded_chat_selection(intent.clone(), Some(home.path().into()), None).await;
        assert_eq!(picked, intent);
    }

    /// Turns from before Dure relaunched the conversation with a selection of
    /// its own ran another one: a switch after launches with that selection,
    /// and with a turn's settings again once one is written since (#2662).
    #[tokio::test]
    async fn account_switch_after_a_relaunch_skips_the_turns_before_it() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("projects/project");
        std::fs::create_dir_all(&project).unwrap();
        let at = "2026-12-26T07:00:00.000Z";
        std::fs::write(
            project.join(format!("{CONVERSATION}.jsonl")),
            format!(
                "{}\n",
                serde_json::json!({"type": "assistant", "timestamp": at,
                    "requestedModel": "claude-sonnet-5-5", "effort": "low",
                    "message": {"model": "claude-sonnet-5-5", "content": "ok"}})
            ),
        )
        .unwrap();
        let turn_ms = u64::try_from(
            chrono::DateTime::parse_from_rfc3339(at)
                .unwrap()
                .timestamp_millis(),
        )
        .unwrap();
        let intent = account_switch("claude", selection(Some("opus"), Some("high")));
        let launch = |relaunched_at_ms| {
            successor_launch_selection(&intent, Some(home.path().into()), Some(relaunched_at_ms))
        };
        assert_eq!(
            launch(turn_ms + 1).await,
            selection(Some("opus"), Some("high"))
        );
        assert_eq!(
            launch(turn_ms).await,
            selection(Some("claude-sonnet-5-5"), Some("low"))
        );
    }

    #[tokio::test]
    async fn another_permission_mode_keeps_an_in_session_model_and_effort_change() {
        let home = tempfile::tempdir().unwrap();
        write_claude_turn(home.path(), "claude-sonnet-5-5", "low");
        let launched = selection(Some("opus"), Some("high"));
        let mut intent = account_switch("claude", launched.clone());
        intent.target_execution_profile = AgentExecutionProfileV1::ProviderDefault;
        let mut asked = |model, permission_mode| {
            intent.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
                permission_mode: Some(permission_mode),
                ..selection(model, Some("high"))
            });
            intent.clone()
        };
        let mode = ProviderPermissionModeV1::AutoEdit;
        let changed = asked(Some("opus"), mode.clone());
        assert_eq!(
            successor_launch_selection(&changed, Some(home.path().into()), None).await,
            AgentRuntimeLaunchSelectionV1 {
                permission_mode: Some(mode.clone()),
                ..selection(Some("claude-sonnet-5-5"), Some("low"))
            }
        );
        // A model picked with it is the one that starts.
        let picked = asked(Some("haiku"), mode);
        assert_eq!(
            successor_launch_selection(&picked, Some(home.path().into()), None).await,
            picked.effective_launch_selection()
        );
    }

    #[tokio::test]
    async fn only_a_claude_conversation_never_written_starts_under_its_own_id() {
        let home = tempfile::tempdir().unwrap();
        let mut same_account = account_switch("claude", selection(None, None));
        same_account.target_execution_profile = AgentExecutionProfileV1::ProviderDefault;
        let mut codex = account_switch("codex", selection(None, None));
        codex.target_execution_profile = AgentExecutionProfileV1::ProviderDefault;
        let moved = account_switch("claude", selection(None, None));
        let mut stopped_at_ms = 4;
        let flag = async |intent: &AgentRuntimeTransitionIntentV1, stopped_at_ms: i64| {
            let mut transition = AgentRuntimeTransitionRecordV1::admitted(account_switch(
                "claude",
                selection(None, None),
            ))
            .unwrap();
            transition.intent = intent.clone();
            transition.updated_at_ms = stopped_at_ms;
            let mut arguments = ["--settings", "{}", "--resume", CONVERSATION].map(str::to_owned);
            start_unwritten_conversation(&transition, Some(home.path().into()), &mut arguments)
                .await;
            assert_eq!(arguments[3], CONVERSATION);
            arguments[2].clone()
        };
        assert_eq!(flag(&same_account, stopped_at_ms).await, "--session-id");
        assert_eq!(flag(&moved, stopped_at_ms).await, "--resume");
        assert_eq!(flag(&codex, stopped_at_ms).await, "--resume");
        write_claude_turn(home.path(), "claude-sonnet-5-5", "low");
        assert_eq!(flag(&same_account, stopped_at_ms).await, "--resume");
        // What the first try of this start wrote changes nothing for its next
        // try. What came before the source stopped, though after the start
        // was asked for, is the conversation.
        std::fs::write(
            home.path()
                .join(format!("projects/project/{CONVERSATION}.jsonl")),
            "{\"type\":\"mode\"}\n{\"timestamp\":\"1970-01-01T00:00:00.005Z\"}\n",
        )
        .unwrap();
        assert_eq!(flag(&same_account, stopped_at_ms).await, "--session-id");
        stopped_at_ms = 6;
        assert_eq!(flag(&same_account, stopped_at_ms).await, "--resume");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_projects_folder_that_cannot_be_read_never_reads_as_empty() {
        use std::os::unix::fs::symlink;
        let mut intent = account_switch("claude", selection(None, None));
        intent.target_execution_profile = AgentExecutionProfileV1::ProviderDefault;
        let root = tempfile::tempdir().unwrap();
        let unwritten =
            async |home: &str| unwritten_before(&intent, Some(root.path().join(home)), 4).await;
        std::fs::create_dir(root.path().join("home")).unwrap();
        assert!(unwritten("home").await);
        assert!(unwritten("not-made-yet").await);
        symlink(root.path().join("gone"), root.path().join("home/projects")).unwrap();
        assert!(!unwritten("home").await);
        symlink(root.path().join("gone"), root.path().join("linked-home")).unwrap();
        assert!(!unwritten("linked-home").await);
    }

    #[tokio::test]
    async fn an_explicit_target_or_missing_history_installs_the_selection_unchanged() {
        let home = tempfile::tempdir().unwrap();
        let mut intent = account_switch("claude", selection(Some("opus"), Some("high")));
        assert_eq!(
            successor_launch_selection(&intent, Some(home.path().into()), None).await,
            selection(Some("opus"), Some("high"))
        );
        write_claude_turn(home.path(), "claude-sonnet-5-5", "low");
        intent.target_launch_selection = Some(selection(None, Some("medium")));
        assert_eq!(
            successor_launch_selection(&intent, Some(home.path().into()), None).await,
            selection(None, Some("medium"))
        );
        // A provider whose turns record no settings keeps its selection.
        let other = account_switch("kimi", selection(Some("kimi-k2"), None));
        assert_eq!(
            successor_launch_selection(&other, Some(home.path().into()), None).await,
            selection(Some("kimi-k2"), None)
        );
    }

    #[test]
    fn recorded_settings_replace_inherited_ones_field_by_field() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let carry = |inherited, observed| carry_session_settings(&claude, inherited, observed);
        assert_eq!(
            carry(
                selection(Some("opus"), Some("high")),
                observed(None, Some("max"))
            ),
            selection(Some("opus"), Some("max"))
        );
        assert_eq!(
            carry(
                selection(None, Some("high")),
                observed(Some("claude-opus-5-5[1m]"), None)
            ),
            selection(Some("claude-opus-5-5[1m]"), Some("high"))
        );
        // A value that is not a valid selection token is not carried.
        assert_eq!(
            carry(
                selection(None, Some("high")),
                observed(Some("-x"), Some("x y"))
            ),
            selection(None, Some("high"))
        );
        // Ultracode records its turns at xhigh and keeps its own setting.
        assert_eq!(
            carry(
                selection(None, Some("ultracode")),
                observed(None, Some("xhigh"))
            ),
            selection(None, Some("ultracode"))
        );
        assert_eq!(
            carry(
                selection(None, Some("ultracode")),
                observed(None, Some("low"))
            ),
            selection(None, Some("low"))
        );
        let codex = ProviderIdV1::new("codex").unwrap();
        assert_eq!(
            carry_session_settings(
                &codex,
                selection(None, None),
                observed(Some("gpt-6-astra"), Some("low"))
            ),
            selection(Some("gpt-6-astra"), Some("low"))
        );
    }
}
