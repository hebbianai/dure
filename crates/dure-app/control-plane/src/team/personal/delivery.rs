//! The existing delivery records behind a page the personal workspace
//! authorized. Inbox progress and reply correlation share these identities.

use dure_team::conversation::Delivery;
use dure_team::id::{AgentRef, ClientId, HomeId, ResourceId};

use super::{Opened, PersonalError};

impl Opened {
    /// A delivery still counts when taken, dropped, or deleted. Only the
    /// launch journal can have assigned the first note's delivery ID.
    pub(crate) async fn has_followup(
        &self,
        home: &HomeId,
        agent: &AgentRef,
        start: &ClientId,
        since_ms: i64,
    ) -> Result<bool, PersonalError> {
        use dure_team::host::Happened;
        use std::collections::BTreeSet;

        const PAGE: u64 = 200;
        let (at, who) = (home.clone(), agent.clone());
        let Some((id, mut end)) = self
            .look(move |facts| Some((facts.agent_principal(&at, &who)?, facts.log_head())))
            .await?
        else {
            return Ok(false);
        };

        // A fresh run can have entered direct conversations and channels,
        // even ones it has since left. Page the log back to launch, giving
        // the workspace back between pages if the caller runs out of time.
        let mut places = BTreeSet::new();
        while end > 0 {
            let count = end.min(PAGE);
            end -= count;
            let page = self
                .look(move |facts| facts.log_after(end, count as usize))
                .await?;
            if page.len() as u64 != count {
                return Err(PersonalError::Unavailable("incomplete Work log".into()));
            }
            let reached_start = page[0].at_ms < since_ms;
            for entry in page {
                if let Happened::Entered {
                    conversation,
                    principal,
                } = entry.happened
                    && principal == id
                {
                    places.insert(conversation);
                }
            }
            if reached_start {
                break;
            }
        }
        for place in places {
            let conversation = place.clone();
            let mut end = self
                .look(move |facts| facts.conversation(&conversation))
                .await?
                .ok_or_else(|| PersonalError::Unavailable("missing Work conversation".into()))?
                .last_seq;
            while end > 0 {
                let after = end.saturating_sub(PAGE);
                let deliveries = self
                    .message_deliveries(place.clone(), (after + 1..=end).collect())
                    .await?;
                if deliveries.iter().any(|d| {
                    &d.home == home && &d.agent == agent && d.id.as_str() != start.as_str()
                }) {
                    return Ok(true);
                }
                end = after;
            }
        }
        Ok(false)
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
