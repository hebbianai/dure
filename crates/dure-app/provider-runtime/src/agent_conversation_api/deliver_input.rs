//! `agent_conversation.deliver_input`: the one place that decides where a
//! client's input to an agent goes (#2133).
//!
//! The input joins the running turn, starts one while none runs, or waits in
//! the conversation's queue, tried in that order. After each step what the
//! store keeps under the input's ID decides whether the next one runs, not
//! the refusal's reason: a turn can start or end under any of them. The
//! store's guards on that ID stop the second of two attempts at once. Only a
//! steer its provider refused, which the conversation keeps without the agent
//! hearing it, gives the input a second ID ([`refused_steer_requeue`]).

use dure_app::{
    AgentDeliverInputV1, AgentInputDeliveryV1, AgentInputOriginV1, AgentInputReceiptV1,
    AgentQueuedInputRouteV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore, AgentStartTurnIntentV1,
    AgentTimelineStore, AgentTurnEffectStateV1,
};
use serde_json::{Value, json};

use super::{AgentConversationApi, AgentConversationApiErrorV1, InputState, refused_steer_requeue};

// Losing a provider's acknowledgment does not prove it rejected the
// message. Never submit it again under the fallback queue ID.
pub(super) fn unconfirmed(receipt: &dure_app::AgentTurnEffectReceiptV1) -> bool {
    dure_app::agent_input_is_unconfirmed(receipt.provider_receipt.as_ref())
}

/// Where one input stands for [`AgentConversationApi::deliver_client_input`].
enum Standing {
    /// The record that answers where it went.
    Kept(Box<AgentInputReceiptV1>),
    /// Nothing is kept under its ID.
    Undelivered,
    /// Kept as a steer its provider refused, with no queued copy yet.
    SteerRefused,
}

impl<S> AgentConversationApi<S>
where
    S: AgentTimelineStore + AgentQueuedTurnStore + 'static,
{
    /// Delivers one input and answers where it went, with the record the
    /// conversation keeps of it. The same input sent again is looked up, not
    /// delivered again. Refusals sent nothing: `Conflict` means that its ID
    /// belongs to other text, `NotFound` that the conversation is gone, and
    /// `RuntimeUnavailable` that it takes no input now. After `StoreFailed`
    /// the input may have been delivered.
    pub(super) async fn deliver_client_input(
        &self,
        body: &Value,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<Value, AgentConversationApiErrorV1> {
        let invalid = AgentConversationApiErrorV1::RequestInvalid;
        let request: AgentDeliverInputV1 =
            serde_json::from_value(body.clone()).map_err(|_| invalid.clone())?;
        // A runtime replaced meanwhile refuses every step, and so can another
        // attempt with this ID that is between two of them. The second pass
        // goes to the new runtime, or finishes what that attempt recorded.
        let mut passes = 2;
        loop {
            passes -= 1;
            let binding = self
                .service
                .binding(&request.interaction_session_id)
                .await?
                .ok_or(AgentConversationApiErrorV1::NotFound)?;
            let intent = request.clone().on(binding.runtime);
            intent.validate().map_err(|_| invalid.clone())?;
            // The second ID it may need has to be one, before anything is written.
            refused_steer_requeue(&intent)?;

            if let Standing::Kept(kept) = self.standing(&intent).await? {
                return self.answer(&intent, &kept).await;
            }
            self.accept_client(&intent, origin).await?;
            if self.steer_input(&intent, origin).await? == InputState::Undelivered {
                // Refused before anything was recorded while a turn runs, or
                // while the provider is gone.
                let _ = self.start_turn_intent(&intent, origin).await;
            }
            // Queued as the look found it: a record made after it is not
            // taken for a refused steer, and the store refuses the queue
            // under an ID that has a turn.
            let state = match self.standing(&intent).await? {
                Standing::Kept(kept) => return self.answer(&intent, &kept).await,
                Standing::Undelivered => InputState::Undelivered,
                Standing::SteerRefused => InputState::SteerRefused,
            };
            let queued = self
                .queue_unsteered(&intent, state, origin, AgentQueuedInputRouteV1::Sent)
                .await;
            match self.standing(&intent).await? {
                Standing::Kept(kept) => return self.answer(&intent, &kept).await,
                // Another attempt recorded its refused steer meanwhile: one
                // more pass queues its copy. That happens once per input.
                Standing::SteerRefused if state == InputState::Undelivered => passes += 1,
                _ => {}
            }
            if passes == 0 {
                // Nothing reached the agent: no record, or a steer its
                // provider refused.
                return Err(match queued {
                    Err(AgentConversationApiErrorV1::Conflict) => {
                        AgentConversationApiErrorV1::RuntimeUnavailable
                    }
                    Err(error) => error,
                    Ok(_) => AgentConversationApiErrorV1::StoreFailed,
                });
            }
        }
    }

    /// Where the input stands, by what the conversation keeps under its own
    /// ID, or under its second one after a refused steer.
    async fn standing(
        &self,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<Standing, AgentConversationApiErrorV1> {
        let session = &intent.interaction_session_id;
        let Some(kept) = self.kept(session, &intent.client_message_id).await? else {
            return Ok(Standing::Undelivered);
        };
        // A failed record of any turn but its own is a steer. Other text
        // under this ID is never queued under its second one.
        let steer_refused = matches!(&kept, AgentInputReceiptV1::Turn { receipt }
            if receipt.state == AgentTurnEffectStateV1::Failed
                && !unconfirmed(receipt)
                && receipt.intent.turn_id != intent.turn_id
                && receipt.intent.input == intent.input);
        if !steer_refused {
            return Ok(Standing::Kept(Box::new(kept)));
        }
        let queued = refused_steer_requeue(intent)?;
        let kept = self.kept(session, &queued.client_message_id).await?;
        Ok(kept.map_or(Standing::SteerRefused, |kept| {
            Standing::Kept(Box::new(kept))
        }))
    }

    async fn answer(
        &self,
        intent: &AgentStartTurnIntentV1,
        kept: &AgentInputReceiptV1,
    ) -> Result<Value, AgentConversationApiErrorV1> {
        if kept.intent().input != intent.input {
            return Err(AgentConversationApiErrorV1::Conflict);
        }
        let delivery = match kept {
            AgentInputReceiptV1::Queued { receipt } => match receipt.state {
                AgentQueuedTurnStateV1::Canceled => AgentInputDeliveryV1::Withdrawn,
                AgentQueuedTurnStateV1::Queued
                    if matches!(
                        self.commands(&intent.interaction_session_id).await,
                        Err(AgentConversationApiErrorV1::RuntimeUnavailable)
                    ) =>
                {
                    AgentInputDeliveryV1::Relaunching
                }
                AgentQueuedTurnStateV1::Queued | AgentQueuedTurnStateV1::Dispatched => {
                    AgentInputDeliveryV1::Queued
                }
            },
            AgentInputReceiptV1::Turn { receipt } => match receipt.state {
                AgentTurnEffectStateV1::Accepted
                    if receipt
                        .provider_receipt
                        .as_ref()
                        .is_some_and(|r| r["delivery"] == "queued") =>
                {
                    AgentInputDeliveryV1::Queued
                }
                AgentTurnEffectStateV1::Accepted if receipt.intent.turn_id == intent.turn_id => {
                    AgentInputDeliveryV1::Started
                }
                AgentTurnEffectStateV1::Accepted => AgentInputDeliveryV1::Steered,
                AgentTurnEffectStateV1::Failed if unconfirmed(receipt) => {
                    AgentInputDeliveryV1::Unconfirmed
                }
                AgentTurnEffectStateV1::Failed => AgentInputDeliveryV1::Refused,
                AgentTurnEffectStateV1::Prepared | AgentTurnEffectStateV1::Uncertain => {
                    AgentInputDeliveryV1::Unconfirmed
                }
            },
        };
        Ok(json!({ "schemaVersion": 1, "delivery": delivery, "input": kept }))
    }
}
