//! A phone that follows an agent's transcript while it works.
//!
//! Two sides follow one for a phone: the desktop hub, whose watch
//! (`ConversationWatchV1`) only says that the transcript grew, and a server's
//! `hmux mobile-gateway`, whose stream (`conversation_follow`) carries the
//! answers themselves, because over SSH every read is a new exec channel.
//! Both start the same way, and the gateway's stream goes on by one rule:
//!
//! - **What is followed** ([`follow_observed`]): the transcript of the
//!   conversation the Host observes, through the process's one follow
//!   registry (`dure_provider_transcript::follow`), at the file the side's
//!   own lookup finds.
//! - **What a stream writes** ([`FollowedStream`]): for each watch signal,
//!   the answer a transcript request would get for the previous answer's
//!   cursor, or `quiet` alone while the agent still works on the followed
//!   conversation. It goes on only while the Host reports the agent working
//!   on that conversation, so a stream never outlives its turn by more than
//!   one quiet interval, whether or not the phone lets go.

use crate::observed::ObservedAgent;
use dure_hub_protocol::conversation::{
    ConversationCursor, ConversationFollowEvent, ConversationRefusal,
    HubConversationTranscriptResult,
};
use dure_hub_protocol::watch::{WatchPace, WatchSignal};
use dure_provider_transcript::follow::{self, FollowError, FollowedConversation, PhoneFollow};
use std::path::PathBuf;
use std::time::Duration;

/// The pace a followed transcript is served at, by either side: the phone
/// hears of what was appended at most once a second, as the desktop's own
/// view reads it.
pub const FOLLOW_PACE: WatchPace = WatchPace {
    coalesce: Duration::from_secs(1),
    quiet: WatchPace::QUIET,
};

/// Why a phone's follow did not start, or its stream stopped, in the phone's
/// terms.
pub type FollowRefusal = (ConversationRefusal, String);

/// Start following the transcript of the conversation the Host observes,
/// at the file `find` finds for a provider and conversation id.
pub fn follow_observed(
    observed: &ObservedAgent,
    find: impl FnOnce(&str, &str) -> Result<PathBuf, String>,
) -> Result<(FollowedConversation, PhoneFollow), FollowRefusal> {
    let conversation = observed.conversation.as_ref().ok_or_else(|| {
        (
            ConversationRefusal::ConversationUnknown,
            "The agent has not reported its conversation yet".to_string(),
        )
    })?;
    let conversation = FollowedConversation {
        provider: conversation.provider_id.clone(),
        conversation_id: conversation.conversation_id.clone(),
    };
    follow::transcript_path(&conversation, find)
        .and_then(|path| follow::follow_for_phone(path, conversation.clone()))
        .map(|follow| (conversation, follow))
        .map_err(follow_refusal)
}

/// A follow that did not start, as the phone's refusal.
fn follow_refusal(error: FollowError) -> FollowRefusal {
    let code = match error.code {
        "transcript_follow_unsupported" => ConversationRefusal::UnsupportedRuntime,
        // Not written yet, for a new conversation: the phone watches again.
        "transcript_follow_not_found" => ConversationRefusal::TranscriptUnavailable,
        _ => ConversationRefusal::Unavailable,
    };
    (code, error.message)
}

/// One followed transcript's stream of answers: the conversation it follows
/// and the cursor of its newest answer, which the next one continues from.
pub struct FollowedStream {
    conversation: FollowedConversation,
    cursor: Option<ConversationCursor>,
}

/// What a stream writes for one signal, and whether it goes on after it.
#[derive(Debug, PartialEq, Eq)]
pub struct FollowStep {
    pub event: ConversationFollowEvent,
    pub goes_on: bool,
}

impl FollowedStream {
    /// A stream of `conversation` whose first answer continues from `after`,
    /// the phone's cursor.
    #[must_use]
    pub fn new(conversation: FollowedConversation, after: Option<ConversationCursor>) -> Self {
        Self {
            conversation,
            cursor: after,
        }
    }

    /// The document for `signal`, decided on one Host observation taken for
    /// it. `answer` answers a transcript request with a cursor, as the side
    /// answers one ([`crate::transcript_answer`]); it is asked for every
    /// signal but a `quiet` one while the agent still works on the followed
    /// conversation.
    pub fn step(
        &mut self,
        observed: Result<&ObservedAgent, FollowRefusal>,
        signal: WatchSignal,
        answer: impl FnOnce(
            &ObservedAgent,
            Option<&ConversationCursor>,
        ) -> HubConversationTranscriptResult,
    ) -> FollowStep {
        let observed = match observed {
            Ok(observed) => observed,
            Err((code, detail)) => {
                return FollowStep {
                    event: ConversationFollowEvent::answered(
                        signal,
                        HubConversationTranscriptResult::refused(code, detail),
                    ),
                    goes_on: false,
                };
            }
        };
        let follows = observed.conversation_ids()
            == Some((
                self.conversation.provider.as_str(),
                self.conversation.conversation_id.as_str(),
            ))
            && observed.runtime.is_some_and(|runtime| runtime.working);
        if signal == WatchSignal::Quiet && follows {
            return FollowStep {
                event: ConversationFollowEvent::quiet(),
                goes_on: true,
            };
        }
        let answer = answer(observed, self.cursor.as_ref());
        if let Some(cursor) = &answer.cursor {
            self.cursor = Some(cursor.clone());
        }
        // A quiet tick that found the turn over answers what it found.
        let signal = if signal == WatchSignal::Quiet {
            WatchSignal::Changed
        } else {
            signal
        };
        let event = ConversationFollowEvent::answered(signal, answer);
        let goes_on = follows && event.signal != WatchSignal::Refused;
        FollowStep { event, goes_on }
    }
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
