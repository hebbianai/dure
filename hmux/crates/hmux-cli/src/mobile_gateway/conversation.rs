//! A paired phone reads one agent session's conversation from this box.
//!
//! The phone's Chat for a session on this server, with no desktop in the
//! path: the desktop hub answers the same questions for its own sessions
//! (`src-tauri/src/hub/conversation.rs`), and this answers them here in the
//! same `dure_hub_protocol::conversation` shape, so the phone draws both
//! alike. Two questions: the transcript, and one image a message of it names.
//!
//! # Who decides what
//!
//! - **Which session** is the exact fence the phone listed. A Host that was
//!   replaced since is a changed identity, never a neighbour's conversation.
//! - **Which conversation, and whether a turn moved** come from the Host,
//!   captured in one bounded inspection: the provider conversation identity
//!   and the agent runtime state of the current terminal epoch. The phone
//!   names a session, never a file or a conversation.
//! - **The transcript** is read with the reader the desktop uses
//!   (`dure-provider-transcript`), from the provider's default state root and
//!   Dure's account profiles under this user's home. Its entries name the
//!   images the person attached, by reference, and its answers are the
//!   reader's own (`dure_provider_transcript::hub`), as on the desktop.
//! - **A message's images** are read from the conversation the Host observes
//!   now, and only when it is the one the phone's transcript answer was
//!   from: a record's place means nothing in another transcript. Only the
//!   person's own message is read, once for all of its images, each bounded
//!   to what one image answer carries, and written as one document each, in
//!   order ([`write_images`]). So a message's thumbnails cost one gateway
//!   process, one Host inspection and one read of its record.
//! - **`unchanged`** is decided by [`ConversationCursor::same_turns_as`], the
//!   hub's own rule, and only while the Host reports runtime state; then the
//!   provider file is not read at all.
//!
//! The rules that decide on a Host observation (`ObservedAgent`,
//! `transcript_answer`, `health_refusal`, `serves_conversation`) are
//! `dure-hub-conversation`'s, which the desktop hub answers by too, applied
//! to this box's Host. They answer refusals the chat already knows; this
//! module adds none. This box reads the transcript whole, so its answers name
//! no position to read on from, and are fitted to one gateway frame.
//!
//! # Why no forced-command gate
//!
//! A read, like the listing and the source-control status: no fence is
//! claimed, nothing is written, and the key that sends it may already watch
//! the same agent's terminal.

use super::{GatewayRefusal, local_fence, validate_gateway_identifier};
use dure_hub_conversation::{
    ObservedAgent, health_refusal, serves_conversation, transcript_answer,
};
use dure_hub_protocol::conversation::{
    ConversationCursor, ConversationRefusal, HubConversationImageResult,
    HubConversationTranscriptResult, MAX_IMAGE_RESULT_BYTES,
};
use dure_provider_transcript::{
    ActivityPage, ProviderConversationActivity, TranscriptImage, TranscriptRoots, hub,
};
use hmux_client::{LocalSessionCatalog, SessionSelector};
use hmux_host::local_protocol::{ErrorCode, FrameLimits, RetryPosture, SessionFence};
use std::path::PathBuf;

pub(super) type ConversationTranscriptRequest =
    hmux_ssh_transport::conversation::ConversationTranscriptRequest<ConversationCursor>;
pub(super) use hmux_ssh_transport::conversation::ConversationImagesRequest;

/// What a message's images request is answered with: the record's images,
/// each in its place, or why there are none.
pub(super) type ImagesAnswer = Result<Vec<Option<TranscriptImage>>, HubConversationImageResult>;

/// A refusal about the session itself, which the answer carries.
type SessionRefusal = (ConversationRefusal, String);

/// The gateway's own typed refusal: an unusable or out-of-scope request.
type RequestRefusal = (GatewayRefusal, RetryPosture);

fn session_refusal(code: ConversationRefusal, detail: impl Into<String>) -> SessionRefusal {
    (code, detail.into())
}

/// What the Host observes of the session a request names, in one bounded
/// handshake, once the request is in this gateway's scope and names a
/// managed Claude Code or Codex agent whose process is still the one the
/// phone listed. `what` names the request in a refusal.
///
/// `Err` is the gateway's own refusal; `Ok(Err)` is about the session, and
/// the answer carries it.
fn observe(
    catalog: &LocalSessionCatalog,
    what: &str,
    expected: &SessionFence,
    identifiers: &[(&str, &str)],
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
) -> Result<Result<ObservedAgent, SessionRefusal>, RequestRefusal> {
    for (label, value) in [
        ("session id", expected.session_id.as_str()),
        ("workspace id", expected.workspace_id.as_str()),
        ("runner principal", expected.runner_principal.as_str()),
        ("runner instance", expected.runner_instance.as_str()),
        ("host instance id", expected.host_instance_id.as_str()),
        ("terminal epoch", expected.terminal_epoch.as_str()),
    ]
    .iter()
    .chain(identifiers)
    {
        if validate_gateway_identifier(label, value, 256).is_err() {
            return Err((
                GatewayRefusal::new(
                    ErrorCode::IdentityMismatch,
                    format!("the {what} {label} is invalid"),
                ),
                RetryPosture::Never,
            ));
        }
    }
    if pinned_session.is_some_and(|pinned| pinned != expected.session_id)
        || pinned_workspace.is_some_and(|pinned| pinned != expected.workspace_id)
    {
        return Err((
            GatewayRefusal::new(
                ErrorCode::AuthorizationDenied,
                format!("the {what} request is outside this gateway's pinned scope"),
            ),
            RetryPosture::Never,
        ));
    }
    let descriptor = match catalog.find(&SessionSelector::new(
        &expected.session_id,
        Some(expected.workspace_id.clone()),
    )) {
        Ok(descriptor) => descriptor,
        Err(error) if error.is_session_absent() => {
            return Ok(Err(session_refusal(
                ConversationRefusal::SessionNotFound,
                "This server serves no such session",
            )));
        }
        Err(error) => {
            return Ok(Err(session_refusal(
                ConversationRefusal::Unavailable,
                format!("Could not find the session ({})", error.code()),
            )));
        }
    };
    let Ok(local) = local_fence(&descriptor) else {
        return Ok(Err(session_refusal(
            ConversationRefusal::Unavailable,
            "The session reported an unreadable generation",
        )));
    };
    if expected.ensure_matches(&local).is_err() {
        return Ok(Err(session_refusal(
            ConversationRefusal::IdentityChanged,
            "The agent's process changed. Read the conversation again",
        )));
    }
    if !serves_conversation(&descriptor.session_class, &descriptor.provider_id) {
        return Ok(Err(session_refusal(
            ConversationRefusal::UnsupportedRuntime,
            "This session is not a Claude Code or Codex agent",
        )));
    }
    let inspection = hmux_client::inspect_local_session(catalog, descriptor);
    if let Some((code, detail)) = health_refusal(inspection.health) {
        return Ok(Err(session_refusal(code, detail)));
    }
    Ok(Ok(ObservedAgent::from_host(
        &inspection.descriptor.terminal_epoch,
        inspection.provider_conversation_identity.as_deref(),
        inspection.agent_runtime_state.as_ref(),
    )))
}

/// Serve one conversation transcript request.
///
/// `Err` is the gateway's own typed refusal (an unusable or out-of-scope
/// request); everything about the session itself is an answer.
pub(super) fn conversation_transcript(
    catalog: &LocalSessionCatalog,
    request: &ConversationTranscriptRequest,
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
) -> Result<HubConversationTranscriptResult, RequestRefusal> {
    // The one bounded handshake that tells whether a turn moved. When nothing
    // did, it is the whole cost of the answer.
    Ok(
        match observe(
            catalog,
            "conversation transcript",
            &request.expected_fence,
            &[],
            pinned_session,
            pinned_workspace,
        )? {
            Ok(observed) => transcript_answer(
                &observed,
                request.limit,
                request.after.as_ref(),
                FrameLimits::default().max_frame_bytes,
                // A server reads no pictures attached as files yet (#1749).
                None,
                read_this_users_transcript,
            ),
            Err((code, detail)) => HubConversationTranscriptResult::refused(code, detail),
        },
    )
}

/// Serve one message's images request: the images of the person's message
/// whose record starts at byte `record`, from the conversation the request
/// expects.
///
/// `Err` is the gateway's own typed refusal, as for the transcript.
pub(super) fn conversation_images(
    catalog: &LocalSessionCatalog,
    request: &ConversationImagesRequest,
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
) -> Result<ImagesAnswer, RequestRefusal> {
    let observed = match observe(
        catalog,
        "conversation images",
        &request.expected_fence,
        &[("conversation id", &request.expected_conversation_id)],
        pinned_session,
        pinned_workspace,
    )? {
        Ok(observed) => observed,
        Err((code, detail)) => return Ok(Err(HubConversationImageResult::refused(code, detail))),
    };
    Ok(hub::record_images(
        observed.conversation_ids(),
        &request.expected_conversation_id,
        |provider, conversation_id| {
            let (roots, profiles) = this_users_state(provider)?;
            let path = dure_provider_transcript::newest_conversation_file(
                &roots,
                &profiles,
                provider,
                conversation_id,
            )?;
            hub::read_record_images(&path, provider, request.record)
        },
    ))
}

/// Write the answer: one document per place of the record's images, in
/// order, each within one image answer's bound, or the one refusal. Each
/// document is made as it is written, so one image is copied at a time. A
/// record that holds no images still answers, that it holds none to show.
pub(super) fn write_images<W: std::io::Write>(
    output: &mut W,
    answer: &ImagesAnswer,
) -> Result<(), crate::CliError> {
    let write = |output: &mut W, document: &HubConversationImageResult| {
        super::write_gateway_document_within(
            output,
            document,
            "a conversation image",
            MAX_IMAGE_RESULT_BYTES,
        )
    };
    match answer {
        Ok(images) if !images.is_empty() => images
            .iter()
            .try_for_each(|place| write(output, &hub::place_answer(place.as_ref()))),
        Ok(_) => write(output, &HubConversationImageResult::unavailable()),
        Err(refused) => write(output, refused),
    }
}

/// The transcript as this user's providers keep it, read whole. Its answers
/// name no position, so only the newest page is ever asked for.
fn read_this_users_transcript(
    provider: &str,
    conversation_id: &str,
    page: ActivityPage,
) -> Result<ProviderConversationActivity, String> {
    if page != ActivityPage::Newest {
        return Err("this server reads the transcript whole".to_string());
    }
    let (roots, profiles) = this_users_state(provider)?;
    dure_provider_transcript::read_newest(&roots, &profiles, provider, conversation_id)
        .map(ProviderConversationActivity::from)
}

/// Where this user's providers keep their conversations: the default state
/// roots (honouring `CLAUDE_CONFIG_DIR` and `CODEX_HOME` as the providers do)
/// and the provider's Dure account profiles, owned by this effective user.
fn this_users_state(provider: &str) -> Result<(TranscriptRoots, Vec<PathBuf>), String> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "this server's account has no home directory".to_string())?;
    let roots = TranscriptRoots::resolve(&home, |name| std::env::var_os(name));
    let profiles =
        dure_provider_transcript::account_profile_directories(&home, provider, owned_by_this_user);
    Ok((roots, profiles))
}

#[cfg(unix)]
fn owned_by_this_user(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid takes no arguments and only reads process identity.
    metadata.uid() == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn owned_by_this_user(_metadata: &std::fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_conversation::ObservedConversation;
    use dure_hub_protocol::conversation::{
        ImageOutcome, MAX_CONVERSATION_IMAGE_BYTES, MAX_ENTRY_IMAGES, MAX_ENTRY_TEXT_BYTES,
    };
    use dure_provider_transcript::{
        ConversationTurnRole, NewerCursor, ProviderConversationTranscript, ProviderTranscriptEntry,
    };

    fn transcript(texts: &[&str]) -> ProviderConversationTranscript {
        ProviderConversationTranscript {
            schema_version: 1,
            provider: "claude".into(),
            conversation_id: "conversation-1".into(),
            history_complete: true,
            final_response: texts.last().map(|text| (*text).to_string()),
            entries: texts
                .iter()
                .map(|text| {
                    ProviderTranscriptEntry::new(
                        ConversationTurnRole::Agent,
                        (*text).to_string(),
                        Vec::new(),
                    )
                })
                .collect(),
        }
    }

    /// What the phone reads back from what was written.
    fn read_back(written: &[u8]) -> Vec<HubConversationImageResult> {
        hmux_ssh_transport::conversation::read_images(
            &mut &written[..],
            &hmux_ssh_transport::conversation::ImagesAnswerLimits {
                document_bytes: MAX_IMAGE_RESULT_BYTES,
                documents: MAX_ENTRY_IMAGES,
                first_bytes_within: std::time::Duration::from_secs(1),
                idle: std::time::Duration::from_secs(1),
            },
        )
        .expect("the phone reads the answer")
    }

    /// One document per place of the record, in order; a refusal or a record
    /// with nothing to show still answers.
    #[test]
    fn a_messages_images_are_written_one_document_per_place() {
        let png = TranscriptImage {
            mime: "image/png".into(),
            data_b64: "iVBORw0KGgo=".into(),
        };
        let mut written = Vec::new();
        write_images(&mut written, &Ok(vec![Some(png), None])).unwrap();
        assert_eq!(
            read_back(&written),
            [
                HubConversationImageResult::image("image/png", "iVBORw0KGgo="),
                HubConversationImageResult::unavailable(),
            ]
        );

        let refused = HubConversationImageResult::refused(
            ConversationRefusal::IdentityChanged,
            "The agent is on another conversation now",
        );
        let mut written = Vec::new();
        write_images(&mut written, &Err(refused.clone())).unwrap();
        assert_eq!(read_back(&written), [refused]);

        let mut written = Vec::new();
        write_images(&mut written, &Ok(Vec::new())).unwrap();
        assert_eq!(read_back(&written)[0].outcome, ImageOutcome::Unavailable);
    }

    /// The largest image an answer carries is written in its own bound, which
    /// one ordinary gateway frame could not hold.
    #[test]
    fn the_largest_image_answer_fits_its_own_frame() {
        let largest = TranscriptImage {
            mime: "image/png".into(),
            data_b64: "A".repeat(
                usize::try_from(MAX_CONVERSATION_IMAGE_BYTES)
                    .unwrap()
                    .div_ceil(3)
                    * 4,
            ),
        };
        let document = hub::place_answer(Some(&largest));
        let mut written = Vec::new();
        assert!(super::super::write_gateway_document(&mut written, &document, "an image").is_err());
        write_images(&mut written, &Ok(vec![Some(largest), None])).unwrap();
        let read = read_back(&written);
        assert_eq!(read[0], document);
        assert_eq!(read[1].outcome, ImageOutcome::Unavailable);
    }

    #[test]
    fn the_answer_fits_the_gateways_frame() {
        let observed = ObservedAgent {
            terminal_epoch: "terminal-1".into(),
            conversation: Some(ObservedConversation {
                provider_id: "claude".into(),
                conversation_id: "conversation-1".into(),
                reported_by_provider: true,
            }),
            runtime: None,
        };
        let long = "\"".repeat(MAX_ENTRY_TEXT_BYTES);
        let texts: Vec<&str> = (0..100).map(|_| long.as_str()).collect();
        let answer = transcript_answer(
            &observed,
            None,
            None,
            FrameLimits::default().max_frame_bytes,
            None,
            |_, _, _| Ok(transcript(&texts).into()),
        );
        let mut written = Vec::new();
        super::super::write_gateway_document(&mut written, &answer, "conversation transcript")
            .expect("one gateway frame");
        assert!(!answer.entries.is_empty());
        assert!(!answer.history_complete);
    }

    /// This box names no position, so a page after one is refused before
    /// anything is read, and the answer reads the transcript whole.
    #[test]
    fn this_box_reads_the_transcript_only_whole() {
        for page in [
            ActivityPage::Before(4_096),
            ActivityPage::After(NewerCursor {
                offset: 4_096,
                file: "file-1".into(),
            }),
        ] {
            assert_eq!(
                read_this_users_transcript("claude", "conversation-1", page),
                Err("this server reads the transcript whole".to_string())
            );
        }
    }
}
