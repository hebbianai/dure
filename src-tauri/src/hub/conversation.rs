//! A phone reads one local agent's conversation and types a prompt into it.
//!
//! # Who decides what
//!
//! - **The transcript** is read with the desktop's provider transcript reader,
//!   for the conversation the Hmux Host observed on the session, from the
//!   default state root or the account profile the agent runs under
//!   (`conv::transcript_activity_any_account`): the newest messages, or, while
//!   the agent works, only what was appended since the phone's cursor
//!   ([`transcript_answer`]). The phone names a session, never a provider file
//!   or conversation to read.
//! - **A watch** of the transcript is the desktop's own follow of its file
//!   (`conversation_watch.rs`).
//! - **The prompt** is admitted by the Hmux Host, through the same
//!   agent-prompt input the control plane's `agent_runtime.native.input`
//!   sends: the Host writes only when it observes the agent idle, with no
//!   attention raised, on the expected conversation, and writes the text and
//!   its submit as one record.
//! - **This module** routes the request to this desktop's sessions, refuses
//!   what it can prove before touching the Host (another box, another process,
//!   another conversation, no conversation yet), and names a Host refusal from
//!   what the Host observes once it has refused. It never re-decides what the
//!   Host admits.
//!
//! - **An approval answer** is admitted by the Hmux Host too, as an attention
//!   response: it writes the provider's keys only while that exact approval
//!   is pending and no one has typed into the terminal since it was raised.
//! - **An image** a transcript answer named is read from the conversation the
//!   Host observes now, and only when it is the one the answer was from: the
//!   provider transcript reader returns only the images of the person's own
//!   message, each bounded to `MAX_CONVERSATION_IMAGE_BYTES`. A message's
//!   images are read once for all of its thumbnails (`record_images`).
//!
//! Sessions on remote hosts are refused `remote_unsupported` for now: their
//! transcript lives on the remote machine.

use super::record_images::{RecordImages, RecordKey};
use super::watch::Changes;
use crate::conv::{ActivityPage, NewerCursor, ProviderConversationActivity};
use dure_hub_protocol::background_work::{
    HubAgentBackgroundWorkResult, HubBackgroundWorkCounts, HubBackgroundWorkItem,
    HubBackgroundWorkKind, HubBackgroundWorkSteps,
};
use dure_hub_protocol::conversation::{
    normalize_agent_prompt, ConversationCursor, ConversationEntry, ConversationImage,
    ConversationRefusal, ConversationRole, HubAgentPromptResult, HubConversationImageResult,
    HubConversationTranscriptResult, TranscriptParts, TranscriptPosition,
    MAX_CONVERSATION_IMAGE_BYTES,
};
use dure_provider_profile::background_work::{BackgroundWorkKind, BackgroundWorkList};
use dure_provider_profile::transcript::{
    ConversationTurnRole, ProviderTranscriptAttachment, TranscriptImage, MAX_RECORD_IMAGE_BYTES,
};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateDescriptor, ClientError, LocalSessionCatalog,
    ProviderConversationIdentityDescriptor, ProviderConversationIdentitySeed,
    ProviderConversationIdentitySource, SessionClass, SessionDescriptor, SessionFence,
    SessionHealth, SessionLifecycle, SessionSelector, TerminalSurfaceAttachment,
};
use std::sync::Arc;
use std::time::Duration;

/// How long the Host has to admit and confirm one prompt. The phone's
/// connection waits longer than this (`server::CONNECTION_TIMEOUT`).
const PROMPT_TIMEOUT: Duration = Duration::from_secs(10);

/// The providers whose transcript the desktop reads and whose native agent
/// takes an existing-conversation prompt.
const CONVERSATION_PROVIDERS: [&str; 2] = ["claude", "codex"];

/// Whether this desktop answers conversation requests for a local session: a
/// managed native Claude Code or Codex agent. Shells and standalone sessions
/// have no Host-observed conversation and take no agent prompt.
#[must_use]
pub fn serves_conversation(session_class: &SessionClass, provider_id: &str) -> bool {
    *session_class == SessionClass::Managed && CONVERSATION_PROVIDERS.contains(&provider_id)
}

/// Whether the catalog offers a chat for a local session: one this desktop
/// serves whose manifest still says it runs. An exited session would only be
/// refused.
#[must_use]
pub fn offers_conversation(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    *lifecycle == SessionLifecycle::Ready && serves_conversation(session_class, provider_id)
}

/// Whether the catalog offers a session's background work: a chat this
/// desktop serves whose provider records it (Claude Code).
#[must_use]
pub fn offers_background_work(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    provider_id == "claude" && offers_conversation(session_class, provider_id, lifecycle)
}

/// Whether the catalog offers following a session's transcript while its
/// agent works (`ConversationWatchV1`, and reads of what was appended): a
/// chat this desktop serves whose provider's transcript is read on from
/// where a read ended.
#[must_use]
pub fn offers_conversation_watch(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    dure_provider_profile::transcript::reads_appended(provider_id)
        && offers_conversation(session_class, provider_id, lifecycle)
}

/// Whether the catalog offers answering a session's approvals from the chat:
/// a chat this desktop serves whose provider's approval prompt it knows.
#[must_use]
pub fn offers_approval_answer(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    dure_provider_adapter::native_approval::native_approval_answer_keys(provider_id, "approve")
        .is_some()
        && offers_conversation(session_class, provider_id, lifecycle)
}

/// Whether the catalog offers a prompt during a turn: a chat this desktop
/// serves whose provider takes typed input while it works, on a Host that
/// negotiates `agent_prompt_while_working_v1`. A Host started before it
/// admits only a ready prompt.
#[must_use]
pub fn offers_prompt_while_working(descriptor: &SessionDescriptor) -> bool {
    takes_input_while_working(&descriptor.provider_id)
        && descriptor
            .capabilities
            .iter()
            .any(|capability| capability == hmux_client::AGENT_PROMPT_WHILE_WORKING_CAPABILITY)
        && offers_conversation(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        )
}

/// The provider adapter's word that the provider's prompt takes typed input
/// while a turn runs. A prompt then asks the Host to admit it during a turn
/// too; the Host still decides.
fn takes_input_while_working(provider_id: &str) -> bool {
    dure_app::ProviderIdV1::new(provider_id).is_ok_and(|provider| {
        dure_provider_adapter::native_provider_accepts_input_while_working(&provider)
    })
}

/// Where the request's box is, from this hub's point of view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoxRoute {
    /// The box this desktop's own Hmux sessions belong to.
    Local,
    /// A remote host this desktop reaches over SSH.
    Remote,
    /// No box this hub knows.
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub limit: Option<u32>,
    pub after: Option<ConversationCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub text: String,
    pub expected_terminal_epoch: String,
    pub expected_conversation_id: Option<String>,
}

/// A request that names one session and nothing else.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionRequest {
    pub workspace_id: String,
    pub session_id: String,
}

/// One image a transcript answer named, by its place in the conversation
/// that answer was from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImageRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub expected_conversation_id: String,
    pub record: u64,
    pub index: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalAnswerRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub expected_terminal_epoch: String,
    pub attention_id: String,
    pub choice: String,
}

/// The side that reads and writes this desktop's agent sessions.
pub trait ConversationSink: Send + Sync {
    fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult;
    fn prompt(&self, request: PromptRequest) -> HubAgentPromptResult;
    fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult;
    fn approval_answer(&self, request: ApprovalAnswerRequest) -> HubAgentPromptResult;
    fn image(&self, request: ImageRequest) -> HubConversationImageResult;
    /// Follow the session's transcript for a watch.
    fn watch(&self, request: SessionRequest) -> Result<Box<dyn Changes>, Refusal>;
}

/// Why a request was not answered, and a sentence for a person.
pub type Refusal = (ConversationRefusal, String);

/// Follow one session's transcript for a watch, if it is this desktop's to
/// follow. Routed and admitted exactly as the transcript is.
pub fn open_watch(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: SessionRequest,
) -> Result<Box<dyn Changes>, Refusal> {
    admit(route, sink, &request.workspace_id, &request.session_id)
        .map_err(|(code, detail)| (code, detail.to_string()))?
        .watch(request)
}

/// Answer one session's pending approval, if it is this desktop's to write.
pub fn answer_approval(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: ApprovalAnswerRequest,
) -> HubAgentPromptResult {
    let sink = match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink,
        Err((code, detail)) => return HubAgentPromptResult::refused(code, detail),
    };
    if !bounded_identifier(&request.expected_terminal_epoch)
        || !bounded_identifier(&request.attention_id)
        || hmux_client::AgentApprovalChoice::parse(&request.choice).is_none()
    {
        return HubAgentPromptResult::refused(
            ConversationRefusal::InvalidRequest,
            "The answer does not name a valid process, approval or choice",
        );
    }
    sink.approval_answer(request)
}

fn attention_changed() -> HubAgentPromptResult {
    HubAgentPromptResult::refused(
        ConversationRefusal::AttentionChanged,
        "This approval was already answered. Open the terminal to see where the agent is",
    )
}

/// List one session's running background work, if it is this desktop's to
/// read. Routed and admitted exactly as the transcript is.
pub fn answer_background_work(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: SessionRequest,
) -> HubAgentBackgroundWorkResult {
    match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink.background_work(request),
        Err((code, detail)) => HubAgentBackgroundWorkResult::refused(code, detail),
    }
}

/// The desktop's list in the phone's wire shape.
#[must_use]
pub fn hub_background_work(list: BackgroundWorkList) -> HubAgentBackgroundWorkResult {
    let items = list
        .items
        .into_iter()
        .map(|item| HubBackgroundWorkItem {
            id: item.id,
            kind: match item.kind {
                BackgroundWorkKind::Subagent => HubBackgroundWorkKind::Subagent,
                BackgroundWorkKind::Workflow => HubBackgroundWorkKind::Workflow,
                BackgroundWorkKind::Shell => HubBackgroundWorkKind::Shell,
                BackgroundWorkKind::Monitor => HubBackgroundWorkKind::Monitor,
            },
            label: item.label,
            started_unix_ms: item.started_unix_ms,
            steps: item.steps.map(|steps| HubBackgroundWorkSteps {
                done: steps.done,
                total: steps.total,
            }),
            tokens: item.tokens,
        })
        .collect();
    HubAgentBackgroundWorkResult::listed(
        items,
        HubBackgroundWorkCounts {
            subagents: list.counts.subagents,
            workflows: list.counts.workflows,
            shells: list.counts.shells,
            monitors: list.counts.monitors,
        },
        list.truncated,
    )
}

/// Read one session's conversation, if it is this desktop's to read.
pub fn answer_transcript(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: TranscriptRequest,
) -> HubConversationTranscriptResult {
    match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink.transcript(request),
        Err((code, detail)) => HubConversationTranscriptResult::refused(code, detail),
    }
}

/// Read one image of a session's conversation, if it is this desktop's to
/// read.
pub fn answer_image(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: ImageRequest,
) -> HubConversationImageResult {
    let sink = match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink,
        Err((code, detail)) => return HubConversationImageResult::refused(code, detail),
    };
    if !bounded_identifier(&request.expected_conversation_id) {
        return HubConversationImageResult::refused(
            ConversationRefusal::InvalidRequest,
            "The image does not name a valid conversation",
        );
    }
    sink.image(request)
}

/// Type one prompt into a session's agent, if it is this desktop's to write.
pub fn answer_prompt(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    mut request: PromptRequest,
) -> HubAgentPromptResult {
    let sink = match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink,
        Err((code, detail)) => return HubAgentPromptResult::refused(code, detail),
    };
    // The same normalization the phone applies before sending, so both sides
    // agree on the bytes and the limit; the refusal names the limit.
    request.text = match normalize_agent_prompt(&request.text) {
        Ok(text) => text,
        Err(error) => {
            return HubAgentPromptResult::refused(
                ConversationRefusal::InvalidRequest,
                error.to_string(),
            )
        }
    };
    if !bounded_identifier(&request.expected_terminal_epoch)
        || request
            .expected_conversation_id
            .as_deref()
            .is_some_and(|id| !bounded_identifier(id))
    {
        return HubAgentPromptResult::refused(
            ConversationRefusal::InvalidRequest,
            "The prompt does not name a valid process or conversation",
        );
    }
    sink.prompt(request)
}

/// The sink to ask, once the request is this desktop's own and names a
/// session it could hold.
fn admit<'a>(
    route: BoxRoute,
    sink: Option<&'a dyn ConversationSink>,
    workspace_id: &str,
    session_id: &str,
) -> Result<&'a dyn ConversationSink, (ConversationRefusal, &'static str)> {
    match route {
        BoxRoute::Remote => Err((
            ConversationRefusal::RemoteUnsupported,
            "Conversations of sessions on remote hosts are not served yet. Open the terminal",
        )),
        BoxRoute::Unknown => Err((
            ConversationRefusal::SessionNotFound,
            "This desktop serves no such session",
        )),
        BoxRoute::Local => {
            let sink = sink.ok_or((
                ConversationRefusal::Unavailable,
                "This desktop cannot serve agent conversations",
            ))?;
            if !bounded_identifier(workspace_id) || !bounded_identifier(session_id) {
                return Err((
                    ConversationRefusal::InvalidRequest,
                    "The session is not named validly",
                ));
            }
            Ok(sink)
        }
    }
}

/// The identifier shape Hmux accepts (`hmux::validate_identifier`).
fn bounded_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

/// Name an inspection that did not observe a healthy Host.
///
/// Only an exited session is reported as not running. A probe that ran out of
/// its time, or a transport that did not answer, says nothing about the agent
/// — on a busy desktop a live one does that — so it is its own, retryable
/// code.
fn health_refusal(health: SessionHealth) -> Option<(ConversationRefusal, &'static str)> {
    match health {
        SessionHealth::Healthy => None,
        SessionHealth::Unprobed | SessionHealth::StaleTransport => Some((
            ConversationRefusal::ProbeTimeout,
            "The session's Host did not answer in time. Ask again",
        )),
        SessionHealth::IncompatibleProtocol => Some((
            ConversationRefusal::UnsupportedRuntime,
            "This session's Host cannot serve its conversation",
        )),
        SessionHealth::GenerationChanged => Some((
            ConversationRefusal::IdentityChanged,
            "The agent's process changed. Read the conversation again",
        )),
        SessionHealth::Exited => {
            Some((ConversationRefusal::Unavailable, "The session has exited"))
        }
    }
}

/// The Host-owned facts one answer is decided on, captured in one handshake.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedAgent {
    pub terminal_epoch: String,
    pub conversation: Option<ObservedConversation>,
    pub runtime: Option<ObservedRuntime>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedConversation {
    pub provider_id: String,
    pub conversation_id: String,
    /// The provider itself reported it, rather than the launch request
    /// naming it. Only such an identity admits an existing-conversation
    /// prompt.
    pub reported_by_provider: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObservedRuntime {
    pub revision: u64,
    pub turn_completed_count: u64,
    /// A turn is running: the agent works on a prompt. Background work after
    /// a turn ended is not a turn.
    pub turn_open: bool,
    /// The provider runs and works, on a turn or on background work after it.
    pub working: bool,
    pub attention: bool,
}

impl ObservedAgent {
    /// Keep only what the Host reported for this process: a projection from
    /// another terminal epoch describes a provider that is gone.
    #[must_use]
    pub fn from_host(
        terminal_epoch: &str,
        identity: Option<&ProviderConversationIdentityDescriptor>,
        runtime: Option<&AgentRuntimeStateDescriptor>,
    ) -> Self {
        let conversation = identity
            .filter(|identity| identity.terminal_epoch == terminal_epoch)
            .map(|identity| ObservedConversation {
                provider_id: identity.provider_id.clone(),
                conversation_id: identity.conversation_id.clone(),
                reported_by_provider: identity.source
                    == ProviderConversationIdentitySource::ProviderEvent,
            });
        let runtime = runtime
            .filter(|runtime| runtime.terminal_epoch == terminal_epoch)
            .and_then(|runtime| {
                Some(ObservedRuntime {
                    revision: runtime.revision.parse().ok()?,
                    turn_completed_count: runtime.turn_completed_count.parse().ok()?,
                    turn_open: runtime.lifecycle == AgentRuntimeLifecycle::Running
                        && runtime.activity == AgentRuntimeActivity::Working
                        && !runtime.background_work,
                    working: runtime.lifecycle == AgentRuntimeLifecycle::Running
                        && runtime.activity == AgentRuntimeActivity::Working,
                    attention: runtime.attention != AgentRuntimeAttention::None
                        || runtime.attention_id.is_some(),
                })
            });
        Self {
            terminal_epoch: terminal_epoch.to_string(),
            conversation,
            runtime,
        }
    }

    fn cursor(&self, conversation: &ObservedConversation) -> ConversationCursor {
        ConversationCursor {
            terminal_epoch: self.terminal_epoch.clone(),
            conversation_id: conversation.conversation_id.clone(),
            turn_completed_count: self.runtime.map_or(0, |runtime| runtime.turn_completed_count),
            turn_open: self.runtime.is_some_and(|runtime| runtime.turn_open),
            runtime_revision: self.runtime.map_or(0, |runtime| runtime.revision),
            transcript: None,
        }
    }

    /// Still the process and conversation a prompt was fenced on.
    fn is_on(&self, expected_terminal_epoch: &str, expected: &ProviderConversationIdentitySeed) -> bool {
        self.terminal_epoch == expected_terminal_epoch
            && self.conversation.as_ref().is_some_and(|conversation| {
                conversation.provider_id == expected.provider_id()
                    && conversation.conversation_id == expected.conversation_id()
            })
    }
}

/// Answer a transcript request from what the Host observed. `read` is the
/// provider transcript reader, asked for one page of the conversation: the
/// newest, or what was appended after a position. While the turns are the
/// same it reads nothing for an idle agent, and only what was appended for a
/// working one whose cursor carries a position.
pub fn transcript_answer(
    observed: &ObservedAgent,
    request: &TranscriptRequest,
    mut read: impl FnMut(&str, &str, ActivityPage) -> Result<ProviderConversationActivity, String>,
) -> HubConversationTranscriptResult {
    let Some(conversation) = &observed.conversation else {
        return HubConversationTranscriptResult::refused(
            ConversationRefusal::ConversationUnknown,
            "The agent has not reported its conversation yet",
        );
    };
    let cursor = observed.cursor(conversation);
    // Without the Host's runtime state the cursor cannot see a turn start or
    // complete, so it never vouches for the same turns. The runtime revision
    // moves on every progress event and does not decide it (`same_turns_as`).
    let same_turns = request
        .after
        .as_ref()
        .filter(|after| observed.runtime.is_some() && after.same_turns_as(&cursor));
    if let Some(after) = same_turns {
        let working = observed.runtime.is_some_and(|runtime| runtime.working);
        let Some(position) = after.transcript.as_ref().filter(|_| working) else {
            return HubConversationTranscriptResult::unchanged(
                conversation.provider_id.clone(),
                conversation.conversation_id.clone(),
                ConversationCursor {
                    transcript: after.transcript.clone(),
                    ..cursor
                },
            );
        };
        let appended = read(
            &conversation.provider_id,
            &conversation.conversation_id,
            ActivityPage::After(NewerCursor {
                offset: position.offset,
                file: position.file.clone(),
            }),
        );
        if let Some(answer) = appended
            .ok()
            .and_then(|page| appended_answer(conversation, &cursor, page, request.limit))
        {
            return answer;
        }
    }
    match read(
        &conversation.provider_id,
        &conversation.conversation_id,
        ActivityPage::Newest,
    ) {
        Ok(page) => HubConversationTranscriptResult::transcript(
            transcript_parts(conversation, &cursor, page),
            request.limit,
        ),
        Err(detail) => HubConversationTranscriptResult::refused(
            ConversationRefusal::TranscriptUnavailable,
            format!("Could not read the provider transcript: {detail}"),
        ),
    }
}

/// What a read after the cursor's position answers: `unchanged` when nothing
/// appended is a message, the appended messages when they all fit one answer,
/// and `None` when only a whole read answers — the read could not reach back
/// to the position or names none to continue from, or holds more than one
/// answer.
fn appended_answer(
    conversation: &ObservedConversation,
    cursor: &ConversationCursor,
    page: ProviderConversationActivity,
    limit: Option<u32>,
) -> Option<HubConversationTranscriptResult> {
    if page.older_cursor.is_some() || page.newer_cursor.is_none() {
        return None;
    }
    let parts = transcript_parts(conversation, cursor, page);
    if parts.entries.is_empty() {
        return Some(HubConversationTranscriptResult::unchanged(
            parts.provider,
            parts.conversation_id,
            parts.cursor,
        ));
    }
    HubConversationTranscriptResult::appended(parts, limit)
}

/// One read of the transcript as the phone's messages, with the cursor naming
/// where the read ended. Tool calls stay on the desktop.
fn transcript_parts(
    conversation: &ObservedConversation,
    cursor: &ConversationCursor,
    page: ProviderConversationActivity,
) -> TranscriptParts {
    let transcript = page.newer_cursor.map(|read| TranscriptPosition {
        offset: read.offset,
        file: read.file,
    });
    TranscriptParts {
        provider: conversation.provider_id.clone(),
        conversation_id: conversation.conversation_id.clone(),
        entries: page
            .transcript
            .entries
            .into_iter()
            .map(|entry| ConversationEntry {
                role: match entry.role {
                    ConversationTurnRole::User => ConversationRole::User,
                    ConversationTurnRole::Agent => ConversationRole::Agent,
                },
                text: entry.text,
                truncated: false,
                images: entry
                    .attachments
                    .into_iter()
                    .map(conversation_image)
                    .collect(),
            })
            .collect(),
        final_response: page.transcript.final_response,
        history_complete: page.transcript.history_complete,
        cursor: ConversationCursor {
            transcript,
            ..cursor.clone()
        },
    }
}

/// What the phone is told of an attachment: an image, by its place in the
/// transcript.
fn conversation_image(attachment: ProviderTranscriptAttachment) -> ConversationImage {
    match attachment {
        ProviderTranscriptAttachment::Image(image) => ConversationImage {
            record: image.record,
            index: image.index,
            media_type: image.media_type,
            byte_size: image.byte_size,
            width: image.width,
            height: image.height,
            paste_id: image.paste_id,
        },
    }
}

/// The images of the record an image request names, from what the Host
/// observed: only from the conversation the agent is on now, and only when
/// that is the one the phone's answer was from, since a record's place means
/// nothing in another transcript. `read` reads a record's images; it is not
/// called for another conversation.
pub fn record_images(
    observed: &ObservedAgent,
    request: &ImageRequest,
    read: impl FnOnce(&str, &str) -> Result<Vec<Option<TranscriptImage>>, String>,
) -> Result<Vec<Option<TranscriptImage>>, HubConversationImageResult> {
    let Some(conversation) = &observed.conversation else {
        return Err(HubConversationImageResult::refused(
            ConversationRefusal::ConversationUnknown,
            "The agent has not reported its conversation yet",
        ));
    };
    if conversation.conversation_id != request.expected_conversation_id {
        return Err(HubConversationImageResult::refused(
            ConversationRefusal::IdentityChanged,
            "The agent is on another conversation now",
        ));
    }
    read(&conversation.provider_id, &conversation.conversation_id).map_err(|detail| {
        HubConversationImageResult::refused(
            ConversationRefusal::TranscriptUnavailable,
            format!("Could not read the image: {detail}"),
        )
    })
}

/// The answer for the `index`th of a record's images: its bytes, or
/// `unavailable` when that place holds none the phone can show.
#[must_use]
pub fn image_answer(images: &[Option<TranscriptImage>], index: u32) -> HubConversationImageResult {
    match usize::try_from(index)
        .ok()
        .and_then(|index| images.get(index))
    {
        Some(Some(image)) => {
            HubConversationImageResult::image(image.mime.clone(), image.data_b64.clone())
        }
        _ => HubConversationImageResult::unavailable(),
    }
}

/// The agent's running background work, decided in this one place: the
/// provider's records list the items and the Host's facts gate them. Nothing
/// is read unless the Host reports the provider running and working, so an
/// item whose end the records never got (a crash, a replaced process) cannot
/// show while the agent is idle, and `provider_started_unix_ms` drops items an
/// earlier process started. `read` is the provider record reader.
pub fn background_work_answer(
    observed: &ObservedAgent,
    provider_started_unix_ms: Option<u64>,
    read: impl FnOnce(&str, &str, Option<u64>) -> BackgroundWorkList,
) -> BackgroundWorkList {
    let (Some(runtime), Some(conversation)) = (observed.runtime, &observed.conversation) else {
        return BackgroundWorkList::default();
    };
    if !runtime.working || conversation.provider_id != "claude" {
        return BackgroundWorkList::default();
    }
    read(
        &conversation.provider_id,
        &conversation.conversation_id,
        provider_started_unix_ms,
    )
}

/// When the provider process started, on the wall clock the provider's
/// records use: the Windows runtime's start marker, or the operating system's
/// process start on macOS and Linux. Unknown leaves the Host gate alone.
fn provider_started_unix_ms(process: &hmux_client::ProcessDescriptor) -> Option<u64> {
    if let Some(started) = windows_start_marker_unix_ms(&process.start_marker) {
        return Some(started);
    }
    #[cfg(unix)]
    {
        hebbian_process_sampler::process_start_time(process.process_id)
            .and_then(crate::hmux::process_start_unix_ms)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// `windows-proc-start-v1:<FILETIME>`, the marker Hmux's Windows runtime gives
/// a process: 100 ns ticks since 1601-01-01 UTC.
fn windows_start_marker_unix_ms(marker: &str) -> Option<u64> {
    const UNIX_EPOCH_AS_FILETIME_MS: u64 = 11_644_473_600_000;
    let ticks: u64 = marker.strip_prefix("windows-proc-start-v1:")?.parse().ok()?;
    (ticks / 10_000).checked_sub(UNIX_EPOCH_AS_FILETIME_MS)
}

/// The conversation to prompt, once everything provable before the Host
/// admits is ruled out. Nothing has been written when this refuses.
pub fn prompt_target(
    observed: &ObservedAgent,
    expected_terminal_epoch: &str,
    expected_conversation_id: Option<&str>,
) -> Result<ProviderConversationIdentitySeed, HubAgentPromptResult> {
    if observed.terminal_epoch != expected_terminal_epoch {
        return Err(identity_changed());
    }
    let Some(conversation) = observed
        .conversation
        .as_ref()
        .filter(|conversation| conversation.reported_by_provider)
    else {
        return Err(HubAgentPromptResult::refused(
            ConversationRefusal::ConversationUnknown,
            "The agent has not reported its conversation yet",
        ));
    };
    if expected_conversation_id.is_some_and(|expected| expected != conversation.conversation_id) {
        return Err(identity_changed());
    }
    ProviderConversationIdentitySeed::new(
        conversation.provider_id.as_str(),
        conversation.conversation_id.as_str(),
    )
    .map_err(|_| {
        HubAgentPromptResult::refused(
            ConversationRefusal::ConversationUnknown,
            "The agent reported a conversation that cannot be addressed",
        )
    })
}

fn identity_changed() -> HubAgentPromptResult {
    HubAgentPromptResult::refused(
        ConversationRefusal::IdentityChanged,
        "The agent's process or conversation changed. Read the conversation again",
    )
}

/// The Host refusals whose reason the Host does not name: idle admission
/// (`agent_runtime_changed`) and the rest (`refused`, a stale terminal epoch
/// among them).
fn refusal_needs_a_second_look(code: &str) -> bool {
    matches!(
        code,
        "hmux_agent_prompt_runtime_changed" | "hmux_agent_prompt_refused"
    )
}

/// Name the Host's answer to a prompt it did not confirm.
///
/// For the refusals the Host gives one reason for
/// ([`refusal_needs_a_second_look`]), `now` is a second inspection taken
/// after the refusal ([`refusal_after_second_look`]), not the snapshot taken
/// at attach: the conversation can change between the two. When the agent is
/// no longer on the conversation the prompt was fenced on, that is the
/// reason.
#[must_use]
pub fn prompt_failure(
    code: &str,
    delivery_state: &str,
    expected_terminal_epoch: &str,
    expected: &ProviderConversationIdentitySeed,
    now: &ObservedAgent,
) -> HubAgentPromptResult {
    if delivery_state != "not_written" {
        return HubAgentPromptResult::unknown(format!(
            "The prompt may have reached the agent ({code}). Read the conversation before sending it again"
        ));
    }
    match code {
        _ if refusal_needs_a_second_look(code) && !now.is_on(expected_terminal_epoch, expected) => {
            identity_changed()
        }
        "hmux_agent_prompt_runtime_changed" => match now.runtime {
            Some(runtime) if runtime.attention => HubAgentPromptResult::refused(
                ConversationRefusal::AttentionPending,
                "The agent is waiting for an answer in the terminal",
            ),
            _ => HubAgentPromptResult::refused(
                ConversationRefusal::NotIdle,
                "The agent is not waiting for input",
            ),
        },
        "hmux_input_draft_pending" => HubAgentPromptResult::refused(
            ConversationRefusal::InputDraftPending,
            "Someone has typed into the terminal without submitting",
        ),
        "hmux_capability_missing" | "hmux_capability_unsupported" => {
            HubAgentPromptResult::refused(
                ConversationRefusal::UnsupportedRuntime,
                "This session's Host cannot take an agent prompt",
            )
        }
        _ => HubAgentPromptResult::refused(
            ConversationRefusal::Unavailable,
            format!("The session did not take the prompt ({code})"),
        ),
    }
}

/// Name a Host refusal from the second inspection taken after it, on its own
/// terms: a Host that cannot be observed now, has exited or was replaced says
/// so, rather than the attach snapshot answering for it. Nothing was written.
#[must_use]
pub fn refusal_after_second_look(
    code: &str,
    expected_terminal_epoch: &str,
    expected: &ProviderConversationIdentitySeed,
    health: SessionHealth,
    now: &ObservedAgent,
) -> HubAgentPromptResult {
    match health_refusal(health) {
        Some((refusal, detail)) => HubAgentPromptResult::refused(refusal, detail),
        None => prompt_failure(code, "not_written", expected_terminal_epoch, expected, now),
    }
}

/// A deadline ran out, as opposed to the Host or the transport refusing. Only
/// this is worth asking again unchanged.
fn timed_out(error: &ClientError) -> bool {
    match error {
        ClientError::Io { source, .. } => matches!(
            source.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ),
        ClientError::WriteNotStarted { .. } => true,
        _ => matches!(
            error.code(),
            "hmux_attach_deadline_exceeded"
                | "hmux_read_deadline_exceeded"
                | "hmux_managed_authorization_grant_timeout"
                | "hmux_discovery_census_timeout"
        ),
    }
}

/// Name a failure to attach for a prompt. Nothing was written. Incompatibility
/// and generation changes are final, a deadline is worth asking again, and
/// anything else (authorization, a Host that is exiting, a broken transport)
/// is reported as unavailable with its code, not as something a retry fixes.
fn attach_refusal(error: &ClientError) -> HubAgentPromptResult {
    match error.code() {
        "hmux_expected_generation_mismatch"
        | "hmux_identity_mismatch"
        | "hmux_manifest_process_mismatch" => identity_changed(),
        "hmux_agent_prompt_requires_managed" => HubAgentPromptResult::refused(
            ConversationRefusal::UnsupportedRuntime,
            "This session takes no agent prompt",
        ),
        "hmux_protocol_version_unsupported"
        | "hmux_capability_missing"
        | "hmux_capability_unsupported" => HubAgentPromptResult::refused(
            ConversationRefusal::UnsupportedRuntime,
            "This session's Host cannot take an agent prompt",
        ),
        _ if error.is_session_absent() => HubAgentPromptResult::refused(
            ConversationRefusal::SessionNotFound,
            "This desktop serves no such session",
        ),
        code if timed_out(error) => HubAgentPromptResult::refused(
            ConversationRefusal::ProbeTimeout,
            format!("The session's Host did not answer in time ({code}). Ask again"),
        ),
        code => HubAgentPromptResult::refused(
            ConversationRefusal::Unavailable,
            format!("Could not reach the session ({code})"),
        ),
    }
}

/// Name what an answer that did not land says about the approval; any other
/// failure is named as for any attach (`attach_refusal`). Only an outcome
/// the Host could not report may have reached the terminal.
fn approval_answer_refusal(code: &str) -> Option<HubAgentPromptResult> {
    match code {
        "hmux_attention_response_changed" => Some(attention_changed()),
        "hmux_attention_response_unavailable" | "hmux_attention_response_requires_managed" => {
            Some(HubAgentPromptResult::refused(
                ConversationRefusal::UnsupportedRuntime,
                "This session's Host cannot take an answer from here. Open the terminal",
            ))
        }
        "hmux_terminal_input_outcome_unknown" | "hmux_terminal_input_failed" => {
            Some(HubAgentPromptResult::unknown(
                "The answer may have reached the terminal. Check it before answering again",
            ))
        }
        _ => None,
    }
}

/// This desktop's own Hmux sessions.
pub struct LocalConversations {
    /// The record whose images the phone read last.
    record_images: Arc<RecordImages>,
}

impl Default for LocalConversations {
    fn default() -> Self {
        Self {
            record_images: RecordImages::new(super::record_images::KEPT_FOR),
        }
    }
}

impl LocalConversations {
    /// The running background work of one local session, behind the same
    /// lookup and one bounded Host handshake as its transcript.
    pub fn background_work(
        workspace_id: &str,
        session_id: &str,
    ) -> Result<BackgroundWorkList, Refusal> {
        let (observed, descriptor) = Self::observe(workspace_id, session_id)?;
        Ok(background_work_answer(
            &observed,
            provider_started_unix_ms(&descriptor.provider_process),
            crate::conv::background_work_any_account,
        ))
    }

    /// What the session's Host observes about its agent, from the one
    /// bounded handshake every read is decided on, with the session as that
    /// handshake found it.
    fn observe(
        workspace_id: &str,
        session_id: &str,
    ) -> Result<(ObservedAgent, SessionDescriptor), Refusal> {
        let (catalog, descriptor) = Self::session(workspace_id, session_id)?;
        let inspection = hmux_client::inspect_local_session(&catalog, descriptor);
        if let Some((code, detail)) = health_refusal(inspection.health) {
            return Err((code, detail.to_string()));
        }
        let observed = ObservedAgent::from_host(
            &inspection.descriptor.terminal_epoch,
            inspection.provider_conversation_identity.as_deref(),
            inspection.agent_runtime_state.as_ref(),
        );
        Ok((observed, inspection.descriptor))
    }

    fn session(
        workspace_id: &str,
        session_id: &str,
    ) -> Result<(LocalSessionCatalog, SessionDescriptor), Refusal> {
        let catalog = crate::hmux::product_catalog().map_err(|error| {
            (
                ConversationRefusal::Unavailable,
                format!("Could not open the session list ({})", error.code()),
            )
        })?;
        let descriptor = catalog
            .find(&SessionSelector::new(
                session_id,
                Some(workspace_id.to_string()),
            ))
            .map_err(|error| {
                if error.is_session_absent() {
                    (
                        ConversationRefusal::SessionNotFound,
                        "This desktop serves no such session".to_string(),
                    )
                } else {
                    (
                        ConversationRefusal::Unavailable,
                        format!("Could not find the session ({})", error.code()),
                    )
                }
            })?;
        if !serves_conversation(&descriptor.session_class, &descriptor.provider_id) {
            return Err((
                ConversationRefusal::UnsupportedRuntime,
                "This session is not a Claude Code or Codex agent".to_string(),
            ));
        }
        Ok((catalog, descriptor))
    }

    /// The session to write to, fenced to the provider process the person was
    /// looking at: the rest of the fence comes from the catalog, and the
    /// attach refuses a Host that moved since.
    fn exact_session(
        workspace_id: &str,
        session_id: &str,
        expected_terminal_epoch: &str,
    ) -> Result<(LocalSessionCatalog, SessionDescriptor, SessionFence), HubAgentPromptResult> {
        let (catalog, descriptor) = Self::session(workspace_id, session_id)
            .map_err(|(code, detail)| HubAgentPromptResult::refused(code, detail))?;
        if descriptor.terminal_epoch != expected_terminal_epoch {
            return Err(identity_changed());
        }
        let Ok(channel_epoch) = descriptor.channel_epoch.parse() else {
            return Err(HubAgentPromptResult::refused(
                ConversationRefusal::Unavailable,
                "The session reported an unreadable generation",
            ));
        };
        let fence = SessionFence {
            workspace_id: descriptor.workspace_id.clone(),
            session_id: descriptor.session_id.clone(),
            runner_principal: descriptor.runner_principal.clone(),
            runner_instance: descriptor.runner_instance.clone(),
            channel_epoch,
            host_instance_id: descriptor.host_instance_id.clone(),
            terminal_epoch: expected_terminal_epoch.to_string(),
        };
        Ok((catalog, descriptor, fence))
    }
}

impl ConversationSink for LocalConversations {
    fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
        // The one bounded handshake that tells whether a turn completed. When
        // nothing did and the agent is idle, it is the whole cost of the
        // answer: the provider file is not read.
        match Self::observe(&request.workspace_id, &request.session_id) {
            Ok((observed, _)) => transcript_answer(
                &observed,
                &request,
                crate::conv::transcript_activity_any_account,
            ),
            Err((code, detail)) => HubConversationTranscriptResult::refused(code, detail),
        }
    }

    /// One handshake and one read of the record for all of a message's
    /// images: the rest come from `record_images` while it keeps them.
    fn image(&self, request: ImageRequest) -> HubConversationImageResult {
        let key = RecordKey {
            workspace_id: request.workspace_id.clone(),
            session_id: request.session_id.clone(),
            conversation_id: request.expected_conversation_id.clone(),
            record: request.record,
        };
        let images = self.record_images.get(&key, || {
            let (observed, _) = Self::observe(&request.workspace_id, &request.session_id)
                .map_err(|(code, detail)| HubConversationImageResult::refused(code, detail))?;
            record_images(&observed, &request, |provider, conversation_id| {
                let path = crate::conv::transcript_file_any_account(provider, conversation_id)?;
                dure_provider_profile::transcript::transcript_record_images_within(
                    &path,
                    provider,
                    request.record,
                    MAX_CONVERSATION_IMAGE_BYTES,
                    MAX_RECORD_IMAGE_BYTES,
                )
            })
        });
        match images {
            Ok(images) => image_answer(&images, request.index),
            Err(refused) => refused,
        }
    }

    fn watch(&self, request: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
        let (observed, _) = Self::observe(&request.workspace_id, &request.session_id)?;
        super::conversation_watch::follow(&observed)
    }

    fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult {
        match Self::background_work(&request.workspace_id, &request.session_id) {
            Ok(list) => hub_background_work(list),
            Err((code, detail)) => HubAgentBackgroundWorkResult::refused(code, detail),
        }
    }

    fn approval_answer(&self, request: ApprovalAnswerRequest) -> HubAgentPromptResult {
        let (catalog, descriptor, fence) = match Self::exact_session(
            &request.workspace_id,
            &request.session_id,
            &request.expected_terminal_epoch,
        ) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let Some(choice) = hmux_client::AgentApprovalChoice::parse(&request.choice) else {
            return HubAgentPromptResult::refused(
                ConversationRefusal::InvalidRequest,
                "The answer does not name a valid choice",
            );
        };
        let Some(keys) = dure_provider_adapter::native_approval::native_approval_answer_keys(
            &descriptor.provider_id,
            choice.as_str(),
        ) else {
            return HubAgentPromptResult::refused(
                ConversationRefusal::UnsupportedRuntime,
                "This agent's approvals are answered in the terminal",
            );
        };
        match TerminalSurfaceAttachment::answer_local_approval(
            &catalog,
            &fence,
            &request.attention_id,
            choice,
            keys,
            PROMPT_TIMEOUT,
        ) {
            Ok(receipt) => HubAgentPromptResult::written(
                fence.terminal_epoch,
                receipt.in_reply_to_record_id.to_string(),
            ),
            Err(error) => {
                approval_answer_refusal(error.code()).unwrap_or_else(|| attach_refusal(&error))
            }
        }
    }

    fn prompt(&self, request: PromptRequest) -> HubAgentPromptResult {
        let (catalog, descriptor, fence) = match Self::exact_session(
            &request.workspace_id,
            &request.session_id,
            &request.expected_terminal_epoch,
        ) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let mut surface = match TerminalSurfaceAttachment::connect_local_agent_prompt(&catalog, &fence)
        {
            Ok(surface) => surface,
            Err(error) => return attach_refusal(&error),
        };
        let snapshot = ObservedAgent::from_host(
            &fence.terminal_epoch,
            surface.initial_provider_conversation_identity(),
            surface.initial_agent_runtime_state(),
        );
        let expected = match prompt_target(
            &snapshot,
            &request.expected_terminal_epoch,
            request.expected_conversation_id.as_deref(),
        ) {
            Ok(expected) => expected,
            Err(refusal) => {
                let _ = surface.detach();
                return refusal;
            }
        };
        let sent = surface.send_existing_agent_prompt_confirmed(
            request.text,
            &expected,
            takes_input_while_working(&descriptor.provider_id),
            PROMPT_TIMEOUT,
        );
        let _ = surface.detach();
        match sent {
            Ok(receipt) => HubAgentPromptResult::written(
                receipt.terminal_epoch(),
                receipt.input().in_reply_to_record_id.to_string(),
            ),
            Err(error)
                if error.delivery_state() == "not_written"
                    && refusal_needs_a_second_look(error.code()) =>
            {
                let inspection = hmux_client::inspect_local_session(&catalog, descriptor);
                let now = ObservedAgent::from_host(
                    &inspection.descriptor.terminal_epoch,
                    inspection.provider_conversation_identity.as_deref(),
                    inspection.agent_runtime_state.as_ref(),
                );
                refusal_after_second_look(
                    error.code(),
                    &request.expected_terminal_epoch,
                    &expected,
                    inspection.health,
                    &now,
                )
            }
            Err(error) => prompt_failure(
                error.code(),
                error.delivery_state(),
                &request.expected_terminal_epoch,
                &expected,
                &snapshot,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::background_work::{
        BackgroundWorkOutcome, HubBackgroundWorkItem, HubBackgroundWorkKind,
    };
    use dure_hub_protocol::conversation::{
        AgentPromptState, ImageOutcome, TranscriptOutcome, MAX_AGENT_PROMPT_BYTES,
    };
    use dure_provider_profile::background_work::{
        BackgroundWorkCounts, BackgroundWorkItem, BackgroundWorkKind,
    };
    use dure_provider_profile::transcript::{ProviderTranscriptEntry, TranscriptImageReference};
    use hmux_client::{AgentRuntimeActivity, AgentRuntimeLifecycle};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder {
        transcripts: Mutex<Vec<TranscriptRequest>>,
        prompts: Mutex<Vec<PromptRequest>>,
        background: Mutex<Vec<SessionRequest>>,
        answers: Mutex<Vec<ApprovalAnswerRequest>>,
        watches: Mutex<Vec<SessionRequest>>,
        images: Mutex<Vec<ImageRequest>>,
    }

    impl ConversationSink for Recorder {
        fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
            self.transcripts.lock().unwrap().push(request);
            HubConversationTranscriptResult::refused(ConversationRefusal::ConversationUnknown, "recorded")
        }

        fn prompt(&self, request: PromptRequest) -> HubAgentPromptResult {
            self.prompts.lock().unwrap().push(request);
            HubAgentPromptResult::written("terminal-1", "7")
        }

        fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult {
            self.background.lock().unwrap().push(request);
            hub_background_work(shell_list())
        }

        fn approval_answer(&self, request: ApprovalAnswerRequest) -> HubAgentPromptResult {
            self.answers.lock().unwrap().push(request);
            HubAgentPromptResult::written("terminal-1", "9")
        }

        fn watch(&self, request: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
            self.watches.lock().unwrap().push(request);
            Err((ConversationRefusal::ConversationUnknown, "recorded".into()))
        }
        fn image(&self, request: ImageRequest) -> HubConversationImageResult {
            self.images.lock().unwrap().push(request);
            HubConversationImageResult::unavailable()
        }
    }

    fn image_request() -> ImageRequest {
        ImageRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            expected_conversation_id: "conversation-1".into(),
            record: 4_096,
            index: 1,
        }
    }

    /// An image read is routed and admitted like the transcript, and names
    /// the conversation it expects before the desktop hears of it.
    #[test]
    fn an_image_read_is_routed_like_the_transcript() {
        let sink = Recorder::default();
        for (route, code) in [
            (BoxRoute::Remote, ConversationRefusal::RemoteUnsupported),
            (BoxRoute::Unknown, ConversationRefusal::SessionNotFound),
        ] {
            let refused = answer_image(Some(&sink), route, image_request());
            assert_eq!(refused.code, Some(code));
        }
        let unnamed = answer_image(
            Some(&sink),
            BoxRoute::Local,
            ImageRequest {
                expected_conversation_id: String::new(),
                ..image_request()
            },
        );
        assert_eq!(unnamed.code, Some(ConversationRefusal::InvalidRequest));
        assert!(sink.images.lock().unwrap().is_empty());

        let read = answer_image(Some(&sink), BoxRoute::Local, image_request());
        assert_eq!(read.outcome, ImageOutcome::Unavailable);
        assert_eq!(sink.images.lock().unwrap().as_slice(), [image_request()]);
    }

    /// A record's images come only from the conversation the Host observes
    /// now, the one the phone's answer named, and are read once it is.
    #[test]
    fn a_records_images_are_read_only_from_the_conversation_the_answer_named() {
        let png = TranscriptImage {
            mime: "image/png".into(),
            data_b64: "iVBORw0KGgo=".into(),
        };
        let read = record_images(&idle_agent(), &image_request(), |provider, conversation| {
            assert_eq!((provider, conversation), ("claude", "conversation-1"));
            Ok(vec![None, Some(png.clone())])
        })
        .expect("the record's images");
        assert_eq!(
            image_answer(&read, 1),
            HubConversationImageResult::image("image/png", "iVBORw0KGgo=")
        );
        // A place without an image the phone can show, or past the record's.
        assert_eq!(
            image_answer(&read, 0),
            HubConversationImageResult::unavailable()
        );
        assert_eq!(
            image_answer(&read, 9),
            HubConversationImageResult::unavailable()
        );

        let elsewhere = ImageRequest {
            expected_conversation_id: "conversation-0".into(),
            ..image_request()
        };
        let moved = record_images(&idle_agent(), &elsewhere, |_, _| {
            panic!("another conversation's transcript must not be read")
        })
        .expect_err("refused");
        assert_eq!(moved.code, Some(ConversationRefusal::IdentityChanged));

        let unreported = ObservedAgent::from_host("terminal-1", None, None);
        let unknown = record_images(&unreported, &image_request(), |_, _| Ok(Vec::new()))
            .expect_err("refused");
        assert_eq!(unknown.code, Some(ConversationRefusal::ConversationUnknown));

        let unreadable = record_images(&idle_agent(), &image_request(), |_, _| {
            Err("no provider transcript record starts there".into())
        })
        .expect_err("refused");
        assert_eq!(unreadable.outcome, ImageOutcome::Refused);
        assert_eq!(
            unreadable.code,
            Some(ConversationRefusal::TranscriptUnavailable)
        );
        assert!(unreadable.data_b64.is_none());
    }

    fn answer_request(choice: &str) -> ApprovalAnswerRequest {
        ApprovalAnswerRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            expected_terminal_epoch: "terminal-1".into(),
            attention_id: "attention-4".into(),
            choice: choice.into(),
        }
    }

    #[test]
    fn an_approval_answer_is_routed_and_checked_like_a_prompt() {
        let sink = Recorder::default();
        assert_eq!(
            answer_approval(Some(&sink), BoxRoute::Remote, answer_request("approve")).code,
            Some(ConversationRefusal::RemoteUnsupported)
        );
        assert_eq!(
            answer_approval(Some(&sink), BoxRoute::Local, answer_request("maybe")).code,
            Some(ConversationRefusal::InvalidRequest)
        );
        let written = answer_approval(Some(&sink), BoxRoute::Local, answer_request("deny"));
        assert_eq!(written.state, AgentPromptState::WrittenToPty);
        assert_eq!(*sink.answers.lock().unwrap(), vec![answer_request("deny")]);
    }

    #[test]
    fn an_answer_the_terminal_already_gave_is_named_as_such() {
        let changed = approval_answer_refusal("hmux_attention_response_changed").unwrap();
        assert_eq!(changed.code, Some(ConversationRefusal::AttentionChanged));
        let lost = approval_answer_refusal("hmux_terminal_input_outcome_unknown").unwrap();
        assert_eq!(lost.state, AgentPromptState::Unknown);
        // Anything else is an attach failure, named as for a prompt.
        assert!(approval_answer_refusal("hmux_read_deadline_exceeded").is_none());
    }

    fn background_request() -> SessionRequest {
        SessionRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
        }
    }

    #[test]
    fn background_work_follows_the_same_routing_as_the_transcript() {
        let sink = Recorder::default();
        let remote = answer_background_work(Some(&sink), BoxRoute::Remote, background_request());
        assert_eq!(remote.code, Some(ConversationRefusal::RemoteUnsupported));
        let unknown = answer_background_work(Some(&sink), BoxRoute::Unknown, background_request());
        assert_eq!(unknown.code, Some(ConversationRefusal::SessionNotFound));
        let unserved = answer_background_work(None, BoxRoute::Local, background_request());
        assert_eq!(unserved.code, Some(ConversationRefusal::Unavailable));
        assert!(sink.background.lock().unwrap().is_empty());
        let local = answer_background_work(Some(&sink), BoxRoute::Local, background_request());
        assert_eq!(local.outcome, BackgroundWorkOutcome::Listed);
        assert_eq!(sink.background.lock().unwrap().as_slice(), [background_request()]);
    }

    #[test]
    fn the_list_crosses_as_its_wire_shape() {
        let result = hub_background_work(shell_list());
        assert_eq!(result.outcome, BackgroundWorkOutcome::Listed);
        assert_eq!(result.counts.shells, 1);
        assert_eq!(
            result.items,
            vec![HubBackgroundWorkItem {
                id: "b1".into(),
                kind: HubBackgroundWorkKind::Shell,
                label: Some("Watch the release chain".into()),
                started_unix_ms: 1_793_600_000_000,
                steps: None,
                tokens: None,
            }]
        );
    }

    fn read_request() -> TranscriptRequest {
        TranscriptRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            limit: None,
            after: None,
        }
    }

    fn prompt_request() -> PromptRequest {
        PromptRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            text: "Run the tests".into(),
            expected_terminal_epoch: "terminal-1".into(),
            expected_conversation_id: None,
        }
    }

    fn identity(
        terminal_epoch: &str,
        conversation_id: &str,
        source: ProviderConversationIdentitySource,
    ) -> ProviderConversationIdentityDescriptor {
        ProviderConversationIdentityDescriptor {
            session_id: "session-1".into(),
            workspace_id: "workspace-1".into(),
            runner_principal: "local-user".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: terminal_epoch.into(),
            revision: "1".into(),
            observed_through_output_seq: "10".into(),
            provider_id: "claude".into(),
            conversation_id: conversation_id.into(),
            source,
        }
    }

    fn reported(terminal_epoch: &str) -> ProviderConversationIdentityDescriptor {
        identity(
            terminal_epoch,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        )
    }

    fn runtime(
        terminal_epoch: &str,
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
    ) -> AgentRuntimeStateDescriptor {
        AgentRuntimeStateDescriptor {
            progress: None,
            terminal_epoch: terminal_epoch.into(),
            revision: "12".into(),
            observed_through_output_seq: "10".into(),
            lifecycle: AgentRuntimeLifecycle::Running,
            activity,
            attention,
            attention_id: None,
            source: hmux_client::AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: "3".into(),
            program_status: None,
            background_work: false,
            approval_request: None,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
        }
    }

    fn agent(
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
    ) -> ObservedAgent {
        ObservedAgent::from_host(
            "terminal-1",
            Some(&reported("terminal-1")),
            Some(&runtime("terminal-1", activity, attention)),
        )
    }

    fn idle_agent() -> ObservedAgent {
        agent(AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None)
    }

    fn expected() -> ProviderConversationIdentitySeed {
        ProviderConversationIdentitySeed::new("claude", "conversation-1").unwrap()
    }

    /// One read of the transcript: its messages, and where it ended when it
    /// read to the end.
    fn page(
        entries: &[(ConversationTurnRole, &str)],
        newer: Option<u64>,
    ) -> ProviderConversationActivity {
        ProviderConversationActivity {
            transcript: dure_provider_profile::transcript::ProviderConversationTranscript {
                schema_version: 1,
                provider: "claude".into(),
                conversation_id: "conversation-1".into(),
                history_complete: true,
                final_response: Some("All green.".into()),
                entries: entries
                    .iter()
                    .map(|(role, text)| ProviderTranscriptEntry {
                        role: *role,
                        text: (*text).into(),
                        attachments: Vec::new(),
                    })
                    .collect(),
            },
            tools: Vec::new(),
            older_cursor: None,
            newer_cursor: newer.map(|offset| NewerCursor {
                offset,
                file: "file-1".into(),
            }),
            size: None,
            results: Vec::new(),
        }
    }

    /// The newest read: the person's message with the image they pasted, and
    /// the agent's answer.
    fn transcript() -> ProviderConversationActivity {
        let mut read = page(
            &[
                (ConversationTurnRole::User, "[Image #2] Run the tests"),
                (ConversationTurnRole::Agent, "All green."),
            ],
            Some(100),
        );
        read.transcript.entries[0].attachments = vec![ProviderTranscriptAttachment::Image(
            TranscriptImageReference {
                record: 512,
                index: 0,
                media_type: "image/png".into(),
                byte_size: 40_960,
                width: Some(1_280),
                height: Some(720),
                paste_id: Some(2),
            },
        )];
        read
    }

    fn position(offset: u64) -> TranscriptPosition {
        TranscriptPosition {
            offset,
            file: "file-1".into(),
        }
    }

    #[test]
    fn a_remote_session_is_refused_before_the_desktop_hears_of_it() {
        let sink = Recorder::default();
        let read = answer_transcript(Some(&sink), BoxRoute::Remote, read_request());
        let prompt = answer_prompt(Some(&sink), BoxRoute::Remote, prompt_request());
        assert_eq!(read.code, Some(ConversationRefusal::RemoteUnsupported));
        assert_eq!(prompt.state, AgentPromptState::Refused);
        assert_eq!(prompt.code, Some(ConversationRefusal::RemoteUnsupported));
        assert!(sink.transcripts.lock().unwrap().is_empty());
        assert!(sink.prompts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_box_this_hub_does_not_know_has_no_such_session() {
        let read = answer_transcript(Some(&Recorder::default()), BoxRoute::Unknown, read_request());
        assert_eq!(read.code, Some(ConversationRefusal::SessionNotFound));
    }

    #[test]
    fn a_hub_without_the_service_says_so() {
        let read = answer_transcript(None, BoxRoute::Local, read_request());
        let prompt = answer_prompt(None, BoxRoute::Local, prompt_request());
        assert_eq!(read.code, Some(ConversationRefusal::Unavailable));
        assert_eq!(prompt.code, Some(ConversationRefusal::Unavailable));
    }

    /// The workspace travels with the session id, so the desktop resolves
    /// the one session the catalog entry named.
    #[test]
    fn a_local_request_reaches_the_desktop_with_its_workspace() {
        let sink = Recorder::default();
        let prompt = answer_prompt(Some(&sink), BoxRoute::Local, prompt_request());
        assert_eq!(prompt.state, AgentPromptState::WrittenToPty);
        assert_eq!(sink.prompts.lock().unwrap().as_slice(), [prompt_request()]);
        let _ = answer_transcript(Some(&sink), BoxRoute::Local, read_request());
        assert_eq!(sink.transcripts.lock().unwrap().as_slice(), [read_request()]);
        assert_eq!(sink.transcripts.lock().unwrap()[0].workspace_id, "workspace-1");
    }

    #[test]
    fn an_unusable_prompt_never_reaches_the_desktop() {
        let sink = Recorder::default();
        for request in [
            PromptRequest {
                text: "  \n".into(),
                ..prompt_request()
            },
            PromptRequest {
                text: "a\0b".into(),
                ..prompt_request()
            },
            PromptRequest {
                text: "clear \u{1b}[2J".into(),
                ..prompt_request()
            },
            PromptRequest {
                expected_terminal_epoch: String::new(),
                ..prompt_request()
            },
            PromptRequest {
                session_id: String::new(),
                ..prompt_request()
            },
            PromptRequest {
                workspace_id: String::new(),
                ..prompt_request()
            },
        ] {
            let result = answer_prompt(Some(&sink), BoxRoute::Local, request);
            assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        }
        assert!(sink.prompts.lock().unwrap().is_empty());
    }

    /// The hub refuses a long prompt with the same limit the phone checks,
    /// and says what the limit is.
    #[test]
    fn a_prompt_over_the_protocol_limit_is_refused_with_the_limit_named() {
        let sink = Recorder::default();
        let result = answer_prompt(
            Some(&sink),
            BoxRoute::Local,
            PromptRequest {
                text: "x".repeat(MAX_AGENT_PROMPT_BYTES + 1),
                ..prompt_request()
            },
        );
        assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        assert!(
            result
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains(&MAX_AGENT_PROMPT_BYTES.to_string())),
            "{:?}",
            result.detail
        );
        assert!(sink.prompts.lock().unwrap().is_empty());
    }

    #[test]
    fn only_managed_claude_and_codex_sessions_serve_a_conversation() {
        for (provider, served) in [("claude", true), ("codex", true), ("shell", false), ("gemini", false)] {
            assert_eq!(serves_conversation(&SessionClass::Managed, provider), served, "{provider}");
        }
        assert!(!serves_conversation(&SessionClass::Standalone, "claude"));
    }

    /// An exited session would only be refused, so the catalog never offers
    /// it a chat.
    #[test]
    fn only_a_running_session_offers_a_conversation() {
        assert!(offers_conversation(&SessionClass::Managed, "claude", &SessionLifecycle::Ready));
        assert!(!offers_conversation(&SessionClass::Managed, "claude", &SessionLifecycle::Exited));
        assert!(!offers_conversation(&SessionClass::Standalone, "claude", &SessionLifecycle::Ready));
    }

    /// A probe that ran out of time is not a dead agent: a busy desktop must
    /// not flip a live chat to "not running".
    #[test]
    fn an_unhealthy_inspection_is_named_by_what_it_proves() {
        assert_eq!(health_refusal(SessionHealth::Healthy), None);
        for (health, code) in [
            (SessionHealth::Unprobed, ConversationRefusal::ProbeTimeout),
            (SessionHealth::StaleTransport, ConversationRefusal::ProbeTimeout),
            (SessionHealth::IncompatibleProtocol, ConversationRefusal::UnsupportedRuntime),
            (SessionHealth::GenerationChanged, ConversationRefusal::IdentityChanged),
            (SessionHealth::Exited, ConversationRefusal::Unavailable),
        ] {
            assert_eq!(health_refusal(health).map(|(code, _)| code), Some(code), "{health:?}");
        }
    }

    #[test]
    fn projections_from_another_process_are_not_this_agent() {
        let observed = ObservedAgent::from_host(
            "terminal-2",
            Some(&reported("terminal-1")),
            Some(&runtime(
                "terminal-1",
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
            )),
        );
        assert_eq!(observed.conversation, None);
        assert_eq!(observed.runtime, None);
    }

    #[test]
    fn the_host_runtime_state_is_read_with_its_attention() {
        assert_eq!(
            idle_agent().runtime,
            Some(ObservedRuntime {
                revision: 12,
                turn_completed_count: 3,
                turn_open: false,
                working: false,
                attention: false,
            })
        );
        let approving = agent(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::ApprovalRequired,
        );
        assert!(approving.runtime.unwrap().attention);
        assert!(approving.runtime.unwrap().turn_open);
        // Background work after a turn ended is not a running turn.
        let mut background = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        background.background_work = true;
        let observed = ObservedAgent::from_host("terminal-1", None, Some(&background));
        assert!(!observed.runtime.unwrap().turn_open);
        assert!(observed.runtime.unwrap().working);
    }

    fn shell_list() -> BackgroundWorkList {
        BackgroundWorkList {
            items: vec![BackgroundWorkItem {
                id: "b1".into(),
                kind: BackgroundWorkKind::Shell,
                label: Some("Watch the release chain".into()),
                started_unix_ms: 1_793_600_000_000,
                steps: None,
                tokens: None,
            }],
            counts: BackgroundWorkCounts {
                shells: 1,
                ..BackgroundWorkCounts::default()
            },
            truncated: false,
        }
    }

    fn after_turn() -> ObservedAgent {
        let mut background = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        background.background_work = true;
        ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), Some(&background))
    }

    #[test]
    fn a_host_without_open_turn_or_background_work_shows_nothing() {
        let unread = |_: &str, _: &str, _: Option<u64>| -> BackgroundWorkList {
            panic!("records must not be read while the Host reports no work")
        };
        assert_eq!(background_work_answer(&idle_agent(), None, unread), BackgroundWorkList::default());
        let unobserved = ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), None);
        assert_eq!(background_work_answer(&unobserved, None, unread), BackgroundWorkList::default());
        let mut exited = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        exited.lifecycle = AgentRuntimeLifecycle::Exited;
        let exited = ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), Some(&exited));
        assert_eq!(background_work_answer(&exited, None, unread), BackgroundWorkList::default());
    }

    #[test]
    fn background_work_after_the_turn_reads_the_list() {
        let list = background_work_answer(&after_turn(), None, |provider, conversation, since| {
            assert_eq!((provider, conversation, since), ("claude", "conversation-1", None));
            shell_list()
        });
        assert_eq!(list, shell_list());
        let working = agent(AgentRuntimeActivity::Working, AgentRuntimeAttention::None);
        assert_eq!(background_work_answer(&working, None, |_, _, _| shell_list()), shell_list());
    }

    #[test]
    fn items_from_an_earlier_provider_process_are_dropped() {
        let mut seen = None;
        background_work_answer(&after_turn(), Some(1_793_600_000_000), |_, _, since| {
            seen = since;
            BackgroundWorkList::default()
        });
        assert_eq!(seen, Some(1_793_600_000_000));
    }

    /// Hmux's Windows runtime marks a provider process with its creation
    /// FILETIME; that is a wall-clock start the records can be compared to.
    #[test]
    fn a_windows_start_marker_reads_as_its_unix_time() {
        // 2026-11-02T06:13:20Z as 100 ns ticks since 1601-01-01.
        let filetime = (1_793_600_000_000u64 + 11_644_473_600_000) * 10_000;
        assert_eq!(
            windows_start_marker_unix_ms(&format!("windows-proc-start-v1:{filetime}")),
            Some(1_793_600_000_000)
        );
        assert_eq!(windows_start_marker_unix_ms("host-process-1"), None);
        assert_eq!(windows_start_marker_unix_ms("windows-proc-start-v1:soon"), None);
        assert_eq!(windows_start_marker_unix_ms("windows-proc-start-v1:5"), None);
    }

    #[test]
    fn a_non_claude_provider_answers_empty() {
        let mut codex = reported("terminal-1");
        codex.provider_id = "codex".into();
        let mut background = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        background.background_work = true;
        let observed = ObservedAgent::from_host("terminal-1", Some(&codex), Some(&background));
        let list = background_work_answer(&observed, None, |_, _, _| panic!("codex records are not read"));
        assert_eq!(list, BackgroundWorkList::default());
    }

    #[test]
    fn a_transcript_carries_the_conversation_and_a_cursor() {
        let result = transcript_answer(
            &idle_agent(),
            &read_request(),
            |provider, conversation, page| {
                assert_eq!((provider, conversation), ("claude", "conversation-1"));
                assert_eq!(page, ActivityPage::Newest);
                Ok(transcript())
            },
        );
        assert_eq!(result.outcome, TranscriptOutcome::Transcript);
        assert_eq!(result.provider.as_deref(), Some("claude"));
        assert_eq!(result.conversation_id.as_deref(), Some("conversation-1"));
        assert_eq!(result.final_response.as_deref(), Some("All green."));
        assert!(result.history_complete);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| (entry.role, entry.text.as_str()))
                .collect::<Vec<_>>(),
            [
                (ConversationRole::User, "[Image #2] Run the tests"),
                (ConversationRole::Agent, "All green."),
            ]
        );
        // The person's image crosses as the reader referenced it, never as
        // bytes; the text keeps its token for a phone that draws no images.
        assert_eq!(
            result.entries[0].images,
            [ConversationImage {
                record: 512,
                index: 0,
                media_type: "image/png".into(),
                byte_size: 40_960,
                width: Some(1_280),
                height: Some(720),
                paste_id: Some(2),
            }]
        );
        assert!(result.entries[1].images.is_empty());
        assert_eq!(
            result.cursor,
            Some(ConversationCursor {
                terminal_epoch: "terminal-1".into(),
                conversation_id: "conversation-1".into(),
                turn_completed_count: 3,
                turn_open: false,
                runtime_revision: 12,
                transcript: Some(position(100)),
            })
        );
    }

    /// The cheap path: echoing the cursor back reads no provider file.
    #[test]
    fn an_echoed_cursor_answers_unchanged_without_reading_the_transcript() {
        let first = transcript_answer(&idle_agent(), &read_request(), |_, _, _| Ok(transcript()));
        let again = TranscriptRequest {
            after: first.cursor.clone(),
            ..read_request()
        };
        let result = transcript_answer(&idle_agent(), &again, |_, _, _| {
            panic!("an unchanged conversation must not be read")
        });
        assert_eq!(result.outcome, TranscriptOutcome::Unchanged);
        // The position comes back, so the next read continues from it.
        assert_eq!(result.cursor, first.cursor);
        assert!(result.entries.is_empty());
    }

    fn working_at(revision: &str) -> ObservedAgent {
        let mut working = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        working.revision = revision.into();
        ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), Some(&working))
    }

    /// The prompt the phone just wrote (or one typed in the terminal) starts a
    /// turn; that re-reads once, so it shows before the turn completes.
    #[test]
    fn a_turn_starting_rereads_the_transcript_once() {
        let idle = transcript_answer(&idle_agent(), &read_request(), |_, _, _| Ok(transcript()));
        let started = transcript_answer(
            &working_at("13"),
            &TranscriptRequest {
                after: idle.cursor,
                ..read_request()
            },
            |_, _, _| Ok(transcript()),
        );
        assert_eq!(started.outcome, TranscriptOutcome::Transcript);
        assert_eq!(started.cursor.as_ref().map(|cursor| cursor.turn_open), Some(true));
    }

    /// A working agent reports progress on every step. An older phone polls
    /// with a cursor that carries no position, so progress alone must not
    /// re-read the provider file.
    #[test]
    fn progress_while_a_turn_runs_does_not_reread_the_transcript() {
        let started = transcript_answer(&working_at("13"), &read_request(), |_, _, _| {
            Ok(transcript())
        });
        let result = transcript_answer(
            &working_at("40"),
            &TranscriptRequest {
                after: started.cursor.map(|cursor| ConversationCursor {
                    transcript: None,
                    ..cursor
                }),
                ..read_request()
            },
            |_, _, _| panic!("progress alone must not read the transcript"),
        );
        assert_eq!(result.outcome, TranscriptOutcome::Unchanged);
        // The answer still reports where the runtime is now.
        assert_eq!(result.cursor.map(|cursor| cursor.runtime_revision), Some(40));
    }

    /// The same turns, from the phone's cursor: what a working agent wrote
    /// since the phone's read.
    fn read_on(
        page_read: impl FnMut(&str, &str, ActivityPage) -> Result<ProviderConversationActivity, String>,
    ) -> HubConversationTranscriptResult {
        let started = transcript_answer(&working_at("13"), &read_request(), |_, _, _| {
            Ok(transcript())
        });
        assert_eq!(
            started
                .cursor
                .as_ref()
                .and_then(|cursor| cursor.transcript.clone()),
            Some(position(100))
        );
        transcript_answer(
            &working_at("20"),
            &TranscriptRequest {
                after: started.cursor,
                ..read_request()
            },
            page_read,
        )
    }

    /// While the agent works, the phone's position is read on from: only the
    /// appended messages cross, with where that read ended.
    #[test]
    fn a_working_agents_transcript_is_read_on_from_the_phones_position() {
        let mut pages = Vec::new();
        let result = read_on(|_, _, asked| {
            pages.push(asked);
            Ok(page(
                &[(ConversationTurnRole::Agent, "Reading the build log")],
                Some(180),
            ))
        });
        assert_eq!(
            pages,
            [ActivityPage::After(NewerCursor {
                offset: 100,
                file: "file-1".into(),
            })]
        );
        assert_eq!(result.outcome, TranscriptOutcome::Appended);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["Reading the build log"]
        );
        let cursor = result.cursor.expect("a cursor");
        assert_eq!(cursor.transcript, Some(position(180)));
        assert_eq!(cursor.runtime_revision, 20);
    }

    /// A message typed during the turn names its images as a whole read does:
    /// their records are the transcript's own offsets, whichever read found
    /// them.
    #[test]
    fn an_appended_message_carries_its_images() {
        let mut typed = transcript();
        typed.newer_cursor = Some(NewerCursor {
            offset: 180,
            file: "file-1".into(),
        });
        typed.transcript.entries.truncate(1);
        let result = read_on(|_, _, _| Ok(typed.clone()));
        assert_eq!(result.outcome, TranscriptOutcome::Appended);
        assert_eq!(result.entries[0].text, "[Image #2] Run the tests");
        assert_eq!(
            result.entries[0]
                .images
                .iter()
                .map(|image| (image.record, image.index, image.paste_id))
                .collect::<Vec<_>>(),
            [(512, 0, Some(2))]
        );
    }

    /// Tool calls and results are appended too, and stay on the desktop: no
    /// message is `unchanged`, at the new position.
    #[test]
    fn appended_records_without_a_message_are_unchanged_at_their_end() {
        let result = read_on(|_, _, _| Ok(page(&[], Some(150))));
        assert_eq!(result.outcome, TranscriptOutcome::Unchanged);
        assert_eq!(
            result.cursor.and_then(|cursor| cursor.transcript),
            Some(position(150))
        );
    }

    /// Whatever the read after the position cannot answer is read whole:
    /// another file or a cut one, more appended than one read reaches back
    /// over, a read that names no end, more than one answer holds.
    #[test]
    fn an_appended_read_that_cannot_answer_reads_the_transcript_whole() {
        let cannot_reach_back = || {
            let mut appended = page(&[(ConversationTurnRole::Agent, "step")], Some(9_000));
            appended.older_cursor = Some(4_000);
            Ok(appended)
        };
        let no_end = || Ok(page(&[(ConversationTurnRole::Agent, "step")], None));
        let failed = || Err("provider transcript was replaced since the newer read".to_string());
        let cases: [&dyn Fn() -> Result<ProviderConversationActivity, String>; 3] =
            [&cannot_reach_back, &no_end, &failed];
        for appended in cases {
            let mut pages = Vec::new();
            let result = read_on(|_, _, asked| {
                let answer = if matches!(asked, ActivityPage::After(_)) {
                    appended()
                } else {
                    Ok(transcript())
                };
                pages.push(asked);
                answer
            });
            assert_eq!(pages.last(), Some(&ActivityPage::Newest));
            assert_eq!(result.outcome, TranscriptOutcome::Transcript);
            assert_eq!(
                result.cursor.and_then(|cursor| cursor.transcript),
                Some(position(100))
            );
        }

        let started = transcript_answer(&working_at("13"), &read_request(), |_, _, _| {
            Ok(transcript())
        });
        let more_than_asked = transcript_answer(
            &working_at("20"),
            &TranscriptRequest {
                after: started.cursor,
                limit: Some(1),
                ..read_request()
            },
            |_, _, asked| match asked {
                ActivityPage::After(_) => Ok(page(
                    &[
                        (ConversationTurnRole::Agent, "first"),
                        (ConversationTurnRole::Agent, "second"),
                    ],
                    Some(300),
                )),
                ActivityPage::Newest | ActivityPage::Before(_) => Ok(transcript()),
            },
        );
        assert_eq!(more_than_asked.outcome, TranscriptOutcome::Transcript);
        assert_eq!(more_than_asked.entries.len(), 1);
    }

    #[test]
    fn a_completed_turn_or_another_conversation_rereads_the_transcript() {
        let first = transcript_answer(&idle_agent(), &read_request(), |_, _, _| Ok(transcript()));
        let mut completed = runtime(
            "terminal-1",
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
        );
        completed.turn_completed_count = "4".into();
        let next_turn =
            ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), Some(&completed));
        let cleared = ObservedAgent::from_host(
            "terminal-1",
            Some(&identity(
                "terminal-1",
                "conversation-2",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
            Some(&runtime(
                "terminal-1",
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
            )),
        );
        for observed in [next_turn, cleared] {
            let again = TranscriptRequest {
                after: first.cursor.clone(),
                ..read_request()
            };
            let result = transcript_answer(&observed, &again, |_, _, _| Ok(transcript()));
            assert_eq!(result.outcome, TranscriptOutcome::Transcript);
        }
    }

    #[test]
    fn without_runtime_state_the_cursor_never_vouches_for_unchanged() {
        let observed = ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), None);
        let first = transcript_answer(&observed, &read_request(), |_, _, _| Ok(transcript()));
        let again = TranscriptRequest {
            after: first.cursor,
            ..read_request()
        };
        let result = transcript_answer(&observed, &again, |_, _, _| Ok(transcript()));
        assert_eq!(result.outcome, TranscriptOutcome::Transcript);
    }

    #[test]
    fn an_agent_without_a_conversation_has_nothing_to_read() {
        let observed = ObservedAgent::from_host("terminal-1", None, None);
        let result = transcript_answer(&observed, &read_request(), |_, _, _| {
            panic!("no conversation to read")
        });
        assert_eq!(result.code, Some(ConversationRefusal::ConversationUnknown));
    }

    #[test]
    fn a_transcript_the_reader_cannot_open_is_a_typed_refusal() {
        let result = transcript_answer(&idle_agent(), &read_request(), |_, _, _| {
            Err("provider conversation was not found".into())
        });
        assert_eq!(result.outcome, TranscriptOutcome::Refused);
        assert_eq!(result.code, Some(ConversationRefusal::TranscriptUnavailable));
    }

    #[test]
    fn a_prompt_targets_the_conversation_the_provider_reported() {
        let expected = prompt_target(&idle_agent(), "terminal-1", Some("conversation-1"))
            .expect("admissible");
        assert_eq!(expected.provider_id(), "claude");
        assert_eq!(expected.conversation_id(), "conversation-1");
        assert!(prompt_target(&idle_agent(), "terminal-1", None).is_ok());
    }

    #[test]
    fn a_prompt_for_another_process_or_conversation_is_refused_unwritten() {
        for (epoch, conversation) in [
            ("terminal-0", None),
            ("terminal-1", Some("conversation-0")),
        ] {
            let refused = prompt_target(&idle_agent(), epoch, conversation).expect_err("refused");
            assert_eq!(refused.state, AgentPromptState::Refused);
            assert_eq!(refused.code, Some(ConversationRefusal::IdentityChanged));
        }
    }

    /// The Host admits an existing-conversation prompt only on an identity
    /// the provider reported; one the launch request named is not enough.
    #[test]
    fn a_prompt_needs_a_conversation_the_provider_reported() {
        for observed in [
            ObservedAgent::from_host("terminal-1", None, None),
            ObservedAgent::from_host(
                "terminal-1",
                Some(&identity(
                    "terminal-1",
                    "conversation-1",
                    ProviderConversationIdentitySource::LaunchRequest,
                )),
                None,
            ),
        ] {
            let refused = prompt_target(&observed, "terminal-1", None).expect_err("refused");
            assert_eq!(refused.code, Some(ConversationRefusal::ConversationUnknown));
        }
    }

    #[test]
    fn a_host_refusal_on_the_same_conversation_is_named_from_the_state_now() {
        let working = agent(AgentRuntimeActivity::Working, AgentRuntimeAttention::None);
        let approving = agent(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
        );
        let cases = [
            ("hmux_agent_prompt_runtime_changed", &working, ConversationRefusal::NotIdle),
            (
                "hmux_agent_prompt_runtime_changed",
                &approving,
                ConversationRefusal::AttentionPending,
            ),
            ("hmux_input_draft_pending", &working, ConversationRefusal::InputDraftPending),
            ("hmux_capability_missing", &working, ConversationRefusal::UnsupportedRuntime),
            ("hmux_agent_prompt_refused", &working, ConversationRefusal::Unavailable),
            ("hmux_endpoint_unavailable", &working, ConversationRefusal::Unavailable),
        ];
        for (code, now, refusal) in cases {
            let result = prompt_failure(code, "not_written", "terminal-1", &expected(), now);
            assert_eq!(result.state, AgentPromptState::Refused, "{code}");
            assert_eq!(result.code, Some(refusal), "{code}");
            assert!(result.record_id.is_none());
        }
    }

    /// The conversation changed between the attach snapshot and the write:
    /// the agent is idle, just elsewhere. "Busy" would be the wrong answer.
    #[test]
    fn a_host_refusal_after_the_conversation_moved_is_an_identity_change() {
        let elsewhere = ObservedAgent::from_host(
            "terminal-1",
            Some(&identity(
                "terminal-1",
                "conversation-2",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
            Some(&runtime(
                "terminal-1",
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
            )),
        );
        for code in ["hmux_agent_prompt_runtime_changed", "hmux_agent_prompt_refused"] {
            let result = prompt_failure(code, "not_written", "terminal-1", &expected(), &elsewhere);
            assert_eq!(result.code, Some(ConversationRefusal::IdentityChanged), "{code}");
        }
        // A replaced process is moved too, whatever its new conversation.
        let respawned = ObservedAgent::from_host(
            "terminal-2",
            Some(&reported("terminal-2")),
            None,
        );
        let result = prompt_failure(
            "hmux_agent_prompt_runtime_changed",
            "not_written",
            "terminal-1",
            &expected(),
            &respawned,
        );
        assert_eq!(result.code, Some(ConversationRefusal::IdentityChanged));
    }

    /// When writing may have started, the phone must not be told "refused":
    /// sending again could type the prompt twice.
    #[test]
    fn an_unconfirmed_write_is_unknown_not_refused() {
        let result = prompt_failure(
            "hmux_agent_prompt_failed",
            "unknown",
            "terminal-1",
            &expected(),
            &idle_agent(),
        );
        assert_eq!(result.state, AgentPromptState::Unknown);
        assert_eq!(result.code, None);
    }

    #[test]
    fn an_attach_failure_is_named_the_way_hmux_classifies_a_probe() {
        let transport = |code: &'static str| ClientError::Transport {
            code,
            message: "test".into(),
        };
        for (error, refusal) in [
            (
                transport("hmux_expected_generation_mismatch"),
                ConversationRefusal::IdentityChanged,
            ),
            (
                transport("hmux_agent_prompt_requires_managed"),
                ConversationRefusal::UnsupportedRuntime,
            ),
            (
                ClientError::MissingCapability {
                    capability: "agent_prompt",
                },
                ConversationRefusal::UnsupportedRuntime,
            ),
            (
                ClientError::SessionNotFound {
                    session_id: "session-1".into(),
                    workspace_id: Some("workspace-1".into()),
                },
                ConversationRefusal::SessionNotFound,
            ),
        ] {
            assert_eq!(attach_refusal(&error).code, Some(refusal), "{}", error.code());
        }
    }

    /// Only a deadline is worth asking again. A permanent failure reported as
    /// "ask again" would keep the phone retrying forever.
    #[test]
    fn only_a_deadline_is_a_probe_timeout() {
        let transport = |code: &'static str| ClientError::Transport {
            code,
            message: "test".into(),
        };
        for error in [
            transport("hmux_attach_deadline_exceeded"),
            transport("hmux_read_deadline_exceeded"),
            transport("hmux_managed_authorization_grant_timeout"),
            ClientError::Io {
                operation: "read",
                source: std::io::Error::from(std::io::ErrorKind::TimedOut),
            },
            ClientError::WriteNotStarted {
                message: "write deadline".into(),
            },
        ] {
            assert_eq!(
                attach_refusal(&error).code,
                Some(ConversationRefusal::ProbeTimeout),
                "{}",
                error.code()
            );
        }
        for error in [
            transport("hmux_authorization_denied"),
            transport("hmux_managed_attach_proof_invalid"),
            ClientError::Io {
                operation: "connect",
                source: std::io::Error::from(std::io::ErrorKind::ConnectionRefused),
            },
            transport("hmux_session_exited"),
        ] {
            let result = attach_refusal(&error);
            assert_eq!(result.code, Some(ConversationRefusal::Unavailable), "{}", error.code());
            assert!(
                result.detail.as_deref().is_some_and(|detail| detail.contains(error.code())),
                "{:?}",
                result.detail
            );
        }
    }

    /// The second inspection after a Host refusal is classified on its own:
    /// the attach snapshot never stands in for a Host that cannot be observed
    /// now, has exited or was replaced.
    #[test]
    fn a_second_look_that_finds_no_healthy_host_says_what_it_found() {
        // The snapshot would have read as idle on the expected conversation.
        let snapshot = idle_agent();
        for (health, refusal) in [
            (SessionHealth::Unprobed, ConversationRefusal::ProbeTimeout),
            (SessionHealth::StaleTransport, ConversationRefusal::ProbeTimeout),
            (SessionHealth::Exited, ConversationRefusal::Unavailable),
            (SessionHealth::GenerationChanged, ConversationRefusal::IdentityChanged),
            (SessionHealth::IncompatibleProtocol, ConversationRefusal::UnsupportedRuntime),
        ] {
            let result = refusal_after_second_look(
                "hmux_agent_prompt_runtime_changed",
                "terminal-1",
                &expected(),
                health,
                &snapshot,
            );
            assert_eq!(result.state, AgentPromptState::Refused, "{health:?}");
            assert_eq!(result.code, Some(refusal), "{health:?}");
        }
        // A healthy second look on another process is an identity change.
        let respawned = ObservedAgent::from_host("terminal-2", Some(&reported("terminal-2")), None);
        let result = refusal_after_second_look(
            "hmux_agent_prompt_runtime_changed",
            "terminal-1",
            &expected(),
            SessionHealth::Healthy,
            &respawned,
        );
        assert_eq!(result.code, Some(ConversationRefusal::IdentityChanged));
    }

    /// The hub sends what the shared normalization returns: a CRLF prompt
    /// from a phone's text field reaches the Host as line feeds only.
    #[test]
    fn a_prompt_reaches_the_desktop_normalized() {
        let sink = Recorder::default();
        let _ = answer_prompt(
            Some(&sink),
            BoxRoute::Local,
            PromptRequest {
                text: "first\r\nsecond\rthird".into(),
                ..prompt_request()
            },
        );
        assert_eq!(sink.prompts.lock().unwrap()[0].text, "first\nsecond\nthird");
    }
}
