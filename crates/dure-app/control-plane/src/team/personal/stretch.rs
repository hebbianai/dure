//! A stretch ends only when an answer covers every preceding person message.
//! The first waiting input identifies a revision. Unedited reminders keep
//! the original stretch identity across partial answers and restarts.

use dure_team::conversation::{Message, Range, dm_parties};
use dure_team::host::Among;
use dure_team::id::{AgentRef, HomeId, PrincipalId};

use super::{Opened, PersonalError, replies::answered_through};

pub(crate) struct UnansweredStretch {
    pub first: u64,
    pub started: u64,
    pub revision: Option<dure_team::id::DeliveryId>,
    pub messages: Vec<Message>,
}

impl UnansweredStretch {
    pub(crate) fn reminder_start(&self) -> u64 {
        if self.revision.is_some() {
            self.first
        } else {
            self.started
        }
    }
}

impl Opened {
    pub(crate) async fn unanswered_stretch(
        &self,
        home: HomeId,
        agent: AgentRef,
    ) -> Result<Option<UnansweredStretch>, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            let principal = facts.agent_principal(&home, &agent)?;
            let conversation = facts.dm_between(&dm_parties(&person, &principal))?;
            let page = facts.messages(&conversation, Among::All, Range::Latest, 200);
            stretch(page, &person, &principal, |seq| {
                let delivery = facts
                    .message_deliveries(&conversation, seq)
                    .into_iter()
                    .find(|d| d.principal == principal)?;
                Some((delivery.update?.after, delivery.id))
            })
        })
        .await
    }
}

fn stretch(
    page: Vec<Message>,
    person: &PrincipalId,
    agent: &PrincipalId,
    revision: impl Fn(u64) -> Option<(u64, dure_team::id::DeliveryId)>,
) -> Option<UnansweredStretch> {
    let mut known_start = page.len() < 200;
    let mut first = None;
    let mut latest_person = None;
    let mut waiting = Vec::<Message>::new();
    let mut edits = std::collections::BTreeMap::new();
    for message in page {
        if &message.author == person {
            first.get_or_insert(message.seq);
            latest_person = Some(message.seq);
            if message.deleted_at_ms.is_none() {
                if message.edited_at_ms.is_some()
                    && let Some(update) = revision(message.seq)
                {
                    edits.insert(message.seq, update);
                }
                waiting.push(message);
            }
        } else if &message.author == agent {
            let through = answered_through(&message);
            waiting.retain(|input| {
                input.seq > through
                    || edits
                        .get(&input.seq)
                        .is_some_and(|(after, _)| message.seq <= *after)
            });
            edits.retain(|&seq, (after, _)| seq > through || message.seq <= *after);
            if waiting.is_empty()
                && (latest_person.is_some_and(|seq| seq <= through)
                    || through == message.seq.saturating_sub(1))
            {
                first = None;
                latest_person = None;
                known_start = true;
            }
        }
    }
    if !known_start || waiting.is_empty() {
        return None;
    }
    let started = first?;
    let first = waiting.first()?.seq;
    Some(UnansweredStretch {
        first,
        started,
        revision: edits.remove(&first).map(|(_, id)| id),
        messages: waiting,
    })
}
