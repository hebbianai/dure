//! The observer chat's two questions to the paired computer (#361).
//!
//! `ConversationTranscriptV1` reads the newest messages of one local agent
//! session; `ConversationImageV1` reads one image a message of it names;
//! `AgentPromptV1` types one prompt into it while it waits for input, and
//! `AgentPromptV2` one with pictures;
//! `AgentApprovalAnswerV1` answers the approval it waits on, and
//! `AgentQuestionAnswerV1` its question.
//! Both ride a fresh TLS connection over the paired relay, the way the account
//! sheet's questions do: the greeting carries the request, the ack comes back,
//! then one answer document (`dure_hub_protocol::conversation`).
//!
//! # A transcript that never comes
//!
//! A desktop that predates these requests reads them as `Unsupported`, acks
//! and closes without another byte — but so does a relay that drops, a desktop
//! that restarts, or one that fails to encode its answer. Chat is only offered
//! when the catalog says the computer serves it, which an older desktop never
//! does, so a silent close is reported as [`NO_ANSWER`] and the screen treats
//! it as one more failed ask; only a run of them suggests updating.
//!
//! # A prompt whose answer is lost
//!
//! Once the greeting with the prompt is fully written, the desktop may write
//! the prompt even if nothing at all comes back: it acknowledges and then acts,
//! and the ack can be lost after it was sent. From that point every failure is
//! the protocol's own `unknown` ("read the transcript before sending this
//! again"), never an error. An error from [`hub_agent_prompt`] therefore always
//! means nothing was written.
//!
//! A prompt with pictures moves that point: the desktop reads every picture
//! before it acts, so until the last one is handed to the connection,
//! nothing can have been written, and a failure is an error. Handed over is
//! not received: a link that drops while the pictures are still on their way
//! usually reads as `unknown`.

use crate::hub_client::{self, HubClientError};
use crate::CommandError;
use base64::Engine as _;
use dure_hub_protocol::agent_chat::{
    self, AgentChatAnswer, AgentChatRefusal, HubAgentChatActionResult, HubAgentChatContextResult,
    HubAgentChatTimelineResult,
};
use dure_hub_protocol::allow::AllowShown;
use dure_hub_protocol::background_work::{self, HubAgentBackgroundWorkResult};
use dure_hub_protocol::conversation::{
    self, ConversationCursor, ConversationRefusal, HubAgentPromptResult,
    HubConversationImageResult, HubConversationTranscriptResult,
};
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::prompt_image::{
    self, PromptImageError, PromptImageHeader, MAX_PROMPT_IMAGES, MAX_PROMPT_IMAGE_BYTES,
};
use dure_hub_protocol::versioned::DocumentError;
use serde::Deserialize;
use std::io::{Read, Write};

/// The computer took a transcript request and closed without answering. An
/// older Dure does this, and so does a dropped relay or a restarting desktop.
pub const NO_ANSWER: &str = "conversation_no_answer";

/// The computer answered in a conversation version this build cannot read.
pub const VERSION_UNSUPPORTED: &str = "conversation_version_unsupported";

/// The computer answered a chat-owned agent's request in an older chat
/// version than this phone speaks: update Dure on the computer.
pub const DESKTOP_OUTDATED: &str = "agent_chat_desktop_outdated";

/// Counts what a reader handed out, so "closed before saying anything" is told
/// apart from "broke off in the middle of an answer".
///
/// The byte count is the evidence, not the error kind: a desktop that drops
/// its TLS stream sends no `close_notify`, so rustls reports the silent close
/// as an unexpected end of file, which the frame reader names `Truncated` just
/// as it names a connection lost half-way through a frame.
pub(crate) struct Counted<'a, R> {
    inner: &'a mut R,
    read: usize,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.read += read;
        Ok(read)
    }
}

/// Nothing came back: the stream ended before the first byte.
fn closed_silently(error: &FrameError, read: usize) -> bool {
    read == 0 && matches!(error, FrameError::Closed | FrameError::Truncated(_))
}

fn command_error(code: &str, message: impl Into<String>) -> CommandError {
    CommandError {
        code: code.to_string(),
        message: message.into(),
    }
}

pub(crate) fn client_error(error: &HubClientError) -> CommandError {
    command_error(error.code(), error.to_string())
}

fn no_answer() -> CommandError {
    command_error(
        NO_ANSWER,
        "The computer closed the connection without answering",
    )
}

fn lost(error: impl std::fmt::Display) -> String {
    format!("The computer's answer was lost: {error}")
}

fn answer_error(error: &DocumentError) -> CommandError {
    match error {
        DocumentError::UnsupportedVersion { .. } => {
            command_error(VERSION_UNSUPPORTED, error.to_string())
        }
        DocumentError::Frame(FrameError::TimedOut) => client_error(&HubClientError::Unreachable(
            "The computer did not answer in time".to_string(),
        )),
        DocumentError::Frame(_) => command_error("hub_protocol", error.to_string()),
    }
}

/// One question on an open stream, read by `read`. A close before the first
/// byte of the answer is [`NO_ANSWER`]; any other failure is `error`'s.
fn ask_on_stream<'s, S: Read + Write, T>(
    stream: &'s mut S,
    token: &str,
    request: HubRequest,
    read: impl FnOnce(&mut Counted<'s, S>) -> Result<T, DocumentError>,
    error: impl FnOnce(&DocumentError) -> CommandError,
) -> Result<T, CommandError> {
    hub_client::handshake_for(stream, token, request).map_err(|error| client_error(&error))?;
    answer_on_stream(stream, read, error)
}

/// The answer to a question the computer already took. See [`ask_on_stream`].
fn answer_on_stream<'s, S: Read, T>(
    stream: &'s mut S,
    read: impl FnOnce(&mut Counted<'s, S>) -> Result<T, DocumentError>,
    error: impl FnOnce(&DocumentError) -> CommandError,
) -> Result<T, CommandError> {
    let mut counted = Counted {
        inner: stream,
        read: 0,
    };
    match read(&mut counted) {
        Ok(result) => Ok(result),
        Err(DocumentError::Frame(frame)) if closed_silently(&frame, counted.read) => {
            Err(no_answer())
        }
        Err(failure) => Err(error(&failure)),
    }
}

/// One write on an open stream, read by `read`.
///
/// `Err` only while the greeting is not yet fully written: the desktop cannot
/// act on part of a frame. Once it is, every failure — no ack, a lost ack, a
/// silent close, a broken answer — is `Ok(unknown(..))`, because the desktop
/// acks before it acts and the write may already have happened.
pub(crate) fn write_on_stream<S: Read + Write, T>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
    read: impl FnOnce(&mut S) -> Result<T, DocumentError>,
    unknown: impl FnOnce(String) -> T,
) -> Result<T, CommandError> {
    write_greeting(
        stream,
        hello::encode_phone_hello_for(token, request),
        read,
        unknown,
    )
}

fn write_greeting<S: Read + Write, T>(
    stream: &mut S,
    greeting: Result<Vec<u8>, FrameError>,
    read: impl FnOnce(&mut S) -> Result<T, DocumentError>,
    unknown: impl FnOnce(String) -> T,
) -> Result<T, CommandError> {
    let framed = greeting.map_err(|error| command_error("hub_protocol", error.to_string()))?;
    stream
        .write_all(&framed)
        .and_then(|()| stream.flush())
        .map_err(|error| client_error(&HubClientError::Unreachable(error.to_string())))?;
    if let Err(error) = hello::read_ack(stream) {
        return Ok(unknown(lost(error)));
    }
    Ok(read(stream).unwrap_or_else(|error| unknown(lost(error))))
}

/// One question on an open stream that says the rest of itself in a frame of
/// its own after the greeting, as the greeting is small.
pub(crate) fn framed_ask_on_stream<'s, S: Read + Write, T>(
    stream: &'s mut S,
    token: &str,
    request: HubRequest,
    framed: Result<Vec<u8>, FrameError>,
    read: impl FnOnce(&mut Counted<'s, S>) -> Result<T, DocumentError>,
) -> Result<T, CommandError> {
    send_after_greeting(stream, token, request, framed)?;
    answer_on_stream(stream, read, answer_error)
}

/// One write of that form. Until its frame is handed to the connection every
/// failure is an error, as the computer does nothing on part of a frame. After
/// it, a lost answer is `unknown`.
pub(crate) fn framed_write_on_stream<S: Read + Write, T>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
    framed: Result<Vec<u8>, FrameError>,
    read: impl FnOnce(&mut S) -> Result<T, DocumentError>,
    unknown: impl FnOnce(String) -> T,
) -> Result<T, CommandError> {
    send_after_greeting(stream, token, request, framed)?;
    Ok(read(stream).unwrap_or_else(|error| unknown(lost(error))))
}

fn send_after_greeting<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
    framed: Result<Vec<u8>, FrameError>,
) -> Result<(), CommandError> {
    let framed = framed.map_err(|error| command_error("hub_protocol", error.to_string()))?;
    hub_client::handshake_for(stream, token, request).map_err(|error| client_error(&error))?;
    stream
        .write_all(&framed)
        .and_then(|()| stream.flush())
        .map_err(|error| client_error(&HubClientError::Unreachable(error.to_string())))
}

/// One transcript question on an open stream.
pub(crate) fn transcript_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubConversationTranscriptResult, CommandError> {
    ask_on_stream(
        stream,
        token,
        request,
        conversation::read_transcript,
        answer_error,
    )
}

/// One image question on an open stream.
fn image_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubConversationImageResult, CommandError> {
    ask_on_stream(
        stream,
        token,
        request,
        conversation::read_image,
        answer_error,
    )
}

/// One background-work question on an open stream.
fn background_work_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubAgentBackgroundWorkResult, CommandError> {
    ask_on_stream(
        stream,
        token,
        request,
        background_work::read_background_work,
        answer_error,
    )
}

/// One prompt on an open stream. See [`write_on_stream`] for why only an
/// unwritten greeting is an error.
pub(crate) fn prompt_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubAgentPromptResult, CommandError> {
    write_on_stream(
        stream,
        token,
        request,
        conversation::read_prompt,
        HubAgentPromptResult::unknown,
    )
}

/// One prompt with pictures on an open stream: the pictures follow the ack,
/// one frame each. The desktop writes the prompt only once it holds all of
/// them, so until the last is handed to the connection every failure, the
/// ack's included, is an error: nothing was written. After it, a lost answer
/// is `unknown`, as for a prompt alone.
fn pictures_prompt_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
    pictures: &[Vec<u8>],
) -> Result<HubAgentPromptResult, CommandError> {
    hub_client::handshake_for(stream, token, request).map_err(|error| client_error(&error))?;
    for picture in pictures {
        prompt_image::write_image(stream, picture)
            .map_err(|error| client_error(&HubClientError::Unreachable(error)))?;
    }
    Ok(conversation::read_prompt(stream)
        .unwrap_or_else(|error| HubAgentPromptResult::unknown(lost(error))))
}

/// The pinned TLS stream [`hub_client::dial_tls`] opens.
pub(crate) use dure_hub_client::HubStream;

/// Dial the computer behind `id` on a blocking thread and hand `run` the
/// stream, with the device token to greet it with.
pub(crate) async fn with_stream<T: Send + 'static>(
    app: &tauri::AppHandle,
    id: &str,
    run: impl FnOnce(HubStream, &str) -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    let entry = crate::hub_target(app, id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let relay = entry
            .relay_endpoint
            .as_deref()
            .zip(entry.server_id.as_deref());
        let stream = hub_client::dial_tls(relay, &entry.fingerprint)
            .map_err(|error| client_error(&error))?;
        run(stream, &entry.token)
    })
    .await
    .map_err(|error| command_error("hub_join", error.to_string()))?
}

/// Dial the computer behind `id` and run one exchange on the stream.
pub(crate) async fn exchange<T: Send + 'static>(
    app: &tauri::AppHandle,
    id: &str,
    run: impl FnOnce(&mut HubStream, &str) -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    with_stream(app, id, move |mut stream, token| run(&mut stream, token)).await
}

/// Which session, as the catalog entry names it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptInput {
    box_id: String,
    workspace_id: String,
    session_id: String,
    #[serde(default)]
    limit: Option<u32>,
    /// The cursor of the previous answer, echoed so an unchanged conversation
    /// is answered without the desktop reading its transcript.
    #[serde(default)]
    after: Option<ConversationCursor>,
    /// Whether a person is viewing this conversation on screen in the foreground
    /// (#5012). Defaults to false so background reads cannot quiet answer alerts.
    #[serde(default)]
    person_views: bool,
}

fn transcript_request_from(input: TranscriptInput, app_in_front: bool) -> HubRequest {
    HubRequest::ConversationTranscriptV1 {
        box_id: input.box_id,
        workspace_id: input.workspace_id,
        session_id: input.session_id,
        limit: input.limit,
        after: input.after,
        person_views: Some(input.person_views && app_in_front),
    }
}

async fn resolve_person_views(app: &tauri::AppHandle, requested: bool) -> bool {
    requested && crate::foreground::app_in_front_and_unlocked(app).await
}

#[tauri::command]
pub async fn hub_resume_session(
    app: tauri::AppHandle,
    id: String,
    input: dure_hub_protocol::session_resume::ResumeSession,
) -> Result<dure_hub_protocol::session_resume::ResumeOutcome, CommandError> {
    exchange(&app, &id, move |stream, token| {
        resume_on_stream(stream, token, input)
    })
    .await
}

fn resume_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    target: dure_hub_protocol::session_resume::ResumeSession,
) -> Result<dure_hub_protocol::session_resume::ResumeOutcome, CommandError> {
    ask_on_stream(
        stream,
        token,
        HubRequest::ResumeSessionV1 { target },
        dure_hub_protocol::session_resume::read,
        answer_error,
    )
}

/// The chat opened, refreshed, or noticed a turn end.
#[tauri::command]
pub async fn hub_conversation_transcript(
    app: tauri::AppHandle,
    id: String,
    input: TranscriptInput,
) -> Result<HubConversationTranscriptResult, CommandError> {
    let in_front = resolve_person_views(&app, input.person_views).await;
    let request = transcript_request_from(input, in_front);
    exchange(&app, &id, move |stream, token| {
        transcript_on_stream(stream, token, request)
    })
    .await
}

/// One image a transcript answer named: the session, the conversation that
/// answer was from, and the image's place in it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    box_id: String,
    workspace_id: String,
    session_id: String,
    conversation_id: String,
    record: u64,
    index: u32,
    /// A picture the person attached as a file (`ConversationAttachment`):
    /// `index` is its reference line's place, read with
    /// `ConversationAttachmentV1`.
    #[serde(default)]
    attached: bool,
}

impl ImageInput {
    fn request(self) -> HubRequest {
        let (box_id, workspace_id, session_id, expected_conversation_id) = (
            self.box_id,
            self.workspace_id,
            self.session_id,
            self.conversation_id,
        );
        let (record, index) = (self.record, self.index);
        if self.attached {
            HubRequest::ConversationAttachmentV1 {
                box_id,
                workspace_id,
                session_id,
                expected_conversation_id,
                record,
                index,
            }
        } else {
            HubRequest::ConversationImageV1 {
                box_id,
                workspace_id,
                session_id,
                expected_conversation_id,
                record,
                index,
            }
        }
    }
}

/// The chat shows an image a message of the transcript named.
#[tauri::command]
pub async fn hub_conversation_image(
    app: tauri::AppHandle,
    id: String,
    input: ImageInput,
) -> Result<HubConversationImageResult, CommandError> {
    let request = input.request();
    exchange(&app, &id, move |stream, token| {
        image_on_stream(stream, token, request)
    })
    .await
}

/// Which session, as the catalog entry names it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInput {
    pub(crate) box_id: String,
    pub(crate) workspace_id: String,
    pub(crate) session_id: String,
}

/// The chat is open on an agent whose catalog entry carries `background_work`.
#[tauri::command]
pub async fn hub_agent_background_work(
    app: tauri::AppHandle,
    id: String,
    input: SessionInput,
) -> Result<HubAgentBackgroundWorkResult, CommandError> {
    let request = HubRequest::AgentBackgroundWorkV1 {
        box_id: input.box_id,
        workspace_id: input.workspace_id,
        session_id: input.session_id,
    };
    exchange(&app, &id, move |stream, token| {
        background_work_on_stream(stream, token, request)
    })
    .await
}

/// One prompt for an agent, with the process and conversation it is meant for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptInput {
    pub(crate) box_id: String,
    pub(crate) workspace_id: String,
    pub(crate) session_id: String,
    pub(crate) text: String,
    pub(crate) expected_terminal_epoch: String,
    #[serde(default)]
    pub(crate) expected_conversation_id: Option<String>,
    /// The pictures sent with it, in order. Sent only where the catalog
    /// entry carries `prompt_images`.
    #[serde(default)]
    pub(crate) pictures: Vec<PromptPicture>,
}

/// One picture as the composer hands it over, already downsized: its media
/// type and its bytes in base64, as the terminal's paste hands a picture over.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptPicture {
    media_type: String,
    data_b64: String,
}

/// A prompt ready to go: the greeting, and the pictures that follow it.
#[derive(Debug)]
struct Prompt {
    request: HubRequest,
    pictures: Vec<Vec<u8>>,
}

impl Prompt {
    fn send_on<S: Read + Write>(
        self,
        stream: &mut S,
        token: &str,
    ) -> Result<HubAgentPromptResult, CommandError> {
        if self.pictures.is_empty() {
            prompt_on_stream(stream, token, self.request)
        } else {
            pictures_prompt_on_stream(stream, token, self.request, &self.pictures)
        }
    }
}

fn invalid(error: impl std::fmt::Display) -> HubAgentPromptResult {
    HubAgentPromptResult::refused(ConversationRefusal::InvalidRequest, error.to_string())
}

/// Normalized and checked here as the desktop will, so a prompt it would
/// refuse for its shape never leaves the phone: the text, and each picture
/// with the protocol's own checks. The desktop checks them all again.
fn prompt_request(input: PromptInput) -> Result<Prompt, HubAgentPromptResult> {
    let PromptInput {
        box_id,
        workspace_id,
        session_id,
        text,
        expected_terminal_epoch,
        expected_conversation_id,
        pictures,
    } = input;
    if pictures.is_empty() {
        let text = conversation::normalize_agent_prompt(&text).map_err(invalid)?;
        let request = HubRequest::AgentPromptV1 {
            box_id,
            workspace_id,
            session_id,
            text,
            expected_terminal_epoch,
            expected_conversation_id,
        };
        return Ok(Prompt {
            request,
            pictures: Vec::new(),
        });
    }
    let text = prompt_image::normalize_text_beside_images(&text).map_err(invalid)?;
    let (images, pictures) = pictures_with_headers(pictures)?;
    let request = HubRequest::AgentPromptV2 {
        box_id,
        workspace_id,
        session_id,
        text,
        expected_terminal_epoch,
        expected_conversation_id,
        images,
    };
    Ok(Prompt { request, pictures })
}

/// The longest base64 a picture within [`MAX_PROMPT_IMAGE_BYTES`] takes.
pub(crate) const MAX_PICTURE_BASE64_BYTES: usize =
    (MAX_PROMPT_IMAGE_BYTES as usize).div_ceil(3) * 4;

/// Each picture's bytes and the header the greeting announces it by, once
/// they keep to the protocol's limits (`check_headers`) and each is the
/// picture its header says (`check_image`). Too many pictures, or one too
/// long, are refused before any is decoded.
fn pictures_with_headers(
    pictures: Vec<PromptPicture>,
) -> Result<(Vec<PromptImageHeader>, Vec<Vec<u8>>), HubAgentPromptResult> {
    if pictures.len() > MAX_PROMPT_IMAGES {
        return Err(invalid(PromptImageError::Count {
            count: pictures.len(),
        }));
    }
    let mut headers = Vec::with_capacity(pictures.len());
    let mut decoded = Vec::with_capacity(pictures.len());
    for picture in pictures {
        if picture.data_b64.len() > MAX_PICTURE_BASE64_BYTES {
            return Err(invalid(PromptImageError::Size {
                bytes: (picture.data_b64.len() / 4 * 3) as u64,
            }));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(picture.data_b64.as_bytes())
            .map_err(|_| invalid("A picture's bytes could not be read"))?;
        headers.push(PromptImageHeader {
            media_type: picture.media_type,
            bytes: bytes.len() as u64,
        });
        decoded.push(bytes);
    }
    let kinds = prompt_image::check_headers(&headers).map_err(invalid)?;
    for ((bytes, header), kind) in decoded.iter().zip(&headers).zip(kinds) {
        prompt_image::check_image(bytes, header, kind).map_err(invalid)?;
    }
    Ok((headers, decoded))
}

/// Deliver one prompt. A refusal is an answer, not an error; an error means
/// nothing was written. Of the errors, only `hub_unreachable` and
/// `hub_computer_offline` say the computer may answer a retry: both come from
/// dialing or from writing the greeting, before anything could be acted on,
/// or for a prompt with pictures from its ack or its pictures, before the
/// last picture went (`pictures_prompt_on_stream`).
#[tauri::command]
pub async fn hub_agent_prompt(
    app: tauri::AppHandle,
    id: String,
    input: PromptInput,
    keep_during_handover: Option<bool>,
) -> Result<HubAgentPromptResult, CommandError> {
    if keep_during_handover == Some(true) && input.pictures.is_empty() {
        let prompt = match prompt_request(input) {
            Ok(p) => p,
            Err(refused) => return Ok(refused),
        };
        return exchange(&app, &id, move |stream, token| {
            write_greeting(
                stream,
                hello::encode_phone_hello_with_hold(token, prompt.request),
                conversation::read_prompt,
                HubAgentPromptResult::unknown,
            )
        })
        .await;
    }
    send_prompt(&app, &id, input).await
}

/// The one way this phone sends a prompt to an agent on a paired computer:
/// the chat's composer through the command above, and a reply from a
/// finished turn's alert (`push::reply_from_alert`).
pub(crate) async fn send_prompt(
    app: &tauri::AppHandle,
    id: &str,
    input: PromptInput,
) -> Result<HubAgentPromptResult, CommandError> {
    let prompt = match prompt_request(input) {
        Ok(prompt) => prompt,
        Err(refused) => return Ok(refused),
    };
    exchange(app, id, move |stream, token| prompt.send_on(stream, token)).await
}

/// One chat-owned agent's timeline on an open stream (#562). A silent close
/// is [`NO_ANSWER`], as for the transcript: the phone asks only about agents
/// the catalog listed, which an older desktop never does. An answer in an
/// older chat version names the computer as the side to update.
pub(crate) fn agent_chat_timeline_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubAgentChatTimelineResult, CommandError> {
    ask_on_stream(
        stream,
        token,
        request,
        agent_chat::read_timeline,
        |error| match error {
            DocumentError::UnsupportedVersion { found, .. }
                if *found < agent_chat::HUB_AGENT_CHAT_VERSION =>
            {
                command_error(
                    DESKTOP_OUTDATED,
                    format!(
                        "The computer speaks chat version {found}. Update Dure on the computer"
                    ),
                )
            }
            other => answer_error(other),
        },
    )
}

/// One chat action on an open stream, with the prompt's rule
/// ([`write_on_stream`]).
pub(crate) fn agent_chat_action_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubAgentChatActionResult, CommandError> {
    write_on_stream(
        stream,
        token,
        request,
        agent_chat::read_action,
        HubAgentChatActionResult::unknown,
    )
}

/// Which chat-owned agent, as the catalog's `chat_sessions` entry names it.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatTarget {
    pub(crate) box_id: String,
    pub(crate) agent_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatTimelineInput {
    #[serde(flatten)]
    pub(crate) target: AgentChatTarget,
    #[serde(default)]
    pub(crate) before: Option<u64>,
    #[serde(default)]
    pub(crate) limit: Option<u32>,
    /// Whether a person is viewing this Chat (or its conversation in Work) on
    /// screen in the foreground (#5012). Defaults to false so background reads
    /// cannot quiet answer alerts.
    #[serde(default)]
    pub(crate) person_views: bool,
}

fn agent_chat_timeline_request_from(
    input: AgentChatTimelineInput,
    app_in_front: bool,
) -> HubRequest {
    HubRequest::AgentChatTimelineV1 {
        box_id: input.target.box_id,
        agent_id: input.target.agent_id,
        before: input.before,
        limit: input.limit,
        person_views: Some(input.person_views && app_in_front),
    }
}

fn agent_chat_context_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    target: AgentChatTarget,
) -> Result<HubAgentChatContextResult, CommandError> {
    let request = HubRequest::AgentChatContextV1 {
        box_id: target.box_id,
        agent_id: target.agent_id,
    };
    ask_on_stream(
        stream,
        token,
        request,
        agent_chat::read_context,
        answer_error,
    )
}

/// Details does not count as viewing the conversation. An older computer
/// closes after the acknowledgement, which the sheet handles as NO_ANSWER.
#[tauri::command]
pub async fn hub_agent_chat_context(
    app: tauri::AppHandle,
    id: String,
    input: AgentChatTarget,
) -> Result<HubAgentChatContextResult, CommandError> {
    exchange(&app, &id, move |stream, token| {
        agent_chat_context_on_stream(stream, token, input)
    })
    .await
}

/// The chat of a chat-owned agent opened, refreshed, or paged back.
#[tauri::command]
pub async fn hub_agent_chat_timeline(
    app: tauri::AppHandle,
    id: String,
    input: AgentChatTimelineInput,
) -> Result<HubAgentChatTimelineResult, CommandError> {
    let in_front = resolve_person_views(&app, input.person_views).await;
    let request = agent_chat_timeline_request_from(input, in_front);
    exchange(&app, &id, move |stream, token| {
        agent_chat_timeline_on_stream(stream, token, request)
    })
    .await
}

/// One action on a chat-owned agent. `actionId` names the press, so a retry
/// after a lost answer finds what the first attempt did.
#[derive(Clone, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AgentChatActionInput {
    Send {
        #[serde(flatten)]
        target: AgentChatTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_interaction_session_id: Option<String>,
        action_id: String,
        text: String,
    },
    Interrupt {
        #[serde(flatten)]
        target: AgentChatTarget,
        action_id: String,
        turn_id: String,
    },
    Answer {
        #[serde(flatten)]
        target: AgentChatTarget,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_interaction_session_id: Option<String>,
        request_id: String,
        answer: AgentChatAnswer,
    },
}

/// The request for an action, normalized as the desktop will normalize it.
pub(crate) fn agent_chat_action_request(
    input: AgentChatActionInput,
) -> Result<HubRequest, HubAgentChatActionResult> {
    let refused = |detail: String| {
        HubAgentChatActionResult::refused(AgentChatRefusal::InvalidRequest, detail)
    };
    let valid = |action_id: &str| {
        agent_chat::valid_action_id(action_id)
            .then_some(())
            .ok_or_else(|| refused("The press has no valid name".to_string()))
    };
    Ok(match input {
        AgentChatActionInput::Send {
            target,
            expected_interaction_session_id,
            action_id,
            text,
        } => {
            valid(&action_id)?;
            let text = conversation::normalize_agent_prompt(&text)
                .map_err(|error| refused(error.to_string()))?;
            match expected_interaction_session_id {
                Some(interaction_session_id) => HubRequest::AgentChatAlertSendV1 {
                    box_id: target.box_id,
                    agent_id: target.agent_id,
                    interaction_session_id,
                    action_id,
                    text: text.into(),
                },
                None => HubRequest::AgentChatSendV1 {
                    box_id: target.box_id,
                    agent_id: target.agent_id,
                    action_id,
                    text,
                },
            }
        }
        AgentChatActionInput::Interrupt {
            target,
            action_id,
            turn_id,
        } => {
            valid(&action_id)?;
            HubRequest::AgentChatInterruptV1 {
                box_id: target.box_id,
                agent_id: target.agent_id,
                action_id,
                turn_id,
            }
        }
        AgentChatActionInput::Answer {
            target,
            action_id,
            expected_interaction_session_id,
            request_id,
            answer,
        } => {
            valid(&action_id)?;
            match expected_interaction_session_id {
                Some(interaction_session_id) => HubRequest::AgentChatAlertAnswerV1 {
                    box_id: target.box_id,
                    agent_id: target.agent_id,
                    action_id,
                    interaction_session_id,
                    request_id,
                    answer,
                },
                None => HubRequest::AgentChatAnswerV1 {
                    box_id: target.box_id,
                    agent_id: target.agent_id,
                    action_id,
                    request_id,
                    answer,
                },
            }
        }
    })
}

/// Send, interrupt or answer. A refusal or `unknown` is an answer; an error
/// means nothing reached the computer.
#[tauri::command]
pub async fn hub_agent_chat_action(
    app: tauri::AppHandle,
    id: String,
    input: AgentChatActionInput,
) -> Result<HubAgentChatActionResult, CommandError> {
    let settled = match &input {
        AgentChatActionInput::Answer {
            target,
            expected_interaction_session_id,
            request_id,
            answer,
            ..
        } => {
            let answered = crate::alert_withdrawal::LocalChatAnswer {
                agent_id: target.agent_id.clone(),
                interaction_session_id: expected_interaction_session_id.clone(),
                request_id: request_id.clone(),
            };
            match answer {
                AgentChatAnswer::Permission { .. } => {
                    Some(crate::alert_withdrawal::LocalSettlement {
                        chat_approval: Some(answered),
                        ..crate::alert_withdrawal::LocalSettlement::default()
                    })
                }
                AgentChatAnswer::Question { .. } => {
                    Some(crate::alert_withdrawal::LocalSettlement {
                        chat_question: Some(answered),
                        ..crate::alert_withdrawal::LocalSettlement::default()
                    })
                }
                AgentChatAnswer::Reconnect { .. } => None,
            }
        }
        AgentChatActionInput::Send { .. } | AgentChatActionInput::Interrupt { .. } => None,
    };
    let request = match agent_chat_action_request(input) {
        Ok(request) => request,
        Err(refused) => return Ok(refused),
    };
    let result = exchange(&app, &id, move |stream, token| {
        agent_chat_action_on_stream(stream, token, request)
    })
    .await;
    if let (Ok(ref outcome), Some(local)) = (&result, settled) {
        if outcome.state == agent_chat::AgentChatActionState::Done {
            crate::alert_withdrawal::withdraw_local(id, local);
        }
    }
    result
}

/// One answer to the agent's pending approval, as its chat card shows it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalAnswerInput {
    pub(crate) box_id: String,
    pub(crate) workspace_id: String,
    pub(crate) session_id: String,
    pub(crate) expected_terminal_epoch: String,
    pub(crate) attention_id: String,
    pub(crate) choice: String,
    /// What the card said beside its Allow. An alert says nothing of its own.
    #[serde(default)]
    pub(crate) shown: Option<AllowShown>,
}

fn approval_answer_request(input: ApprovalAnswerInput) -> HubRequest {
    HubRequest::AgentApprovalAnswerV1 {
        box_id: input.box_id,
        workspace_id: input.workspace_id,
        session_id: input.session_id,
        expected_terminal_epoch: input.expected_terminal_epoch,
        attention_id: input.attention_id,
        choice: input.choice,
        shown: input.shown,
    }
}

/// Deliver one approval answer. Like a prompt: a refusal is an answer, an
/// error means nothing was written, and once the greeting is written a lost
/// answer is `unknown` ("look at the terminal before answering again").
#[tauri::command]
pub async fn hub_agent_approval_answer(
    app: tauri::AppHandle,
    id: String,
    input: ApprovalAnswerInput,
) -> Result<HubAgentPromptResult, CommandError> {
    let settled = crate::alert_withdrawal::LocalTerminalRequest {
        session_id: input.session_id.clone(),
        terminal_epoch: input.expected_terminal_epoch.clone(),
        attention_id: input.attention_id.clone(),
    };
    let result = answer_approval(&app, &id, input).await;
    if let Ok(ref outcome) = result {
        if outcome.state == conversation::AgentPromptState::WrittenToPty {
            crate::alert_withdrawal::withdraw_local(
                id,
                crate::alert_withdrawal::LocalSettlement {
                    terminal_approval: Some(settled),
                    ..crate::alert_withdrawal::LocalSettlement::default()
                },
            );
        }
    }
    result
}

/// The one way this phone answers an approval on a paired computer: the
/// screen's cards through the command above, and an alert's Allow once and
/// Deny (`push::answer_from_alert`).
pub(crate) async fn answer_approval(
    app: &tauri::AppHandle,
    id: &str,
    input: ApprovalAnswerInput,
) -> Result<HubAgentPromptResult, CommandError> {
    let request = approval_answer_request(input);
    exchange(app, id, move |stream, token| {
        prompt_on_stream(stream, token, request)
    })
    .await
}

/// One option picked for the agent's pending question, as its chat card shows
/// both.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswerInput {
    box_id: String,
    workspace_id: String,
    session_id: String,
    expected_terminal_epoch: String,
    attention_id: String,
    question: String,
    option: String,
}

fn question_answer_request(input: QuestionAnswerInput) -> HubRequest {
    HubRequest::AgentQuestionAnswerV1 {
        box_id: input.box_id,
        workspace_id: input.workspace_id,
        session_id: input.session_id,
        expected_terminal_epoch: input.expected_terminal_epoch,
        attention_id: input.attention_id,
        question: input.question,
        option: input.option,
    }
}

/// Deliver one question's answer, with the outcomes of an approval's.
#[tauri::command]
pub async fn hub_agent_question_answer(
    app: tauri::AppHandle,
    id: String,
    input: QuestionAnswerInput,
) -> Result<HubAgentPromptResult, CommandError> {
    let settled = crate::alert_withdrawal::LocalTerminalRequest {
        session_id: input.session_id.clone(),
        terminal_epoch: input.expected_terminal_epoch.clone(),
        attention_id: input.attention_id.clone(),
    };
    let request = question_answer_request(input);
    let result = exchange(&app, &id, move |stream, token| {
        prompt_on_stream(stream, token, request)
    })
    .await;
    if let Ok(ref outcome) = result {
        if outcome.state == conversation::AgentPromptState::WrittenToPty {
            crate::alert_withdrawal::withdraw_local(
                id,
                crate::alert_withdrawal::LocalSettlement {
                    terminal_question: Some(settled),
                    ..crate::alert_withdrawal::LocalSettlement::default()
                },
            );
        }
    }
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use dure_hub_protocol::conversation::{
        AgentPromptState, ConversationEntry, ConversationRole, TranscriptOutcome, TranscriptParts,
    };
    use std::io::Cursor;

    /// What the desktop says, then what the stream does after it runs out.
    pub(crate) struct Duplex {
        incoming: Cursor<Vec<u8>>,
        end: End,
        pub(crate) written: Vec<u8>,
    }

    #[derive(Clone, Copy)]
    pub(crate) enum End {
        /// A clean end of stream, as `close_notify` reads.
        Closed,
        /// The end rustls reports when the peer drops without `close_notify`.
        Dropped,
        /// The socket's read timeout.
        TimedOut,
    }

    impl Duplex {
        pub(crate) fn new(incoming: Vec<u8>, end: End) -> Self {
            Self {
                incoming: Cursor::new(incoming),
                end,
                written: Vec::new(),
            }
        }
    }

    impl Read for Duplex {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = self.incoming.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            match self.end {
                End::Closed => Ok(0),
                End::Dropped => Err(std::io::ErrorKind::UnexpectedEof.into()),
                End::TimedOut => Err(std::io::ErrorKind::TimedOut.into()),
            }
        }
    }

    impl Write for Duplex {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buffer);
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    pub(crate) fn ack() -> Vec<u8> {
        hello::encode_ack("device-1", "phone").expect("ack encodes")
    }

    fn cursor() -> ConversationCursor {
        ConversationCursor {
            terminal_epoch: "terminal-1".to_string(),
            conversation_id: "conversation-1".to_string(),
            turn_completed_count: 2,
            turn_open: false,
            runtime_revision: 7,
            transcript: None,
        }
    }

    fn transcript_request() -> HubRequest {
        HubRequest::ConversationTranscriptV1 {
            box_id: "box-1".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            limit: None,
            after: Some(cursor()),
            person_views: Some(true),
        }
    }

    fn prompt_input(text: &str) -> PromptInput {
        PromptInput {
            box_id: "box-1".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            text: text.to_string(),
            expected_terminal_epoch: "terminal-1".to_string(),
            expected_conversation_id: Some("conversation-1".to_string()),
            pictures: Vec::new(),
        }
    }

    fn prompt_request_for(text: &str) -> HubRequest {
        prompt_request(prompt_input(text))
            .expect("a usable prompt")
            .request
    }

    fn background_request() -> HubRequest {
        HubRequest::AgentBackgroundWorkV1 {
            box_id: "box-1".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
        }
    }

    #[test]
    fn a_background_work_answer_is_read_after_the_ack() {
        let answer = dure_hub_protocol::background_work::HubAgentBackgroundWorkResult::listed(
            Vec::new(),
            Vec::new(),
            dure_hub_protocol::background_work::HubBackgroundWorkCounts {
                shells: 1,
                ..Default::default()
            },
            false,
            1_793_600_000_000,
        );
        let mut incoming = ack();
        incoming.extend(
            dure_hub_protocol::background_work::encode_background_work(&answer).expect("encodes"),
        );
        let mut stream = Duplex::new(incoming, End::Dropped);

        let read = background_work_on_stream(&mut stream, "token-1", background_request())
            .expect("an answer");

        assert_eq!(read, answer);
        let sent = hello::read_hello(&mut stream.written.as_slice()).expect("a greeting");
        assert_eq!(sent.request, background_request());
    }

    /// The flag in the catalog keeps a phone from asking an older desktop, so
    /// a silent close is one failed ask, as for the transcript.
    #[test]
    fn background_work_closed_after_the_ack_reads_as_no_answer() {
        for end in [End::Closed, End::Dropped] {
            let mut stream = Duplex::new(ack(), end);
            let error = background_work_on_stream(&mut stream, "token-1", background_request())
                .expect_err("no answer");
            assert_eq!(error.code, NO_ANSWER);
        }
    }

    fn image_request() -> HubRequest {
        HubRequest::ConversationImageV1 {
            box_id: "box-1".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            expected_conversation_id: "conversation-1".to_string(),
            record: 4_096,
            index: 1,
        }
    }

    /// A picture attached as a file is asked for by its own request, with
    /// the same place; an image without the flag by the image request.
    #[test]
    fn an_attached_picture_is_asked_for_by_its_own_request() {
        let input = |attached: &str| -> ImageInput {
            serde_json::from_str(&format!(
                r#"{{"boxId":"box-1","workspaceId":"workspace-1","sessionId":"session-1",
                "conversationId":"conversation-1","record":4096,"index":1{attached}}}"#
            ))
            .expect("an input")
        };
        assert_eq!(input("").request(), image_request());
        assert_eq!(input(r#","attached":false"#).request(), image_request());
        assert_eq!(
            input(r#","attached":true"#).request(),
            HubRequest::ConversationAttachmentV1 {
                box_id: "box-1".to_string(),
                workspace_id: "workspace-1".to_string(),
                session_id: "session-1".to_string(),
                expected_conversation_id: "conversation-1".to_string(),
                record: 4_096,
                index: 1,
            }
        );
    }

    /// The image comes back in its own document after the ack, and a close
    /// before it is one failed ask, as for the transcript.
    #[test]
    fn an_image_answer_is_read_after_the_ack() {
        let answer = HubConversationImageResult::image("image/png", "iVBORw0KGgo=");
        let mut incoming = ack();
        incoming.extend(conversation::encode_image(&answer).expect("encodes"));
        let mut stream = Duplex::new(incoming, End::Dropped);

        let read = image_on_stream(&mut stream, "token-1", image_request()).expect("an answer");

        assert_eq!(read, answer);
        let sent = hello::read_hello(&mut stream.written.as_slice()).expect("a greeting");
        assert_eq!(sent.request, image_request());

        for end in [End::Closed, End::Dropped] {
            let mut stream = Duplex::new(ack(), end);
            let error =
                image_on_stream(&mut stream, "token-1", image_request()).expect_err("no answer");
            assert_eq!(error.code, NO_ANSWER);
        }
    }

    #[test]
    fn a_transcript_answer_is_read_after_the_ack() {
        let answer = HubConversationTranscriptResult::transcript(
            TranscriptParts {
                provider: "claude".to_string(),
                conversation_id: "conversation-1".to_string(),
                entries: vec![ConversationEntry {
                    role: ConversationRole::User,
                    text: "Run the tests".to_string(),
                    truncated: false,
                    images: Vec::new(),
                    attachments: Vec::new(),
                    summary: None,
                    origin: None,
                }],
                tools: Vec::new(),
                tool_results: Vec::new(),
                final_response: None,
                history_complete: true,
                cursor: cursor(),
            },
            None,
        );
        let mut incoming = ack();
        incoming.extend(conversation::encode_transcript(&answer).expect("encodes"));
        let mut stream = Duplex::new(incoming, End::Dropped);

        let read =
            transcript_on_stream(&mut stream, "token-1", transcript_request()).expect("an answer");

        assert_eq!(read, answer);
        assert_eq!(read.outcome, TranscriptOutcome::Transcript);
        let sent = hello::read_hello(&mut stream.written.as_slice()).expect("a greeting");
        assert_eq!(sent.request, transcript_request());
    }

    /// A silent close after the ack — an older desktop, a dropped relay, a
    /// restart — is named for what was seen, not for a guessed cause. Through
    /// rustls it is an unexpected end, not a clean one; both read the same.
    #[test]
    fn a_transcript_closed_after_the_ack_reads_as_no_answer() {
        for end in [End::Closed, End::Dropped] {
            let mut stream = Duplex::new(ack(), end);
            let error = transcript_on_stream(&mut stream, "token-1", transcript_request())
                .expect_err("no answer");
            assert_eq!(error.code, NO_ANSWER);
        }
    }

    /// Half an answer is a broken connection, not a silent close.
    #[test]
    fn a_transcript_cut_mid_answer_is_not_no_answer() {
        let answer = HubConversationTranscriptResult::refused(
            ConversationRefusal::ConversationUnknown,
            "not yet",
        );
        let mut incoming = ack();
        let frame = conversation::encode_transcript(&answer).expect("encodes");
        incoming.extend(&frame[..frame.len() / 2]);
        let mut stream = Duplex::new(incoming, End::Dropped);

        let error =
            transcript_on_stream(&mut stream, "token-1", transcript_request()).expect_err("cut");
        assert_eq!(error.code, "hub_protocol");
    }

    #[test]
    fn a_silent_transcript_is_unreachable() {
        let mut stream = Duplex::new(ack(), End::TimedOut);
        let error = transcript_on_stream(&mut stream, "token-1", transcript_request())
            .expect_err("timed out");
        assert_eq!(error.code, "hub_unreachable");
    }

    #[test]
    fn a_prompt_answer_is_passed_through() {
        for answer in [
            HubAgentPromptResult::written("terminal-1", "record-1"),
            HubAgentPromptResult::refused(ConversationRefusal::NotIdle, "working"),
        ] {
            let mut incoming = ack();
            incoming.extend(conversation::encode_prompt(&answer).expect("encodes"));
            let mut stream = Duplex::new(incoming, End::Dropped);
            let read = prompt_on_stream(&mut stream, "token-1", prompt_request_for("hello"))
                .expect("an answer");
            assert_eq!(read, answer);
            // A write greets the way every other question does.
            let sent = hello::read_hello(&mut stream.written.as_slice()).expect("a greeting");
            assert!(sent.removal_notice);
        }
    }

    /// The desktop acks and then acts, and an ack can be lost after it was
    /// sent. Once the greeting is out, nothing that comes back — or does not —
    /// proves the prompt was not written.
    #[test]
    fn every_failure_after_the_greeting_is_unknown_never_an_error() {
        let written =
            conversation::encode_prompt(&HubAgentPromptResult::written("terminal-1", "record-1"))
                .expect("encodes");
        let mut cut_answer = ack();
        cut_answer.extend(&written[..written.len() - 3]);
        let half_ack = ack()[..3].to_vec();
        let cases: [(&str, Vec<u8>, End); 9] = [
            ("closed before the ack", Vec::new(), End::Closed),
            ("dropped before the ack", Vec::new(), End::Dropped),
            ("silent before the ack", Vec::new(), End::TimedOut),
            ("cut inside the ack", half_ack, End::Dropped),
            ("closed after the ack", ack(), End::Closed),
            ("dropped after the ack", ack(), End::Dropped),
            ("silent after the ack", ack(), End::TimedOut),
            ("cut inside the answer", cut_answer, End::Dropped),
            (
                "garbage for an answer",
                {
                    let mut garbage = ack();
                    garbage.extend([0, 0, 0, 2, b'{', b'}']);
                    garbage
                },
                End::Dropped,
            ),
        ];
        for (case, incoming, end) in cases {
            let mut stream = Duplex::new(incoming, end);
            let read = prompt_on_stream(&mut stream, "token-1", prompt_request_for("hello"))
                .unwrap_or_else(|error| panic!("{case}: an error ({})", error.code));
            assert_eq!(read.state, AgentPromptState::Unknown, "{case}");
        }
    }

    /// A greeting that never got out whole cannot have been acted on.
    #[test]
    fn a_prompt_whose_greeting_did_not_go_out_was_not_sent() {
        struct Unwritable;
        impl Read for Unwritable {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Ok(0)
            }
        }
        impl Write for Unwritable {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let error = prompt_on_stream(&mut Unwritable, "token-1", prompt_request_for("hello"))
            .expect_err("not sent");
        assert_eq!(error.code, "hub_unreachable");
    }

    fn chat_target() -> AgentChatTarget {
        AgentChatTarget {
            box_id: "box-1".to_string(),
            agent_id: "agent-1".to_string(),
        }
    }

    fn chat_send(text: &str) -> HubRequest {
        agent_chat_action_request(AgentChatActionInput::Send {
            expected_interaction_session_id: None,
            target: chat_target(),
            action_id: "press-1".to_string(),
            text: text.to_string(),
        })
        .expect("a usable message")
    }

    #[test]
    fn resume_uses_the_catalog_generation_and_reads_the_new_session() {
        use dure_hub_protocol::session_resume::{self, ResumeOutcome, ResumeSession};
        let target: ResumeSession = serde_json::from_value(serde_json::json!({
            "box_id":"box","workspace_id":"w","session_id":"old","agent_id":"a",
            "terminal_epoch":"t","action_id":"press"
        }))
        .unwrap();
        let answer = ResumeOutcome::Resumed {
            session_id: "new".into(),
        };
        let mut incoming = ack();
        incoming.extend(session_resume::encode(answer.clone()).unwrap());
        let mut stream = Duplex::new(incoming, End::Dropped);
        assert_eq!(
            resume_on_stream(&mut stream, "token", target.clone()).unwrap(),
            answer
        );
        assert_eq!(
            hello::read_hello(&mut stream.written.as_slice())
                .unwrap()
                .request,
            HubRequest::ResumeSessionV1 { target }
        );
    }

    #[test]
    fn details_reads_only_the_providers_counts_after_the_ack() {
        let mut incoming = ack();
        let reply = serde_json::json!({"hub_agent_chat_version": 1, "provider_id": "codex",
            "context_usage": {"used_tokens": 62, "capacity_tokens": 100}});
        incoming.extend(
            agent_chat::encode_context(&serde_json::from_value(reply.clone()).unwrap()).unwrap(),
        );
        let mut stream = Duplex::new(incoming, End::Dropped);
        let read = agent_chat_context_on_stream(
            &mut stream,
            "token-1",
            AgentChatTarget {
                box_id: "box".into(),
                agent_id: "ada".into(),
            },
        )
        .unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), reply);
    }

    #[test]
    fn agent_chat_context_never_opens_a_timeline_on_an_older_hub() {
        for end in [End::Closed, End::Dropped] {
            let mut stream = Duplex::new(ack(), end);
            let error = agent_chat_context_on_stream(
                &mut stream,
                "token-1",
                AgentChatTarget {
                    box_id: "box".into(),
                    agent_id: "ada".into(),
                },
            )
            .unwrap_err();
            assert_eq!(error.code, NO_ANSWER);
            let mut sent = stream.written.as_slice();
            let request = hello::read_hello(&mut sent).unwrap().request;
            assert_eq!(
                serde_json::to_value(request).unwrap(),
                serde_json::json!({
                    "kind":"agent_chat_context_v1", "box_id":"box", "agent_id":"ada",
                })
            );
            assert!(sent.is_empty());
        }
    }

    #[test]
    fn a_chat_timeline_is_read_after_the_ack_and_a_silent_close_is_no_answer() {
        let answer = HubAgentChatTimelineResult::refused(AgentChatRefusal::AgentNotFound, "gone");
        let request = HubRequest::AgentChatTimelineV1 {
            box_id: "box-1".to_string(),
            agent_id: "agent-1".to_string(),
            before: None,
            limit: None,
            person_views: Some(true),
        };
        let mut incoming = ack();
        incoming.extend(agent_chat::encode_timeline(&answer).expect("encodes"));
        let mut stream = Duplex::new(incoming, End::Dropped);
        let read =
            agent_chat_timeline_on_stream(&mut stream, "token-1", request.clone()).expect("read");
        assert_eq!(read, answer);
        assert_eq!(
            hello::read_hello(&mut stream.written.as_slice())
                .expect("greeting")
                .request,
            request
        );
        let mut silent = Duplex::new(ack(), End::Dropped);
        let error =
            agent_chat_timeline_on_stream(&mut silent, "token-1", request).expect_err("silent");
        assert_eq!(error.code, NO_ANSWER);
    }

    /// As for a prompt: once the greeting is out, a lost answer is `unknown`.
    #[test]
    fn a_chat_action_whose_answer_is_lost_is_unknown() {
        for (incoming, end) in [
            (Vec::new(), End::Closed),
            (ack(), End::Dropped),
            (ack(), End::TimedOut),
        ] {
            let mut stream = Duplex::new(incoming, end);
            let read = agent_chat_action_on_stream(&mut stream, "token-1", chat_send("hi"))
                .expect("an answer, not an error");
            assert_eq!(read.state, agent_chat::AgentChatActionState::Unknown);
        }
        let done = agent_chat::HubAgentChatActionResult::done(Some(
            agent_chat::AgentChatDelivery::Started,
        ));
        let mut incoming = ack();
        incoming.extend(agent_chat::encode_action(&done).expect("encodes"));
        let mut stream = Duplex::new(incoming, End::Dropped);
        let read =
            agent_chat_action_on_stream(&mut stream, "token-1", chat_send("hi")).expect("read");
        assert_eq!(read, done);
    }

    #[test]
    fn a_separate_request_for_alert_answers() {
        let input: AgentChatActionInput = serde_json::from_value(serde_json::json!({
            "kind":"answer", "boxId":"box-1", "agentId":"agent-1", "actionId":"press-1",
            "requestId":"request-1", "expectedInteractionSessionId":"chat-1",
            "answer":{"kind":"permission","allow":false}
        }))
        .unwrap();
        let request = agent_chat_action_request(input).unwrap();
        assert!(matches!(request, HubRequest::AgentChatAlertAnswerV1 { .. }));
        // Without a whole receipt the answer may still have landed.
        let mut partial = ack();
        partial.push(0);
        for (incoming, end) in [
            (Vec::new(), End::Dropped),
            (partial, End::Dropped),
            (ack(), End::Closed),
            (ack(), End::Dropped),
            (ack(), End::TimedOut),
        ] {
            let mut stream = Duplex::new(incoming, end);
            let result =
                agent_chat_action_on_stream(&mut stream, "token-1", request.clone()).unwrap();
            assert_eq!(result.state, agent_chat::AgentChatActionState::Unknown);
        }
    }

    #[test]
    fn a_chat_message_is_normalized_and_a_bad_press_never_leaves() {
        let HubRequest::AgentChatSendV1 { text, .. } = chat_send("one\r\ntwo") else {
            panic!("a send");
        };
        assert_eq!(text, "one\ntwo");
        for input in [
            AgentChatActionInput::Send {
                expected_interaction_session_id: None,
                target: chat_target(),
                action_id: "press-1".to_string(),
                text: "  ".to_string(),
            },
            AgentChatActionInput::Interrupt {
                target: chat_target(),
                action_id: "bad press".to_string(),
                turn_id: "turn-1".to_string(),
            },
        ] {
            let refused = agent_chat_action_request(input).expect_err("refused");
            assert_eq!(refused.code, Some(AgentChatRefusal::InvalidRequest));
        }
    }

    /// The shape the phone's screen sends (`ipc.hubAgentApprovalAnswer`), and
    /// what crosses of it.
    #[test]
    fn an_approval_answer_carries_what_the_card_showed() {
        let input = |shown: serde_json::Value| {
            let mut input = serde_json::json!({
                "boxId": "box-1", "workspaceId": "workspace-1", "sessionId": "session-1",
                "expectedTerminalEpoch": "terminal-1", "attentionId": "attention-1",
                "choice": "approve",
            });
            if !shown.is_null() {
                input["shown"] = shown;
            }
            let request = approval_answer_request(serde_json::from_value(input).expect("reads"));
            serde_json::to_value(request).expect("to value")["shown"].clone()
        };
        let partial = serde_json::json!({"scope": "once", "partial": true});
        assert_eq!(input(partial.clone()), partial);
        assert!(input(serde_json::Value::Null).is_null());
    }

    /// The shape the phone's screen sends (`ipc.hubAgentQuestionAnswer`).
    #[test]
    fn a_question_s_answer_carries_the_texts_the_card_showed() {
        let input = serde_json::json!({
            "boxId": "box-1", "workspaceId": "workspace-1", "sessionId": "session-1",
            "expectedTerminalEpoch": "terminal-1", "attentionId": "attention-1",
            "question": "Which database?", "option": "SQLite",
        });
        let request = question_answer_request(serde_json::from_value(input).expect("reads"));
        assert_eq!(
            serde_json::to_value(request).expect("to value"),
            serde_json::json!({
                "kind": "agent_question_answer_v1",
                "box_id": "box-1", "workspace_id": "workspace-1", "session_id": "session-1",
                "expected_terminal_epoch": "terminal-1", "attention_id": "attention-1",
                "question": "Which database?", "option": "SQLite",
            })
        );
    }

    /// The shape the phone's screen sends.
    #[test]
    fn chat_action_input_reads_the_screens_shape() {
        let input: AgentChatActionInput = serde_json::from_value(serde_json::json!({
            "kind": "answer", "boxId": "box-1", "agentId": "agent-1", "actionId": "press-1",
            "requestId": "request-1",
            "answer": {"kind": "permission", "allow": true, "shown": {"scope": "turn", "files": true}},
        }))
        .expect("reads");
        let HubRequest::AgentChatAnswerV1 {
            request_id, answer, ..
        } = agent_chat_action_request(input).expect("a request")
        else {
            panic!("an answer");
        };
        assert_eq!(request_id, "request-1");
        assert_eq!(
            answer,
            AgentChatAnswer::Permission {
                allow: true,
                shown: Some(dure_hub_protocol::allow::AllowShown {
                    scope: "turn".to_string(),
                    partial: false,
                    rule: None,
                    files: true,
                    diffs: false,
                }),
            }
        );
    }

    #[test]
    fn a_prompt_is_normalized_before_it_leaves() {
        let HubRequest::AgentPromptV1 { text, .. } = prompt_request_for("one\r\ntwo\rthree") else {
            panic!("a prompt request");
        };
        assert_eq!(text, "one\ntwo\nthree");

        for unusable in [
            "   ",
            "bell\u{7}",
            &"x".repeat(conversation::MAX_AGENT_PROMPT_BYTES + 1),
        ] {
            let refused = prompt_request(prompt_input(unusable)).expect_err("refused");
            assert_eq!(refused.state, AgentPromptState::Refused);
            assert_eq!(refused.code, Some(ConversationRefusal::InvalidRequest));
        }
    }

    use dure_hub_protocol::prompt_image::test_pictures;

    fn picture(media_type: &str, bytes: &[u8]) -> PromptPicture {
        PromptPicture {
            media_type: media_type.to_string(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    fn with_pictures(text: &str, pictures: Vec<PromptPicture>) -> PromptInput {
        PromptInput {
            pictures,
            ..prompt_input(text)
        }
    }

    fn two_pictures() -> [Vec<u8>; 2] {
        [test_pictures::png(4, 3), test_pictures::jpeg(3, 2)]
    }

    fn two_pictures_prompt() -> Prompt {
        let [png, jpeg] = two_pictures();
        prompt_request(with_pictures(
            "look",
            vec![picture("image/png", &png), picture("image/jpeg", &jpeg)],
        ))
        .expect("a usable prompt")
    }

    /// The greeting `prompt` opens with, as the phone writes it.
    fn greeting_of(prompt: &Prompt) -> Vec<u8> {
        hello::encode_phone_hello_for("token-1", prompt.request.clone()).expect("encodes")
    }

    #[test]
    fn a_prompt_with_pictures_announces_each_and_sends_it_after_the_ack() {
        let prompt = two_pictures_prompt();
        let HubRequest::AgentPromptV2 { text, images, .. } = &prompt.request else {
            panic!("a prompt with pictures");
        };
        assert_eq!(text, "look");
        let [png, jpeg] = two_pictures();
        assert_eq!(
            images,
            &vec![
                PromptImageHeader {
                    media_type: "image/png".to_string(),
                    bytes: png.len() as u64,
                },
                PromptImageHeader {
                    media_type: "image/jpeg".to_string(),
                    bytes: jpeg.len() as u64,
                },
            ]
        );
        let answer = HubAgentPromptResult::written("terminal-1", "record-1");
        let mut incoming = ack();
        incoming.extend(conversation::encode_prompt(&answer).expect("encodes"));
        let mut stream = Duplex::new(incoming, End::Dropped);
        assert_eq!(
            prompt.send_on(&mut stream, "token-1").expect("an answer"),
            answer
        );

        let mut written = stream.written.as_slice();
        let sent = hello::read_hello(&mut written).expect("a greeting");
        assert!(sent.removal_notice);
        assert!(matches!(sent.request, HubRequest::AgentPromptV2 { .. }));
        for expected in two_pictures() {
            let limit = usize::try_from(MAX_PROMPT_IMAGE_BYTES).expect("fits");
            let frame = dure_hub_protocol::frame::read_bytes(&mut written, limit).expect("a frame");
            assert_eq!(frame, expected);
        }
        assert!(written.is_empty(), "nothing after the pictures");
    }

    #[test]
    fn pictures_need_no_words_and_a_prompt_alone_stays_the_first_kind() {
        let prompt = prompt_request(with_pictures(
            "  ",
            vec![picture("image/gif", &test_pictures::gif(2, 2))],
        ))
        .expect("pictures alone");
        let HubRequest::AgentPromptV2 { text, .. } = prompt.request else {
            panic!("a prompt with pictures");
        };
        assert_eq!(text, "");
        assert!(matches!(
            prompt_request_for("hello"),
            HubRequest::AgentPromptV1 { .. }
        ));
    }

    /// What the desktop would refuse for its shape never leaves the phone.
    #[test]
    fn pictures_the_desktop_would_refuse_are_refused_here() {
        let png = test_pictures::png(4, 3);
        let limit = usize::try_from(MAX_PROMPT_IMAGE_BYTES).expect("fits");
        let mut over = test_pictures::png(4, 3);
        over.resize(limit + 1, 0);
        // Its base64 is longer than any picture's within the limit: refused
        // before it is decoded.
        let mut longer = test_pictures::png(4, 3);
        longer.resize(limit + 3, 0);
        let mut unstated = b"\x89PNG\r\n\x1a\n".to_vec();
        unstated.resize(64, 0);
        let cases: [(&str, Vec<PromptPicture>); 9] = [
            (
                "more than five",
                (0..=MAX_PROMPT_IMAGES)
                    .map(|_| picture("image/png", &png))
                    .collect(),
            ),
            ("a type no client draws", vec![picture("image/heic", &png)]),
            ("bytes of another type", vec![picture("image/jpeg", &png)]),
            ("over the size limit", vec![picture("image/png", &over)]),
            ("too long to decode", vec![picture("image/png", &longer)]),
            (
                "past the pixel cap",
                vec![picture("image/png", &test_pictures::png(8_000, 6_000))],
            ),
            (
                "no size in its header",
                vec![picture("image/png", &unstated)],
            ),
            ("empty", vec![picture("image/png", &[])]),
            (
                "not base64",
                vec![PromptPicture {
                    media_type: "image/png".to_string(),
                    data_b64: "not base64!".to_string(),
                }],
            ),
        ];
        for (case, pictures) in cases {
            let refused = prompt_request(with_pictures("look", pictures))
                .map(|_| ())
                .expect_err(case);
            assert_eq!(refused.state, AgentPromptState::Refused, "{case}");
            assert_eq!(
                refused.code,
                Some(ConversationRefusal::InvalidRequest),
                "{case}"
            );
        }
        let refused = prompt_request(with_pictures("bell\u{7}", vec![picture("image/png", &png)]))
            .map(|_| ())
            .expect_err("words the desktop refuses");
        assert_eq!(refused.code, Some(ConversationRefusal::InvalidRequest));
    }

    /// The desktop holds every picture before it writes the prompt: until the
    /// last one is handed to the connection, nothing can have been written,
    /// and no picture goes before the ack.
    #[test]
    fn every_failure_before_the_last_picture_is_out_was_not_sent() {
        let half_ack = ack()[..3].to_vec();
        // A clean close before the ack is how a computer says it removed
        // this phone, as for every other question.
        let cases: [(&str, Vec<u8>, End, &str); 4] = [
            (
                "closed before the ack",
                Vec::new(),
                End::Closed,
                "hub_refused",
            ),
            (
                "dropped before the ack",
                Vec::new(),
                End::Dropped,
                "hub_unreachable",
            ),
            (
                "silent before the ack",
                Vec::new(),
                End::TimedOut,
                "hub_unreachable",
            ),
            (
                "cut inside the ack",
                half_ack,
                End::Dropped,
                "hub_unreachable",
            ),
        ];
        for (case, incoming, end, code) in cases {
            let prompt = two_pictures_prompt();
            let greeting = greeting_of(&prompt);
            let mut stream = Duplex::new(incoming, end);
            let error = prompt
                .send_on(&mut stream, "token-1")
                .map(|_| ())
                .expect_err(case);
            assert_eq!(error.code, code, "{case}");
            assert_eq!(stream.written, greeting, "{case}: the greeting alone");
        }

        /// Takes `budget` bytes, then refuses the rest.
        struct Breaks {
            incoming: Cursor<Vec<u8>>,
            budget: usize,
        }
        impl Read for Breaks {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.incoming.read(buffer)
            }
        }
        impl Write for Breaks {
            fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
                if self.budget == 0 {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                let taken = buffer.len().min(self.budget);
                self.budget -= taken;
                Ok(taken)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let [png, jpeg] = two_pictures();
        let greeting = greeting_of(&two_pictures_prompt()).len();
        for (case, budget) in [
            ("in the first picture", greeting + 2),
            (
                "in the last picture",
                greeting + 4 + png.len() + 4 + jpeg.len() / 2,
            ),
        ] {
            let mut stream = Breaks {
                incoming: Cursor::new(ack()),
                budget,
            };
            let error = two_pictures_prompt()
                .send_on(&mut stream, "token-1")
                .map(|_| ())
                .expect_err(case);
            assert_eq!(error.code, "hub_unreachable", "{case}");
        }
    }

    /// Once the last picture is out, the desktop may write the prompt.
    #[test]
    fn a_lost_answer_after_the_pictures_is_unknown() {
        for (case, end) in [
            ("closed", End::Closed),
            ("dropped", End::Dropped),
            ("silent", End::TimedOut),
        ] {
            let mut stream = Duplex::new(ack(), end);
            let read = two_pictures_prompt()
                .send_on(&mut stream, "token-1")
                .unwrap_or_else(|error| panic!("{case}: an error ({})", error.code));
            assert_eq!(read.state, AgentPromptState::Unknown, "{case}");
        }
    }

    #[test]
    fn person_views_defaults_to_false_and_requires_the_app_in_front() {
        let omitted_timeline: AgentChatTimelineInput =
            serde_json::from_value(serde_json::json!({ "boxId": "b", "agentId": "a" }))
                .expect("reads");
        assert!(!omitted_timeline.person_views);

        let omitted_transcript: TranscriptInput = serde_json::from_value(serde_json::json!({
            "boxId": "b",
            "workspaceId": "w",
            "sessionId": "s",
        }))
        .expect("reads");
        assert!(!omitted_transcript.person_views);

        for flag in [true, false] {
            let timeline: AgentChatTimelineInput = serde_json::from_value(serde_json::json!({
                "boxId": "b",
                "agentId": "a",
                "personViews": flag,
            }))
            .expect("reads");
            assert_eq!(timeline.person_views, flag);

            let transcript: TranscriptInput = serde_json::from_value(serde_json::json!({
                "boxId": "b",
                "workspaceId": "w",
                "sessionId": "s",
                "personViews": flag,
            }))
            .expect("reads");
            assert_eq!(transcript.person_views, flag);
        }

        for (requested, app_in_front, expected) in [
            (false, false, false),
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            let timeline = agent_chat_timeline_request_from(
                AgentChatTimelineInput {
                    target: AgentChatTarget {
                        box_id: "b".into(),
                        agent_id: "a".into(),
                    },
                    before: None,
                    limit: Some(60),
                    person_views: requested,
                },
                app_in_front,
            );
            assert!(matches!(
                timeline,
                HubRequest::AgentChatTimelineV1 { person_views: Some(got), .. } if got == expected
            ));

            let transcript = transcript_request_from(
                TranscriptInput {
                    box_id: "b".into(),
                    workspace_id: "w".into(),
                    session_id: "s".into(),
                    limit: Some(50),
                    after: None,
                    person_views: requested,
                },
                app_in_front,
            );
            assert!(matches!(
                transcript,
                HubRequest::ConversationTranscriptV1 { person_views: Some(got), .. } if got == expected
            ));
        }
    }
}
