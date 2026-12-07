//! Alerts: what a person chose, who a message alerts, and deciding each
//! alert again at the moment it is sent.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::{Change, Host, Refusal, Reply};
use crate::admission::{MEMBER_ALERTS, reach_used};
use crate::conversation::{Conversation, Message, Sender};
use crate::id::{PrincipalId, PrincipalKind, ResourceId};
use crate::names::action;
use crate::notify::{
    Alert, AlertReason, MAX_FOLLOWERS_ALERTED, MAX_MUTED, NotificationPref, alerts,
};
use crate::policy::{Actor, Context};

/// What a person chose that holds everywhere: what alerts them where they
/// chose nothing else, and whom they muted.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chosen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<NotificationPref>,
    pub muted: Vec<PrincipalId>,
}

/// One alert, about to go to a person's devices, with the message as it
/// is now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notice {
    pub alert: Alert,
    pub message: Message,
}

impl Host<'_> {
    /// What `person` chose for `conversation`: for it, else for every
    /// conversation, else what holds when nothing was chosen.
    pub(super) fn pref(&self, person: &PrincipalId, conversation: &ResourceId) -> NotificationPref {
        self.facts
            .notification_pref(person, Some(conversation))
            .or_else(|| self.facts.notification_pref(person, None))
            .unwrap_or_default()
    }

    /// Whether `person` muted anyone a message comes from: its author, the
    /// owner of an agent that wrote it, or anyone that agent was working
    /// for. So muting someone is not undone by their agent, nor by an
    /// agent of someone else working for them.
    pub(super) fn muted_for(
        &self,
        person: &PrincipalId,
        author: &PrincipalId,
        on_behalf_of: &[PrincipalId],
    ) -> bool {
        let owner = self.owner_of(author);
        std::iter::once(author)
            .chain(owner.as_ref())
            .chain(on_behalf_of)
            .any(|from| self.facts.is_muted(person, from))
    }

    /// Whether `person` follows the thread of `root`. Whoever started a
    /// thread follows it until they say otherwise; anyone else follows it
    /// once they said so, or replied in it.
    pub(super) fn following(&self, person: &PrincipalId, root: &Message) -> bool {
        self.facts
            .follows(person, &root.conversation, root.seq)
            .unwrap_or(&root.author == person)
    }

    /// What `person` chose that holds everywhere.
    pub(super) fn chosen(&self, person: &Actor, context: &Context) -> Result<Chosen, Refusal> {
        self.allow(
            person,
            action::of(action::ORGANIZATION_READ),
            &self.organization_ref(),
            context,
        )?;
        Ok(Chosen {
            default: self.facts.notification_pref(&person.principal, None),
            muted: self.facts.muted(&person.principal, MAX_MUTED),
        })
    }
}

impl Draft<'_> {
    /// Stores what the person chose for one conversation they read, or
    /// with no conversation, for every one they chose nothing else for.
    /// Without `to`, what was chosen there is forgotten.
    pub(super) fn set_notifications(
        &mut self,
        person: &Actor,
        conversation: Option<&ResourceId>,
        to: Option<&NotificationPref>,
    ) -> Result<Reply, Refusal> {
        match conversation {
            Some(id) => {
                self.conversation(id)?;
                self.allow(
                    person,
                    action::CONVERSATION_READ,
                    &self.host.conversation_ref(id),
                )?;
            }
            None => self.allow(
                person,
                action::ORGANIZATION_READ,
                &self.host.organization_ref(),
            )?,
        }
        let chosen = self
            .host
            .facts
            .notification_pref(&person.principal, conversation);
        if chosen.as_ref() != to {
            self.changes.push(Change::SetNotifications {
                principal: person.principal.clone(),
                conversation: conversation.cloned(),
                to: to.copied(),
            });
        }
        Ok(Reply::Done)
    }

    /// Mutes a person for the caller, or stops muting them: what they and
    /// their agents write no longer alerts the caller.
    pub(super) fn mute_person(
        &mut self,
        person: &Actor,
        muted: &PrincipalId,
        on: bool,
    ) -> Result<Reply, Refusal> {
        self.allow(
            person,
            action::ORGANIZATION_READ,
            &self.host.organization_ref(),
        )?;
        let found = self
            .host
            .facts
            .principal(muted)
            .ok_or(Refusal::UnknownPrincipal)?;
        if !found.kind.is(PrincipalKind::PERSON) {
            return Err(Refusal::NotAPerson);
        }
        if self.host.facts.is_muted(&person.principal, muted) == on {
            return Ok(Reply::Done);
        }
        if on && self.host.facts.muted(&person.principal, MAX_MUTED).len() >= MAX_MUTED {
            return Err(Refusal::TooManyMuted);
        }
        self.changes.push(Change::Mute {
            principal: person.principal.clone(),
            person: muted.clone(),
            on,
        });
        Ok(Reply::Done)
    }

    /// Follows the thread a message belongs to, or stops following it.
    pub(super) fn follow_thread(
        &mut self,
        person: &Actor,
        conversation: &ResourceId,
        seq: u64,
        on: bool,
    ) -> Result<Reply, Refusal> {
        self.conversation(conversation)?;
        self.allow(
            person,
            action::CONVERSATION_READ,
            &self.host.conversation_ref(conversation),
        )?;
        let root = self.thread_of(conversation, seq)?;
        if self.host.following(&person.principal, &root) != on {
            self.changes.push(Change::Follow {
                principal: person.principal.clone(),
                conversation: conversation.clone(),
                root: root.seq,
                on,
            });
        }
        Ok(Reply::Done)
    }

    /// A person who replies in a thread follows it from then on, unless
    /// it is already recorded whether they do. An agent follows nothing:
    /// it is delivered to, not alerted.
    pub(super) fn follow_reply(&mut self, sender: &Sender, root: &Message) {
        let author = &sender.author;
        let said = self
            .host
            .facts
            .follows(author, &root.conversation, root.seq);
        if sender.kind.is(PrincipalKind::PERSON) && said.is_none() {
            self.changes.push(Change::Follow {
                principal: author.clone(),
                conversation: root.conversation.clone(),
                root: root.seq,
                on: true,
            });
        }
    }

    /// Queues an alert for each person a message alerts: those it names,
    /// the other side of a direct conversation, and whoever follows its
    /// thread. Each only if they are a person who reads the conversation,
    /// chose to be alerted by it, and the sender's alerts are not used up.
    pub(super) fn alert(
        &mut self,
        sender: &Sender,
        found: &Conversation,
        root: Option<&Message>,
        message: &Message,
    ) {
        let place = self.host.conversation_ref(&found.id);
        for (person, why) in self.alerted(sender, found, root, &message.mentions) {
            let reads = self.allows(
                &self.host.standing(&person),
                action::CONVERSATION_READ,
                &place,
            );
            let muted = self
                .host
                .muted_for(&person, &message.author, &message.on_behalf_of);
            let pref = self.host.pref(&person, &found.id);
            if !reads || !alerts(why, &pref, muted, self.context.now_ms) {
                continue;
            }
            // What is wholly the person's own request alerts them at
            // nobody's cost. Anything else uses the alerts of the person
            // whose request it is.
            if let Some(charged) = reach_used(sender, Some(&person)) {
                let gate = self.gate(&MEMBER_ALERTS, Some(charged), None);
                if !self.admission(&gate, 1).is_accepted() {
                    continue;
                }
                self.count(&gate);
            }
            self.changes.push(Change::Alert(Alert {
                principal: person,
                conversation: found.id.clone(),
                seq: message.seq,
                why,
                at_ms: self.context.now_ms,
            }));
        }
    }

    /// The people a message could alert, each once with the strongest
    /// reason, never its author.
    fn alerted(
        &self,
        sender: &Sender,
        found: &Conversation,
        root: Option<&Message>,
        mentions: &[PrincipalId],
    ) -> Vec<(PrincipalId, AlertReason)> {
        let named = mentions
            .iter()
            .map(|person| (person.clone(), AlertReason::Mention));
        let direct = found
            .parties
            .iter()
            .flatten()
            .map(|party| (party.clone(), AlertReason::Direct));
        let mut following = Vec::new();
        if let Some(root) = root {
            if self.host.following(&root.author, root) {
                following.push(root.author.clone());
            }
            following.extend(self.host.facts.followers(
                &root.conversation,
                root.seq,
                MAX_FOLLOWERS_ALERTED,
            ));
        }
        let thread = following
            .into_iter()
            .map(|person| (person, AlertReason::Thread));

        let mut alerted: Vec<(PrincipalId, AlertReason)> = Vec::new();
        for (person, why) in named.chain(direct).chain(thread) {
            let is_person = self
                .host
                .facts
                .principal(&person)
                .is_some_and(|facts| facts.kind.is(PrincipalKind::PERSON));
            let known = alerted.iter().any(|(already, _)| already == &person);
            if is_person && !known && person != sender.author {
                alerted.push((person, why));
            }
        }
        alerted
    }
}

/// Decides, at `now_ms`, whether a queued alert still goes out, and with
/// what. Between a post and its alert the message can be deleted, the
/// person can lose their place or mute what it came from: so everything
/// that allowed the alert is asked again here, and the message is read as
/// it is now.
pub fn announce(host: &Host<'_>, alert: &Alert, now_ms: i64) -> Option<Notice> {
    let context = Context {
        now_ms,
        attested: false,
    };
    let reads = host.allows(
        &host.standing(&alert.principal),
        action::of(action::CONVERSATION_READ),
        &host.conversation_ref(&alert.conversation),
        &context,
    );
    let message = host
        .facts
        .message(&alert.conversation, alert.seq)
        .filter(|message| message.deleted_at_ms.is_none())?;
    let muted = host.muted_for(&alert.principal, &message.author, &message.on_behalf_of);
    let pref = host.pref(&alert.principal, &alert.conversation);
    (reads && alerts(alert.why, &pref, muted, now_ms)).then(|| Notice {
        alert: alert.clone(),
        message,
    })
}
