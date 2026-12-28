//! Sending a delivery to an agent's home, decided again at the moment it
//! leaves.

use serde::{Deserialize, Serialize};

use super::{Change, Host};
use crate::conversation::{Delivery, DeliveryState};
use crate::id::OrgId;
use crate::names::action;
use crate::policy::{Attested, Context};

/// What a host tells an agent's home: one message for one of its agents.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Deliver {
    pub organization: OrgId,
    pub delivery: Delivery,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Dispatch {
    Send(Deliver),
    /// The sender or the agent lost their place since the message was
    /// posted, or the message was deleted or swept away: nothing is sent,
    /// and the delivery is closed.
    Cancel(Change),
}

/// Decides, at `now_ms`, whether a pending delivery still goes out or
/// a home can refresh one it holds. Between
/// a post and its delivery a member can be removed or an agent unseated, so
/// what allowed the delivery is asked again here.
pub fn dispatch(host: &Host<'_>, delivery: &Delivery, now_ms: i64) -> Dispatch {
    // A caller may have selected the ID before an edit. Only the stored
    // sender, recipient and words may cross the link.
    let cancel = || {
        Dispatch::Cancel(Change::SettleDelivery {
            id: delivery.id.clone(),
            state: DeliveryState::Cancelled,
        })
    };
    let Some(mut current) = host.facts.delivery(&delivery.id) else {
        return cancel();
    };
    if !delivery.valid_update()
        || !current.valid_update()
        || current.home != delivery.home
        || !matches!(current.state, DeliveryState::Pending | DeliveryState::Held)
    {
        return cancel();
    }
    let delivery = &current;
    let context = Context {
        now_ms,
        attested: Attested::No,
    };
    let place = host.conversation_ref(&delivery.conversation);
    // The sender as it was when it sent, and the agent under the agents
    // that manage it now: unseating a manager closes what is below it.
    let reaching = host.sent_as(&delivery.sender);
    let recipient = host.standing(&delivery.principal);
    // A person is asked about on any device of theirs: the delivery does
    // not say which one they wrote from.
    let still_reaches = host.allows_anywhere(&reaching, action::MENTION_AGENT, &place, now_ms);
    let still_seated = host.allows(
        &recipient,
        action::of(action::CONVERSATION_READ),
        &place,
        &context,
    );
    // A message deleted or swept away before it was delivered is not
    // delivered: its text is no longer anyone's to read.
    let Some(message) = host.facts.message(&delivery.conversation, delivery.seq) else {
        return cancel();
    };
    if !still_reaches
        || !still_seated
        || message.deleted_at_ms.is_some() != delivery.retracted()
        || message.author != delivery.sender.author
    {
        return cancel();
    }
    // The host drops its second copy of the body once the home holds it.
    if delivery.state == DeliveryState::Held && !delivery.retracted() {
        current.body = message.body;
    }
    Dispatch::Send(Deliver {
        organization: host.organization.clone(),
        delivery: current,
    })
}
