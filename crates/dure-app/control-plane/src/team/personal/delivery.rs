//! The existing delivery records behind a page the personal workspace
//! authorized. Inbox progress and reply correlation share these identities.

use dure_team::conversation::{Delivery, DeliveryState};
use dure_team::host::{Change, Served};
use dure_team::id::{DeliveryId, ResourceId};

use super::{Opened, PersonalError};

impl Opened {
    /// Resolve a wake against its actual delivery. An earlier wake cannot
    /// preview new words under the old input ID, even after a restart.
    pub(crate) async fn wake_message(
        &self,
        conversation: ResourceId,
        seq: u64,
        delivery: String,
        queued: bool,
    ) -> Result<Option<dure_team::conversation::Message>, PersonalError> {
        let person = self.person.clone();
        let found = self
            .look(move |facts| {
                let mut message = facts.message(&conversation, seq)?;
                if message.author != person {
                    return None;
                }
                let current = facts
                    .message_deliveries(&conversation, seq)
                    .into_iter()
                    .find(|d| d.id.as_str() == delivery && d.sender.author == person)?;
                if message.deleted_at_ms.is_some() != current.retracted() {
                    return None;
                }
                message.body = current.words(&message.body);
                Some((message, current.update))
            })
            .await?;
        let Some((message, update)) = found else {
            return Ok(None);
        };
        if !queued && update.is_none() {
            // A reply or edit can overtake an ordinary notification.
            return Ok(self
                .person_message(message.conversation.clone(), seq)
                .await?
                .filter(|latest| latest.body == message.body));
        }
        Ok(Some(message))
    }

    pub(crate) async fn current_delivery(
        &self,
        delivery: &Delivery,
    ) -> Result<bool, PersonalError> {
        let expected = delivery.clone();
        self.look(move |facts| {
            facts.delivery(&expected.id).as_ref() == Some(&expected)
                && facts
                    .message(&expected.conversation, expected.seq)
                    .is_some_and(|message| message.deleted_at_ms.is_some() == expected.retracted())
        })
        .await
    }

    /// The route had handed the previous version to a queue. Withdrawing
    /// that input leaves the same obligation as before it went to the queue.
    pub(crate) async fn unqueue(&self, delivery: Delivery) -> Result<(), PersonalError> {
        let kept = self.store.serve_home(move |host, _, _| {
            let mut next = delivery;
            let mut changes = Vec::new();
            if host.facts.delivery(&next.id).as_ref() == Some(&next)
                && let Some(update) = &mut next.update
                && let Some(previous) = update
                    .previous
                    .as_ref()
                    .and_then(|id| host.facts.delivery(id))
            {
                update.previous = previous.update.and_then(|old| old.previous);
                // A withdrawn correction can itself point to an earlier input.
                // Only the end of the chain proves there is nothing to retract.
                if update.retracted && update.previous.is_none() {
                    changes.push(Change::SettleDelivery {
                        id: next.id,
                        state: dure_team::conversation::DeliveryState::Dropped,
                    });
                } else {
                    changes.push(Change::ReviseDelivery(next));
                }
            }
            (
                Served {
                    answer: Ok(()),
                    changes,
                    effects: Vec::new(),
                },
                Vec::new(),
            )
        });
        super::refused_as_unavailable(kept.await.map_err(PersonalError::Store)?)
    }

    pub(crate) async fn delivery_by_id(
        &self,
        id: DeliveryId,
    ) -> Result<Option<Delivery>, PersonalError> {
        self.look(move |facts| facts.delivery(&id)).await
    }

    /// Deliveries for a deleted message: prior versions whose queued Chat inputs
    /// can be withdrawn, plus pending retraction notices that stay queued until
    /// their prior input itself is withdrawn.
    pub(crate) async fn deleted_deliveries(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<(Vec<Delivery>, Vec<Delivery>), PersonalError> {
        self.look(move |facts| {
            let mut withdraw = Vec::new();
            let mut retractions = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for latest in facts.message_deliveries(&conversation, seq) {
                let mut current = Some(latest);
                while let Some(delivery) = current {
                    if !seen.insert(delivery.id.clone()) {
                        break;
                    }
                    let previous = delivery
                        .update
                        .as_ref()
                        .and_then(|update| update.previous.clone());
                    if delivery.retracted() && previous.is_some() {
                        if delivery.state == DeliveryState::Pending {
                            retractions.push(delivery);
                        }
                    } else {
                        withdraw.push(delivery);
                    }
                    current = previous.and_then(|id| facts.delivery(&id));
                }
            }
            (withdraw, retractions)
        })
        .await
    }

    pub(crate) async fn message_deliveries(
        &self,
        conversation: ResourceId,
        seqs: Vec<u64>,
    ) -> Result<Vec<Delivery>, PersonalError> {
        self.store
            .message_deliveries(conversation, seqs)
            .await
            .map_err(PersonalError::Store)
    }
}
