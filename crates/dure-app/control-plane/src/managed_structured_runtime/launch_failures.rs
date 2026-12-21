//! What a conversation's runtimes failed at of late, and what that holds
//! back (#3099):
//! - New runtimes that failed to start in a row. Each one reads the Chat's
//!   history again, and one that cannot be read never starts: recovery
//!   replaced it every few minutes for good, and what waited for the Chat
//!   never sent. After [`MAX_FAILED_STARTS`] the conversation gets none for
//!   [`FAILED_STARTS_HOLD`], and its session reads as ended.
//! - Attaches to a running provider that answered with a refusal. Stopping
//!   it for that cut its turn and ended the commands it started, which Dure
//!   can't read (#3100): it keeps running for [`FAILED_ATTACH_KEEP`] since
//!   the first, while recovery attaches again.

use std::collections::BTreeMap;
use std::sync::Mutex;

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMutationV1, AgentTimelineStore,
};
use tokio::time::{Duration, Instant};

use crate::agent_conversation::AgentConversationService;

/// New runtimes in a row that may fail to start before the conversation gets
/// no more for [`FAILED_STARTS_HOLD`].
const MAX_FAILED_STARTS: u32 = 3;

/// How long a conversation whose new runtimes stopped starting gets none,
/// whoever asks. A backend that starts, as an update's, tries again at once.
/// The desktop says until when and holds Resume as long, from the session's
/// end row (`STARTS_FAILED_HOLD_MS` in `lifecycleRowPresentation.ts`).
const FAILED_STARTS_HOLD: Duration = Duration::from_secs(30 * 60);

/// How long a running provider keeps running while its attaches are
/// refused. One that still refuses after this is replaced, as one that never
/// answers is at once (#2512).
const FAILED_ATTACH_KEEP: Duration = Duration::from_secs(15 * 60);

/// The reason the session row gives once a conversation's new runtimes
/// stopped starting.
pub(crate) const STARTS_FAILED_REASON: &str = "runtime_start_failed";

#[derive(Default)]
pub(super) struct LaunchFailures {
    starts: Mutex<BTreeMap<AgentInteractionSessionIdV1, FailedStarts>>,
    /// The running provider, by its runtime generation, whose attaches were
    /// refused, and since when.
    attaches: Mutex<BTreeMap<AgentInteractionSessionIdV1, (String, Instant)>>,
}

#[derive(Clone, Copy)]
struct FailedStarts {
    count: u32,
    last: Instant,
}

impl FailedStarts {
    fn held(&self, now: Instant) -> bool {
        self.count >= MAX_FAILED_STARTS && now.duration_since(self.last) < FAILED_STARTS_HOLD
    }
}

impl LaunchFailures {
    /// Counts a new runtime of `session` that failed to start. True once it
    /// is the [`MAX_FAILED_STARTS`]th in a row: the conversation is held.
    pub(super) fn start_failed(&self, session: &AgentInteractionSessionIdV1) -> bool {
        let Ok(mut starts) = self.starts.lock() else {
            return false;
        };
        let now = Instant::now();
        let failed = starts.entry(session.clone()).or_insert(FailedStarts {
            count: 0,
            last: now,
        });
        // A hold that ended starts a new count.
        if failed.count >= MAX_FAILED_STARTS {
            failed.count = 0;
        }
        failed.count += 1;
        failed.last = now;
        failed.count >= MAX_FAILED_STARTS
    }

    /// Whether no new runtime of `session` starts now.
    pub(super) fn held(&self, session: &AgentInteractionSessionIdV1) -> bool {
        self.starts.lock().is_ok_and(|starts| {
            starts
                .get(session)
                .is_some_and(|failed| failed.held(Instant::now()))
        })
    }

    /// An attach to `session`'s running provider of runtime `generation`
    /// was refused. True while it keeps running: for [`FAILED_ATTACH_KEEP`]
    /// since its first refused attach.
    pub(super) fn keeps_running(
        &self,
        session: &AgentInteractionSessionIdV1,
        generation: &str,
    ) -> bool {
        let Ok(mut attaches) = self.attaches.lock() else {
            return false;
        };
        let now = Instant::now();
        let (kept, since) = attaches
            .entry(session.clone())
            .or_insert_with(|| (generation.to_owned(), now));
        if kept != generation {
            *kept = generation.to_owned();
            *since = now;
        }
        now.duration_since(*since) < FAILED_ATTACH_KEEP
    }

    /// A runtime of `session` started or was attached.
    pub(super) fn ready(&self, session: &AgentInteractionSessionIdV1) {
        if let Ok(mut starts) = self.starts.lock() {
            starts.remove(session);
        }
        if let Ok(mut attaches) = self.attaches.lock() {
            attaches.remove(session);
        }
    }
}

/// Ends `binding`'s session in its conversation, as a provider that exited
/// does: the conversation no longer reads as working, and what waits for it
/// stays, as for any session that ended, until a runtime starts.
pub(super) async fn record_session_ended<S>(
    service: &AgentConversationService<S>,
    binding: &AgentInteractionBindingV1,
) where
    S: AgentTimelineStore + 'static,
{
    let Ok(cursor) = service
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
    else {
        return;
    };
    let Ok(at) = super::now_ms() else {
        return;
    };
    let Ok(item_id) = AgentTimelineItemIdV1::new(format!(
        "starts-failed-{}-{}",
        binding.runtime.runtime_generation, cursor.committed_through_sequence,
    )) else {
        return;
    };
    let _ = service
        .commit_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: cursor.committed_through_sequence + 1,
            },
            source_fingerprint: STARTS_FAILED_REASON.into(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id,
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(
                            serde_json::json!({ "reason": STARTS_FAILED_REASON }).to_string(),
                        ),
                    },
                    created_at_ms: at,
                },
            }],
            recorded_at_ms: at,
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_third_failed_start_in_a_row_holds_the_conversation_for_a_while() {
        let failures = LaunchFailures::default();
        let session = AgentInteractionSessionIdV1::new("conversation-held").unwrap();

        assert!(!failures.start_failed(&session));
        assert!(!failures.start_failed(&session));
        assert!(!failures.held(&session));
        assert!(failures.start_failed(&session));
        assert!(failures.held(&session));
        tokio::time::advance(FAILED_STARTS_HOLD / 2).await;
        assert!(failures.held(&session));
        tokio::time::advance(FAILED_STARTS_HOLD / 2).await;
        assert!(!failures.held(&session));

        // After the hold, a new count begins.
        assert!(!failures.start_failed(&session));
        assert!(!failures.held(&session));

        // One that starts forgets the count.
        failures.start_failed(&session);
        failures.ready(&session);
        assert!(!failures.start_failed(&session));
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_running_provider_keeps_running_for_a_while_from_its_first_refusal() {
        let failures = LaunchFailures::default();
        let session = AgentInteractionSessionIdV1::new("conversation-kept").unwrap();

        assert!(failures.keeps_running(&session, "runtime-1"));
        tokio::time::advance(FAILED_ATTACH_KEEP / 2).await;
        assert!(failures.keeps_running(&session, "runtime-1"));
        tokio::time::advance(FAILED_ATTACH_KEEP / 2).await;
        assert!(!failures.keeps_running(&session, "runtime-1"));

        // Another runtime, or one attached since, starts its own time.
        assert!(failures.keeps_running(&session, "runtime-2"));
        tokio::time::advance(FAILED_ATTACH_KEEP).await;
        failures.ready(&session);
        assert!(failures.keeps_running(&session, "runtime-2"));
    }
}
