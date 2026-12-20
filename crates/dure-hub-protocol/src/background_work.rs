//! An agent's background work, for the paired phone.
//!
//! # What it is
//!
//! The subagents, workflows, background shells and monitors an agent runs,
//! as the chat's line above the composer shows them: what runs, then what
//! ended since the earliest of it started, each with when it last did
//! something. The desktop decides the list from the provider's records
//! behind the Host's facts, by the same rule as its own Work detail, and
//! answers [`crate::hello::HubRequest::AgentBackgroundWorkV1`] with it.
//!
//! # Why its own request
//!
//! The transcript answer stays `unchanged` while no turn starts or completes
//! (`ConversationCursor::same_turns_as`), and background work moves without
//! turns. Asking for it separately keeps that rule and the transcript's cost
//! as they are.
//!
//! # What crosses
//!
//! Each item's model-written description, kind, start time, recorded steps
//! and token count, when it last wrote to its own records, and how and when
//! it ended. Never a command line, a tool input or output, a path, or the
//! provider's own summary of how it ended.
//!
//! # Version
//!
//! It shares `HUB_CONVERSATION_VERSION` with the transcript: both belong to
//! the chat, and a phone that cannot read one cannot use the other.
//!
//! Ended items and last activity came later, as optional fields rather than
//! a new version or capability. An older desktop leaves them out, which reads
//! as "nothing ended, no activity recorded", so the phone shows the running
//! items as before. An older phone ignores them: ended items travel in their
//! own list, never in `items`, and share `items`' bound, so the answer still
//! fits the frame such a phone reads.
//!
//! The desktop's clock came later the same way. Every time in the answer is
//! on the desktop's clock, which can be minutes from the phone's, so a
//! listed answer also says what that clock read as it answered
//! (`now_unix_ms`), and the phone counts elapsed time on it. An older
//! desktop leaves it out, and the phone counts on its own clock as before;
//! an older phone ignores it.
use crate::conversation::{ConversationRefusal, HUB_CONVERSATION_VERSION, read_versioned};
use crate::frame::{self, FrameError};
use crate::versioned::DocumentError;
use serde::{Deserialize, Serialize};
use std::io::Read;

/// Bounds one answer, with room for every item at its bound.
pub const MAX_BACKGROUND_WORK_RESULT_BYTES: usize = 64 * 1024;
/// Items in one answer, running and ended together.
pub const MAX_BACKGROUND_WORK_ITEMS: usize = 64;
pub const MAX_BACKGROUND_WORK_LABEL_CHARS: usize = 120;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HubBackgroundWorkKind {
    Subagent,
    Workflow,
    Shell,
    Monitor,
    /// A kind a newer desktop sends; shown by its count only.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubBackgroundWorkSteps {
    pub done: u32,
    pub total: u32,
}

/// How an ended item ended, as the provider's end record says.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HubBackgroundWorkEndOutcome {
    Completed,
    Failed,
    /// Stopped before it finished, by the agent or the person.
    Stopped,
    /// An outcome a newer desktop sends; the phone leaves the item out.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubBackgroundWorkEnd {
    pub outcome: HubBackgroundWorkEndOutcome,
    pub ended_unix_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubBackgroundWorkItem {
    pub id: String,
    pub kind: HubBackgroundWorkKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub started_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<HubBackgroundWorkSteps>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// When a running item last wrote to its own records: a subagent's or
    /// workflow's transcript, a monitor's latest event. Absent when they say
    /// nothing about it (a shell), and from an older desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_unix_ms: Option<u64>,
    /// How and when an item in `ended` ended; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<HubBackgroundWorkEnd>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubBackgroundWorkCounts {
    #[serde(default)]
    pub subagents: u32,
    #[serde(default)]
    pub workflows: u32,
    #[serde(default)]
    pub shells: u32,
    #[serde(default)]
    pub monitors: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundWorkOutcome {
    /// Here is what runs; an empty list means nothing does.
    Listed,
    /// No list. `code` says why.
    Refused,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentBackgroundWorkResult {
    pub hub_conversation_version: u16,
    pub outcome: BackgroundWorkOutcome,
    /// The running items, newest first, at most [`MAX_BACKGROUND_WORK_ITEMS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<HubBackgroundWorkItem>,
    /// The items that ended since the earliest running one started, each
    /// with its `end`, the most recently ended first. They take what room
    /// `items` leaves of [`MAX_BACKGROUND_WORK_ITEMS`]. Empty while nothing
    /// runs, and absent from an older desktop.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<HubBackgroundWorkItem>,
    /// Every running item, including those cut from `items`.
    #[serde(default)]
    pub counts: HubBackgroundWorkCounts,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// The desktop's clock as it answered, in Unix milliseconds: the clock
    /// every time in the answer is on. Absent from a refusal and from an
    /// older desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ConversationRefusal>,
    /// A sentence for a person. The screen branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HubAgentBackgroundWorkResult {
    /// A list fitted to the answer's bounds: at most
    /// [`MAX_BACKGROUND_WORK_ITEMS`] items, the running ones first, labels cut
    /// on a character boundary. `truncated` says running items were cut;
    /// ended items that find no room are left out quietly, as the oldest
    /// news. `now_unix_ms` is the desktop's clock as it answers.
    #[must_use]
    pub fn listed(
        mut items: Vec<HubBackgroundWorkItem>,
        mut ended: Vec<HubBackgroundWorkItem>,
        counts: HubBackgroundWorkCounts,
        truncated: bool,
        now_unix_ms: u64,
    ) -> Self {
        let cut = items.len() > MAX_BACKGROUND_WORK_ITEMS;
        items.truncate(MAX_BACKGROUND_WORK_ITEMS);
        ended.truncate(MAX_BACKGROUND_WORK_ITEMS - items.len());
        for item in items.iter_mut().chain(&mut ended) {
            if let Some(label) = &mut item.label {
                if label.chars().count() > MAX_BACKGROUND_WORK_LABEL_CHARS {
                    *label = label
                        .chars()
                        .take(MAX_BACKGROUND_WORK_LABEL_CHARS)
                        .collect();
                }
            }
        }
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            outcome: BackgroundWorkOutcome::Listed,
            items,
            ended,
            counts,
            truncated: truncated || cut,
            now_unix_ms: Some(now_unix_ms),
            code: None,
            detail: None,
        }
    }

    #[must_use]
    pub fn refused(code: ConversationRefusal, detail: impl Into<String>) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            outcome: BackgroundWorkOutcome::Refused,
            items: Vec::new(),
            ended: Vec::new(),
            counts: HubBackgroundWorkCounts::default(),
            truncated: false,
            now_unix_ms: None,
            code: Some(code),
            detail: Some(detail.into()),
        }
    }
}

/// Hub side: one background-work answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode_background_work(
    result: &HubAgentBackgroundWorkResult,
) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_BACKGROUND_WORK_RESULT_BYTES)
}

/// Phone side: read a background-work answer. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_background_work<R: Read>(
    reader: &mut R,
) -> Result<HubAgentBackgroundWorkResult, DocumentError> {
    read_versioned(reader, MAX_BACKGROUND_WORK_RESULT_BYTES)
}

#[cfg(test)]
#[path = "background_work_tests.rs"]
mod tests;
