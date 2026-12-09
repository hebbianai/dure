//! Retention on the host: setting it, and the sweep that removes what it
//! no longer keeps.

use super::decide::Draft;
use super::log::with_log;
use super::{Change, Host, Refusal, Reply};
use crate::id::ResourceId;
use crate::names::action;
use crate::policy::Actor;
use crate::retention::{
    MAX_FILES_DROPPED_AT_ONCE, Retention, UNATTACHED_FOR_MS, check_retention, sweep,
};

impl Host<'_> {
    /// The retention that holds for `conversation`: its own, else the
    /// organization's, else none. A hold on the organization holds every
    /// conversation, whatever each one set for itself: a hold stops all
    /// removal.
    pub(super) fn retention(&self, conversation: &ResourceId) -> Option<Retention> {
        let organization = self.facts.retention(None);
        let held = organization.is_some_and(|set| set.hold);
        self.facts
            .retention(Some(conversation))
            .or(organization)
            .map(|set| Retention {
                hold: set.hold || held,
                ..set
            })
    }
}

impl Draft<'_> {
    /// Sets how long messages are kept: in one conversation, or with none
    /// named, in the organization. Without `to`, what was set there is
    /// removed and the next wider one holds again.
    pub(super) fn set_retention(
        &mut self,
        actor: &Actor,
        conversation: Option<&ResourceId>,
        to: Option<&Retention>,
    ) -> Result<Reply, Refusal> {
        self.allow(
            actor,
            action::ORGANIZATION_MANAGE,
            &self.host.organization_ref(),
        )?;
        if let Some(conversation) = conversation {
            self.conversation(conversation)?;
        }
        if let Some(retention) = to {
            check_retention(retention).map_err(|why| Refusal::InvalidRetention(why.into()))?;
        }
        if self.host.facts.retention(conversation).as_ref() != to {
            self.changes.push(Change::SetRetention {
                conversation: conversation.cloned(),
                to: to.copied(),
            });
        }
        Ok(Reply::Done)
    }
}

/// What one sweep of one conversation removes at `now_ms`: the oldest
/// messages its retention no longer keeps, a batch at a time, and files
/// that waited a day for a message to carry them. Whatever runs sweeps
/// calls this for each conversation, and again while it removes anything.
///
/// A sweep is nobody's command: it carries out what whoever manages the
/// organization set.
pub fn swept(host: &Host<'_>, conversation: &ResourceId, now_ms: i64) -> Vec<Change> {
    let Some(found) = host.facts.conversation(conversation) else {
        return Vec::new();
    };
    let retention = host.retention(conversation).unwrap_or_default();
    if retention.hold {
        return Vec::new();
    }
    let mut changes = Vec::new();
    let aged_through = retention.max_age_ms.map_or(0, |age| {
        host.facts
            .seq_before(conversation, now_ms.saturating_sub(age))
    });
    if let Some(through) = sweep(
        &retention,
        found.purged_through,
        found.last_seq,
        aged_through,
    ) {
        changes.push(Change::Purge {
            conversation: conversation.clone(),
            through,
            at_ms: now_ms,
        });
    }
    let stale = host.facts.stale_uploads(
        conversation,
        now_ms.saturating_sub(UNATTACHED_FOR_MS),
        MAX_FILES_DROPPED_AT_ONCE,
    );
    changes.extend(stale.into_iter().map(|id| Change::DropUpload {
        conversation: conversation.clone(),
        id,
    }));
    with_log(host.policy, changes, now_ms)
}
