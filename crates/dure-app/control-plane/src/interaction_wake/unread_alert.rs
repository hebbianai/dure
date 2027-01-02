//! Alerts a sending agent once when its terminal inbox message stays unread
//! past [`UNREAD_ALERT_THRESHOLD_MS`] (#5711).
//!
//! Only local agent-to-agent messages qualify. Intentional `--quiet` messages,
//! superseded/withdrawn copies, child-request notices, self-sends, remote or
//! channel messages, ambiguous-session history, and alerts themselves are
//! excluded; `--batch` messages count unread time from when their digest came
//! due (`recorded_at_ms + batch_ms`), preserving that floor after digest
//! release while `--urgent` sends keep `recorded_at_ms`.
//!
//! Deduplication uses both an in-memory pile high-water mark (so a partial read
//! of Message 1 in an unbroken pile does not immediately re-alert for Message 2)
//! and deterministic [`InboxMessageIds`] keyed by `(sender, recipient,
//! oldest_interaction_id)` checked against SQLite inbox progress and Chat input
//! receipts (including refused-steer requeues and canceled alerts) with zero
//! schema migrations. Delivery uses [`AgentInbox::of`] on live, connected
//! runtimes only (`Hearing::NextStep`), so stopped, exited, disconnected, or
//! resting senders are never woken and open prompts/questions are never
//! interrupted.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::time::{Duration, MissedTickBehavior};

use agent_orchestration::contract::{DeliveryReceipt, DeliveryWakeState};
use dure_app::{
    AgentClientMessageIdV1, AgentIdV1, AgentInputReceiptV1, AgentInteractionBindingV1,
    AgentRuntimeBindingAuthorityV1, AgentTimelineStore, AgentTurnEffectStateV1, DomainStore,
};
use sha2::{Digest, Sha256};

use crate::ServiceState;
use crate::agent_conversation_outcome::{ConversationOutcome, OUTCOME_TAIL_ROWS, read_tail};
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1 as Observed, read_unwaited};
use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::child_result_delivery::ChildParent;

use super::WAKE_RETRY_WINDOW_MS;

/// How long an unread terminal inbox message may wait before its sending agent
/// receives one alert.
pub(crate) const UNREAD_ALERT_THRESHOLD_MS: i64 = 15 * 60_000;
const UNREAD_ALERT_POLL_INTERVAL: Duration = Duration::from_secs(60);
const UNREAD_ALERT_RETRY_BACKOFF_MS: i64 = 5 * 60_000;
const UNREAD_ALERT_LIMIT: u32 = 256;
const MAX_ATTEMPTS_PER_PASS: usize = 8;
const MAX_RECIPIENT_NAME_BYTES: usize = 120;

type PileKey = (AgentIdV1, AgentIdV1, String);

struct SettledPile {
    oldest_interaction_id: String,
    through_cursor: i64,
}

#[derive(Default)]
pub(crate) struct UnreadAlertTracker {
    settled: HashMap<PileKey, SettledPile>,
    retry_after: HashMap<PileKey, i64>,
}

/// Deterministic IDs for one unread-past-limit alert, keyed by the sender,
/// recipient, and oldest unread interaction ID in the pile. Using
/// `interaction_id` avoids cross-authority `receipt_id` collisions.
pub(crate) fn alert_ids(
    sender: &AgentIdV1,
    recipient: &AgentIdV1,
    oldest_interaction_id: &str,
) -> InboxMessageIds {
    let key = format!(
        "{}\0{}\0{}",
        sender.as_str(),
        recipient.as_str(),
        oldest_interaction_id
    );
    let input_id = format!("unread-alert-{:x}", Sha256::digest(key));
    InboxMessageIds {
        interaction_id: format!("message.{input_id}"),
        input_id,
    }
}

/// Checks overdue unread agent-to-agent terminal inbox piles on its own
/// background loop so slow provider deliveries never delay
/// [`super::retry_loop`].
pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(UNREAD_ALERT_POLL_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tracker = UnreadAlertTracker::default();
    loop {
        interval.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        let Ok(now) = crate::now_ms() else { continue };
        check_due(&state, now, &mut tracker).await;
    }
}

/// Checks overdue unread agent-to-agent terminal inbox piles at `now` and
/// alerts each live sending agent at most once per unread pile.
pub(crate) async fn check_due(state: &ServiceState, now: i64, tracker: &mut UnreadAlertTracker) {
    let Ok(piles) = state
        .store
        .unread_agent_deliveries(
            now.saturating_sub(WAKE_RETRY_WINDOW_MS),
            now.saturating_sub(UNREAD_ALERT_THRESHOLD_MS),
            UNREAD_ALERT_LIMIT,
        )
        .await
    else {
        return;
    };

    let active_keys: HashSet<PileKey> = piles
        .iter()
        .map(|pile| {
            (
                pile.sender_agent_id.clone(),
                pile.recipient_agent_id.clone(),
                pile.authority_key.clone(),
            )
        })
        .collect();
    tracker.settled.retain(|key, _| active_keys.contains(key));
    tracker
        .retry_after
        .retain(|key, _| active_keys.contains(key));

    let mut attempts = 0;
    let mut blocked_senders: HashMap<AgentIdV1, BlockedSender> = HashMap::new();

    for pile in piles {
        if attempts >= MAX_ATTEMPTS_PER_PASS {
            break;
        }
        let key: PileKey = (
            pile.sender_agent_id.clone(),
            pile.recipient_agent_id.clone(),
            pile.authority_key.clone(),
        );
        if let Some(prior) = tracker.settled.get_mut(&key)
            && (prior.oldest_interaction_id == pile.interaction_id
                || prior.through_cursor >= pile.oldest_cursor)
        {
            prior.through_cursor = prior.through_cursor.max(pile.newest_cursor);
            continue;
        }
        if tracker
            .retry_after
            .get(&key)
            .is_some_and(|&until| now < until)
        {
            continue;
        }
        if let Some(&blocked) = blocked_senders.get(&pile.sender_agent_id) {
            match blocked {
                BlockedSender::Gone => {
                    tracker.settled.insert(
                        key.clone(),
                        SettledPile {
                            oldest_interaction_id: pile.interaction_id,
                            through_cursor: pile.newest_cursor,
                        },
                    );
                    tracker.retry_after.remove(&key);
                }
                BlockedSender::Backoff => {
                    tracker
                        .retry_after
                        .insert(key, now.saturating_add(UNREAD_ALERT_RETRY_BACKOFF_MS));
                }
            }
            continue;
        }

        attempts += 1;
        let ids = alert_ids(
            &pile.sender_agent_id,
            &pile.recipient_agent_id,
            &pile.interaction_id,
        );
        match already_delivered(state, &pile.sender_agent_id, &ids).await {
            Ok(true) => {
                tracker.settled.insert(
                    key.clone(),
                    SettledPile {
                        oldest_interaction_id: pile.interaction_id,
                        through_cursor: pile.newest_cursor,
                    },
                );
                tracker.retry_after.remove(&key);
                continue;
            }
            Ok(false) => {}
            Err(()) => {
                tracker
                    .retry_after
                    .insert(key, now.saturating_add(UNREAD_ALERT_RETRY_BACKOFF_MS));
                continue;
            }
        }

        let inbox = match live_sender_inbox(state, &pile.sender_agent_id).await {
            SenderInbox::Ready(inbox) => *inbox,
            SenderInbox::Gone => {
                blocked_senders.insert(pile.sender_agent_id, BlockedSender::Gone);
                tracker.settled.insert(
                    key.clone(),
                    SettledPile {
                        oldest_interaction_id: pile.interaction_id,
                        through_cursor: pile.newest_cursor,
                    },
                );
                tracker.retry_after.remove(&key);
                continue;
            }
            SenderInbox::Backoff => {
                blocked_senders.insert(pile.sender_agent_id, BlockedSender::Backoff);
                tracker
                    .retry_after
                    .insert(key, now.saturating_add(UNREAD_ALERT_RETRY_BACKOFF_MS));
                continue;
            }
        };

        let recipient_name = display_name(state, &pile.recipient_agent_id).await;
        let message = build_message(
            ids,
            &pile.recipient_agent_id,
            recipient_name.as_deref(),
            pile.overdue_count,
            now.saturating_sub(pile.effective_since_ms),
            &pile.delivery,
            now,
        );
        match inbox.deliver(state, message).await {
            Ok(()) => {
                tracker.settled.insert(
                    key.clone(),
                    SettledPile {
                        oldest_interaction_id: pile.interaction_id,
                        through_cursor: pile.newest_cursor,
                    },
                );
                tracker.retry_after.remove(&key);
            }
            Err(_) => {
                blocked_senders.insert(pile.sender_agent_id, BlockedSender::Backoff);
                tracker
                    .retry_after
                    .insert(key, now.saturating_add(UNREAD_ALERT_RETRY_BACKOFF_MS));
            }
        }
    }
}

#[derive(Clone, Copy)]
enum BlockedSender {
    Gone,
    Backoff,
}

enum SenderInbox {
    Ready(Box<AgentInbox>),
    Gone,
    Backoff,
}

fn chat_receipt_counts_as_delivered(receipt: &AgentInputReceiptV1) -> bool {
    match receipt {
        AgentInputReceiptV1::Turn { receipt } => {
            matches!(
                receipt.state,
                AgentTurnEffectStateV1::Prepared
                    | AgentTurnEffectStateV1::Accepted
                    | AgentTurnEffectStateV1::Uncertain
            ) || dure_app::agent_input_is_unconfirmed(receipt.provider_receipt.as_ref())
        }
        // Treat any queued receipt (including Canceled) as already alerted so
        // an alert a person dismissed is never resurrected on runtime switch.
        AgentInputReceiptV1::Queued { .. } => true,
    }
}

async fn already_delivered(
    state: &ServiceState,
    sender: &AgentIdV1,
    ids: &InboxMessageIds,
) -> Result<bool, ()> {
    if !state
        .store
        .orchestration_message_progress(&ids.interaction_id)
        .await
        .map_err(|_| ())?
        .is_empty()
    {
        return Ok(true);
    }
    let Some(binding) = state
        .store
        .agent_interaction_for_agent(sender)
        .await
        .map_err(|_| ())?
    else {
        return Ok(false);
    };
    let Ok(input_id) = AgentClientMessageIdV1::new(ids.input_id.clone()) else {
        return Ok(false);
    };
    let session = &binding.interaction_session_id;
    if let Some(receipt) = state
        .agent_conversations
        .kept(session, &input_id)
        .await
        .map_err(|_| ())?
        && chat_receipt_counts_as_delivered(&receipt)
    {
        return Ok(true);
    }
    // A refused background steer leaves a Failed turn receipt under `input_id`
    // and queues/delivers under `refused_steer_requeue_id(&input_id)`.
    if let Ok(requeue_id) = crate::agent_conversation_api::refused_steer_requeue_id(&input_id)
        && let Some(receipt) = state
            .agent_conversations
            .kept(session, &requeue_id)
            .await
            .map_err(|_| ())?
        && chat_receipt_counts_as_delivered(&receipt)
    {
        return Ok(true);
    }
    Ok(false)
}

async fn is_live_chat(state: &ServiceState, binding: &AgentInteractionBindingV1) -> bool {
    let runtimes = &state.agent_conversation_runtimes;
    if runtimes.reattach_failure(binding).is_some()
        || !runtimes
            .resolve(binding)
            .is_ok_and(|provider| provider.connection_open())
    {
        return false;
    }
    // Require `busy == false` so an in-flight stop/hibernation/transition backs
    // off instead of racing into `enqueue_turn` and re-waking a sleeping Chat.
    match read_unwaited(state, &binding.agent_id).await {
        Ok((Observed::Stable { authority, .. }, false))
            if matches!(
                authority.as_ref(),
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current }
                    if current.same_runtime_authority(binding)
            ) =>
        {
            read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
                .await
                .ok()
                .flatten()
                .is_some_and(|page| {
                    ConversationOutcome::from_page(&page)
                        .exit_to_report()
                        .is_none()
                })
        }
        _ => false,
    }
}

async fn live_sender_inbox(state: &ServiceState, sender: &AgentIdV1) -> SenderInbox {
    let target = ChildParent::Agent {
        agent_id: sender.clone(),
        session: match current_binding(state, sender).await {
            CurrentBinding::Terminal(session) => Some(session),
            _ => None,
        },
    };
    let inbox = match AgentInbox::of(state, &target).await {
        Ok(Some(inbox)) => inbox,
        Ok(None) => return SenderInbox::Gone,
        Err(_) => return SenderInbox::Backoff,
    };
    match &inbox {
        AgentInbox::Session(_) => SenderInbox::Ready(Box::new(inbox)),
        AgentInbox::Conversation(binding) if is_live_chat(state, binding).await => {
            SenderInbox::Ready(Box::new(inbox))
        }
        // Never wake resting, disconnected, or hibernated senders, and never
        // type unsolicited alerts into unmanaged terminals without durable dedup.
        AgentInbox::Conversation(_) | AgentInbox::Terminal(_) | AgentInbox::Resting(_) => {
            SenderInbox::Backoff
        }
    }
}

fn clean_name(id: &AgentIdV1, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) || trimmed == id.as_str() {
        return None;
    }
    if trimmed.len() <= MAX_RECIPIENT_NAME_BYTES {
        return Some(trimmed.to_owned());
    }
    let mut end = 0;
    for (idx, ch) in trimmed.char_indices() {
        if idx + ch.len_utf8() > MAX_RECIPIENT_NAME_BYTES {
            break;
        }
        end = idx + ch.len_utf8();
    }
    let truncated = trimmed[..end].trim_end();
    (!truncated.is_empty()).then(|| format!("{truncated}…"))
}

async fn display_name(state: &ServiceState, id: &AgentIdV1) -> Option<String> {
    if let Ok(mut names) = state
        .store
        .given_agent_names(std::slice::from_ref(id))
        .await
        && let Some(name) = names
            .pop()
            .and_then(|(_, name)| name)
            .and_then(|name| clean_name(id, &name))
    {
        return Some(name);
    }
    state
        .store
        .agent(id)
        .await
        .ok()
        .flatten()
        .and_then(|agent| clean_name(id, &agent.display_name))
}

fn format_age(ms: i64) -> String {
    let seconds = ms.max(0) / 1_000;
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => format!("{seconds}s"),
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

fn wake_summary(delivery: &DeliveryReceipt, now: i64) -> String {
    match delivery.wake.as_ref() {
        Some(wake) => match wake.state {
            DeliveryWakeState::Triggered => {
                let since = now.saturating_sub(wake.updated_at_ms);
                if since >= 60_000 {
                    format!(
                        "wake prompt written {} ago, still unread",
                        format_age(since)
                    )
                } else {
                    "wake prompt written, still unread".to_owned()
                }
            }
            DeliveryWakeState::QueuedUntilNextTurn => match wake.reason_code.as_ref() {
                Some(code) => format!("wake waiting ({})", code.as_str()),
                None => "wake waiting".to_owned(),
            },
            DeliveryWakeState::Uncertain => "wake outcome uncertain".to_owned(),
            DeliveryWakeState::Pending => "wake pending".to_owned(),
        },
        None => "wake pending".to_owned(),
    }
}

fn build_message(
    ids: InboxMessageIds,
    recipient: &AgentIdV1,
    recipient_name: Option<&str>,
    count: u64,
    age_ms: i64,
    oldest: &DeliveryReceipt,
    now: i64,
) -> InboxMessage {
    let label = recipient_name.unwrap_or(recipient.as_str());
    let subject = match recipient_name {
        Some(name) => format!("{name} ({recipient})"),
        None => recipient.to_string(),
    };
    let age = format_age(age_ms);
    let threshold = format_age(UNREAD_ALERT_THRESHOLD_MS);
    let wake = wake_summary(oldest, now);
    let (title, lead, scope) = if count == 1 {
        (
            format!("Dure · unread message to {label}"),
            format!("Your message to {subject} has stayed unread for {age} ({wake})."),
            "this message stays",
        )
    } else {
        (
            format!("Dure · unread messages to {label}"),
            format!(
                "{count} of your messages to {subject} have stayed unread past {threshold} (oldest {age}; {wake})."
            ),
            "these messages stay",
        )
    };
    let markdown = format!(
        "{lead}\n\nDure alerts you once while {scope} unread. Check with `dure status` or `dure inspect {recipient}` before resending."
    );
    InboxMessage {
        ids,
        title,
        markdown,
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_orchestration::contract::{DeliveryState, DeliveryWakeReceipt};
    use agent_orchestration::domain::{
        DeliveryReceiptId, EventCursor, ParticipantRef, WakeEffectRef, WakeReasonCode,
    };

    fn receipt(wake: Option<DeliveryWakeReceipt>) -> DeliveryReceipt {
        DeliveryReceipt {
            receipt_id: DeliveryReceiptId::new("delivery-0123456789abcdef").unwrap(),
            event_cursor: EventCursor::new(1),
            participant: ParticipantRef::new("worker").unwrap(),
            endpoint: None,
            state: DeliveryState::Queued,
            wake,
        }
    }

    #[test]
    fn formats_wake_states_and_ages_clearly() {
        let now = 1_000_000_000;
        assert_eq!(format_age(15 * 60_000), "15m");
        assert_eq!(format_age(90 * 60_000), "1h 30m");
        assert_eq!(format_age(2 * 3_600_000), "2h");

        let triggered = receipt(Some(DeliveryWakeReceipt {
            state: DeliveryWakeState::Triggered,
            effect_ref: Some(WakeEffectRef::new("wake-effect-1").unwrap()),
            reason_code: None,
            updated_at_ms: now - 15 * 60_000,
        }));
        assert_eq!(
            wake_summary(&triggered, now),
            "wake prompt written 15m ago, still unread"
        );

        let waiting = receipt(Some(DeliveryWakeReceipt {
            state: DeliveryWakeState::QueuedUntilNextTurn,
            effect_ref: None,
            reason_code: Some(WakeReasonCode::new("hmux_input_draft_pending").unwrap()),
            updated_at_ms: now - 60_000,
        }));
        assert_eq!(
            wake_summary(&waiting, now),
            "wake waiting (hmux_input_draft_pending)"
        );

        let uncertain = receipt(Some(DeliveryWakeReceipt {
            state: DeliveryWakeState::Uncertain,
            effect_ref: None,
            reason_code: None,
            updated_at_ms: now - 60_000,
        }));
        assert_eq!(wake_summary(&uncertain, now), "wake outcome uncertain");

        assert_eq!(wake_summary(&receipt(None), now), "wake pending");
    }

    #[test]
    fn alert_ids_are_deterministic_and_within_domain_id_limits() {
        let sender = AgentIdV1::new("agent-sender").unwrap();
        let recipient = AgentIdV1::new("agent-recipient").unwrap();
        let ids = alert_ids(&sender, &recipient, "message.1");
        assert_eq!(ids.interaction_id, format!("message.{}", ids.input_id));
        assert!(ids.input_id.starts_with("unread-alert-"));
        assert!(AgentClientMessageIdV1::new(ids.input_id.clone()).is_ok());
        assert_eq!(
            ids.interaction_id,
            alert_ids(&sender, &recipient, "message.1").interaction_id
        );
        assert_ne!(
            ids.interaction_id,
            alert_ids(&sender, &recipient, "message.2").interaction_id
        );
    }

    #[test]
    fn bounds_long_recipient_names_and_pluralizes_multi_message_copy() {
        let recipient = AgentIdV1::new("agent-recipient").unwrap();
        let long_ascii = "a".repeat(512);
        let bounded_ascii = clean_name(&recipient, &long_ascii).unwrap();
        assert!(bounded_ascii.ends_with('…'));
        assert!(bounded_ascii.len() <= MAX_RECIPIENT_NAME_BYTES + '…'.len_utf8());

        let long_utf8 = "가".repeat(170);
        let bounded_utf8 = clean_name(&recipient, &long_utf8).unwrap();
        assert!(bounded_utf8.ends_with('…'));
        assert!(bounded_utf8.len() <= MAX_RECIPIENT_NAME_BYTES + '…'.len_utf8());

        let now = 1_000_000_000;
        let ids = alert_ids(&AgentIdV1::new("agent-s").unwrap(), &recipient, "message.1");
        let plural = build_message(
            ids,
            &recipient,
            Some(&bounded_utf8),
            3,
            30 * 60_000,
            &receipt(None),
            now,
        );
        assert!(plural.title.len() <= 512);
        assert!(plural.title.starts_with("Dure · unread messages to "));
        assert!(plural.markdown.contains("3 of your messages to "));
        assert!(plural.markdown.contains("while these messages stay unread"));
    }
}
