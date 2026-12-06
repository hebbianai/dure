//! Sending a delivery to an agent's home, decided again at the moment it
//! leaves.

use serde::{Deserialize, Serialize};

use super::{Change, Host};
use crate::conversation::{Delivery, DeliveryState};
use crate::id::{OrgId, PrincipalKind};
use crate::names::action;
use crate::policy::{Actor, Context};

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
    /// posted: nothing is sent, and the delivery is closed.
    Cancel(Change),
}

/// Decides, at `now_ms`, whether a pending delivery still goes out. Between
/// a post and its delivery a member can be removed or an agent unseated, so
/// what allowed the delivery is asked again here.
pub fn dispatch(host: &Host<'_>, delivery: &Delivery, now_ms: i64) -> Dispatch {
    let context = Context {
        now_ms,
        attested: false,
    };
    let place = host.conversation_ref(&delivery.conversation);
    let sender = &delivery.sender;
    // An agent reaches another agent for the person it was working for.
    let reaching = if sender.kind.is(PrincipalKind::AGENT) {
        Actor {
            on_behalf_of: Some(sender.requester.clone()),
            ..Actor::of(sender.author.clone())
        }
    } else {
        Actor::of(sender.author.clone())
    };
    let still_reaches = host.allows(
        &reaching,
        action::of(action::MENTION_AGENT),
        &place,
        &context,
    );
    let still_seated = host.allows(
        &Actor::of(delivery.principal.clone()),
        action::of(action::CONVERSATION_READ),
        &place,
        &context,
    );
    if still_reaches && still_seated {
        Dispatch::Send(Deliver {
            organization: host.organization.clone(),
            delivery: delivery.clone(),
        })
    } else {
        Dispatch::Cancel(Change::SettleDelivery {
            id: delivery.id.clone(),
            state: DeliveryState::Cancelled,
        })
    }
}
