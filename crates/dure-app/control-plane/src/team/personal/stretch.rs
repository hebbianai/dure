//! A stretch ends only when an answer covers every preceding person message.
//! Partial answers keep its first sequence, including after a restart.

use dure_team::conversation::{Message, Range, dm_parties};
use dure_team::host::Among;
use dure_team::id::{AgentRef, HomeId, PrincipalId};

use super::{Opened, PersonalError, replies::answered_through};

pub(crate) struct UnansweredStretch {
    pub first: u64,
    pub messages: Vec<Message>,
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
            stretch(page, &person, &principal)
        })
        .await
    }
}

fn stretch(
    page: Vec<Message>,
    person: &PrincipalId,
    agent: &PrincipalId,
) -> Option<UnansweredStretch> {
    let mut known_start = page.len() < 200;
    let mut first = None;
    let mut latest_person = None;
    let mut waiting = Vec::<Message>::new();
    for message in page {
        if &message.author == person {
            first.get_or_insert(message.seq);
            latest_person = Some(message.seq);
            if message.deleted_at_ms.is_none() {
                waiting.push(message);
            }
        } else if &message.author == agent {
            let through = answered_through(&message);
            waiting.retain(|message| message.seq > through);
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
    Some(UnansweredStretch {
        first: first?,
        messages: waiting,
    })
}
