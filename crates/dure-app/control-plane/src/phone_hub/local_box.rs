//! This box's Hmux sessions for the phone hub, read with the toolchain this
//! backend validated when it started (`HmuxToolchainIdentity`), not with
//! anything the environment names.

use super::alerts::AlertOwner;
use super::chats::BackendChats;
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
    pub(super) nudges: Nudges,
}

impl<S> NudgedConversations<S> {
    fn wrote(&self, session_id: &str, result: HubAgentPromptResult) -> HubAgentPromptResult {
        if result.state != AgentPromptState::Refused && self.owner.watch_runs() {
            self.nudges.nudge(session_id);
        }
        result
    }
}

impl<S: ConversationSink> ConversationSink for NudgedConversations<S> {
    fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
        self.sink.transcript(request)
    }

    fn prompt(&self, request: PromptRequest, permission: &PhonePermission) -> HubAgentPromptResult {
        let session_id = request.session_id.clone();
        let result = self.sink.prompt(request, permission);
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
        backend_log::record(phone_answered(
            PhoneId::of(&answer.device_id.to_owned()),
            SessionId::of(&answer.session_id.to_owned()),
            AskId::of(&answer.attention_id.to_owned()),
            match answer.kind {
                AnsweredKind::Approval => PhoneAnswerKind::Approval,
                AnsweredKind::Question => PhoneAnswerKind::Question,
            },
            match answer.state {
                AgentPromptState::WrittenToPty => PhoneAnswerOutcome::Written,
                AgentPromptState::Refused => PhoneAnswerOutcome::Refused,
                AgentPromptState::Unknown => PhoneAnswerOutcome::Unknown,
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
