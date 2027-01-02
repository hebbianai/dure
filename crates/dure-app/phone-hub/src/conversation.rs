//! A phone reads one local agent's conversation and types a prompt into it.
//!
//! # Who decides what
//!
//! - **The transcript** is read with the desktop's provider transcript reader,
//!   for the conversation the Hmux Host observed on the session, from the
//!   default state root or the account profile the agent runs under (the
//!   host's `dure_agent_transcripts::TranscriptLocations`): the newest
//!   messages, or, while the agent works, only what was appended since the
//!   phone's cursor, by the rules `hmux mobile-gateway` answers a server's
//!   sessions by too (`dure_hub_conversation`). The phone names a session,
//!   never a provider file or conversation to read.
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
//!   This module takes an Allow only when the phone showed what it allows
//!   (`allow::takes_allow`).
//! - **An image** a transcript answer named is read from the conversation the
//!   Host observes now, and only when it is the one the answer was from: the
//!   provider transcript reader returns only the images of the person's own
//!   message, each bounded to `MAX_CONVERSATION_IMAGE_BYTES`. A message's
//!   images are read once for all of its thumbnails (`record_images`).
//! - **An ended session** has no Host to observe. Its transcript and images
//!   are read, read only, from the conversation the box's host recorded for
//!   its agent on that last Host generation (`RecordedConversations`, #844);
//!   on a box whose host records none it is refused as before.
//!
//! Sessions on remote hosts are refused `remote_unsupported` for now: their
//! transcript lives on the remote machine.

use super::allow::{Asked, takes_allow};
use super::attached_pictures::AttachedPictures;
use super::host::{InboxWakes, LocalBox, RecordedConversations};
use super::permission::{self, PhonePermission};
use super::record_images::{RecordImages, RecordKey};
use super::session_route::{OFFERS_ROUTED_FILES, route_files};
use super::watched_rows;
use dure_agent_transcripts::TranscriptLocations;
use dure_hub_conversation::paste::NotRouted;
use dure_hub_conversation::{
    EntryReads, ObservedAgent, health_refusal, serves_conversation, transcript_answer,
};
use dure_hub_protocol::allow::{ALLOW_ONCE, AllowShown};
use dure_hub_protocol::background_work::{
    HubAgentBackgroundWorkResult, HubBackgroundWorkCounts, HubBackgroundWorkEnd,
    HubBackgroundWorkEndOutcome, HubBackgroundWorkItem, HubBackgroundWorkKind,
    HubBackgroundWorkSteps,
};
use dure_hub_protocol::conversation::{
    AgentPromptState, ConversationCursor, ConversationRefusal, HubAgentPromptResult,
    HubConversationImageResult, HubConversationTranscriptResult, InboxMessage,
    MAX_TRANSCRIPT_BYTES, normalize_agent_prompt,
};
use dure_hub_protocol::prompt_image::normalize_text_beside_images;
use dure_hub_protocol::watch::Changes;
// How an item ended, apart from the phone answer's own `BackgroundWorkOutcome`.
use dure_provider_profile::background_work::{
    BackgroundWorkItem, BackgroundWorkKind, BackgroundWorkList,
    BackgroundWorkOutcome as WorkEndOutcome,
};
use dure_provider_profile::transcript::hub;
use hmux_client::{
    AgentApprovalChoice, ClientError, LocalSessionCatalog, ProviderConversationIdentitySeed,
    SessionClass, SessionDescriptor, SessionFence, SessionHealth, SessionInspection,
    SessionLifecycle, SessionSelector, TerminalAgentPromptError, TerminalSurfaceAttachment,
};
use hmux_session_protocol::{AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES, AgentApprovalRequest};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// How long the Host has to admit and confirm one prompt. The phone's
/// connection waits longer than this (`server::CONNECTION_TIMEOUT`).
const PROMPT_TIMEOUT: Duration = Duration::from_secs(10);

/// Offer saving only where the desktop can clear the choice through a
/// verified local app connection.
pub(crate) const REMEMBERS_RESUME: bool = cfg!(any(target_os = "macos", target_os = "linux"));

/// How long one transcript answer spends naming the messages behind its
/// wakes, from its first ask. A wake left when it is spent says only that a
/// message arrived, so a slow inbox delays an answer by this and one read at
/// most.
const WAKES_WITHIN: Duration = Duration::from_secs(2);

/// The host's inbox, asked by one answer until [`WAKES_WITHIN`] after its
/// first ask.
struct InboxWithin<'a> {
    inbox: &'a dyn InboxWakes,
    until: OnceLock<Instant>,
}

impl InboxWakes for InboxWithin<'_> {
    fn told(&self, reference: &str, messages: u64) -> Vec<InboxMessage> {
        let until = *self.until.get_or_init(|| Instant::now() + WAKES_WITHIN);
        if Instant::now() < until {
            self.inbox.told(reference, messages)
        } else {
            Vec::new()
        }
    }
}

/// Whether the catalog offers a chat for a local session: one this desktop
/// serves whose manifest still says it runs. An exited one takes no prompt;
/// at most its last conversation is read ([`offers_last_conversation`]).
#[must_use]
pub fn offers_conversation(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    *lifecycle == SessionLifecycle::Ready && serves_conversation(session_class, provider_id)
}

/// Whether the catalog offers an ended local session's last conversation,
/// read only (#844): a chat this desktop served while it ran, whose Host
/// ended, on a box whose host records the conversations its agents were on.
#[must_use]
pub fn offers_last_conversation(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
    recorded: Option<&dyn RecordedConversations>,
) -> bool {
    recorded.is_some()
        && *lifecycle == SessionLifecycle::Exited
        && serves_conversation(session_class, provider_id)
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
    dure_provider_hooks::native_approval::native_approval_answer_keys(provider_id, "approve")
        .is_some()
        && offers_conversation(session_class, provider_id, lifecycle)
}

/// Whether the catalog offers answering a session's questions from the chat:
/// a chat this desktop serves whose provider's question dialog it knows.
#[must_use]
pub fn offers_question_answer(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    dure_provider_hooks::native_question::native_question_option_keys(provider_id).is_some()
        && offers_conversation(session_class, provider_id, lifecycle)
}

/// Whether the catalog offers pictures with a prompt (`AgentPromptV2`): a
/// chat this desktop serves, on a computer that routes a picture to where
/// the session's program reads it (`session_route::OFFERS_ROUTED_FILES`). Its
/// agents read a picture by path, as they read a paste into the desktop's
/// composer (`prompt_images`).
#[must_use]
pub fn offers_prompt_images(
    session_class: &SessionClass,
    provider_id: &str,
    lifecycle: &SessionLifecycle,
) -> bool {
    OFFERS_ROUTED_FILES && offers_conversation(session_class, provider_id, lifecycle)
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
    pub keep_during_handover: bool,
    pub workspace_id: String,
    pub session_id: String,
    pub text: String,
    pub expected_terminal_epoch: String,
    pub expected_conversation_id: Option<String>,
    /// The pictures saved for this prompt, by absolute path, in order
    /// (`prompt_images`). The prompt names each, as a paste into the
    /// desktop's composer does; with any, the text may be empty.
    pub attachments: Vec<String>,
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
    /// What the phone's card said beside its Allow.
    pub shown: Option<AllowShown>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuestionAnswerRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub expected_terminal_epoch: String,
    pub attention_id: String,
    /// The question's text and the picked option's label, as the phone's card
    /// showed them.
    pub question: String,
    pub option: String,
}

/// What a phone answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnsweredKind {
    Approval,
    Question,
}

/// An answer a paired phone gave, for this computer's record of them: who,
/// to what and what became of it, never what was asked or picked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhoneAnswered<'a> {
    pub device_id: &'a str,
    pub session_id: &'a str,
    pub attention_id: &'a str,
    pub kind: AnsweredKind,
    pub state: AgentPromptState,
}

/// Only the composer may steer a working provider or wait for handover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptSource {
    Composer,
    Alert,
}

/// The side that reads and writes this desktop's agent sessions. What writes asks its
/// permission right before each write.
pub trait ConversationSink: Send + Sync {
    fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult;
    fn prompt(
        &self,
        request: PromptRequest,
        permission: &PhonePermission,
        source: PromptSource,
    ) -> HubAgentPromptResult;
    fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult;
    fn approval_answer(
        &self,
        request: ApprovalAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult;
    fn question_answer(
        &self,
        request: QuestionAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult;
    /// A phone's answer to an approval or a question was written, refused or
    /// may have been written. The host that keeps a record of them does so
    /// here.
    fn answered(&self, answer: PhoneAnswered<'_>) {
        let _ = answer;
    }
    fn image(&self, request: ImageRequest) -> HubConversationImageResult;
    /// One picture a person attached to a message as a file: the `index`th
    /// reference line of the person's message at `record`. A side that names
    /// no attached pictures in its transcript answers `unavailable`; a sink
    /// that wraps another forwards this to it.
    fn attachment(&self, request: ImageRequest) -> HubConversationImageResult {
        let _ = request;
        HubConversationImageResult::unavailable()
    }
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
    permission: &PhonePermission,
) -> HubAgentPromptResult {
    let sink = match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink,
        Err((code, detail)) => return HubAgentPromptResult::refused(code, detail),
    };
    if !bounded_identifier(&request.expected_terminal_epoch)
        || !bounded_identifier(&request.attention_id)
        || AgentApprovalChoice::parse(&request.choice).is_none()
    {
        return HubAgentPromptResult::refused(
            ConversationRefusal::InvalidRequest,
            "The answer does not name a valid process, approval or choice",
        );
    }
    sink.approval_answer(request, permission)
}

/// Answer one session's pending question, if it is this desktop's to write.
pub fn answer_question(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: QuestionAnswerRequest,
    permission: &PhonePermission,
) -> HubAgentPromptResult {
    let sink = match admit(route, sink, &request.workspace_id, &request.session_id) {
        Ok(sink) => sink,
        Err((code, detail)) => return HubAgentPromptResult::refused(code, detail),
    };
    let shown =
        |text: &str| !text.trim().is_empty() && text.len() <= AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES;
    if !bounded_identifier(&request.expected_terminal_epoch)
        || !bounded_identifier(&request.attention_id)
        || !shown(&request.question)
        || !shown(&request.option)
    {
        return HubAgentPromptResult::refused(
            ConversationRefusal::InvalidRequest,
            "The answer does not name a valid process, question or option",
        );
    }
    sink.question_answer(request, permission)
}

/// List one session's background work, if it is this desktop's to read.
/// Routed and admitted exactly as the transcript is.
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

/// The desktop's list in the phone's wire shape, with the desktop's clock
/// as it answers (`now_unix_ms`), the clock the provider's records date the
/// items by.
#[must_use]
pub fn hub_background_work(
    list: BackgroundWorkList,
    now_unix_ms: u64,
) -> HubAgentBackgroundWorkResult {
    let wire = |items: Vec<BackgroundWorkItem>| items.into_iter().map(hub_item).collect();
    HubAgentBackgroundWorkResult::listed(
        wire(list.items),
        wire(list.ended),
        HubBackgroundWorkCounts {
            subagents: list.counts.subagents,
            workflows: list.counts.workflows,
            shells: list.counts.shells,
            monitors: list.counts.monitors,
        },
        list.truncated,
        now_unix_ms,
    )
}

fn hub_item(item: BackgroundWorkItem) -> HubBackgroundWorkItem {
    HubBackgroundWorkItem {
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
        last_activity_unix_ms: item.last_activity_unix_ms,
        end: item.end.map(|end| HubBackgroundWorkEnd {
            outcome: match end.outcome {
                WorkEndOutcome::Completed => HubBackgroundWorkEndOutcome::Completed,
                WorkEndOutcome::Failed => HubBackgroundWorkEndOutcome::Failed,
                WorkEndOutcome::Stopped => HubBackgroundWorkEndOutcome::Stopped,
            },
            ended_unix_ms: end.ended_unix_ms,
        }),
    }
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
    match admit_image(sink, route, &request) {
        Ok(sink) => sink.image(request),
        Err(refused) => refused,
    }
}

/// Read one picture a person attached to a message as a file, if it is this
/// desktop's to read: routed and admitted exactly as an image is.
pub fn answer_attachment(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: ImageRequest,
) -> HubConversationImageResult {
    match admit_image(sink, route, &request) {
        Ok(sink) => sink.attachment(request),
        Err(refused) => refused,
    }
}

/// The sink an image or attachment request is for, once its session is this
/// desktop's and it names a valid conversation.
fn admit_image<'a>(
    sink: Option<&'a dyn ConversationSink>,
    route: BoxRoute,
    request: &ImageRequest,
) -> Result<&'a dyn ConversationSink, HubConversationImageResult> {
    let sink = admit(route, sink, &request.workspace_id, &request.session_id)
        .map_err(|(code, detail)| HubConversationImageResult::refused(code, detail))?;
    if !bounded_identifier(&request.expected_conversation_id) {
        return Err(HubConversationImageResult::refused(
            ConversationRefusal::InvalidRequest,
            "The image does not name a valid conversation",
        ));
    }
    Ok(sink)
}

/// Type one prompt into a session's agent, if it is this desktop's to write.
pub fn answer_prompt(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: PromptRequest,
    permission: &PhonePermission,
    source: PromptSource,
) -> HubAgentPromptResult {
    match checked_prompt(sink, route, request, false) {
        Ok((sink, request)) => sink.prompt(request, permission, source),
        Err(refusal) => refusal,
    }
}

/// The sink to ask and the prompt to give it, once everything this desktop
/// can rule out without the Host is: whose session it is, its names, and
/// its words, normalized as the phone normalized them before sending, so
/// both sides agree on the bytes and the limit. Words may be left out
/// `beside_images`. Nothing has been read past the greeting when this
/// refuses.
pub(crate) fn checked_prompt(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    mut request: PromptRequest,
    beside_images: bool,
) -> Result<(&dyn ConversationSink, PromptRequest), HubAgentPromptResult> {
    let sink = admit(route, sink, &request.workspace_id, &request.session_id)
        .map_err(|(code, detail)| HubAgentPromptResult::refused(code, detail))?;
    let normalize = if beside_images {
        normalize_text_beside_images
    } else {
        normalize_agent_prompt
    };
    request.text = normalize(&request.text).map_err(|error| {
        HubAgentPromptResult::refused(ConversationRefusal::InvalidRequest, error.to_string())
    })?;
    if !bounded_identifier(&request.expected_terminal_epoch)
        || request
            .expected_conversation_id
            .as_deref()
            .is_some_and(|id| !bounded_identifier(id))
    {
        return Err(HubAgentPromptResult::refused(
            ConversationRefusal::InvalidRequest,
            "The prompt does not name a valid process or conversation",
        ));
    }
    Ok((sink, request))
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
pub(crate) fn bounded_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

/// The agent's background work, decided in this one place for the desktop's
/// views and the phone: the provider's records list the items, the Host's
/// facts gate them, and only what ended beside the running work is kept
/// (`BackgroundWorkList::beside_running`). Nothing is read unless the Host
/// reports the provider running and working, so an item whose end the
/// records never got (a crash, a replaced process) cannot show while the
/// agent is idle, and `provider_started_unix_ms` drops items an earlier
/// process started. `read` is the provider record reader.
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
    .beside_running()
}

/// When the provider process started, on the wall clock the provider's
/// records use: the Windows runtime's start marker, or the process start the
/// box reports on macOS and Linux. Unknown leaves the Host gate alone.
fn provider_started_unix_ms(
    local: &dyn LocalBox,
    process: &hmux_client::ProcessDescriptor,
) -> Option<u64> {
    windows_start_marker_unix_ms(&process.start_marker)
        .or_else(|| local.process_started_unix_ms(process.process_id))
}

/// `windows-proc-start-v1:<FILETIME>`, the marker Hmux's Windows runtime gives
/// a process: 100 ns ticks since 1601-01-01 UTC.
fn windows_start_marker_unix_ms(marker: &str) -> Option<u64> {
    const UNIX_EPOCH_AS_FILETIME_MS: u64 = 11_644_473_600_000;
    let ticks: u64 = marker
        .strip_prefix("windows-proc-start-v1:")?
        .parse()
        .ok()?;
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

fn not_idle(now: &ObservedAgent) -> HubAgentPromptResult {
    match now.runtime {
        Some(runtime) if runtime.attention => HubAgentPromptResult::refused(
            ConversationRefusal::AttentionPending,
            "The agent is waiting for an answer in the terminal",
        ),
        _ => HubAgentPromptResult::refused(
            ConversationRefusal::NotIdle,
            "The agent is not waiting for input",
        ),
    }
}

fn alert_prompt_target(
    observed: &ObservedAgent,
    epoch: &str,
) -> Result<ProviderConversationIdentitySeed, HubAgentPromptResult> {
    let expected = prompt_target(observed, epoch, None)?;
    if !observed
        .runtime
        .is_some_and(|state| !state.working && !state.attention)
    {
        return Err(not_idle(observed));
    }
    Ok(expected)
}

/// The text a prompt is written as: its words, and with pictures a
/// reference to each where the session's program reads it, in the format a
/// paste into the desktop's composer writes (`prompt_attachments::prompt_with_attachments`).
/// Nothing has been written when this refuses.
fn delivered_text(
    catalog: &LocalSessionCatalog,
    request: &PromptRequest,
    permission: &PhonePermission,
) -> Result<String, HubAgentPromptResult> {
    let text = if request.attachments.is_empty() {
        request.text.clone()
    } else {
        with_attachments(catalog, request, permission)?
    };
    // The last look before it is typed. The pictures may have taken a while.
    permission.to_write().map_err(|_| not_paired())?;
    Ok(text)
}

/// The prompt's words with the pictures beside them, named where the session's program
/// reads them.
fn with_attachments(
    catalog: &LocalSessionCatalog,
    request: &PromptRequest,
    permission: &PhonePermission,
) -> Result<String, HubAgentPromptResult> {
    let routed = route_files(
        catalog,
        &request.workspace_id,
        &request.session_id,
        &request.expected_terminal_epoch,
        request.attachments.clone(),
        permission,
    )
    .map_err(|not_routed| match not_routed {
        NotRouted::Changed => identity_changed(),
        NotRouted::Failed(code) => HubAgentPromptResult::refused(
            ConversationRefusal::Unavailable,
            format!("The pictures could not be given to the session ({code})"),
        ),
    })?;
    Ok(
        dure_provider_profile::transcript::prompt_attachments::prompt_with_attachments(
            &request.text,
            &routed,
        ),
    )
}

/// The phone was removed before its prompt could go.
fn not_paired() -> HubAgentPromptResult {
    HubAgentPromptResult::refused(ConversationRefusal::Unavailable, permission::ENDED)
}

fn identity_changed() -> HubAgentPromptResult {
    HubAgentPromptResult::refused(
        ConversationRefusal::IdentityChanged,
        "The agent's process or conversation changed. Read the conversation again",
    )
}

/// Still the process and conversation a prompt was fenced on.
fn is_on(
    observed: &ObservedAgent,
    expected_terminal_epoch: &str,
    expected: &ProviderConversationIdentitySeed,
) -> bool {
    observed.terminal_epoch == expected_terminal_epoch
        && observed.conversation.as_ref().is_some_and(|conversation| {
            conversation.provider_id == expected.provider_id()
                && conversation.conversation_id == expected.conversation_id()
        })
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

/// A prompt the Host refused, writing nothing, with one of the reasons it
/// does not name ([`refusal_needs_a_second_look`]): its sender names it from
/// a second look ([`second_look_at_refusal`]).
#[must_use]
pub fn takes_a_second_look(error: &TerminalAgentPromptError) -> bool {
    error.delivery_state() == "not_written" && refusal_needs_a_second_look(error.code())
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
        _ if refusal_needs_a_second_look(code)
            && !is_on(now, expected_terminal_epoch, expected) =>
        {
            identity_changed()
        }
        "hmux_agent_prompt_runtime_changed" => not_idle(now),
        "hmux_input_draft_pending" => HubAgentPromptResult::refused(
            ConversationRefusal::InputDraftPending,
            "Someone has typed into the terminal without submitting",
        ),
        "hmux_capability_missing" | "hmux_capability_unsupported" => HubAgentPromptResult::refused(
            ConversationRefusal::UnsupportedRuntime,
            "This session's Host cannot take an agent prompt",
        ),
        _ => HubAgentPromptResult::refused(
            ConversationRefusal::Unavailable,
            format!("The session did not take the prompt ({code})"),
        ),
    }
}

/// Name a Host refusal that needs a second look ([`takes_a_second_look`])
/// from an inspection of `descriptor`'s session taken now, after the
/// refusal ([`refusal_after_second_look`]). Nothing was written. The phone's
/// prompts and the desktop's Chat read their refusals this one way.
#[must_use]
pub fn second_look_at_refusal(
    catalog: &LocalSessionCatalog,
    descriptor: SessionDescriptor,
    code: &str,
    expected_terminal_epoch: &str,
    expected: &ProviderConversationIdentitySeed,
) -> HubAgentPromptResult {
    let inspection = hmux_client::inspect_local_session(catalog, descriptor);
    let now = ObservedAgent::from_host(
        &inspection.descriptor.terminal_epoch,
        inspection.provider_conversation_identity.as_deref(),
        inspection.agent_runtime_state.as_ref(),
    );
    refusal_after_second_look(
        code,
        expected_terminal_epoch,
        expected,
        inspection.health,
        &now,
    )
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

/// Whether `request`'s answer may be given to the approval `pending` that it
/// names: a Deny always, and an Allow when the phone showed all it allows or
/// said that it did not (`takes_allow`). What counts as all is what this
/// computer shows of it (`watched_rows::approval`).
///
/// Without `shown` an Allow is taken as one for this once, for the whole
/// request. A card that predates `shown` had the request's text and no word
/// about a missing part, and an alert offers Allow once only beside the whole
/// request. (Released alerts that predate that rule have no actions for the
/// category an alert has now, `PUSH_APPROVAL_CATEGORY`.)
fn may_answer(
    request: &ApprovalAnswerRequest,
    choice: AgentApprovalChoice,
    pending: &AgentApprovalRequest,
    permission: &PhonePermission,
) -> bool {
    // A removed phone answers nothing, not even no.
    if !permission.holds() {
        return false;
    }
    let scope = match choice {
        AgentApprovalChoice::Deny => return true,
        AgentApprovalChoice::Approve => ALLOW_ONCE,
        AgentApprovalChoice::ApproveAlways => "always",
    };
    let asked = Asked {
        whole: watched_rows::approval(&request.attention_id, pending)
            .request
            .whole,
        scope,
    };
    let without = AllowShown {
        scope: ALLOW_ONCE.to_owned(),
        partial: false,
        rule: None,
        files: false,
        diffs: false,
    };
    takes_allow(&asked, Some(request.shown.as_ref().unwrap_or(&without)))
}

/// Name what an answer that did not land says about the approval; any other
/// failure is named as for any attach (`attach_refusal`). Only an outcome
/// the Host could not report may have reached the terminal.
fn approval_answer_refusal(code: &str) -> Option<HubAgentPromptResult> {
    answer_refusal(
        code,
        "This approval was already answered. Open the terminal to see where the agent is",
        "This phone did not show the whole request. Answer it in the terminal",
    )
}

/// The same for a question's answer.
fn question_answer_refusal(code: &str) -> Option<HubAgentPromptResult> {
    answer_refusal(
        code,
        "This question was already answered. Open the terminal to see where the agent is",
        "This question takes no answer from here. Answer it in the terminal",
    )
}

fn answer_refusal(code: &str, changed: &str, not_admitted: &str) -> Option<HubAgentPromptResult> {
    match code {
        "hmux_attention_response_changed" => Some(HubAgentPromptResult::refused(
            ConversationRefusal::AttentionChanged,
            changed,
        )),
        "hmux_attention_response_not_admitted" => Some(HubAgentPromptResult::refused(
            ConversationRefusal::UnsupportedRuntime,
            not_admitted,
        )),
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

/// This box's own Hmux sessions.
pub struct LocalConversations {
    /// Where this box's sessions are looked up.
    local: Arc<dyn LocalBox>,
    /// Where their agents' transcripts are read.
    transcripts: TranscriptLocations,
    /// The record whose images the phone read last.
    record_images: Arc<RecordImages>,
    /// The chat attachments the pictures a person attached as files are
    /// read from: none reads and names none.
    attachments: Option<PathBuf>,
    /// What this run keeps to answer for them.
    attached: AttachedPictures,
    /// The inbox the host keeps its agents' messages in: a wake's entry
    /// names the messages behind it. None names none.
    inbox: Option<Arc<dyn InboxWakes>>,
}

impl LocalConversations {
    pub fn new(local: Arc<dyn LocalBox>, transcripts: TranscriptLocations) -> Self {
        Self {
            local,
            transcripts,
            record_images: RecordImages::new(super::record_images::KEPT_FOR),
            attachments: None,
            attached: AttachedPictures::new(),
            inbox: None,
        }
    }

    /// Name the messages behind Dure's inbox wakes from `inbox`.
    #[must_use]
    pub fn naming_wakes_from(mut self, inbox: Arc<dyn InboxWakes>) -> Self {
        self.inbox = Some(inbox);
        self
    }

    /// Name and read the pictures a person attached as files inside `root`,
    /// the chat attachments the pictures a phone sends are saved in too.
    #[must_use]
    pub fn reading_attachments_in(mut self, root: PathBuf) -> Self {
        self.attachments = Some(root);
        self
    }

    /// The chat attachments, where this platform reads attached pictures:
    /// only Unix opens a file by descriptor without following a link.
    fn attachments_root(&self) -> Option<&Path> {
        if cfg!(unix) {
            self.attachments.as_deref()
        } else {
            None
        }
    }

    /// The background work of one local session, behind the same lookup and
    /// one bounded Host handshake as its transcript.
    pub fn background_work(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<BackgroundWorkList, Refusal> {
        let (observed, descriptor) = self.observe(workspace_id, session_id)?;
        Ok(background_work_answer(
            &observed,
            provider_started_unix_ms(self.local.as_ref(), &descriptor.provider_process),
            |provider, conversation_id, since_unix_ms| {
                self.transcripts
                    .background_work(provider, conversation_id, since_unix_ms)
            },
        ))
    }

    /// What the session's Host observes about its agent, from the one
    /// bounded handshake every read is decided on, with the session as that
    /// handshake found it.
    fn observe(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<(ObservedAgent, SessionDescriptor), Refusal> {
        observed(self.inspect(workspace_id, session_id)?)
    }

    /// What a read of the session's conversation is answered from: the
    /// Host's observation while it runs, or, once the session ended, the
    /// conversation this box's host recorded for its agent there (#844).
    /// Only reads ask this: a prompt, an approval answer, a watch and
    /// background work need a running Host, and refuse an ended one.
    fn observe_to_read(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<ObservedAgent, Refusal> {
        let inspection = self.inspect(workspace_id, session_id)?;
        if inspection.health == SessionHealth::Exited
            && let Some(records) = self.local.recorded_conversations()
        {
            let ended = &inspection.descriptor;
            let generation = generation_of(ended).map_err(|refusal| {
                (
                    refusal,
                    "The session reported an unreadable generation".to_string(),
                )
            })?;
            return match records.recorded(&generation) {
                Ok(Some(conversation)) => Ok(ObservedAgent::ended(
                    &ended.terminal_epoch,
                    &ended.provider_id,
                    conversation,
                )),
                Ok(None) => Err((
                    ConversationRefusal::ConversationUnknown,
                    "This computer recorded no conversation for this ended session".to_string(),
                )),
                Err(detail) => Err((
                    ConversationRefusal::Unavailable,
                    format!("Could not read this computer's records now ({detail})"),
                )),
            };
        }
        observed(inspection).map(|(observed, _)| observed)
    }

    /// One bounded inspection of the session's Host.
    fn inspect(&self, workspace_id: &str, session_id: &str) -> Result<SessionInspection, Refusal> {
        let (catalog, descriptor) = self.session(workspace_id, session_id)?;
        Ok(hmux_client::inspect_local_session(&catalog, descriptor))
    }

    fn session(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<(LocalSessionCatalog, SessionDescriptor), Refusal> {
        let catalog = self.local.catalog().map_err(|error| {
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
        &self,
        workspace_id: &str,
        session_id: &str,
        expected_terminal_epoch: &str,
    ) -> Result<(LocalSessionCatalog, SessionDescriptor, SessionFence), HubAgentPromptResult> {
        let (catalog, descriptor) = self
            .session(workspace_id, session_id)
            .map_err(|(code, detail)| HubAgentPromptResult::refused(code, detail))?;
        if descriptor.terminal_epoch != expected_terminal_epoch {
            return Err(identity_changed());
        }
        let fence = generation_of(&descriptor).map_err(|code| {
            HubAgentPromptResult::refused(code, "The session reported an unreadable generation")
        })?;
        Ok((catalog, descriptor, fence))
    }
}

/// The exact Host generation a catalog row names: what a write is fenced to,
/// and what an ended session's record is kept for.
fn generation_of(descriptor: &SessionDescriptor) -> Result<SessionFence, ConversationRefusal> {
    Ok(SessionFence {
        workspace_id: descriptor.workspace_id.clone(),
        session_id: descriptor.session_id.clone(),
        runner_principal: descriptor.runner_principal.clone(),
        runner_instance: descriptor.runner_instance.clone(),
        channel_epoch: descriptor
            .channel_epoch
            .parse()
            .map_err(|_| ConversationRefusal::Unavailable)?,
        host_instance_id: descriptor.host_instance_id.clone(),
        terminal_epoch: descriptor.terminal_epoch.clone(),
    })
}

/// What one inspection proves of a running Host's agent, with the session
/// as it found it; an inspection that observed no healthy Host is refused.
fn observed(inspection: SessionInspection) -> Result<(ObservedAgent, SessionDescriptor), Refusal> {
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

impl ConversationSink for LocalConversations {
    fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
        // The one bounded handshake that tells whether a turn completed. When
        // nothing did and the agent is idle, it is the whole cost of the
        // answer: the provider file is not read.
        match self.observe_to_read(&request.workspace_id, &request.session_id) {
            Ok(observed) => {
                let inbox = self.inbox.as_deref().map(|inbox| InboxWithin {
                    inbox,
                    until: OnceLock::new(),
                });
                transcript_answer(
                    &observed,
                    request.limit,
                    request.after.as_ref(),
                    MAX_TRANSCRIPT_BYTES,
                    EntryReads {
                        attachments_under: self.attachments_root(),
                        inbox: inbox.as_ref().map(|inbox| inbox as &dyn InboxWakes),
                    },
                    |provider, conversation_id, page| {
                        self.transcripts.activity(provider, conversation_id, page)
                    },
                )
            }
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
            let observed = self
                .observe_to_read(&request.workspace_id, &request.session_id)
                .map_err(|(code, detail)| HubConversationImageResult::refused(code, detail))?;
            hub::record_images(
                observed.conversation_ids(),
                &request.expected_conversation_id,
                |provider, conversation_id| {
                    let path = self.transcripts.file(provider, conversation_id)?;
                    hub::read_record_images(&path, provider, request.record)
                },
            )
        });
        match images {
            Ok(images) => hub::image_answer(&images, request.index),
            Err(refused) => refused,
        }
    }

    /// The message's words are read from the transcript the agent is on
    /// now, and only when it is the conversation the phone's answer was from.
    fn attachment(&self, request: ImageRequest) -> HubConversationImageResult {
        let Some(root) = self.attachments_root() else {
            return HubConversationImageResult::unavailable();
        };
        let key = RecordKey {
            workspace_id: request.workspace_id.clone(),
            session_id: request.session_id.clone(),
            conversation_id: request.expected_conversation_id.clone(),
            record: request.record,
        };
        self.attached.answer(root, key, request.index, || {
            let observed = self
                .observe_to_read(&request.workspace_id, &request.session_id)
                .map_err(|(code, detail)| HubConversationImageResult::refused(code, detail))?;
            hub::record_images(
                observed.conversation_ids(),
                &request.expected_conversation_id,
                |provider, conversation_id| {
                    let path = self.transcripts.file(provider, conversation_id)?;
                    dure_provider_profile::transcript::transcript_record_words(
                        &path,
                        provider,
                        request.record,
                    )
                },
            )
        })
    }

    fn watch(&self, request: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
        let (observed, _) = self.observe(&request.workspace_id, &request.session_id)?;
        super::conversation_watch::follow(&self.transcripts, &observed)
    }

    fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult {
        match Self::background_work(self, &request.workspace_id, &request.session_id) {
            Ok(list) => hub_background_work(list, watched_rows::wall_clock()),
            Err((code, detail)) => HubAgentBackgroundWorkResult::refused(code, detail),
        }
    }

    fn approval_answer(
        &self,
        request: ApprovalAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult {
        let (catalog, descriptor, fence) = match self.exact_session(
            &request.workspace_id,
            &request.session_id,
            &request.expected_terminal_epoch,
        ) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let Some(choice) = AgentApprovalChoice::parse(&request.choice) else {
            return HubAgentPromptResult::refused(
                ConversationRefusal::InvalidRequest,
                "The answer does not name a valid choice",
            );
        };
        // "Always allow" names the rule the phone showed it saves, which the
        // Host's request must still have (#2078). A phone that predates the
        // rule names none, and is answered in the terminal.
        let always_rule = request
            .shown
            .as_ref()
            .and_then(|shown| shown.rule.as_deref())
            .filter(|_| choice == AgentApprovalChoice::ApproveAlways);
        let keys = (choice != AgentApprovalChoice::ApproveAlways || always_rule.is_some())
            .then(|| {
                dure_provider_hooks::native_approval::native_approval_answer_keys(
                    &descriptor.provider_id,
                    choice.as_str(),
                )
            })
            .flatten();
        let Some(keys) = keys else {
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
            always_rule,
            keys,
            PROMPT_TIMEOUT,
            // The last look before the keys go to the session.
            |pending| may_answer(&request, choice, pending, permission),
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

    fn question_answer(
        &self,
        request: QuestionAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult {
        let (catalog, descriptor, fence) = match self.exact_session(
            &request.workspace_id,
            &request.session_id,
            &request.expected_terminal_epoch,
        ) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let Some(keys) = dure_provider_hooks::native_question::native_question_option_keys(
            &descriptor.provider_id,
        ) else {
            return HubAgentPromptResult::refused(
                ConversationRefusal::UnsupportedRuntime,
                "This agent's questions are answered in the terminal",
            );
        };
        let resume = hmux_client::ResumeChoice::from_answer(&request.question, &request.option);
        let response = if let Some((choice, keep)) = resume {
            if keep && !REMEMBERS_RESUME {
                return HubAgentPromptResult::refused(
                    ConversationRefusal::UnsupportedRuntime,
                    "This computer cannot save a resume choice",
                );
            }
            TerminalSurfaceAttachment::answer_local_resume(
                &catalog,
                &fence,
                &request.attention_id,
                choice,
                PROMPT_TIMEOUT,
                || permission.holds(),
            )
        } else {
            TerminalSurfaceAttachment::answer_local_question(
                &catalog,
                &fence,
                &request.attention_id,
                &request.question,
                &request.option,
                keys,
                PROMPT_TIMEOUT,
                || permission.holds(),
            )
        };
        match response {
            Ok(_)
                if resume.is_some_and(|(choice, keep)| {
                    keep && (!permission.holds() || !self.local.remember_resume(choice))
                }) =>
            {
                HubAgentPromptResult::unknown(
                    "The terminal took the answer, but saving it could not be confirmed",
                )
            }
            Ok(receipt) => HubAgentPromptResult::written(
                fence.terminal_epoch,
                receipt.in_reply_to_record_id.to_string(),
            ),
            Err(error) => {
                question_answer_refusal(error.code()).unwrap_or_else(|| attach_refusal(&error))
            }
        }
    }

    fn prompt(
        &self,
        request: PromptRequest,
        permission: &PhonePermission,
        source: PromptSource,
    ) -> HubAgentPromptResult {
        let (catalog, descriptor, fence) = match self.exact_session(
            &request.workspace_id,
            &request.session_id,
            &request.expected_terminal_epoch,
        ) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let mut surface =
            match TerminalSurfaceAttachment::connect_local_person_agent_prompt(&catalog, &fence) {
                Ok(surface) => surface,
                Err(error) => return attach_refusal(&error),
            };
        let snapshot = ObservedAgent::from_host(
            &fence.terminal_epoch,
            surface.initial_provider_conversation_identity(),
            surface.initial_agent_runtime_state(),
        );
        let target = match source {
            PromptSource::Alert => alert_prompt_target(&snapshot, &request.expected_terminal_epoch),
            PromptSource::Composer => prompt_target(
                &snapshot,
                &request.expected_terminal_epoch,
                request.expected_conversation_id.as_deref(),
            ),
        };
        let expected = match target {
            Ok(expected) => expected,
            Err(refusal) => {
                let _ = surface.detach();
                return refusal;
            }
        };
        let _guard = match self.local.prompt_guard(&request, permission) {
            Ok(guard) => guard,
            Err(answer) => {
                let _ = surface.detach();
                return answer;
            }
        };
        // Where the session's program reads the pictures, once the prompt can
        // go: an SSH hop in its terminal gets its own copy.
        let text = match delivered_text(&catalog, &request, permission) {
            Ok(text) => text,
            Err(refusal) => {
                let _ = surface.detach();
                return refusal;
            }
        };
        // A snapshot cannot rule out a new turn, dialog or draft at the PTY.
        let sent = match source {
            PromptSource::Alert => {
                surface.send_existing_idle_agent_prompt_confirmed(text, &expected, PROMPT_TIMEOUT)
            }
            PromptSource::Composer => surface.send_existing_agent_prompt_confirmed(
                text,
                &expected,
                takes_input_while_working(&descriptor.provider_id),
                PROMPT_TIMEOUT,
            ),
        };
        let _ = surface.detach();
        match sent {
            Ok(receipt) => HubAgentPromptResult::written(
                receipt.terminal_epoch(),
                receipt.input().in_reply_to_record_id.to_string(),
            ),
            Err(error) if takes_a_second_look(&error) => second_look_at_refusal(
                &catalog,
                descriptor,
                error.code(),
                &request.expected_terminal_epoch,
                &expected,
            ),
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
    use dure_hub_protocol::conversation::{ImageOutcome, MAX_AGENT_PROMPT_BYTES};
    use dure_provider_profile::background_work::{
        BackgroundWorkCounts, BackgroundWorkEnd, BackgroundWorkItem, BackgroundWorkKind,
    };
    use hmux_client::{
        AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
        AgentRuntimeStateDescriptor, ProviderConversationIdentityDescriptor,
        ProviderConversationIdentitySource,
    };
    use std::sync::Mutex;

    /// An inbox that counts its asks and names one message each time.
    #[derive(Default)]
    struct CountedInbox(Mutex<usize>);

    impl InboxWakes for CountedInbox {
        fn told(&self, _: &str, _: u64) -> Vec<InboxMessage> {
            *self.0.lock().unwrap() += 1;
            vec![InboxMessage::default()]
        }
    }

    /// One answer's time to name its wakes starts at its first ask, after
    /// the transcript was read, and once spent the host's inbox is not asked
    /// again.
    #[test]
    fn an_answer_asks_the_inbox_only_within_its_time() {
        let inbox = CountedInbox::default();
        let fresh = InboxWithin {
            inbox: &inbox,
            until: OnceLock::new(),
        };
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(fresh.told("aaaaaaaaaaaa", 1).len(), 1);
        assert!(*fresh.until.get().unwrap() > Instant::now() + WAKES_WITHIN / 2);
        let spent = InboxWithin {
            inbox: &inbox,
            until: OnceLock::from(Instant::now()),
        };
        assert!(spent.told("aaaaaaaaaaaa", 1).is_empty());
        assert_eq!(*inbox.0.lock().unwrap(), 1);
    }

    #[derive(Default)]
    struct Recorder {
        transcripts: Mutex<Vec<TranscriptRequest>>,
        prompts: Mutex<Vec<PromptRequest>>,
        background: Mutex<Vec<SessionRequest>>,
        answers: Mutex<Vec<ApprovalAnswerRequest>>,
        picks: Mutex<Vec<QuestionAnswerRequest>>,
        watches: Mutex<Vec<SessionRequest>>,
        images: Mutex<Vec<ImageRequest>>,
        attachments: Mutex<Vec<ImageRequest>>,
    }

    impl ConversationSink for Recorder {
        fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
            self.transcripts.lock().unwrap().push(request);
            HubConversationTranscriptResult::refused(
                ConversationRefusal::ConversationUnknown,
                "recorded",
            )
        }

        fn prompt(
            &self,
            request: PromptRequest,
            _: &PhonePermission,
            _: PromptSource,
        ) -> HubAgentPromptResult {
            self.prompts.lock().unwrap().push(request);
            HubAgentPromptResult::written("terminal-1", "7")
        }

        fn background_work(&self, request: SessionRequest) -> HubAgentBackgroundWorkResult {
            self.background.lock().unwrap().push(request);
            hub_background_work(shell_list(), NOW)
        }

        fn approval_answer(
            &self,
            request: ApprovalAnswerRequest,
            _: &PhonePermission,
        ) -> HubAgentPromptResult {
            self.answers.lock().unwrap().push(request);
            HubAgentPromptResult::written("terminal-1", "9")
        }

        fn question_answer(
            &self,
            request: QuestionAnswerRequest,
            _: &PhonePermission,
        ) -> HubAgentPromptResult {
            self.picks.lock().unwrap().push(request);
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

        fn attachment(&self, request: ImageRequest) -> HubConversationImageResult {
            self.attachments.lock().unwrap().push(request);
            HubConversationImageResult::image("image/png", "AA==")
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

    /// An attached picture is routed and admitted like an image, and a sink
    /// that does not answer for them says it is unavailable.
    #[test]
    fn an_attached_picture_is_routed_like_an_image() {
        let sink = Recorder::default();
        for (route, code) in [
            (BoxRoute::Remote, ConversationRefusal::RemoteUnsupported),
            (BoxRoute::Unknown, ConversationRefusal::SessionNotFound),
        ] {
            let refused = answer_attachment(Some(&sink), route, image_request());
            assert_eq!(refused.code, Some(code));
        }
        let unnamed = ImageRequest {
            expected_conversation_id: String::new(),
            ..image_request()
        };
        let refused = answer_attachment(Some(&sink), BoxRoute::Local, unnamed);
        assert_eq!(refused.code, Some(ConversationRefusal::InvalidRequest));
        assert!(sink.attachments.lock().unwrap().is_empty());

        let read = answer_attachment(Some(&sink), BoxRoute::Local, image_request());
        assert_eq!(read.outcome, ImageOutcome::Image);
        assert_eq!(
            sink.attachments.lock().unwrap().as_slice(),
            [image_request()]
        );
        assert!(sink.images.lock().unwrap().is_empty());

        struct NoAttachments;
        impl ConversationSink for NoAttachments {
            fn transcript(&self, _: TranscriptRequest) -> HubConversationTranscriptResult {
                unreachable!()
            }
            fn prompt(
                &self,
                _: PromptRequest,
                _: &PhonePermission,
                _: PromptSource,
            ) -> HubAgentPromptResult {
                unreachable!()
            }
            fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
                unreachable!()
            }
            fn approval_answer(
                &self,
                _: ApprovalAnswerRequest,
                _: &PhonePermission,
            ) -> HubAgentPromptResult {
                unreachable!()
            }

            fn question_answer(
                &self,
                _: QuestionAnswerRequest,
                _: &PhonePermission,
            ) -> HubAgentPromptResult {
                unreachable!()
            }
            fn image(&self, _: ImageRequest) -> HubConversationImageResult {
                unreachable!()
            }
            fn watch(&self, _: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
                unreachable!()
            }
        }
        let none = answer_attachment(Some(&NoAttachments), BoxRoute::Local, image_request());
        assert_eq!(none.outcome, ImageOutcome::Unavailable);
    }

    fn answer_request(choice: &str) -> ApprovalAnswerRequest {
        ApprovalAnswerRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            expected_terminal_epoch: "terminal-1".into(),
            attention_id: "attention-4".into(),
            choice: choice.into(),
            shown: None,
        }
    }

    #[test]
    fn an_allow_is_taken_only_for_what_the_phone_showed() {
        let waits = |tool_name: &str, summary: &str, whole| AgentApprovalRequest {
            tool_name: tool_name.into(),
            summary: summary.into(),
            choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
            whole,
            dialog: None,
            dialog_name: Some("approve".into()),
            always: None,
            reason: None,
        };
        let shown = |partial| {
            Some(AllowShown {
                scope: ALLOW_ONCE.into(),
                partial,
                rule: None,
                files: false,
                diffs: false,
            })
        };
        // "Always allow", with the rule the card showed it saves: the
        // client checks that rule against the Host's (`answer_local_approval`).
        let always = |partial| {
            Some(AllowShown {
                scope: "always".into(),
                partial,
                rule: Some("Bash(npm test *)".into()),
                files: false,
                diffs: false,
            })
        };
        let command = waits("Bash", "npm test", true);
        let write = waits("Write", "/tmp/a", false);
        // The computer takes a character out before it shows the command.
        let altered = waits("Bash", "ls\u{200b}", true);
        for (pending, choice, shown, taken) in [
            // An older phone's card, or an alert.
            (&command, "approve", None, true),
            (&write, "approve", None, false),
            (&altered, "approve", None, false),
            // A card, without and with its line that something is not shown.
            (&command, "approve", shown(false), true),
            (&write, "approve", shown(false), false),
            (&write, "approve", shown(true), true),
            // An Allow that holds longer than the card said.
            (&command, "approve_always", None, false),
            (&command, "approve", always(false), false),
            (&command, "approve_always", always(false), true),
            (&write, "approve_always", always(false), false),
            (&write, "approve_always", always(true), true),
            (&write, "deny", None, true),
        ] {
            let request = ApprovalAnswerRequest {
                shown: shown.clone(),
                ..answer_request(choice)
            };
            let choice = AgentApprovalChoice::parse(choice).unwrap();
            assert_eq!(
                may_answer(&request, choice, pending, &PhonePermission::always()),
                taken,
                "{pending:?} {choice:?} {shown:?}"
            );
            let removed = PhonePermission::given_while(|| false);
            assert!(!may_answer(&request, choice, pending, &removed));
        }
    }

    /// Nothing is typed for a phone that was removed, also where that happened while its
    /// prompt was made ready.
    #[test]
    fn a_removed_phones_prompt_is_not_typed() {
        let root = tempfile::tempdir().unwrap();
        let catalog = LocalSessionCatalog::new(root.path());
        let request = prompt_request();
        let ready = |permission: &PhonePermission| delivered_text(&catalog, &request, permission);
        assert_eq!(ready(&PhonePermission::always()).unwrap(), request.text);
        let removed = ready(&PhonePermission::given_while(|| false)).unwrap_err();
        assert_eq!(removed.detail.as_deref(), Some(permission::ENDED));
    }

    #[test]
    fn an_approval_answer_is_routed_and_checked_like_a_prompt() {
        let sink = Recorder::default();
        assert_eq!(
            answer_approval(
                Some(&sink),
                BoxRoute::Remote,
                answer_request("approve"),
                &PhonePermission::always()
            )
            .code,
            Some(ConversationRefusal::RemoteUnsupported)
        );
        assert_eq!(
            answer_approval(
                Some(&sink),
                BoxRoute::Local,
                answer_request("maybe"),
                &PhonePermission::always()
            )
            .code,
            Some(ConversationRefusal::InvalidRequest)
        );
        let written = answer_approval(
            Some(&sink),
            BoxRoute::Local,
            answer_request("deny"),
            &PhonePermission::always(),
        );
        assert_eq!(written.state, AgentPromptState::WrittenToPty);
        assert_eq!(*sink.answers.lock().unwrap(), vec![answer_request("deny")]);
    }

    #[test]
    fn a_question_s_answer_is_routed_and_checked_like_an_approval_s() {
        let sink = Recorder::default();
        let pick = |question: &str, option: &str| QuestionAnswerRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            expected_terminal_epoch: "terminal-1".into(),
            attention_id: "attention-4".into(),
            question: question.into(),
            option: option.into(),
        };
        let answer = |route, request| {
            answer_question(Some(&sink), route, request, &PhonePermission::always())
        };
        let picked = pick("Which database?", "SQLite");
        assert_eq!(
            answer(BoxRoute::Remote, picked.clone()).code,
            Some(ConversationRefusal::RemoteUnsupported)
        );
        let long = "x".repeat(AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES + 1);
        for unusable in [
            pick("", "SQLite"),
            pick("Which database?", " "),
            pick(&long, "SQLite"),
            pick("Which database?", &long),
        ] {
            assert_eq!(
                answer(BoxRoute::Local, unusable).code,
                Some(ConversationRefusal::InvalidRequest)
            );
        }
        assert!(sink.picks.lock().unwrap().is_empty());
        let written = answer(BoxRoute::Local, picked.clone());
        assert_eq!(written.state, AgentPromptState::WrittenToPty);
        assert_eq!(*sink.picks.lock().unwrap(), vec![picked]);
    }

    #[test]
    fn an_answer_the_terminal_already_gave_is_named_as_such() {
        let settled = question_answer_refusal("hmux_attention_response_changed").unwrap();
        assert_eq!(settled.code, Some(ConversationRefusal::AttentionChanged));

        let changed = approval_answer_refusal("hmux_attention_response_changed").unwrap();
        assert_eq!(changed.code, Some(ConversationRefusal::AttentionChanged));
        let unshown = approval_answer_refusal("hmux_attention_response_not_admitted").unwrap();
        assert_eq!(unshown.code, Some(ConversationRefusal::UnsupportedRuntime));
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
        assert_eq!(
            sink.background.lock().unwrap().as_slice(),
            [background_request()]
        );
    }

    #[test]
    fn the_list_crosses_as_its_wire_shape() {
        let result = hub_background_work(shell_list(), NOW);
        assert_eq!(result.outcome, BackgroundWorkOutcome::Listed);
        assert_eq!(result.counts.shells, 1);
        assert_eq!(result.now_unix_ms, Some(NOW));
        assert_eq!(
            result.items,
            vec![HubBackgroundWorkItem {
                id: "b1".into(),
                kind: HubBackgroundWorkKind::Shell,
                label: Some("Watch the release chain".into()),
                started_unix_ms: 1_793_600_000_000,
                steps: None,
                tokens: None,
                last_activity_unix_ms: None,
                end: None,
            }]
        );
        assert!(result.ended.is_empty());
    }

    #[test]
    fn ended_work_and_last_activity_cross_to_the_phone() {
        let mut list = shell_list();
        list.items[0].last_activity_unix_ms = Some(1_793_600_060_000);
        list.ended = vec![BackgroundWorkItem {
            id: "a1".into(),
            kind: BackgroundWorkKind::Subagent,
            label: Some("Port the parser".into()),
            started_unix_ms: 1_793_600_010_000,
            steps: None,
            tokens: None,
            last_activity_unix_ms: None,
            end: Some(BackgroundWorkEnd {
                outcome: WorkEndOutcome::Failed,
                ended_unix_ms: 1_793_600_090_000,
            }),
        }];
        let result = hub_background_work(list, NOW);
        assert_eq!(
            result.items[0].last_activity_unix_ms,
            Some(1_793_600_060_000)
        );
        assert_eq!(result.items[0].end, None);
        assert_eq!(result.ended.len(), 1);
        assert_eq!(result.ended[0].kind, HubBackgroundWorkKind::Subagent);
        assert_eq!(
            result.ended[0].end,
            Some(HubBackgroundWorkEnd {
                outcome: HubBackgroundWorkEndOutcome::Failed,
                ended_unix_ms: 1_793_600_090_000,
            })
        );
    }

    #[test]
    fn only_work_that_ended_beside_the_running_work_is_kept() {
        let ended = |id: &str, at: u64| BackgroundWorkItem {
            id: id.into(),
            kind: BackgroundWorkKind::Shell,
            label: None,
            started_unix_ms: at - 1_000,
            steps: None,
            tokens: None,
            last_activity_unix_ms: None,
            end: Some(BackgroundWorkEnd {
                outcome: WorkEndOutcome::Completed,
                ended_unix_ms: at,
            }),
        };
        let mut list = shell_list();
        list.ended = vec![
            ended("beside", 1_793_600_005_000),
            ended("before", 1_793_599_000_000),
        ];
        let kept = background_work_answer(&after_turn(), None, |_, _, _| list.clone());
        let ids: Vec<_> = kept.ended.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["beside"]);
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
            keep_during_handover: false,
            attachments: Vec::new(),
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
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: None,
            source: hmux_client::AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: "3".into(),
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            approval_request: None,
            question_request: None,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        }
    }

    fn agent(activity: AgentRuntimeActivity, attention: AgentRuntimeAttention) -> ObservedAgent {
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

    #[test]
    fn a_remote_session_is_refused_before_the_desktop_hears_of_it() {
        let sink = Recorder::default();
        let read = answer_transcript(Some(&sink), BoxRoute::Remote, read_request());
        let prompt = answer_prompt(
            Some(&sink),
            BoxRoute::Remote,
            prompt_request(),
            &PhonePermission::always(),
            PromptSource::Composer,
        );
        assert_eq!(read.code, Some(ConversationRefusal::RemoteUnsupported));
        assert_eq!(prompt.state, AgentPromptState::Refused);
        assert_eq!(prompt.code, Some(ConversationRefusal::RemoteUnsupported));
        assert!(sink.transcripts.lock().unwrap().is_empty());
        assert!(sink.prompts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_box_this_hub_does_not_know_has_no_such_session() {
        let read = answer_transcript(
            Some(&Recorder::default()),
            BoxRoute::Unknown,
            read_request(),
        );
        assert_eq!(read.code, Some(ConversationRefusal::SessionNotFound));
    }

    #[test]
    fn a_hub_without_the_service_says_so() {
        let read = answer_transcript(None, BoxRoute::Local, read_request());
        let prompt = answer_prompt(
            None,
            BoxRoute::Local,
            prompt_request(),
            &PhonePermission::always(),
            PromptSource::Composer,
        );
        assert_eq!(read.code, Some(ConversationRefusal::Unavailable));
        assert_eq!(prompt.code, Some(ConversationRefusal::Unavailable));
    }

    /// The workspace travels with the session id, so the desktop resolves
    /// the one session the catalog entry named.
    #[test]
    fn a_local_request_reaches_the_desktop_with_its_workspace() {
        let sink = Recorder::default();
        let prompt = answer_prompt(
            Some(&sink),
            BoxRoute::Local,
            prompt_request(),
            &PhonePermission::always(),
            PromptSource::Composer,
        );
        assert_eq!(prompt.state, AgentPromptState::WrittenToPty);
        assert_eq!(sink.prompts.lock().unwrap().as_slice(), [prompt_request()]);
        let _ = answer_transcript(Some(&sink), BoxRoute::Local, read_request());
        assert_eq!(
            sink.transcripts.lock().unwrap().as_slice(),
            [read_request()]
        );
        assert_eq!(
            sink.transcripts.lock().unwrap()[0].workspace_id,
            "workspace-1"
        );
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
            let result = answer_prompt(
                Some(&sink),
                BoxRoute::Local,
                request,
                &PhonePermission::always(),
                PromptSource::Composer,
            );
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
            &crate::permission::PhonePermission::always(),
            PromptSource::Composer,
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

    /// An exited session would only be refused, so the catalog never offers
    /// it a chat.
    #[test]
    fn only_a_running_session_offers_a_conversation() {
        assert!(offers_conversation(
            &SessionClass::Managed,
            "claude",
            &SessionLifecycle::Ready
        ));
        assert!(!offers_conversation(
            &SessionClass::Managed,
            "claude",
            &SessionLifecycle::Exited
        ));
        assert!(!offers_conversation(
            &SessionClass::Standalone,
            "claude",
            &SessionLifecycle::Ready
        ));
    }

    /// The desktop's clock as it answers.
    const NOW: u64 = 1_793_600_120_000;

    fn shell_list() -> BackgroundWorkList {
        BackgroundWorkList {
            items: vec![BackgroundWorkItem {
                id: "b1".into(),
                kind: BackgroundWorkKind::Shell,
                label: Some("Watch the release chain".into()),
                started_unix_ms: 1_793_600_000_000,
                steps: None,
                tokens: None,
                last_activity_unix_ms: None,
                end: None,
            }],
            counts: BackgroundWorkCounts {
                shells: 1,
                ..BackgroundWorkCounts::default()
            },
            truncated: false,
            ended: Vec::new(),
        }
    }

    fn after_turn() -> ObservedAgent {
        let mut background = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        background.background_work = true;
        ObservedAgent::from_host(
            "terminal-1",
            Some(&reported("terminal-1")),
            Some(&background),
        )
    }

    #[test]
    fn a_host_without_open_turn_or_background_work_shows_nothing() {
        let unread = |_: &str, _: &str, _: Option<u64>| -> BackgroundWorkList {
            panic!("records must not be read while the Host reports no work")
        };
        assert_eq!(
            background_work_answer(&idle_agent(), None, unread),
            BackgroundWorkList::default()
        );
        let unobserved =
            ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), None);
        assert_eq!(
            background_work_answer(&unobserved, None, unread),
            BackgroundWorkList::default()
        );
        let mut exited = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        exited.lifecycle = AgentRuntimeLifecycle::Exited;
        let exited =
            ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), Some(&exited));
        assert_eq!(
            background_work_answer(&exited, None, unread),
            BackgroundWorkList::default()
        );
    }

    #[test]
    fn background_work_after_the_turn_reads_the_list() {
        let list = background_work_answer(&after_turn(), None, |provider, conversation, since| {
            assert_eq!(
                (provider, conversation, since),
                ("claude", "conversation-1", None)
            );
            shell_list()
        });
        assert_eq!(list, shell_list());
        let working = agent(AgentRuntimeActivity::Working, AgentRuntimeAttention::None);
        assert_eq!(
            background_work_answer(&working, None, |_, _, _| shell_list()),
            shell_list()
        );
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
        assert_eq!(
            windows_start_marker_unix_ms("windows-proc-start-v1:soon"),
            None
        );
        assert_eq!(
            windows_start_marker_unix_ms("windows-proc-start-v1:5"),
            None
        );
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
        let list = background_work_answer(&observed, None, |_, _, _| {
            panic!("codex records are not read")
        });
        assert_eq!(list, BackgroundWorkList::default());
    }

    #[test]
    fn a_prompt_targets_the_conversation_the_provider_reported() {
        let expected =
            prompt_target(&idle_agent(), "terminal-1", Some("conversation-1")).expect("admissible");
        assert_eq!(expected.provider_id(), "claude");
        assert_eq!(expected.conversation_id(), "conversation-1");
        assert!(prompt_target(&idle_agent(), "terminal-1", None).is_ok());
    }

    #[test]
    fn a_prompt_for_another_process_or_conversation_is_refused_unwritten() {
        for (epoch, conversation) in [("terminal-0", None), ("terminal-1", Some("conversation-0"))]
        {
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
    fn answer_reply_requires_the_same_resting_process_and_defers_to_the_host_at_write() {
        use AgentRuntimeActivity::{Waiting, Working};
        use AgentRuntimeAttention::{ApprovalRequired, InputRequired};
        assert!(alert_prompt_target(&idle_agent(), "terminal-1").is_ok());
        assert!(alert_prompt_target(&idle_agent(), "replaced").is_err());
        for now in [
            agent(Working, AgentRuntimeAttention::None),
            agent(Waiting, InputRequired),
            agent(Waiting, ApprovalRequired),
        ] {
            assert!(alert_prompt_target(&now, "terminal-1").is_err());
            let late = prompt_failure(
                "hmux_agent_prompt_runtime_changed",
                "not_written",
                "terminal-1",
                &expected(),
                &now,
            );
            assert_eq!(late.state, AgentPromptState::Refused);
        }
        let draft = prompt_failure(
            "hmux_input_draft_pending",
            "not_written",
            "terminal-1",
            &expected(),
            &idle_agent(),
        );
        assert_eq!(draft.code, Some(ConversationRefusal::InputDraftPending));
    }

    #[test]
    fn a_host_refusal_on_the_same_conversation_is_named_from_the_state_now() {
        let working = agent(AgentRuntimeActivity::Working, AgentRuntimeAttention::None);
        let approving = agent(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
        );
        let cases = [
            (
                "hmux_agent_prompt_runtime_changed",
                &working,
                ConversationRefusal::NotIdle,
            ),
            (
                "hmux_agent_prompt_runtime_changed",
                &approving,
                ConversationRefusal::AttentionPending,
            ),
            (
                "hmux_input_draft_pending",
                &working,
                ConversationRefusal::InputDraftPending,
            ),
            (
                "hmux_capability_missing",
                &working,
                ConversationRefusal::UnsupportedRuntime,
            ),
            (
                "hmux_agent_prompt_refused",
                &working,
                ConversationRefusal::Unavailable,
            ),
            (
                "hmux_endpoint_unavailable",
                &working,
                ConversationRefusal::Unavailable,
            ),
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
        for code in [
            "hmux_agent_prompt_runtime_changed",
            "hmux_agent_prompt_refused",
        ] {
            let result = prompt_failure(code, "not_written", "terminal-1", &expected(), &elsewhere);
            assert_eq!(
                result.code,
                Some(ConversationRefusal::IdentityChanged),
                "{code}"
            );
        }
        // A replaced process is moved too, whatever its new conversation.
        let respawned = ObservedAgent::from_host("terminal-2", Some(&reported("terminal-2")), None);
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
            assert_eq!(
                attach_refusal(&error).code,
                Some(refusal),
                "{}",
                error.code()
            );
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
            assert_eq!(
                result.code,
                Some(ConversationRefusal::Unavailable),
                "{}",
                error.code()
            );
            assert!(
                result
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains(error.code())),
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
            (
                SessionHealth::StaleTransport,
                ConversationRefusal::ProbeTimeout,
            ),
            (SessionHealth::Exited, ConversationRefusal::Unavailable),
            (
                SessionHealth::GenerationChanged,
                ConversationRefusal::IdentityChanged,
            ),
            (
                SessionHealth::IncompatibleProtocol,
                ConversationRefusal::UnsupportedRuntime,
            ),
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
            &crate::permission::PhonePermission::always(),
            PromptSource::Composer,
        );
        assert_eq!(sink.prompts.lock().unwrap()[0].text, "first\nsecond\nthird");
    }
}
