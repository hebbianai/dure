//! The personal workspace hosted by the paired connection is the only
//! destination. Nothing here looks up a screen, a box or a server route.
use super::*;
use crate::team::Opened;
use dure_team::id::HomeId;
use protocol::{Preview, Reply, Source};

type Refusal = SecretRefusal;

struct Recipient {
    opened: Opened,
    home: HomeId,
    conversation: ResourceId,
    agent: AgentRef,
    name: String,
}

impl Recipient {
    async fn resolve(
        state: &ServiceState,
        workspace: &Arc<crate::team::PersonalWorkspace>,
        conversation: String,
        agent_id: String,
    ) -> Result<Self, Refusal> {
        let target = offer::Target {
            conversation: ResourceId::new(conversation).map_err(|_| Refusal::InvalidInput)?,
            agent_id: AgentIdV1::new(agent_id).map_err(|_| Refusal::InvalidInput)?,
        };
        let (opened, home) = opened(state, Some(workspace))
            .await
            .map_err(|_| Refusal::TargetUnavailable)?;
        let (agent, name) = offer::direct(state, &opened, &home, &target)
            .await
            .ok()
            .flatten()
            .ok_or(Refusal::TargetUnavailable)?;
        Ok(Self {
            opened,
            home,
            conversation: target.conversation,
            agent,
            name,
        })
    }

    async fn inspect(self, holder: &Secrets, seq: Option<u64>) -> Result<Reply, Refusal> {
        let asked = match seq {
            Some(seq) => self
                .opened
                .secret_card(&self.home, self.conversation.clone(), seq)
                .await
                .map_err(|_| Refusal::TargetUnavailable)?,
            None => None,
        };
        let (kept, now_ms) = holder.0.kept();
        let held = kept.iter().find(|it| {
            Some(it.seq) == seq
                && it.conversation == self.conversation
                && it.agent == self.agent
                && matches!(it.state, Holding::Ready(_))
        });
        let card = if let Some(it) = held {
            Preview::Held {
                label: it.label.clone(),
                source: Source::Computer {},
            }
        } else {
            let preview = if seq.is_some() {
                let card = asked
                    .filter(|card| card.open && card.agent == self.agent)
                    .ok_or(Refusal::SettledCard)?;
                Preview::Asked {
                    label: card.label,
                    name: card.name,
                    command: card.command,
                    folder: card.folder,
                }
            } else {
                Preview::Offer {}
            };
            if !Secrets::room(&kept, &self.agent) {
                return Err(Refusal::NoRoom);
            }
            preview
        };
        Ok(Reply::Preview {
            agent: self.name,
            card,
            until: false,
            now_ms,
        })
    }
}
