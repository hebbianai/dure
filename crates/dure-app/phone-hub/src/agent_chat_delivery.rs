//! What became of one message from the phone.
//!
//! The backend decides where it goes (`agent_conversation.deliver_input`,
//! #2133), and [`delivered`] reads its answer. The rest of this module is the
//! rule a backend without that operation still gets: how a message settles at
//! a turn boundary (#1814). It goes in 0.4.0.
//!
//! The hub reads the conversation, then writes the message as a new turn
//! while none runs or as a steer into the running one. A turn can start or
//! end between that read and the write, the provider may have no mid-turn
//! channel or may have exited, and it can refuse a steer it was given. The
//! message then waits in the conversation's queue, which starts the next
//! turn. `dure send` and the desktop chat keep the same rule for such a
//! backend (`cli/lib/contracts/agent-input-delivery.mjs`); this copy and that
//! one are held to `crates/dure-app/testdata/agent-input-delivery-v1.json`.
//!
//! A refused steer may be recorded under the message's ID, and the queue takes
//! no ID that already has a turn effect, so the queued copy takes IDs of its
//! own ([`PressIds`]).

use super::agent_chat::BackendFailure;
use dure_app::{
    AgentInputDeliveryV1, AgentInputReceiptV1, AgentInteractionSessionIdV1, AgentQueuedTurnStateV1,
    AgentTurnEffectStateV1, refused_steer_queue_id,
};
use dure_hub_protocol::agent_chat::AgentChatDelivery;
use serde_json::Value;

/// The IDs one write of a message goes under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InputIds {
    pub client_message_id: String,
    /// The turn the write starts, when it starts one.
    pub turn_id: String,
}

impl InputIds {
    /// A busy provider can refuse a steer before the backend queues it.
    /// Both delivery and later inspection then report the queued copy.
    fn owns(&self, id: &str) -> bool {
        id == self.client_message_id || id == refused_steer_queue_id(&self.client_message_id)
    }
}

/// One press's IDs: its first write's, and its queued copy's. They follow from
/// the phone's action ID alone, so a retried press finds what the first one
/// did instead of doing it twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PressIds {
    pub direct: InputIds,
    /// Only for a backend without `deliver_input`. It goes in 0.4.0.
    pub queued: InputIds,
}

impl PressIds {
    pub(crate) fn of(action_id: &str) -> Self {
        Self {
            direct: InputIds {
                client_message_id: format!("phone-message-{action_id}"),
                turn_id: format!("phone-turn-{action_id}"),
            },
            queued: InputIds {
                client_message_id: format!("phone-queued-{action_id}"),
                turn_id: format!("phone-queued-turn-{action_id}"),
            },
        }
    }
}

/// What became of one message, by the backend's answer or by what the
/// conversation keeps of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    Delivered(AgentChatDelivery),
    /// Its provider refused it, with the provider's receipt. A refused steer
    /// stays in the timeline without reaching the agent.
    Failed {
        /// Only for a backend without `deliver_input`. It goes in 0.4.0.
        steered: bool,
        provider_receipt: Option<Value>,
    },
    /// Not confirmed: a turn its provider has not confirmed, a queued input
    /// that was withdrawn, another input's record, or an answer that could not
    /// be read.
    Uncertain,
    /// The write failed. Its code says whether the backend refused it or it
    /// may have happened.
    WriteFailed(BackendFailure),
}

/// Refusals after which the message waits in the conversation's queue when
/// the conversation kept nothing of the write, and how the phone hears it
/// there: the provider has no mid-turn channel; it exited, and queued input
/// makes the backend start it again; or the turn the write was aimed at
/// changed (one started, or the running one ended).
/// It goes in 0.4.0.
const QUEUE_AFTER: [(&str, AgentChatDelivery); 3] = [
    (
        "agent_conversation_steer_unsupported",
        AgentChatDelivery::Queued,
    ),
    (
        "agent_conversation_runtime_unavailable",
        AgentChatDelivery::Relaunching,
    ),
    ("agent_conversation_conflict", AgentChatDelivery::Queued),
];

/// Refusals of a new turn or a steer that may come after the conversation
/// recorded it: a conflict mostly comes before, but can come after the
/// provider took the input, and the provider's own refusal is recorded.
/// It goes in 0.4.0.
const MAY_FOLLOW_RECORD: [&str; 2] = [
    "agent_conversation_conflict",
    "agent_conversation_provider_failed",
];

/// What became of a message by the backend's answer to
/// `agent_conversation.deliver_input`, which decided where it went. The record
/// the answer carries must be this message's: in `session`, with its text,
/// under its own ID or the one a steer its provider refused queues it under.
/// Anything else is not confirmed.
pub(crate) fn delivered(
    answer: &Value,
    session: &AgentInteractionSessionIdV1,
    sent: &InputIds,
    input: &str,
) -> Outcome {
    let field = |name: &str| answer.get(name).cloned().unwrap_or(Value::Null);
    let (Ok(delivery), Ok(kept)) = (
        serde_json::from_value::<AgentInputDeliveryV1>(field("delivery")),
        serde_json::from_value::<AgentInputReceiptV1>(field("input")),
    ) else {
        return Outcome::Uncertain;
    };
    let intent = kept.intent();
    let id = intent.client_message_id.as_str();
    if !sent.owns(id) || intent.interaction_session_id != *session || intent.input != input {
        return Outcome::Uncertain;
    }
    Outcome::Delivered(match delivery {
        AgentInputDeliveryV1::Started => AgentChatDelivery::Started,
        AgentInputDeliveryV1::Steered => AgentChatDelivery::Steered,
        AgentInputDeliveryV1::Queued => AgentChatDelivery::Queued,
        AgentInputDeliveryV1::Relaunching => AgentChatDelivery::Relaunching,
        // A queued copy the person withdrew never reached the agent.
        AgentInputDeliveryV1::Unconfirmed | AgentInputDeliveryV1::Withdrawn => {
            return Outcome::Uncertain;
        }
        AgentInputDeliveryV1::Refused => {
            let provider_receipt = match kept {
                AgentInputReceiptV1::Turn { receipt } => receipt.provider_receipt,
                AgentInputReceiptV1::Queued { .. } => None,
            };
            return Outcome::Failed {
                steered: false,
                provider_receipt,
            };
        }
    })
}

/// What the conversation's record of one input says became of it. `sent`
/// names the input; a record of another turn than the one `sent` starts is a
/// steer. A turn its provider has not confirmed is not delivered.
/// It goes in 0.4.0.
pub(crate) fn recorded(input: &AgentInputReceiptV1, sent: &InputIds) -> Outcome {
    match input {
        AgentInputReceiptV1::Queued { receipt }
            if sent.owns(receipt.intent.client_message_id.as_str()) =>
        {
            match receipt.state {
                AgentQueuedTurnStateV1::Queued | AgentQueuedTurnStateV1::Dispatched => {
                    Outcome::Delivered(AgentChatDelivery::Queued)
                }
                AgentQueuedTurnStateV1::Canceled => Outcome::Uncertain,
            }
        }
        AgentInputReceiptV1::Turn { receipt }
            if sent.owns(receipt.intent.client_message_id.as_str()) =>
        {
            let steered = receipt.intent.turn_id.as_str() != sent.turn_id;
            match receipt.state {
                AgentTurnEffectStateV1::Accepted => Outcome::Delivered(if steered {
                    AgentChatDelivery::Steered
                } else {
                    AgentChatDelivery::Started
                }),
                AgentTurnEffectStateV1::Failed => Outcome::Failed {
                    steered,
                    provider_receipt: receipt.provider_receipt.clone(),
                },
                AgentTurnEffectStateV1::Prepared | AgentTurnEffectStateV1::Uncertain => {
                    Outcome::Uncertain
                }
            }
        }
        _ => Outcome::Uncertain,
    }
}

/// The outcome of one message after `written`: the answer to its first write,
/// or what the conversation keeps of an earlier press of it. After a refusal
/// that may follow a record, `kept` reads what the conversation keeps under
/// the first write's ID (`None` for nothing); that is the outcome when there is
/// one, so nothing is delivered twice. A message the conversation did not take
/// is written to its queue by `enqueue`, and is heard as the delivery its
/// reason names once the queue has it. It goes in 0.4.0.
pub(crate) fn settle(
    written: Outcome,
    kept: impl FnOnce() -> Option<Outcome>,
    enqueue: impl FnOnce() -> Outcome,
) -> Outcome {
    let settled = if may_follow_record(&written) {
        kept().unwrap_or(written)
    } else {
        written
    };
    match queued_as(&settled) {
        Some(delivery) => match enqueue() {
            Outcome::Delivered(_) => Outcome::Delivered(delivery),
            refused => refused,
        },
        None => settled,
    }
}

/// Whether `outcome` is a refusal in [`MAY_FOLLOW_RECORD`]. It goes in 0.4.0.
fn may_follow_record(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::WriteFailed(failure) if MAY_FOLLOW_RECORD.contains(&failure.code.as_str())
    )
}

/// How the phone hears a message that goes into the queue instead, or `None`
/// when it stays as it is: the conversation kept nothing of a write refused
/// for a reason in [`QUEUE_AFTER`], or kept it only as a steer its provider
/// refused. It goes in 0.4.0.
fn queued_as(outcome: &Outcome) -> Option<AgentChatDelivery> {
    match outcome {
        Outcome::WriteFailed(failure) => QUEUE_AFTER
            .iter()
            .find(|(code, _)| *code == failure.code)
            .map(|(_, delivery)| *delivery),
        Outcome::Failed { steered: true, .. } => Some(AgentChatDelivery::Queued),
        _ => None,
    }
}

/// The rule for a backend without `deliver_input`, against the shared table.
/// It goes in 0.4.0, with it.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    const VECTORS: &str = include_str!("../../testdata/agent-input-delivery-v1.json");

    fn vectors() -> Value {
        serde_json::from_str(VECTORS).expect("the table reads")
    }

    fn refused(code: &str) -> Outcome {
        Outcome::WriteFailed(BackendFailure {
            private_kinds: None,
            code: code.to_string(),
            message: "refused".to_string(),
        })
    }

    /// An outcome as the table writes it.
    fn outcome(row: &Value) -> Outcome {
        if let Some(delivery) = row["delivery"].as_str() {
            return Outcome::Delivered(match delivery {
                "sent" => AgentChatDelivery::Started,
                "steered" => AgentChatDelivery::Steered,
                "queued" => AgentChatDelivery::Queued,
                other => panic!("no delivery {other}"),
            });
        }
        if row["failed"] == true {
            return Outcome::Failed {
                steered: row["steered"] == true,
                provider_receipt: None,
            };
        }
        if row["uncertain"] == true {
            return Outcome::Uncertain;
        }
        refused(row["refused"].as_str().expect("an outcome"))
    }

    /// `outcome` in the table's words, where a queued copy is queued whatever
    /// the phone hears it as.
    fn in_table(outcome: Outcome) -> Outcome {
        match outcome {
            Outcome::Delivered(AgentChatDelivery::Relaunching) => {
                Outcome::Delivered(AgentChatDelivery::Queued)
            }
            other => other,
        }
    }

    /// A record as `agent_conversation.inspect_input` answers it, from the
    /// table's short form.
    fn record(input: &Value) -> AgentInputReceiptV1 {
        let intent = json!({
            "schemaVersion": 1,
            "interactionSessionId": "interaction-1",
            "runtime": {"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"},
            "turnId": input["turnId"],
            "clientMessageId": input["clientMessageId"],
            "input": "Run the tests",
            "requestedAtMs": 1,
        });
        let cursor = json!({"epoch": "timeline-1", "sequence": 1});
        let receipt = match input["kind"].as_str() {
            Some("turn") => json!({
                "intent": intent, "state": input["state"], "providerReceipt": null,
                "timelineCursor": cursor, "newlyPrepared": false, "updatedAtMs": 1,
            }),
            _ => json!({"intent": intent, "state": input["state"], "timelineCursor": cursor}),
        };
        serde_json::from_value(json!({"kind": input["kind"], "receipt": receipt}))
            .expect("a record")
    }

    #[test]
    fn each_record_reads_as_the_table_says() {
        let table = vectors();
        let sent = InputIds {
            client_message_id: table["sent"]["clientMessageId"].as_str().unwrap().into(),
            turn_id: table["sent"]["turnId"].as_str().unwrap().into(),
        };
        for row in table["records"].as_array().expect("records") {
            assert_eq!(
                recorded(&record(&row["input"]), &sent),
                outcome(&row["outcome"]),
                "{}",
                row["case"]
            );
        }
    }

    #[test]
    fn each_write_settles_as_the_table_says() {
        for row in vectors()["settles"].as_array().expect("settles") {
            let (read, queued) = (Cell::new(false), Cell::new(false));
            let settled = settle(
                outcome(&row["written"]),
                || {
                    read.set(true);
                    (!row["kept"].is_null()).then(|| outcome(&row["kept"]))
                },
                || {
                    queued.set(true);
                    Outcome::Delivered(AgentChatDelivery::Queued)
                },
            );
            let case = &row["case"];
            assert_eq!(in_table(settled), outcome(&row["outcome"]), "{case}");
            assert_eq!(read.get(), row["readsKept"] == true, "{case}");
            assert_eq!(queued.get(), row["queues"] == true, "{case}");
        }
    }

    /// Queued input makes the backend start the provider again.
    #[test]
    fn a_message_queued_because_its_provider_exited_is_heard_as_relaunching() {
        let settled = settle(
            refused("agent_conversation_runtime_unavailable"),
            || panic!("nothing was recorded"),
            || Outcome::Delivered(AgentChatDelivery::Queued),
        );
        assert_eq!(settled, Outcome::Delivered(AgentChatDelivery::Relaunching));
    }

    #[test]
    fn a_queue_that_refuses_the_copy_says_why() {
        let settled = settle(
            refused("agent_conversation_steer_unsupported"),
            || panic!("nothing was recorded"),
            || refused("agent_conversation_not_found"),
        );
        assert_eq!(settled, refused("agent_conversation_not_found"));
    }

    #[test]
    fn a_press_names_the_same_ids_each_time_and_its_queued_copy_others() {
        let ids = PressIds::of("press-1");
        assert_eq!(ids, PressIds::of("press-1"));
        assert_eq!(ids.direct.client_message_id, "phone-message-press-1");
        assert_eq!(ids.direct.turn_id, "phone-turn-press-1");
        assert_eq!(ids.queued.client_message_id, "phone-queued-press-1");
        assert_eq!(ids.queued.turn_id, "phone-queued-turn-press-1");
    }
}
