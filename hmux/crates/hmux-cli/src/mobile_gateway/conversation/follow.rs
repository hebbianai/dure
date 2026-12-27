//! A paired phone follows one agent's transcript on this box while its chat
//! is shown and the agent works (`conversation_follow`, #2006).
//!
//! The desktop hub tells a phone only *that* a transcript grew, and the phone
//! reads it with its cursor. Over SSH every read is a new exec channel, so
//! this stream carries the reads themselves: one exec channel for the turn,
//! each document the answer a transcript request would get for the cursor of
//! the document before it (the first, for the phone's `after`), so it resumes
//! from the phone's offset and reads only what was appended.
//!
//! # Who decides what
//!
//! - **The session** is the exact fence the phone listed, checked as for a
//!   transcript ([`super::observe`]), once to start and once per document.
//! - **What is followed** is the observed conversation's transcript, through
//!   the process's one follow registry, by the rule the desktop hub follows
//!   by (`dure_hub_conversation::follow_observed`).
//! - **The pace** is every watch's (`dure_hub_protocol::watch::serve`, at
//!   `FOLLOW_PACE`): at most one answer a second, and `quiet` after eight
//!   silent seconds, so a phone that left is noticed on the next write.
//! - **What each document says, and when the stream stops**, is
//!   `dure_hub_conversation::FollowedStream`'s rule: it goes on only while
//!   the Host reports the agent working on the followed conversation, so it
//!   ends within one quiet interval of the turn even if the phone never lets
//!   go.
//!
//! A read, like the transcript: no forced-command gate.

use super::{
    ConversationTranscriptRequest, RequestRefusal, SessionRefusal, observe,
    read_this_users_transcript, session_refusal, this_servers_attachments,
    this_servers_entry_reads, this_users_transcript,
};
use dure_hub_conversation::{
    FOLLOW_PACE, FollowedStream, ObservedAgent, follow_observed, transcript_answer,
};
use dure_hub_protocol::conversation::{
    ConversationFollowEvent, ConversationRefusal, HubConversationTranscriptResult,
    TranscriptOutcome,
};
use dure_hub_protocol::watch::{self, WatchSignal};
use dure_provider_transcript::{ActivityPage, ProviderConversationActivity};
use hmux_client::LocalSessionCatalog;
use hmux_host::local_protocol::FrameLimits;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

/// Serve one `conversation_follow` stream into `output` until the follow
/// ends, the stream's rule stops it, or a write finds the phone gone.
///
/// `Err` is the gateway's own typed refusal (an unusable or out-of-scope
/// request), before anything was written; everything about the session is a
/// document on the stream.
pub(in crate::mobile_gateway) fn conversation_follow<W: Write>(
    catalog: &LocalSessionCatalog,
    request: &ConversationTranscriptRequest,
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
    output: &mut W,
) -> Result<(), RequestRefusal> {
    let observe_session = || {
        observe(
            catalog,
            "conversation follow",
            &request.expected_fence,
            &[],
            pinned_session,
            pinned_workspace,
        )
    };
    let first = observe_session()?;
    let started = first
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|observed| follow_observed(observed, this_users_transcript));
    let (conversation, follow) = match started {
        Ok(started) => started,
        Err((code, detail)) => {
            let _ = write_event(
                output,
                &ConversationFollowEvent::answered(
                    WatchSignal::Watching,
                    HubConversationTranscriptResult::refused(code, detail),
                ),
            );
            return Ok(());
        }
    };
    // The request was admitted once: a later refusal of it is the session's,
    // and ends the stream like one.
    let observe_now = || -> Result<ObservedAgent, SessionRefusal> {
        observe_session().unwrap_or_else(|(refusal, _)| {
            Err(session_refusal(
                ConversationRefusal::Unavailable,
                refusal.message,
            ))
        })
    };
    let mut first = Some(first);
    let attachments = this_servers_attachments();
    let max_answer_bytes =
        FrameLimits::default().max_frame_bytes - ConversationFollowEvent::ENVELOPE_BYTES;
    let mut stream = FollowedStream::new(conversation, request.after.clone());
    let mut last_write = Instant::now();
    watch::serve_where_told(&follow, FOLLOW_PACE, |signal| {
        let observed = first.take().unwrap_or_else(&observe_now);
        let mut repeated = false;
        let step = stream.step(
            observed.as_ref().map_err(Clone::clone),
            signal,
            |observed, after| {
                let answer = transcript_answer(
                    observed,
                    request.limit,
                    after,
                    max_answer_bytes,
                    this_servers_entry_reads(attachments.as_deref()),
                    read_followed(follow.path()),
                );
                repeated = answer.outcome == TranscriptOutcome::Unchanged
                    && answer.cursor.as_ref() == after;
                answer
            },
        );
        // A write can stop mid-line or already be in the previous read.
        // Skip the duplicate notification, but keep speaking even if writes
        // without progress keep the watch from ever ticking quiet.
        if signal == WatchSignal::Changed
            && step.goes_on
            && repeated
            && last_write.elapsed() < FOLLOW_PACE.quiet
        {
            return Ok(false);
        }
        write_event(output, &step.event)?;
        last_write = Instant::now();
        if step.goes_on {
            Ok(true)
        } else {
            Err(std::io::Error::other("the follow ended"))
        }
    });
    Ok(())
}

/// This user's transcript, with what was appended read from the file
/// followed at `path` rather than looked for again each second.
fn read_followed(
    path: &Path,
) -> impl FnMut(&str, &str, ActivityPage) -> Result<ProviderConversationActivity, String> + '_ {
    move |provider, conversation_id, page| match page {
        ActivityPage::After(_) => {
            dure_provider_transcript::activity_page_from_file(path, provider, conversation_id, page)
        }
        _ => read_this_users_transcript(provider, conversation_id, page),
    }
}

/// One document of the stream, as one gateway frame.
fn write_event<W: Write>(output: &mut W, event: &ConversationFollowEvent) -> std::io::Result<()> {
    super::super::write_gateway_document(output, event, "a followed transcript")
        .map_err(|error| std::io::Error::other(error.0))
}
