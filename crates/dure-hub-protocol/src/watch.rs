//! Being told, while the phone shows something, that it changed.
//!
//! A watch is one stream the phone holds open while a screen is shown. The
//! desktop writes one frame per signal and nothing else: no frame carries
//! what changed, so a watch adds nothing to what crosses, and the phone
//! reads the screen's document again with its own request, exactly as a poll
//! would. The phone keeps its interval as the fallback.
//!
//! Each document that offers a watch has its own request and its own frame,
//! so the frame carries that document's version and refusal codes: a chat-owned
//! agent's conversation (`agent_chat`, `AgentChatWatchV1`) and a terminal
//! agent's transcript (`conversation`, `ConversationWatchV1`). The signal is
//! this one.

use serde::{Deserialize, Serialize};

/// One watch frame's limit. It never carries conversation text.
pub const MAX_WATCH_EVENT_BYTES: usize = 4 * 1024;

/// What one frame of a watch says.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WatchSignal {
    /// The watch is open, and every change from here on is told. Read once
    /// now: a change between the last read and this point is told by nothing
    /// else.
    Watching,
    /// It changed: read it again.
    Changed,
    /// Nothing changed for a while. Written so a phone that left is noticed
    /// and the desktop lets go of what it watches, and so the phone can tell a
    /// quiet watch from a lost one.
    Quiet,
    /// The watch could not open. The frame's `code` says why; the stream ends.
    Refused,
    /// A signal a later desktop writes. Reading again is always safe.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_a_later_desktop_adds_reads_as_unknown() {
        let signal: WatchSignal = serde_json::from_value(serde_json::json!("rewound")).unwrap();
        assert_eq!(signal, WatchSignal::Unknown);
        assert_eq!(
            serde_json::to_value(WatchSignal::Watching).unwrap(),
            serde_json::json!("watching")
        );
    }
}
