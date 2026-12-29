//! Combines piled-up queued messages into one bounded input so a backlog of
//! waiting reports arrives together, oldest first, each with its sender and
//! UTC timestamp (#5208).

use std::fmt::Write as _;

use super::{
    AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, MAX_AGENT_TIMELINE_JSON_BYTES_V1,
    MAX_AGENT_TIMELINE_TEXT_BYTES_V1,
};

/// Maximum byte size of a combined queued-message batch. Kept well below
/// [`MAX_AGENT_TIMELINE_TEXT_BYTES_V1`] so a backlog drains in a few steps
/// without risking oversized turn payloads.
pub const MAX_QUEUED_BATCH_BYTES_V1: usize = 64 * 1024;

/// Short line placed ahead of a resent non-person delivery whose earlier
/// attempt received no confirmation from the provider (#5208).
pub const POSSIBLE_DUPLICATE_NOTE_V1: &str =
    "Note: Dure did not confirm the earlier delivery; you may have this already.";

/// Prepends [`POSSIBLE_DUPLICATE_NOTE_V1`] when not already present, unless
/// doing so would exceed [`MAX_AGENT_TIMELINE_TEXT_BYTES_V1`] or
/// [`MAX_AGENT_TIMELINE_JSON_BYTES_V1`].
#[must_use]
pub fn with_possible_duplicate_note(text: &str) -> String {
    if text.starts_with(POSSIBLE_DUPLICATE_NOTE_V1) {
        return text.to_owned();
    }
    let combined = format!("{POSSIBLE_DUPLICATE_NOTE_V1}\n\n{text}");
    if combined.len() > MAX_AGENT_TIMELINE_TEXT_BYTES_V1 {
        return text.to_owned();
    }
    let json_fits = serde_json::to_vec(&AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown: combined.clone(),
    })
    .is_ok_and(|bytes| bytes.len() <= MAX_AGENT_TIMELINE_JSON_BYTES_V1);
    if json_fits { combined } else { text.to_owned() }
}

/// One waiting message considered for a queued batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedBatchMessage<'a> {
    pub sender: Option<&'a str>,
    pub requested_at_ms: i64,
    pub text: &'a str,
    pub possible_duplicate: bool,
}

/// Extracts the sender name from a `[dure send · ...]` header when present,
/// matching `cli/lib/contracts/dure-send-header.mjs`.
#[must_use]
pub fn queued_message_sender_from_input(text: &str) -> Option<&str> {
    let first_line = text.lines().next()?;
    let rest = first_line.strip_prefix("[dure send · ")?;
    let end = rest.find(']')?;
    let after = &rest[end + 1..];
    if !after.is_empty() && !after.starts_with(' ') {
        return None;
    }
    let header = &rest[..end];
    if let Some(from) = header.strip_prefix("from ") {
        let sender = from.split(" · ").next().unwrap_or(from).trim();
        return (!sender.is_empty()).then_some(sender);
    }
    if header == "unregistered" || header.starts_with("unregistered · ") {
        return Some("unregistered");
    }
    None
}

/// Formats a Unix epoch millisecond timestamp as `YYYY-MM-DD HH:MM:SS UTC`.
#[must_use]
pub fn format_queued_message_utc(ms: i64) -> String {
    let total_secs = ms.div_euclid(1_000);
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn batch_intro(count: usize) -> String {
    format!("{count} queued messages arrived while you were busy, oldest first:\n\n")
}

fn append_batch_entry(out: &mut String, index: usize, message: &QueuedBatchMessage<'_>) {
    if index > 0 {
        out.push_str("\n\n");
    }
    let time = format_queued_message_utc(message.requested_at_ms);
    let number = index + 1;
    match message.sender.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sender) => {
            let _ = writeln!(out, "--- Message {number} (from {sender}, {time}) ---");
        }
        None => {
            let _ = writeln!(out, "--- Message {number} ({time}) ---");
        }
    }
    if message.possible_duplicate && !message.text.starts_with(POSSIBLE_DUPLICATE_NOTE_V1) {
        let _ = writeln!(out, "{POSSIBLE_DUPLICATE_NOTE_V1}");
    }
    out.push_str(message.text);
}

/// Returns how many leading messages of `messages` fit within `max_bytes`
/// (always bounded by [`MAX_AGENT_TIMELINE_TEXT_BYTES_V1`] and the serialized
/// timeline item limit [`MAX_AGENT_TIMELINE_JSON_BYTES_V1`]). Returns `0` only
/// when `messages` is empty, and at least `1` otherwise.
#[must_use]
pub fn queued_batch_prefix_count(messages: &[QueuedBatchMessage<'_>], max_bytes: usize) -> usize {
    if messages.len() <= 1 {
        return messages.len();
    }
    let limit = max_bytes.min(MAX_AGENT_TIMELINE_TEXT_BYTES_V1);
    let mut entries = String::new();
    let mut fit = 1;
    for (index, message) in messages.iter().enumerate() {
        let before = entries.len();
        append_batch_entry(&mut entries, index, message);
        if index == 0 {
            continue;
        }
        let intro = batch_intro(index + 1);
        let total = intro.len() + entries.len();
        if total > limit {
            entries.truncate(before);
            break;
        }
        let mut candidate = String::with_capacity(total);
        candidate.push_str(&intro);
        candidate.push_str(&entries);
        let json_fits = serde_json::to_vec(&AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: candidate,
        })
        .is_ok_and(|bytes| bytes.len() <= MAX_AGENT_TIMELINE_JSON_BYTES_V1);
        if !json_fits {
            entries.truncate(before);
            break;
        }
        fit = index + 1;
    }
    fit
}

/// Renders one or more waiting messages into the text handed to the agent.
/// A single message is returned verbatim; two or more are combined oldest first,
/// each with its sender (when known) and UTC timestamp.
#[must_use]
pub fn queued_batch_with_messages(messages: &[QueuedBatchMessage<'_>]) -> String {
    match messages {
        [] => String::new(),
        [only] if only.possible_duplicate => with_possible_duplicate_note(only.text),
        [only] => only.text.to_owned(),
        many => {
            let mut out = batch_intro(many.len());
            for (index, message) in many.iter().enumerate() {
                append_batch_entry(&mut out, index, message);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_formatting_handles_epoch_leap_day_and_current_dates() {
        assert_eq!(format_queued_message_utc(0), "1970-01-01 00:00:00 UTC");
        // 2024-02-29 23:59:59 UTC
        assert_eq!(
            format_queued_message_utc(1_709_251_199_500),
            "2024-02-29 23:59:59 UTC"
        );
        // 2026-12-29 05:10:12 UTC
        assert_eq!(
            format_queued_message_utc(1_798_521_012_000),
            "2026-12-29 05:10:12 UTC"
        );
    }

    #[test]
    fn sender_extraction_reads_dure_send_headers_and_ignores_plain_text() {
        assert_eq!(
            queued_message_sender_from_input("[dure send · from worker-1] done"),
            Some("worker-1")
        );
        assert_eq!(
            queued_message_sender_from_input(
                "[dure send · from lead · label ops · reply with dure send]\nstatus"
            ),
            Some("lead")
        );
        assert_eq!(
            queued_message_sender_from_input("[dure send · unregistered] ping"),
            Some("unregistered")
        );
        assert_eq!(queued_message_sender_from_input("plain text"), None);
        assert_eq!(
            queued_message_sender_from_input("[dure send · from worker]no-space"),
            None
        );
    }

    #[test]
    fn single_message_is_returned_verbatim_and_multiple_carry_sender_and_time() {
        let one = [QueuedBatchMessage {
            sender: Some("worker-1"),
            requested_at_ms: 1_798_521_000_000,
            text: "first report",
            possible_duplicate: false,
        }];
        assert_eq!(queued_batch_with_messages(&one), "first report");

        let two = [
            one[0],
            QueuedBatchMessage {
                sender: None,
                requested_at_ms: 1_798_521_012_000,
                text: "second report",
                possible_duplicate: false,
            },
        ];
        assert_eq!(
            queued_batch_with_messages(&two),
            "2 queued messages arrived while you were busy, oldest first:\n\n\
             --- Message 1 (from worker-1, 2026-12-29 05:10:00 UTC) ---\n\
             first report\n\n\
             --- Message 2 (2026-12-29 05:10:12 UTC) ---\n\
             second report"
        );
    }

    #[test]
    fn possible_duplicate_note_marks_only_unconfirmed_entries_and_is_idempotent() {
        let once = with_possible_duplicate_note("hello");
        assert_eq!(once, format!("{POSSIBLE_DUPLICATE_NOTE_V1}\n\nhello"));
        assert_eq!(with_possible_duplicate_note(&once), once);

        let batch = [
            QueuedBatchMessage {
                sender: Some("worker-1"),
                requested_at_ms: 1_798_521_000_000,
                text: "refused report",
                possible_duplicate: false,
            },
            QueuedBatchMessage {
                sender: Some("worker-2"),
                requested_at_ms: 1_798_521_012_000,
                text: "unanswered report",
                possible_duplicate: true,
            },
        ];
        assert_eq!(
            queued_batch_with_messages(&batch),
            format!(
                "2 queued messages arrived while you were busy, oldest first:\n\n\
                 --- Message 1 (from worker-1, 2026-12-29 05:10:00 UTC) ---\n\
                 refused report\n\n\
                 --- Message 2 (from worker-2, 2026-12-29 05:10:12 UTC) ---\n\
                 {POSSIBLE_DUPLICATE_NOTE_V1}\n\
                 unanswered report"
            )
        );
    }

    #[test]
    fn prefix_count_respects_size_limit_and_always_admits_at_least_one() {
        let big = "x".repeat(1_000);
        let items: Vec<_> = (0..10)
            .map(|i| QueuedBatchMessage {
                sender: Some("worker"),
                requested_at_ms: i * 1_000,
                text: &big,
                possible_duplicate: false,
            })
            .collect();
        let fit = queued_batch_prefix_count(&items, 3_500);
        assert_eq!(fit, 3);
        assert!(queued_batch_with_messages(&items[..fit]).len() <= 3_500);
        assert!(queued_batch_with_messages(&items[..fit + 1]).len() > 3_500);

        // Even when two messages exceed the cap, the head alone is still admitted.
        assert_eq!(queued_batch_prefix_count(&items, 500), 1);
    }

    #[test]
    fn possible_duplicate_note_respects_serialized_timeline_json_byte_limit() {
        // Near MAX_AGENT_TIMELINE_JSON_BYTES_V1 after JSON escaping (`\x1b` -> `\u001b`),
        // prepending the note would push the serialized Message body over 128 KiB.
        let empty_bytes = serde_json::to_vec(&AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: String::new(),
        })
        .unwrap()
        .len();
        let near_json_limit = "\x1b".repeat((MAX_AGENT_TIMELINE_JSON_BYTES_V1 - empty_bytes) / 6);
        let original_bytes = serde_json::to_vec(&AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: near_json_limit.clone(),
        })
        .unwrap()
        .len();
        assert!(original_bytes <= MAX_AGENT_TIMELINE_JSON_BYTES_V1);
        assert!(
            original_bytes + POSSIBLE_DUPLICATE_NOTE_V1.len() > MAX_AGENT_TIMELINE_JSON_BYTES_V1
        );
        assert_eq!(
            with_possible_duplicate_note(&near_json_limit),
            near_json_limit
        );
    }

    #[test]
    fn prefix_count_respects_serialized_timeline_json_byte_limit() {
        // Control characters expand 6x in JSON (`\u001b`), so 12 KiB of ESC
        // serializes to >72 KiB; two such messages stay under 64 KiB raw UTF-8
        // yet exceed MAX_AGENT_TIMELINE_JSON_BYTES_V1 (128 KiB).
        let heavy = "\x1b".repeat(12 * 1024);
        let messages = [
            QueuedBatchMessage {
                sender: Some("worker-1"),
                requested_at_ms: 1_700_000_000_000,
                text: &heavy,
                possible_duplicate: false,
            },
            QueuedBatchMessage {
                sender: Some("worker-2"),
                requested_at_ms: 1_700_000_001_000,
                text: &heavy,
                possible_duplicate: false,
            },
        ];
        assert_eq!(
            queued_batch_prefix_count(&messages, MAX_QUEUED_BATCH_BYTES_V1),
            1
        );
    }
}
