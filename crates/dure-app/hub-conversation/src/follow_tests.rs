//! A phone's follow: what starts it, and what a server's stream writes for
//! each signal.

use super::*;
use crate::test_support::{agent, identity, idle_agent, runtime};
use dure_hub_protocol::conversation::{TranscriptOutcome, TranscriptParts, TranscriptPosition};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, ProviderConversationIdentitySource,
};
use std::cell::RefCell;

fn working() -> ObservedAgent {
    agent(AgentRuntimeActivity::Working, AgentRuntimeAttention::None)
}

fn followed() -> FollowedConversation {
    FollowedConversation {
        provider: "claude".into(),
        conversation_id: "conversation-1".into(),
    }
}

fn cursor(offset: u64) -> ConversationCursor {
    ConversationCursor {
        terminal_epoch: "terminal-1".into(),
        conversation_id: "conversation-1".into(),
        turn_completed_count: 3,
        turn_open: true,
        runtime_revision: 12,
        transcript: Some(TranscriptPosition {
            offset,
            file: "file-1".into(),
        }),
    }
}

/// An answer that read to `offset`.
fn read_to(offset: u64) -> HubConversationTranscriptResult {
    HubConversationTranscriptResult::unchanged(
        "claude".into(),
        "conversation-1".into(),
        cursor(offset),
    )
}

/// Each step's answer reads on from the cursor of the answer before it, and
/// the first from the phone's: the stream resumes from the phone's offset.
#[test]
fn each_answer_continues_from_the_one_before() {
    let mut stream = FollowedStream::new(followed(), Some(cursor(10)));
    let asked = RefCell::new(Vec::new());
    let mut step = |signal, offset| {
        stream.step(Ok(&working()), signal, |_, after| {
            asked
                .borrow_mut()
                .push(after.and_then(|after| after.transcript.as_ref().map(|at| at.offset)));
            read_to(offset)
        })
    };
    let first = step(WatchSignal::Watching, 40);
    let second = step(WatchSignal::Changed, 90);
    assert_eq!(asked.into_inner(), [Some(10), Some(40)]);
    assert_eq!(first.event.signal, WatchSignal::Watching);
    assert_eq!(second.event.signal, WatchSignal::Changed);
    assert!(first.goes_on && second.goes_on);
    assert_eq!(second.event.answer, Some(read_to(90)));
}

/// While the agent works on the followed conversation, a quiet tick says only
/// that, and reads nothing.
#[test]
fn a_quiet_tick_while_the_agent_works_reads_nothing() {
    let mut stream = FollowedStream::new(followed(), Some(cursor(10)));
    let step = stream.step(Ok(&working()), WatchSignal::Quiet, |_, _| {
        panic!("a quiet tick reads nothing while the agent works")
    });
    assert_eq!(
        step,
        FollowStep {
            event: ConversationFollowEvent::quiet(),
            goes_on: true,
        }
    );
}

/// A quiet tick that finds the agent idle answers what it finds (the turn's
/// end, read from the stream's cursor) and ends the stream: a phone that
/// never lets go keeps it at most one quiet interval past the turn.
#[test]
fn a_quiet_tick_after_the_turn_answers_it_and_ends() {
    let mut stream = FollowedStream::new(followed(), Some(cursor(10)));
    let step = stream.step(Ok(&idle_agent()), WatchSignal::Quiet, |_, after| {
        assert_eq!(after, Some(&cursor(10)));
        read_to(55)
    });
    assert_eq!(step.event.signal, WatchSignal::Changed);
    assert_eq!(step.event.answer, Some(read_to(55)));
    assert!(!step.goes_on);
}

/// The agent moved to another conversation: the stream answers it (the
/// answer reads the new one whole) and ends, so the phone follows the new
/// one with a stream of its own.
#[test]
fn another_conversation_is_answered_once_and_ends_the_stream() {
    let mut stream = FollowedStream::new(followed(), Some(cursor(10)));
    let moved = ObservedAgent::from_host(
        "terminal-1",
        Some(&identity(
            "terminal-1",
            "conversation-2",
            ProviderConversationIdentitySource::ProviderEvent,
        )),
        Some(&runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        )),
    );
    let whole = HubConversationTranscriptResult::transcript_within(
        TranscriptParts {
            provider: "claude".into(),
            conversation_id: "conversation-2".into(),
            entries: Vec::new(),
            tools: Vec::new(),
            tool_results: Vec::new(),
            final_response: None,
            history_complete: true,
            cursor: cursor(0),
        },
        None,
        4_096,
    );
    let step = stream.step(Ok(&moved), WatchSignal::Changed, |_, _| whole.clone());
    assert_eq!(step.event.answer, Some(whole));
    assert!(!step.goes_on);
}

/// A Host that no longer serves the session, or an answer that is a
/// refusal, is told as `refused`, and the stream ends there.
#[test]
fn a_refusal_ends_the_stream() {
    let mut stream = FollowedStream::new(followed(), None);
    let gone = stream.step(
        Err((ConversationRefusal::IdentityChanged, "moved".into())),
        WatchSignal::Changed,
        |_, _| panic!("nothing is read for a Host that refused"),
    );
    assert_eq!(gone.event.signal, WatchSignal::Refused);
    assert_eq!(
        gone.event.answer.as_ref().map(|answer| answer.outcome),
        Some(TranscriptOutcome::Refused)
    );
    assert!(!gone.goes_on);

    let unreadable = stream.step(Ok(&working()), WatchSignal::Changed, |_, _| {
        HubConversationTranscriptResult::refused(ConversationRefusal::TranscriptUnavailable, "gone")
    });
    assert_eq!(unreadable.event.signal, WatchSignal::Refused);
    assert!(!unreadable.goes_on);
}

/// No conversation reported yet: nothing to follow, in the phone's terms.
#[test]
fn an_agent_with_no_conversation_has_nothing_to_follow() {
    let observed = ObservedAgent::from_host("terminal-1", None, None);
    let refusal = follow_observed(&observed, |_, _| panic!("nothing is looked up"))
        .err()
        .expect("refused");
    assert_eq!(refusal.0, ConversationRefusal::ConversationUnknown);
}

/// The observed conversation's file, found by the side's own lookup, is
/// followed through the one registry.
#[test]
fn the_observed_conversations_file_is_followed() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("conversation-1.jsonl");
    std::fs::write(&file, "{}\n").unwrap();
    let (conversation, follow) = follow_observed(&working(), |provider, conversation_id| {
        assert_eq!((provider, conversation_id), ("claude", "conversation-1"));
        Ok(file.clone())
    })
    .expect("follows");
    assert_eq!(conversation, followed());
    assert_eq!(
        follow::followed_path(conversation).as_deref(),
        Some(std::fs::canonicalize(&file).unwrap().as_path())
    );
    drop(follow);
}

#[test]
fn a_follow_that_did_not_start_says_why_in_the_phones_terms() {
    let code = |code| follow_refusal(FollowError::new(code, "message")).0;
    assert_eq!(
        code("transcript_follow_unsupported"),
        ConversationRefusal::UnsupportedRuntime
    );
    assert_eq!(
        code("transcript_follow_not_found"),
        ConversationRefusal::TranscriptUnavailable
    );
    assert_eq!(
        code("transcript_follow_capacity"),
        ConversationRefusal::Unavailable
    );
}
