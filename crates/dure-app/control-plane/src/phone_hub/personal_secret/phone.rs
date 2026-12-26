//! The personal workspace hosted by the paired connection is the only
//! destination. Nothing here looks up a screen, a box or a server route.
use super::*;
use crate::team::{Offered, Opened};
use dure_phone_hub::secret::{Failure, Outcome, SecretPhone};
use dure_team::id::HomeId;
use protocol::{Action, Lifetime, Preview, Refusal, Reply, SecretValue, Source, Submission};

struct Recipient {
    opened: Opened,
    home: HomeId,
    target: offer::Target,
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
        #[cfg(test)]
        {
            let pause = secrets(state).test().pause_lookup.take();
            if let Some(pause) = pause {
                pause.wait().await;
            }
        }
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
            target,
            agent,
            name,
        })
    }

    async fn inspect(self, holder: &Secrets, seq: Option<u64>) -> Result<Reply, Refusal> {
        let asked = match seq {
            Some(seq) => self
                .opened
                .secret_card(&self.home, self.target.conversation.clone(), seq)
                .await
                .map_err(|_| Refusal::TargetUnavailable)?,
            None => None,
        };
        let (kept, now_ms) = holder.0.kept();
        let held = kept.iter().find(|it| {
            Some(it.seq) == seq
                && it.conversation == self.target.conversation
                && it.agent == self.agent
                && it.active()
        });
        let card = if let Some(it) = held {
            // A phone can read the committed row before installation.
            // SettledCard would retire its inspection for this conversation.
            if matches!(it.state, Holding::Pending(_)) {
                return Err(Refusal::TargetUnavailable);
            }
            Preview::Held {
                label: it.label.clone(),
                source: it.source.clone(),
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

    async fn stage(
        &self,
        state: &ServiceState,
        action: &Action,
        id: ClientId,
        source: Source,
    ) -> Result<Offered<Slot>, Failure> {
        let conversation = self.target.conversation.clone();
        match action {
            Action::Answer { seq } => {
                let outcome = answer::stage(
                    state,
                    &self.opened,
                    &self.home,
                    CardRef {
                        conversation,
                        seq: *seq,
                    },
                    id,
                    answer::From::Phone(&self.agent, source),
                )
                .await
                .map_err(|error| {
                    if error.code == "team_refused" {
                        Refusal::SettledCard
                    } else {
                        Refusal::TargetUnavailable
                    }
                })?;
                match outcome {
                    answer::Answer::Pending => Err(Failure::Unconfirmed),
                    answer::Answer::Known => Ok(Offered::Known(*seq)),
                    answer::Answer::New(slot) => Ok(Offered::New(slot)),
                    answer::Answer::Refused(reason) => Err(reason.into()),
                    answer::Answer::Declined(_) => Err(Refusal::SettledCard.into()),
                }
            }
            Action::SendFirst { label } => {
                let post = offer::Post {
                    agent: Some(self.agent.clone()),
                    conversation,
                    id,
                    label: label.clone(),
                    deadline_ms: None,
                    source,
                };
                offer::stage(secrets(state), &self.opened, self.home.clone(), post)
                    .await
                    .map_err(|_| Refusal::TargetUnavailable.into())
            }
        }
    }

    async fn give(
        self,
        state: &ServiceState,
        phone: &SecretPhone<'_>,
        action: Action,
        raw_id: String,
        value: SecretValue,
    ) -> Outcome {
        let label = match &action {
            Action::SendFirst { label } if !offer::valid(label, value.text()) => {
                return Err(Refusal::InvalidInput.into());
            }
            Action::SendFirst { label } => Some(label.as_str()),
            Action::Answer { .. } => None,
        };
        let (device, name) =
            phone.authorized(|origin| (origin.device_id.to_owned(), origin.card_name()))?;
        // The initial NUL keeps this digest input distinct from every desktop request ID.
        let id = submission_id(
            "offer",
            &format!("\0phone:{}:{device}:{raw_id}", device.len()),
        )
        .map_err(|_| Refusal::InvalidInput)?;
        let held = secrets(state);
        let stage = self
            .stage(state, &action, id, Source::Phone { name })
            .await?;
        #[cfg(test)]
        {
            let pause = held.test().pause_install.take();
            if let Some(pause) = pause {
                pause.wait().await;
                pause.wait().await;
            }
        }
        // A new session of this same agent is fine. A stopped session
        // cannot receive a new value.
        if offer::direct(state, &self.opened, &self.home, &self.target)
            .await
            .ok()
            .flatten()
            .is_none_or(|(agent, _)| agent != self.agent)
        {
            return Err(Refusal::TargetUnavailable.into());
        }
        phone.at_write(|_| -> Outcome {
            let seq = match stage {
                Offered::New(slot) => {
                    let seq = slot.seq;
                    if held
                        .accept(slot, HeldValue::Phone(value))
                        .is_none_or(|card| card["state"] != "held")
                    {
                        return Err(Refusal::SettledCard.into());
                    }
                    seq
                }
                Offered::Known(seq) => match held.repeat(
                    &self.target.conversation,
                    seq,
                    self.agent.as_str(),
                    label,
                    None,
                    value.text(),
                ) {
                    Repeat::Same => seq,
                    Repeat::Pending => return Err(Failure::Unconfirmed),
                    Repeat::Gone | Repeat::Different => return Err(Refusal::SettledCard.into()),
                },
                Offered::Refused(reason) => return Err(reason.into()),
            };
            Ok(Reply::Accepted {
                submission_id: raw_id,
                conversation: self.target.conversation.as_str().to_owned(),
                seq,
            })
        })?
    }
}

pub(in crate::phone_hub) fn serve(
    phones: &crate::phone_hub::chats::BackendChats,
    state: &ServiceState,
    workspace: &Arc<crate::team::PersonalWorkspace>,
    phone: &SecretPhone<'_>,
    request: protocol::Request,
) -> Outcome {
    let holder = secrets(state);
    // Stop waiting at the same deadline across both stages. Before a
    // write starts it is still possible to give a definite refusal.
    let remaining = || {
        let time = phone.remaining();
        #[cfg(test)]
        let time = holder
            .test()
            .phone_limit
            .map_or(time, |limit| time.min(limit));
        time
    };
    let resolve = |conversation, agent_id| {
        phones
            .wait(
                remaining(),
                Recipient::resolve(state, workspace, conversation, agent_id),
            )
            .ok_or(Refusal::TargetUnavailable)?
    };
    let reply = match request {
        protocol::Request::Inspect {
            conversation,
            agent_id,
            seq,
        } => {
            let recipient = resolve(conversation, agent_id)?;
            let preview = phones
                .wait(remaining(), recipient.inspect(holder, seq))
                .ok_or(Refusal::TargetUnavailable)??;
            phone.at_write(|_| preview)?
        }
        protocol::Request::Give(
            Submission {
                submission_id,
                conversation,
                agent_id,
                action,
                lifetime,
            },
            value,
        ) => {
            if !matches!(lifetime, Lifetime::Once {}) {
                return Err(Refusal::UnsupportedLifetime.into());
            }
            let recipient = resolve(conversation, agent_id)?;
            phones
                .wait(
                    remaining(),
                    recipient.give(state, phone, action, submission_id, value),
                )
                .ok_or(Failure::Unconfirmed)??
        }
        protocol::Request::TakeBack { conversation, seq } => {
            let conversation = ResourceId::new(conversation).map_err(|_| Refusal::InvalidInput)?;
            match phone.at_write(|_| holder.take_back(&conversation, seq))? {
                None => Reply::Refused {
                    reason: Refusal::SettledCard,
                },
                Some(receipt) => {
                    phones
                        .wait(remaining(), receipt.saved())
                        .and_then(Result::ok)
                        .ok_or(Failure::Unconfirmed)?;
                    Reply::TakenBack {}
                }
            }
        }
    };
    if matches!(reply, Reply::Accepted { .. } | Reply::TakenBack {}) {
        state.phone_hub.personal_progress.invalidate();
    }
    Ok(reply)
}
