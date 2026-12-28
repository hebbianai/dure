//! The observer chat for an agent on a server this phone reaches over SSH (#384).
//!
//! The same two questions [`crate::hub_conversation`] asks a paired computer,
//! asked of the server itself, so Chat keeps working with the laptop closed:
//!
//! - **The transcript** is one `conversation_transcript` request to
//!   `hmux mobile-gateway` (gateway request 12). The server resolves the
//!   session by the exact fence this phone listed, reads the provider
//!   transcript there and answers in the hub's conversation shape, so the
//!   screen draws a server's answer exactly as a computer's.
//! - **A message's images** that transcript names are one
//!   `conversation_images` request (gateway request 13): the server reads the
//!   message's record once and answers each image as a computer answers
//!   `ConversationImageV1`, one document each, in order. The answer's first
//!   bytes come within [`IMAGES_LIMITS`]' budget; after them it may take as
//!   long as it keeps moving, so a large picture on a slow link arrives
//!   instead of starting over. Only a server that serves it names images, so
//!   a phone never asks one that predates it.
//! - **The prompt** goes through the Host's own admission, over
//!   [`hmux_ssh_transport::attach_agent_prompt_over_ssh`]: the Host writes it
//!   while it observes the agent idle, with no attention, on the conversation
//!   the provider reported, and writes text and submit as one record. With
//!   the provider adapter's declaration that its prompt takes typed input
//!   during a turn (`accepts_input_while_working`, which the chat reads from
//!   the adapter table's projection, #2007), the Host also admits it while
//!   the program itself reports working, as it does for the computer's hub.
//!   Nothing here re-decides that.
//!
//! The refusal names below are the desktop hub's
//! (`crates/dure-app/phone-hub/src/conversation.rs`), applied to what this
//! attach observed, so a prompt reads the same refused by either.
//!
//! - **Following the transcript** while the chat is shown and the agent
//!   works is one `conversation_follow` stream (gateway request 16,
//!   [`follow`]): one exec channel for the turn, each document the answer a
//!   transcript request would get, read on from the one before. The screen
//!   asks for it only after an answer named where its read ended, which only
//!   a server that serves the stream does (#2006).
//!
//! # A server whose Hmux predates the request
//!
//! It refuses request 12 as an unsupported version. That is answered as
//! [`SERVER_UPDATE_REQUIRED`], which the screen shows as "update the server's
//! Dure CLI" and gives way to the terminal, which still works. A server that
//! serves request 12 but not 13 names no images, so its `[Image #N]` tokens
//! stay text and nothing asks it for one.
//!
//! A server whose gateway predates relaying `agent_prompt_while_working_v1`
//! never negotiates it, so the declaration does not reach its Host
//! (`hmux_client`'s prompt target drops it) and that Host refuses a prompt
//! during a turn as `not_idle`. [`ServerAgentPromptResult`] reports from the
//! attach's `selected_capabilities` that the capability was not negotiated
//! (`prompt_while_working_negotiated: Some(false)`), so the chat withdraws its
//! mid-turn offer, keeps the message queued with no repeated dials, and
//! delivers it once the agent is idle (#2336).
//!
//! # A prompt whose answer is lost
//!
//! An error from [`prompt`] means nothing was written: the dial, the key or
//! the attach failed before the prompt left. Once it has, every failure is
//! the protocol's `unknown`.

use crate::catalog::RemoteSession;
use crate::CommandError;
use dure_hub_protocol::conversation::{
    normalize_agent_prompt, AttachedPictureAnswer, ConversationCursor, ConversationFollowEvent,
    ConversationRefusal, HubAgentPromptResult, HubConversationImageResult,
    HubConversationTranscriptResult, ImageOutcome, HUB_CONVERSATION_VERSION, MAX_ENTRY_IMAGES,
    MAX_IMAGE_RESULT_BYTES,
};
use dure_hub_protocol::watch::WatchSignal;
use hmux_client::{
    AgentRuntimeAttention, AgentRuntimeStateDescriptor, ClientError,
    ProviderConversationIdentityDescriptor, ProviderConversationIdentitySeed,
    ProviderConversationIdentitySource, SessionFence, AGENT_PROMPT_WHILE_WORKING_CAPABILITY,
};
use hmux_ssh_transport::conversation::{
    self, ConversationImagesRequest, ConversationTranscriptRequest, FollowLimits,
    ImagesAnswerLimits,
};
use hmux_ssh_transport::{AttachError, CatalogError, SshExecConfig, SshInterrupt};
use std::sync::Arc;
use std::time::Duration;

/// The server's Hmux predates the conversation request: its Dure CLI needs an
/// update before Chat can read it.
pub const SERVER_UPDATE_REQUIRED: &str = "conversation_server_update_required";

/// The phone could not reach the server, before anything was written.
pub const SERVER_UNREACHABLE: &str = "server_unreachable";

/// One transcript, dial to answer. The server spends at most one bounded Host
/// inspection and one bounded file read of it.
pub const TRANSCRIPT_BUDGET: Duration = Duration::from_secs(15);

/// A message's images: up to one image answer per image the message names.
/// The first bytes come within a transcript's work and then some; after
/// them, the answer may take as long as it keeps moving, each read within
/// the hub's idle limit (`CONNECTION_TIMEOUT`), so its size never decides
/// whether it arrives.
pub const IMAGES_LIMITS: ImagesAnswerLimits = ImagesAnswerLimits {
    document_bytes: MAX_IMAGE_RESULT_BYTES,
    documents: MAX_ENTRY_IMAGES,
    first_bytes_within: Duration::from_secs(30),
    idle: Duration::from_secs(20),
};

/// A followed transcript: its first document within a transcript's budget;
/// after it, the server writes at least once per quiet interval
/// (`WatchPace::QUIET`), so a stream silent for the hub's own read timeout
/// was lost, and the chat goes back to asking on its interval.
pub const FOLLOW_LIMITS: FollowLimits = FollowLimits {
    first_bytes_within: TRANSCRIPT_BUDGET,
    idle: dure_hub_protocol::hello::CLIENT_READ_TIMEOUT,
};

/// How long the Host has to admit and confirm one prompt, as on the hub.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(10);

/// The Host-owned facts a prompt is decided on, from the prompt attach itself.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ObservedAgent {
    terminal_epoch: String,
    conversation: Option<ObservedConversation>,
    attention: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ObservedConversation {
    provider_id: String,
    conversation_id: String,
    /// The provider itself reported it, rather than the launch request
    /// naming it. Only such an identity admits an existing-conversation
    /// prompt.
    reported_by_provider: bool,
}

impl ObservedAgent {
    /// Keep only what the Host reported for this process.
    fn from_host(
        terminal_epoch: &str,
        identity: Option<&ProviderConversationIdentityDescriptor>,
        runtime: Option<&AgentRuntimeStateDescriptor>,
    ) -> Self {
        Self {
            terminal_epoch: terminal_epoch.to_string(),
            conversation: identity
                .filter(|identity| identity.terminal_epoch == terminal_epoch)
                .map(|identity| ObservedConversation {
                    provider_id: identity.provider_id.clone(),
                    conversation_id: identity.conversation_id.clone(),
                    reported_by_provider: identity.source
                        == ProviderConversationIdentitySource::ProviderEvent,
                }),
            attention: runtime
                .filter(|runtime| runtime.terminal_epoch == terminal_epoch)
                .is_some_and(|runtime| {
                    runtime.attention != AgentRuntimeAttention::None
                        || runtime.attention_id.is_some()
                }),
        }
    }
}

fn command_error(code: &str, message: impl Into<String>) -> CommandError {
    CommandError {
        code: code.to_string(),
        message: message.into(),
    }
}

/// The exact session this phone listed.
fn listed_fence(session: &RemoteSession) -> Result<SessionFence, CommandError> {
    session
        .fence()
        .map_err(|error| command_error(error.code(), error.to_string()))
}

/// The question for one listed session.
fn transcript_request(
    session: &RemoteSession,
    limit: Option<u32>,
    after: Option<ConversationCursor>,
) -> Result<ConversationTranscriptRequest<ConversationCursor>, CommandError> {
    Ok(ConversationTranscriptRequest {
        expected_fence: listed_fence(session)?,
        limit,
        after,
    })
}

/// A conversation answer in the hub's shape: the transcript, or one image.
trait ConversationAnswer {
    fn version(&self) -> u16;
}

impl ConversationAnswer for HubConversationTranscriptResult {
    fn version(&self) -> u16 {
        self.hub_conversation_version
    }
}

/// A message's images answer is read only if every document is in this
/// phone's version: the version of the first that isn't, if any.
impl ConversationAnswer for Vec<HubConversationImageResult> {
    fn version(&self) -> u16 {
        self.iter()
            .map(|image| image.hub_conversation_version)
            .find(|version| *version != HUB_CONVERSATION_VERSION)
            .unwrap_or(HUB_CONVERSATION_VERSION)
    }
}

/// The same, for a message's pictures attached as files.
impl ConversationAnswer for Vec<AttachedPictureAnswer> {
    fn version(&self) -> u16 {
        self.iter()
            .map(|picture| picture.answer.hub_conversation_version)
            .find(|version| *version != HUB_CONVERSATION_VERSION)
            .unwrap_or(HUB_CONVERSATION_VERSION)
    }
}

/// A followed transcript's document is read only in this phone's version.
impl ConversationAnswer for ConversationFollowEvent {
    fn version(&self) -> u16 {
        self.hub_conversation_version
    }
}

/// Name what came back. A refusal about the session is an answer; only a
/// server that could not answer, or answered in another shape, is an error.
fn answer<T: ConversationAnswer>(answer: Result<T, CatalogError>) -> Result<T, CommandError> {
    match answer {
        Ok(answer) if answer.version() == HUB_CONVERSATION_VERSION => Ok(answer),
        Ok(answer) => Err(version_unsupported(answer.version())),
        Err(error) => Err(catalog_failure(error)),
    }
}

fn version_unsupported(version: u16) -> CommandError {
    command_error(
        crate::hub_conversation::VERSION_UNSUPPORTED,
        format!(
            "The server answered conversation version {version}; this phone reads {HUB_CONVERSATION_VERSION}"
        ),
    )
}

/// A server that did not answer: one whose Dure CLI predates the request, or
/// one that could not be asked.
fn catalog_failure(error: CatalogError) -> CommandError {
    if error.is_unsupported_protocol_version() {
        command_error(
            SERVER_UPDATE_REQUIRED,
            format!("The server's Dure CLI cannot serve Chat yet: {error}"),
        )
    } else {
        CommandError::from(error)
    }
}

/// Read one server session's conversation.
pub fn transcript(
    config: SshExecConfig,
    session: &RemoteSession,
    limit: Option<u32>,
    after: Option<ConversationCursor>,
) -> Result<HubConversationTranscriptResult, CommandError> {
    let request = transcript_request(session, limit, after)?;
    answer(conversation::transcript_over_ssh(
        config,
        &request,
        TRANSCRIPT_BUDGET,
    ))
}

/// Follow one server session's transcript from `after` while its chat is
/// shown and the agent works: once the server took the question, `opened` is
/// handed what stops the stream; then `each` gets each answer as it arrives,
/// until the stream ends or `each` returns false. An error before `opened`
/// means the stream never opened (a server whose Dure CLI predates it is
/// [`SERVER_UPDATE_REQUIRED`]); after it, the stream ended.
pub fn follow(
    config: SshExecConfig,
    session: &RemoteSession,
    limit: Option<u32>,
    after: Option<ConversationCursor>,
    opened: impl FnOnce(Arc<SshInterrupt>),
    mut each: impl FnMut(HubConversationTranscriptResult) -> bool,
) -> Result<(), CommandError> {
    let request = transcript_request(session, limit, after)?;
    let mut other_version = None;
    conversation::follow_over_ssh(
        config,
        &request,
        FOLLOW_LIMITS,
        opened,
        |event: ConversationFollowEvent| match followed(event) {
            Followed::Answer(answer) => each(*answer),
            Followed::Quiet => true,
            Followed::Ended => false,
            Followed::OtherVersion(version) => {
                other_version = Some(version);
                false
            }
        },
    )
    .map_err(catalog_failure)?;
    other_version.map_or(Ok(()), |version| Err(version_unsupported(version)))
}

/// What one document of a followed transcript gives the chat.
#[derive(Debug, PartialEq)]
enum Followed {
    /// An answer to show, read on from the one before.
    Answer(Box<HubConversationTranscriptResult>),
    /// Nothing changed; the stream is alive.
    Quiet,
    /// The server stopped serving the stream (`refused`). Its answer never
    /// reaches the chat: the watch just ends, as a computer's refused watch
    /// does, so it is not taken for one that answers and its reopening waits
    /// longer each time, while the chat's own reads say why.
    Ended,
    /// A document in another conversation version than this phone reads.
    OtherVersion(u16),
}

fn followed(event: ConversationFollowEvent) -> Followed {
    if event.version() != HUB_CONVERSATION_VERSION {
        return Followed::OtherVersion(event.version());
    }
    match (event.signal, event.answer) {
        (WatchSignal::Refused, _) => Followed::Ended,
        (_, Some(answer)) => Followed::Answer(Box::new(answer)),
        (_, None) => Followed::Quiet,
    }
}

/// Read the images of one message a transcript answer named: the record at
/// byte `record` of `conversation_id`, the conversation that answer was
/// from. Each answer carries its place, or the one refusal none.
pub fn images(
    config: SshExecConfig,
    session: &RemoteSession,
    conversation_id: String,
    record: u64,
) -> Result<Vec<AttachedPictureAnswer>, CommandError> {
    let request = record_request(session, conversation_id, record)?;
    let images = answer(conversation::images_over_ssh(
        config,
        &request,
        &IMAGES_LIMITS,
    ))?;
    Ok(by_place(images))
}

/// Read the pictures one message attached as files, which a transcript
/// answer named (#1749): each answer carries its reference line, or the one
/// refusal none.
pub fn attachments(
    config: SshExecConfig,
    session: &RemoteSession,
    conversation_id: String,
    record: u64,
) -> Result<Vec<AttachedPictureAnswer>, CommandError> {
    let request = record_request(session, conversation_id, record)?;
    answer(conversation::attachments_over_ssh(
        config,
        &request,
        &IMAGES_LIMITS,
    ))
}

fn record_request(
    session: &RemoteSession,
    conversation_id: String,
    record: u64,
) -> Result<ConversationImagesRequest, CommandError> {
    Ok(ConversationImagesRequest {
        expected_fence: listed_fence(session)?,
        expected_conversation_id: conversation_id,
        record,
    })
}

/// A message's images by their places, as its attached pictures come: a
/// refusal of the whole record names none.
fn by_place(images: Vec<HubConversationImageResult>) -> Vec<AttachedPictureAnswer> {
    let refused = images
        .first()
        .is_some_and(|image| image.outcome == ImageOutcome::Refused);
    images
        .into_iter()
        .enumerate()
        .map(|(place, answer)| AttachedPictureAnswer {
            index: (!refused).then(|| u32::try_from(place).unwrap_or(u32::MAX)),
            answer,
        })
        .collect()
}

/// The prompt as it is sent and the exact generation it is fenced on.
/// Refused here, before dialing, when its shape would be refused anyway.
fn prompt_fence(
    session: &RemoteSession,
    text: &str,
    expected_terminal_epoch: &str,
) -> Result<(SessionFence, String), HubAgentPromptResult> {
    let text = normalize_agent_prompt(text).map_err(|error| {
        HubAgentPromptResult::refused(ConversationRefusal::InvalidRequest, error.to_string())
    })?;
    let mut fence = session.fence().map_err(|_| {
        HubAgentPromptResult::refused(
            ConversationRefusal::InvalidRequest,
            "The session reported an unreadable generation",
        )
    })?;
    // The chat's view of the provider process is the fence: a Host that moved
    // since refuses the attach.
    fence.terminal_epoch = expected_terminal_epoch.to_string();
    Ok((fence, text))
}

fn identity_changed() -> HubAgentPromptResult {
    HubAgentPromptResult::refused(
        ConversationRefusal::IdentityChanged,
        "The agent's process or conversation changed. Read the conversation again",
    )
}

/// The conversation to prompt, once everything provable before the Host
/// admits is ruled out. Nothing has been written when this refuses.
fn prompt_target(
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

/// Name the Host's answer to a prompt it did not confirm, from what the
/// prompt attach observed. The hub takes a second look after an idle refusal;
/// over SSH that would be another connection, and the queue keeps a `not_idle`
/// prompt and asks again at the next idle, where a changed conversation is
/// refused before anything is written.
fn prompt_failure(
    code: &str,
    delivery_state: &str,
    observed: &ObservedAgent,
) -> HubAgentPromptResult {
    if delivery_state != "not_written" {
        return HubAgentPromptResult::unknown(format!(
            "The prompt may have reached the agent ({code}). Read the conversation before sending it again"
        ));
    }
    match code {
        "hmux_agent_prompt_runtime_changed" if observed.attention => HubAgentPromptResult::refused(
            ConversationRefusal::AttentionPending,
            "The agent is waiting for an answer in the terminal",
        ),
        "hmux_agent_prompt_runtime_changed" => HubAgentPromptResult::refused(
            ConversationRefusal::NotIdle,
            "The agent is not waiting for input",
        ),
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

/// A deadline ran out, as opposed to the Host or the transport refusing.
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
        ),
    }
}

/// Name a failure to attach for a prompt. Nothing was written.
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
            "This server serves no such session",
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

/// The phone-local answer of `ssh_agent_prompt` (#2336): the hub protocol's
/// [`HubAgentPromptResult`] flattened, plus whether the prompt attach's
/// acknowledgement negotiated `agent_prompt_while_working_v1` when the caller
/// asked to send during a turn.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct ServerAgentPromptResult {
    #[serde(flatten)]
    pub result: HubAgentPromptResult,
    /// `Some(false)` when `accepts_input_while_working` was requested and the
    /// server's attach acknowledgement omitted `agent_prompt_while_working_v1`:
    /// the gateway predates relaying it, so the chat withdraws its mid-turn
    /// offer instead of retrying on its 15 s floor while the turn runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_while_working_negotiated: Option<bool>,
}

impl ServerAgentPromptResult {
    fn from_hub(result: HubAgentPromptResult) -> Self {
        Self {
            result,
            prompt_while_working_negotiated: None,
        }
    }
}

/// Whether `selected_capabilities` from the prompt attach's acknowledgement
/// negotiated mid-turn prompts, when the caller asked for them.
fn prompt_while_working_negotiated(
    accepts_input_while_working: bool,
    selected_capabilities: &[String],
) -> Option<bool> {
    accepts_input_while_working.then(|| {
        selected_capabilities
            .iter()
            .any(|capability| capability == AGENT_PROMPT_WHILE_WORKING_CAPABILITY)
    })
}

/// Type one prompt into a server session's agent. `accepts_input_while_working`
/// is the provider adapter's declaration for the session's provider; the
/// Host honours it only where the attach negotiated it.
pub fn prompt(
    config: SshExecConfig,
    session: &RemoteSession,
    text: &str,
    expected_terminal_epoch: &str,
    expected_conversation_id: Option<&str>,
    accepts_input_while_working: bool,
) -> Result<ServerAgentPromptResult, CommandError> {
    let (fence, text) = match prompt_fence(session, text, expected_terminal_epoch) {
        Ok(prepared) => prepared,
        Err(refused) => return Ok(ServerAgentPromptResult::from_hub(refused)),
    };
    let mut surface = match hmux_ssh_transport::attach_person_agent_prompt_over_ssh(config, fence) {
        Ok(surface) => surface,
        Err(AttachError::Ssh(error)) => {
            return Err(command_error(SERVER_UNREACHABLE, error.to_string()));
        }
        Err(AttachError::Session(error)) => {
            return Ok(ServerAgentPromptResult::from_hub(attach_refusal(&error)));
        }
    };
    let negotiated = prompt_while_working_negotiated(
        accepts_input_while_working,
        surface.selected_capabilities(),
    );
    let observed = ObservedAgent::from_host(
        expected_terminal_epoch,
        surface.initial_provider_conversation_identity(),
        surface.initial_agent_runtime_state(),
    );
    let expected = match prompt_target(&observed, expected_terminal_epoch, expected_conversation_id)
    {
        Ok(expected) => expected,
        Err(refused) => {
            let _ = surface.detach();
            return Ok(ServerAgentPromptResult {
                result: refused,
                prompt_while_working_negotiated: negotiated,
            });
        }
    };
    let sent = surface.send_existing_agent_prompt_confirmed(
        text,
        &expected,
        accepts_input_while_working,
        PROMPT_TIMEOUT,
    );
    let _ = surface.detach();
    let result = match sent {
        Ok(receipt) => HubAgentPromptResult::written(
            receipt.terminal_epoch(),
            receipt.input().in_reply_to_record_id.to_string(),
        ),
        Err(error) => prompt_failure(error.code(), error.delivery_state(), &observed),
    };
    Ok(ServerAgentPromptResult {
        result,
        prompt_while_working_negotiated: negotiated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogEnum;
    use dure_hub_protocol::conversation::{
        AgentPromptState, ConversationRefusal, TranscriptOutcome, HUB_CONVERSATION_VERSION,
        MAX_AGENT_PROMPT_BYTES,
    };
    use hmux_host::local_protocol::ErrorCode;

    fn session() -> RemoteSession {
        RemoteSession {
            session_id: "session-1".into(),
            session_name: None,
            workspace_id: "workspace-1".into(),
            session_class: CatalogEnum("managed".into()),
            lifecycle: CatalogEnum("ready".into()),
            provider_id: "claude".into(),
            launch_program: None,
            host_liveness: None,
            runner_principal: "server-user".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "7".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            capabilities: Vec::new(),
            failure: None,
        }
    }

    fn cursor() -> ConversationCursor {
        ConversationCursor {
            terminal_epoch: "terminal-1".into(),
            conversation_id: "conversation-1".into(),
            turn_completed_count: 2,
            turn_open: false,
            runtime_revision: 9,
            transcript: None,
        }
    }

    fn observed(reported_by_provider: bool, attention: bool) -> ObservedAgent {
        ObservedAgent {
            terminal_epoch: "terminal-1".into(),
            conversation: Some(ObservedConversation {
                provider_id: "claude".into(),
                conversation_id: "conversation-1".into(),
                reported_by_provider,
            }),
            attention,
        }
    }

    fn refusal(result: &HubAgentPromptResult) -> Option<ConversationRefusal> {
        assert_eq!(result.state, AgentPromptState::Refused, "{result:?}");
        result.code
    }

    fn transport(code: &'static str) -> ClientError {
        ClientError::Transport {
            code,
            message: "fixture".into(),
        }
    }

    #[test]
    fn the_transcript_is_asked_by_the_listed_fence_with_the_last_cursor() {
        let request = transcript_request(&session(), Some(100), Some(cursor())).unwrap();
        assert_eq!(request.expected_fence, session().fence().unwrap());
        assert_eq!(request.expected_fence.channel_epoch, 7);
        assert_eq!(request.limit, Some(100));
        assert_eq!(request.after, Some(cursor()));

        let mut unreadable = session();
        unreadable.channel_epoch = "not a number".into();
        assert!(transcript_request(&unreadable, None, None).is_err());
    }

    #[test]
    fn a_server_whose_hmux_predates_the_request_asks_for_an_update() {
        let error = answer::<HubConversationTranscriptResult>(Err(CatalogError::Refused {
            code: ErrorCode::UnsupportedProtocolVersion,
            message: "this gateway serves gateway_request_version 1..=11, not 12".into(),
        }))
        .unwrap_err();
        assert_eq!(error.code, SERVER_UPDATE_REQUIRED);
    }

    #[test]
    fn an_answer_in_another_conversation_version_is_not_read() {
        let mut answer = HubConversationTranscriptResult::unchanged(
            "claude".into(),
            "conversation-1".into(),
            cursor(),
        );
        assert_eq!(
            super::answer(Ok(answer.clone())).unwrap().outcome,
            TranscriptOutcome::Unchanged
        );
        answer.hub_conversation_version = HUB_CONVERSATION_VERSION + 1;
        assert_eq!(
            super::answer(Ok(answer)).unwrap_err().code,
            crate::hub_conversation::VERSION_UNSUPPORTED
        );
    }

    /// An image answer is read as a transcript answer is: its own refusals
    /// are answers, another version is not read.
    #[test]
    fn a_messages_images_are_read_like_the_transcript() {
        let images = vec![
            HubConversationImageResult::image("image/png", "iVBORw0KGgo="),
            HubConversationImageResult::unavailable(),
        ];
        assert_eq!(answer(Ok(images.clone())).unwrap(), images);
        let refused = vec![HubConversationImageResult::refused(
            ConversationRefusal::IdentityChanged,
            "The agent is on another conversation now",
        )];
        assert_eq!(answer(Ok(refused.clone())).unwrap(), refused);
        // One document in another version and the answer is not read.
        let mut newer = images;
        newer[1].hub_conversation_version = HUB_CONVERSATION_VERSION + 1;
        assert_eq!(
            answer(Ok(newer)).unwrap_err().code,
            crate::hub_conversation::VERSION_UNSUPPORTED
        );
    }

    /// A message's images carry their places, as its attached pictures carry
    /// their lines; a refusal of the whole record carries none.
    #[test]
    fn a_messages_images_carry_their_places() {
        let placed = by_place(vec![
            HubConversationImageResult::image("image/png", "iVBORw0KGgo="),
            HubConversationImageResult::unavailable(),
        ]);
        assert_eq!(
            placed.iter().map(|image| image.index).collect::<Vec<_>>(),
            [Some(0), Some(1)]
        );
        let refused = by_place(vec![HubConversationImageResult::refused(
            ConversationRefusal::IdentityChanged,
            "The agent is on another conversation now",
        )]);
        assert_eq!(refused[0].index, None);
        // An attached pictures answer is read only in this phone's version.
        let mut newer = placed;
        newer[0].answer.hub_conversation_version = HUB_CONVERSATION_VERSION + 1;
        assert_eq!(
            answer(Ok(newer)).unwrap_err().code,
            crate::hub_conversation::VERSION_UNSUPPORTED
        );
    }

    #[test]
    fn other_transcript_failures_keep_their_transport_code() {
        let error =
            answer::<HubConversationTranscriptResult>(Err(CatalogError::Response("broken".into())))
                .unwrap_err();
        assert_eq!(error.code, "hmux_gateway_catalog_response_invalid");
    }

    #[test]
    fn a_prompt_is_checked_before_dialing_and_fenced_on_the_process_it_names() {
        let (fence, text) = prompt_fence(&session(), "fix it\r\nplease", "terminal-1").unwrap();
        assert_eq!(text, "fix it\nplease");
        assert_eq!(fence, session().fence().unwrap());

        // The chat's epoch is the fence: a catalog row from before a provider
        // restart cannot redirect the prompt.
        let (fence, _) = prompt_fence(&session(), "fix it", "terminal-2").unwrap();
        assert_eq!(fence.terminal_epoch, "terminal-2");

        let long = "x".repeat(MAX_AGENT_PROMPT_BYTES + 1);
        for text in ["   ", "\u{1b}[A", long.as_str()] {
            let refused = prompt_fence(&session(), text, "terminal-1").unwrap_err();
            assert_eq!(refusal(&refused), Some(ConversationRefusal::InvalidRequest));
        }
    }

    #[test]
    fn only_the_conversation_the_provider_reported_takes_the_prompt() {
        let seed =
            prompt_target(&observed(true, false), "terminal-1", Some("conversation-1")).unwrap();
        assert_eq!(seed.provider_id(), "claude");
        assert_eq!(seed.conversation_id(), "conversation-1");

        let launch_only = prompt_target(&observed(false, false), "terminal-1", None).unwrap_err();
        assert_eq!(
            refusal(&launch_only),
            Some(ConversationRefusal::ConversationUnknown)
        );
        let other_process = prompt_target(&observed(true, false), "terminal-2", None).unwrap_err();
        assert_eq!(
            refusal(&other_process),
            Some(ConversationRefusal::IdentityChanged)
        );
        let other_conversation =
            prompt_target(&observed(true, false), "terminal-1", Some("conversation-2"))
                .unwrap_err();
        assert_eq!(
            refusal(&other_conversation),
            Some(ConversationRefusal::IdentityChanged)
        );
    }

    #[test]
    fn the_hosts_refusal_is_named_and_a_possible_write_is_unknown() {
        let idle = observed(true, false);
        assert_eq!(
            refusal(&prompt_failure(
                "hmux_agent_prompt_runtime_changed",
                "not_written",
                &idle
            )),
            Some(ConversationRefusal::NotIdle)
        );
        assert_eq!(
            refusal(&prompt_failure(
                "hmux_agent_prompt_runtime_changed",
                "not_written",
                &observed(true, true)
            )),
            Some(ConversationRefusal::AttentionPending)
        );
        assert_eq!(
            refusal(&prompt_failure(
                "hmux_input_draft_pending",
                "not_written",
                &idle
            )),
            Some(ConversationRefusal::InputDraftPending)
        );
        assert_eq!(
            refusal(&prompt_failure(
                "hmux_capability_missing",
                "not_written",
                &idle
            )),
            Some(ConversationRefusal::UnsupportedRuntime)
        );
        assert_eq!(
            refusal(&prompt_failure("hmux_something_else", "not_written", &idle)),
            Some(ConversationRefusal::Unavailable)
        );
        let maybe = prompt_failure("hmux_transport_closed", "unknown", &idle);
        assert_eq!(maybe.state, AgentPromptState::Unknown);
    }

    #[test]
    fn an_attach_that_did_not_happen_names_why_and_wrote_nothing() {
        for (code, expected) in [
            (
                "hmux_expected_generation_mismatch",
                ConversationRefusal::IdentityChanged,
            ),
            (
                "hmux_identity_mismatch",
                ConversationRefusal::IdentityChanged,
            ),
            (
                "hmux_agent_prompt_requires_managed",
                ConversationRefusal::UnsupportedRuntime,
            ),
            (
                "hmux_protocol_version_unsupported",
                ConversationRefusal::UnsupportedRuntime,
            ),
            (
                "hmux_attach_deadline_exceeded",
                ConversationRefusal::ProbeTimeout,
            ),
            (
                "hmux_authorization_denied",
                ConversationRefusal::Unavailable,
            ),
        ] {
            assert_eq!(
                refusal(&attach_refusal(&transport(code))),
                Some(expected),
                "{code}"
            );
        }
        let absent = ClientError::SessionNotFound {
            session_id: "session-1".into(),
            workspace_id: None,
        };
        assert_eq!(
            refusal(&attach_refusal(&absent)),
            Some(ConversationRefusal::SessionNotFound)
        );
    }

    /// A followed document hands the chat its answer, says nothing while
    /// quiet, and ends the stream on a refusal without the chat seeing it, or
    /// on a version this phone does not read.
    #[test]
    fn a_followed_document_shows_an_answer_and_a_refusal_only_ends_the_stream() {
        let unchanged = HubConversationTranscriptResult::unchanged(
            "claude".into(),
            "conversation-1".into(),
            dure_hub_protocol::conversation::ConversationCursor {
                terminal_epoch: "terminal-1".into(),
                conversation_id: "conversation-1".into(),
                turn_completed_count: 1,
                turn_open: true,
                runtime_revision: 1,
                transcript: None,
            },
        );
        assert_eq!(
            followed(ConversationFollowEvent::answered(
                WatchSignal::Changed,
                unchanged.clone()
            )),
            Followed::Answer(Box::new(unchanged))
        );
        assert_eq!(followed(ConversationFollowEvent::quiet()), Followed::Quiet);
        let refused = ConversationFollowEvent::answered(
            WatchSignal::Watching,
            HubConversationTranscriptResult::refused(ConversationRefusal::Unavailable, "no watch"),
        );
        assert_eq!(followed(refused), Followed::Ended);
        let mut newer = ConversationFollowEvent::quiet();
        newer.hub_conversation_version = HUB_CONVERSATION_VERSION + 1;
        assert_eq!(
            followed(newer),
            Followed::OtherVersion(HUB_CONVERSATION_VERSION + 1)
        );
    }

    #[test]
    fn mid_turn_prompt_negotiation_follows_selected_capabilities() {
        let relayed = vec![
            "agent_prompt_v1".to_string(),
            AGENT_PROMPT_WHILE_WORKING_CAPABILITY.to_string(),
        ];
        let un_relayed = vec!["agent_prompt_v1".to_string()];
        assert_eq!(prompt_while_working_negotiated(true, &relayed), Some(true));
        assert_eq!(
            prompt_while_working_negotiated(true, &un_relayed),
            Some(false)
        );
        assert_eq!(prompt_while_working_negotiated(false, &relayed), None);
        assert_eq!(prompt_while_working_negotiated(false, &un_relayed), None);

        let refused = ServerAgentPromptResult {
            result: HubAgentPromptResult::refused(
                ConversationRefusal::NotIdle,
                "The agent is not waiting for input",
            ),
            prompt_while_working_negotiated: Some(false),
        };
        let encoded = serde_json::to_value(&refused).unwrap();
        assert_eq!(encoded["state"], "refused");
        assert_eq!(encoded["code"], "not_idle");
        assert_eq!(encoded["prompt_while_working_negotiated"], false);

        let plain = ServerAgentPromptResult::from_hub(HubAgentPromptResult::refused(
            ConversationRefusal::NotIdle,
            "The agent is not waiting for input",
        ));
        let plain_encoded = serde_json::to_value(&plain).unwrap();
        assert!(plain_encoded
            .get("prompt_while_working_negotiated")
            .is_none());
    }
}
