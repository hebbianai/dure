//! The one wake an inbox backlog gets.
//!
//! While unsent text, a limit or a busy turn holds a worker's prompt, each
//! message to it keeps its own held wake. When one is finally written to a
//! backlog of [`DIGEST_WAKE_MIN_MESSAGES`] or more, it says how many messages
//! wait, since when and from whom, and how to read them newest first or by
//! sender. The store then records the other held wakes as triggered by it, so
//! the worker gets one prompt. Nothing is dropped or marked read: the worker
//! decides what to read and acknowledge.
//!
//! The Host counts a held prompt by its text, once however often it is
//! retried. A digest is therefore made of the backlog alone, never the time
//! of the attempt or the wake being claimed: every retry for the same backlog
//! reads the same, and only a new message changes it, as it would add a held
//! wake of its own.
//!
//! Like any wake it starts by naming one delivery, the backlog's `named`, so a
//! provider turn it starts is matched to that message, and through it to the
//! messages the digest covered (`named_reference`).
use agent_orchestration::contract::{DispatchContextReceipt, InboxBacklog};
use agent_orchestration::domain::SenderSelector;

/// A backlog of five or more gets one digest instead of a wake naming one
/// message. Five is the count at which the Host raises "Unsent text is
/// holding N messages" for a person (`HELD_PROMPTS_DUE_COUNT`), so a backlog
/// a person was asked about reaches the agent as one digest, and a smaller
/// inbox keeps the wake it has always had.
pub(super) const DIGEST_WAKE_MIN_MESSAGES: usize = 5;

/// A worker's installed tools declare this when they read an inbox newest
/// first or by sender; without it the digest points at an in-order read.
const EVENT_READ_SELECTION_CAPABILITY: &str = "event_read_selection_v1";

/// Senders named one by one; the rest are summed.
const LISTED_SENDERS: usize = 5;

/// The line after the named reference that marks a digest.
const STANDS_FOR: &str = "This wake stands for ";
const UNREAD_SINCE: &str = " unread messages since ";
const NOTHING_LOST: &str = ". Nothing was dropped or marked read.";

/// Whether the worker's installed tools read newest first or by sender.
pub(super) fn reads_by_selection(context: &DispatchContextReceipt) -> bool {
    context
        .integration_receipt
        .capabilities
        .iter()
        .any(|capability| capability.as_str() == EVENT_READ_SELECTION_CAPABILITY)
}

pub(super) fn handoff(backlog: &InboxBacklog, reads_by_selection: bool) -> String {
    let mut lines = vec![
        format!(
            "{}{}",
            super::WAKE_PREFIX,
            super::wake_reference(backlog.named.as_str())
        ),
        format!(
            "{STANDS_FOR}{}{UNREAD_SINCE}{}{NOTHING_LOST}",
            backlog.messages,
            utc_minute(backlog.oldest_recorded_at_ms),
        ),
        format!("From: {}.", senders(backlog)),
    ];
    match backlog.senders.first() {
        Some(top) if reads_by_selection => {
            let sender = serde_json::to_string(&top.sender).unwrap_or_default();
            lines.extend([
                r#"Newest first: orchestration_events_read {"order":"newest_first","includeInteractions":true}"#.to_owned(),
                format!(
                    r#"One sender: orchestration_events_read {{"sender":{sender},"includeInteractions":true}}"#
                ),
                "Selected reads don't acknowledge; acknowledge with an ordinary in-order read once you've handled the backlog.".to_owned(),
            ]);
        }
        _ => lines.push(
            "Read them oldest first with orchestration_events_read, up to 128 at a time, and acknowledge each page once you have handled it."
                .to_owned(),
        ),
    }
    lines.join("\n")
}

/// Whether the text after a wake's named reference is a digest's.
pub(super) fn stands_for_backlog(rest: &str) -> bool {
    let line = rest.split('\n').next().unwrap_or_default();
    line.strip_prefix(STANDS_FOR)
        .and_then(|line| line.strip_suffix(NOTHING_LOST))
        .and_then(|line| line.split_once(UNREAD_SINCE))
        .is_some_and(|(count, since)| {
            !count.is_empty()
                && count.bytes().all(|byte| byte.is_ascii_digit())
                && !since.is_empty()
        })
}

fn senders(backlog: &InboxBacklog) -> String {
    let mut named: Vec<_> = backlog
        .senders
        .iter()
        .take(LISTED_SENDERS)
        .map(|entry| format!("{} {}", sender(&entry.sender), entry.messages))
        .collect();
    let rest = &backlog.senders[named.len()..];
    if !rest.is_empty() {
        let messages: usize = rest.iter().map(|entry| entry.messages).sum();
        named.push(format!("{} more senders {messages}", rest.len()));
    }
    named.join(", ")
}

fn sender(sender: &SenderSelector) -> String {
    match sender {
        SenderSelector::Agent(agent) => format!("Agent {}", agent.as_str()),
        // The label is the sender's own text, so it is quoted as data.
        SenderSelector::Label(label) => serde_json::to_string(label).unwrap_or_default(),
        SenderSelector::Unknown => "unknown sender".to_owned(),
    }
}

fn utc_minute(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(
        || "an unknown time".to_owned(),
        |time| time.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_orchestration::contract::SenderBacklog;
    use agent_orchestration::domain::{DeliveryReceiptId, EventCursor, SenderAgentRef};

    /// 2026-11-30 10:02:30 UTC.
    const OLDEST_MS: i64 = 1_796_032_950_000;

    fn backlog(senders: Vec<(SenderSelector, usize)>) -> InboxBacklog {
        InboxBacklog {
            messages: senders.iter().map(|(_, messages)| messages).sum(),
            oldest_recorded_at_ms: OLDEST_MS,
            through: EventCursor::new(9),
            senders: senders
                .into_iter()
                .map(|(sender, messages)| SenderBacklog { sender, messages })
                .collect(),
            named: DeliveryReceiptId::new("delivery-0123456789abcdef").unwrap(),
            held: Vec::new(),
            held_answers: 0,
        }
    }

    fn lead() -> SenderSelector {
        SenderSelector::Agent(SenderAgentRef::new("agent-lead").unwrap())
    }

    #[test]
    fn a_digest_counts_the_backlog_and_names_reads_the_worker_can_copy() {
        let backlog = backlog(vec![
            (lead(), 590),
            (SenderSelector::Label("nightly \"build\"".into()), 30),
            (SenderSelector::Unknown, 4),
        ]);
        assert_eq!(
            handoff(&backlog, true),
            [
                "Dure inbox message: 0123456789ab",
                "This wake stands for 624 unread messages since 2026-11-30 10:02 UTC. Nothing was dropped or marked read.",
                r#"From: Agent agent-lead 590, "nightly \"build\"" 30, unknown sender 4."#,
                r#"Newest first: orchestration_events_read {"order":"newest_first","includeInteractions":true}"#,
                r#"One sender: orchestration_events_read {"sender":{"agent":"agent-lead"},"includeInteractions":true}"#,
                "Selected reads don't acknowledge; acknowledge with an ordinary in-order read once you've handled the backlog.",
            ]
            .join("\n")
        );
    }

    #[test]
    fn older_tools_are_pointed_at_an_in_order_read() {
        assert_eq!(
            handoff(&backlog(vec![(SenderSelector::Unknown, 5)]), false),
            [
                "Dure inbox message: 0123456789ab",
                "This wake stands for 5 unread messages since 2026-11-30 10:02 UTC. Nothing was dropped or marked read.",
                "From: unknown sender 5.",
                "Read them oldest first with orchestration_events_read, up to 128 at a time, and acknowledge each page once you have handled it.",
            ]
            .join("\n")
        );
    }

    #[test]
    fn senders_past_the_first_five_are_summed() {
        let senders = (1..=7)
            .map(|n| (SenderSelector::Label(format!("bot-{n}")), 10 - n))
            .collect();
        let text = handoff(&backlog(senders), true);
        assert!(
            text.contains(
                r#"From: "bot-1" 9, "bot-2" 8, "bot-3" 7, "bot-4" 6, "bot-5" 5, 2 more senders 7."#
            ),
            "{text}"
        );
        assert!(
            text.contains(r#"{"sender":{"label":"bot-1"},"includeInteractions":true}"#),
            "{text}"
        );
    }

    #[test]
    fn a_wake_names_its_reference_and_a_persons_text_names_none() {
        let named = super::super::named_reference;
        let single = "Dure inbox message: abcdef012345\nRead and acknowledge it with the installed dure-orchestration tools.";
        assert_eq!(named(single), Some("abcdef012345"));
        for reads_by_selection in [true, false] {
            let digest = handoff(&backlog(vec![(lead(), 5)]), reads_by_selection);
            assert_eq!(named(&digest), Some("0123456789ab"), "{digest}");
        }
        for text in [
            "Dure inbox message: abcdef012345",
            "Dure inbox message: abcdef012345\nPlease look at this.",
            "Dure inbox message: abcdef012345\nThis wake stands for many unread messages since 2026-11-30 10:02 UTC. Nothing was dropped or marked read.",
            "Dure inbox message: abcdef012345\nThis wake stands for 5 unread messages since 2026-11-30 10:02 UTC.",
            "Please read Dure inbox message: abcdef012345\nRead and acknowledge it with the installed dure-orchestration tools.",
        ] {
            assert_eq!(named(text), None, "{text}");
        }
    }
}
