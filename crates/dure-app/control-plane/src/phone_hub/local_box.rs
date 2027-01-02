//! This box's Hmux sessions for the phone hub, read with the toolchain this
//! backend validated when it started (`HmuxToolchainIdentity`), not with
//! anything the environment names.

use super::alerts::AlertOwner;
use super::chats::BackendChats;
use super::reconcile_wakes::ReconcileWakes;
use crate::HmuxToolchainIdentity;
use crate::backend_log::{
    self,
    event::{AskId, PhoneAnswerKind, PhoneAnswerOutcome, PhoneId, SessionId, phone_answered},
};
use crate::host_pass::Nudges;
use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
use dure_hub_protocol::conversation::{
    AgentPromptState, HubAgentPromptResult, HubConversationImageResult,
    HubConversationTranscriptResult,
};
use dure_hub_protocol::watch::Changes;
use dure_phone_hub::conversation::{
    AnsweredKind, ApprovalAnswerRequest, ConversationSink, ImageRequest, PhoneAnswered,
    PromptRequest, QuestionAnswerRequest, Refusal, SessionRequest, TranscriptRequest,
};
use dure_phone_hub::host::{LocalBox, RecordedConversations};
use dure_phone_hub::permission::PhonePermission;
use hmux_client::{
    CatalogCensusWorker, ClientError, LocalSessionCatalog, SessionDescriptor,
    list_local_sessions_isolated,
};
use std::sync::Arc;
use std::time::Duration;

pub(super) struct BackendBox {
    pub(super) hmux: HmuxToolchainIdentity,
    /// This backend's records, which keep the conversation each agent was on
    /// after its Host ended.
    pub(super) records: Arc<BackendChats>,
}

impl LocalBox for BackendBox {
    fn remember_resume(&self, choice: hmux_client::ResumeChoice) -> bool {
        self.records
            .backend()
            .is_ok_and(|state| crate::resume_choice::remember(&state, choice).is_ok())
    }

    fn prompt_guard(
        &self,
        request: &PromptRequest,
        permission: &PhonePermission,
    ) -> Result<Box<dyn Send>, HubAgentPromptResult> {
        let backend = self.records.backend().map_err(|_| {
            HubAgentPromptResult::refused(
                dure_hub_protocol::conversation::ConversationRefusal::Unavailable,
                "The backend is closing",
            )
        })?;
        let guard = self
            .records
            .wait(
                Duration::from_secs(10),
                terminal_prompt(&backend, request, permission),
            )
            .ok_or_else(|| HubAgentPromptResult::unknown("The backend did not answer in time"))??;
        Ok(Box::new(guard))
    }

    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        Ok(LocalSessionCatalog::new(&self.hmux.discovery_root))
    }

    fn census(&self, budget: Duration) -> Result<Vec<SessionDescriptor>, String> {
        // The census runs in `hmux-runtime`, as the desktop's does: a stalled
        // Host costs that child its budget, never this backend.
        list_local_sessions_isolated(
            &LocalSessionCatalog::new(&self.hmux.discovery_root),
            &CatalogCensusWorker::new(&self.hmux.runtime_executable_path),
            budget,
        )
        .map_err(|error| error.to_string())
    }

    fn process_started_unix_ms(&self, process_id: u32) -> Option<u64> {
        hebbian_process_sampler::process_start_time(process_id)
            .and_then(hebbian_process_sampler::process_start_unix_ms)
    }

    fn session_processes_gone(&self, session: &SessionDescriptor) -> bool {
        hmux_client::local_session_processes_gone(session)
    }

    fn recorded_conversations(&self) -> Option<&dyn RecordedConversations> {
        Some(self.records.as_ref())
    }
}

/// This box's conversations as the hub serves them to phones. While the
/// watch runs, a prompt or an answer a phone may have written
/// nudges the Host pass to read that agent, so one the phone set working
/// moves to the quick pace (#1246 S3 design 6.3).
pub(super) struct NudgedConversations<S> {
    pub(super) sink: S,
    pub(super) owner: Arc<AlertOwner>,
    pub(super) wakes: Arc<ReconcileWakes>,
    pub(super) nudges: Nudges,
}

impl<S> NudgedConversations<S> {
    fn wrote(&self, session_id: &str, result: HubAgentPromptResult) -> HubAgentPromptResult {
        if matches!(
            result.state,
            AgentPromptState::WrittenToPty | AgentPromptState::Unknown
        ) && self.owner.watch_runs()
        {
            self.nudges.nudge(session_id);
        }
        result
    }
}

impl<S: ConversationSink> ConversationSink for NudgedConversations<S> {
    fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
        self.sink.transcript(request)
    }

    fn prompt(
        &self,
        request: PromptRequest,
        permission: &PhonePermission,
        source: dure_phone_hub::conversation::PromptSource,
    ) -> HubAgentPromptResult {
        let session_id = request.session_id.clone();
        let result = self.sink.prompt(request, permission, source);
        self.wrote(&session_id, result)
    }

    fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult {
        self.sink.background_work(request)
    }

    fn approval_answer(
        &self,
        request: ApprovalAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult {
        let session_id = request.session_id.clone();
        let result = self.sink.approval_answer(request, permission);
        self.wrote(&session_id, result)
    }

    fn question_answer(
        &self,
        request: QuestionAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult {
        let session_id = request.session_id.clone();
        let result = self.sink.question_answer(request, permission);
        self.wrote(&session_id, result)
    }

    fn answered(&self, answer: PhoneAnswered<'_>) {
        if answer.state == AgentPromptState::WrittenToPty && !answer.device_id.is_empty() {
            self.wakes.phone_answered_terminal(
                answer.device_id,
                answer.session_id,
                answer.attention_id,
                answer.kind == AnsweredKind::Approval,
            );
        }
        backend_log::record(phone_answered(
            PhoneId::of(answer.device_id),
            SessionId::of(answer.session_id),
            AskId::of(answer.attention_id),
            match answer.kind {
                AnsweredKind::Approval => PhoneAnswerKind::Approval,
                AnsweredKind::Question => PhoneAnswerKind::Question,
            },
            match answer.state {
                AgentPromptState::WrittenToPty => PhoneAnswerOutcome::Written,
                AgentPromptState::Refused => PhoneAnswerOutcome::Refused,
                AgentPromptState::Waiting | AgentPromptState::Unknown => {
                    PhoneAnswerOutcome::Unknown
                }
            },
        ));
    }

    fn image(&self, request: ImageRequest) -> HubConversationImageResult {
        self.sink.image(request)
    }

    fn attachment(&self, request: ImageRequest) -> HubConversationImageResult {
        self.sink.attachment(request)
    }

    fn watch(&self, request: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
        self.sink.watch(request)
    }
}

// Neither lock is held for long unless the terminal is slow. Past this the text
// goes back to the phone's message box: nothing was written.
const LOCK_WITHIN: Duration = Duration::from_secs(4);
// Older rows of one terminal can name it again, so an owner is not one row.
const MAX_OWNERS: u32 = 8;

// Return the owned guards to the synchronous caller. They must live through the
// Host's confirmed write, including any attachment transfer, so that no
// handover starts under it. Only a handover changes what happens to a message:
// without one, neither another operation on the agent nor a stale or doubled
// binding is a reason to wait or to refuse what the Host itself still checks.
pub(crate) async fn terminal_prompt(
    state: &crate::ServiceState,
    request: &PromptRequest,
    permission: &PhonePermission,
) -> Result<Vec<tokio::sync::OwnedMutexGuard<()>>, HubAgentPromptResult> {
    use crate::agent_compaction::handover;
    use crate::agent_runtime_projection::{AgentRuntimeObservedV1 as Observed, read_locked};
    use dure_app::AgentRuntimeBindingAuthorityV1::NativeCli;
    let refuse = || {
        HubAgentPromptResult::refused(
            dure_hub_protocol::conversation::ConversationRefusal::Unavailable,
            "This agent cannot take this message now",
        )
    };
    let mut owners: Vec<_> = crate::agent_runtime_session_lookup::session_owners(
        state,
        &request.session_id,
        Some(&request.workspace_id),
        MAX_OWNERS,
    )
    .await
    .ok_or_else(refuse)?
    .into_iter()
    .map(|owner| owner.binding.agent_id)
    .collect();
    owners.sort();
    owners.dedup();
    let queues = async || {
        for id in &owners {
            if state
                .store
                .context_queues_input(id, &request.session_id)
                .await
                .map_err(|_| refuse())?
            {
                return Ok::<_, HubAgentPromptResult>(true);
            }
        }
        Ok(false)
    };
    if !owners.is_empty() && !state.is_mutation_authority() {
        return Err(refuse());
    }
    let writing = tokio::time::timeout(LOCK_WITHIN, handover::hold_starts(state, &owners))
        .await
        .map_err(|_| refuse())?;
    if !queues().await? {
        return Ok(writing);
    }
    // The agent's own lock comes first for whoever takes both.
    drop(writing);
    let [id] = owners.as_slice() else {
        return Err(refuse());
    };
    let guard = tokio::time::timeout(LOCK_WITHIN, state.agent_operations.acquire(id))
        .await
        .map_err(|_| refuse())?;
    if !queues().await? {
        // It ended meanwhile, and none starts while the agent is held.
        return Ok(vec![guard]);
    }
    let observed = read_locked(state, id).await.map_err(|_| refuse())?;
    let (selection, authority) = match &observed {
        Observed::Stable {
            selection,
            authority,
        } => (selection.as_ref(), authority.as_ref()),
        Observed::Transitioning { transition, .. } => (
            &transition.intent.source,
            &transition.intent.source_authority,
        ),
        _ => return Err(refuse()),
    };
    let NativeCli { authority } = authority else {
        return Err(refuse());
    };
    if authority.binding.session_id != request.session_id
        || authority.runtime_workspace_id != request.workspace_id
        || authority.terminal_epoch != request.expected_terminal_epoch
        || !request.keep_during_handover
        || !request.attachments.is_empty()
        || permission.to_write().is_err()
    {
        return Err(refuse());
    }
    let kept = handover::hold_input(state, selection, authority, &request.text)
        .await
        .map_err(|_| refuse())?;
    if kept.is_none() {
        return Ok(vec![guard]);
    }
    Err(HubAgentPromptResult::waiting())
}
