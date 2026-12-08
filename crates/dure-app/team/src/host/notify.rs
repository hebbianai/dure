//! Alerts: what a person chose, who a message alerts, and deciding each
//! alert again at the moment it is sent.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::{Allowed, Change, Host, Refusal, Reply};
use crate::admission::{MEMBER_ALERTS, MEMBER_RELAY_ALERTS, Paid, reach_used};
use crate::conversation::{Conversation, Message, Sender};
use crate::id::{DeviceId, PrincipalId, PrincipalKind, ResourceId};
use crate::names::action;
use crate::notify::{
    Alert, AlertReason, Level, MAX_FOLLOWERS_ALERTED, MAX_FOLLOWERS_READ, MAX_MUTED,
    NotificationPref, alerts,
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
    /// The devices of theirs it may go to, when they read the conversation
    /// on some of their devices only. Nothing of it goes to any other.
    /// `None` when it may go to any device of theirs that is in use. One that
    /// was revoked or ran out gets nothing, in either case.
    pub devices: Option<Vec<DeviceId>>,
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
                self.conversation_for(person, action::CONVERSATION_READ, id)?;
            }
            None => self.allow(
                person,
                action::ORGANIZATION_READ,
                &self.host.organization_ref(),
            )?,
        }
        // A level a newer client names is not stored as something else.
        if to.is_some_and(|pref| pref.level == Level::Unknown) {
            return Err(Refusal::Unsupported);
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
        // Only a person is muted. An id that is nobody's is refused as one
        // that is an agent's: which ids there are is not told here.
        let found = self.host.facts.principal(muted);
        if !found.is_some_and(|found| found.kind.is(PrincipalKind::PERSON)) {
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
        self.conversation_for(person, action::CONVERSATION_READ, conversation)?;
        let root = self.host.thread_of(conversation, seq)?;
        // A "no" is recorded though they do not follow yet: it holds when
        // they reply later. A "yes" from whoever started the thread needs
        // no row.
        let said = self
            .host
            .facts
            .follows(&person.principal, conversation, root.seq);
        let unsaid_no = !on && said.is_none();
        if self.host.following(&person.principal, &root) != on || unsaid_no {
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
    /// thread. Each once, for the strongest of those reasons, and never
    /// its author.
    pub(super) fn alert(
        &mut self,
        sender: &Sender,
        found: &Conversation,
        root: Option<&Message>,
        message: &Message,
    ) {
        let mut considered = vec![sender.author.clone()];
        let named = message
            .mentions
            .iter()
            .map(|person| (person, AlertReason::Mention));
        let direct = found
            .parties
            .iter()
            .flatten()
            .map(|party| (party, AlertReason::Direct));
        for (person, why) in named.chain(direct) {
            self.alert_one(sender, message, &mut considered, person, why);
        }
        let Some(root) = root else {
            return;
        };
        // Whoever started the thread follows it without a row.
        let mut alerted = 0;
        if self.host.following(&root.author, root) {
            let starter = &root.author;
            let raised = self.alert_one(
                sender,
                message,
                &mut considered,
                starter,
                AlertReason::Thread,
            );
            alerted += usize::from(raised);
        }
        // The rest a page at a time, until as many are alerted as one
        // reply alerts or as many were read as one reply reads.
        let mut after: Option<PrincipalId> = None;
        for _ in 0..MAX_FOLLOWERS_READ / MAX_FOLLOWERS_ALERTED {
            let page = self.host.facts.followers(
                &root.conversation,
                root.seq,
                after.as_ref(),
                MAX_FOLLOWERS_ALERTED,
            );
            let last_page = page.len() < MAX_FOLLOWERS_ALERTED;
            for follower in &page {
                if alerted == MAX_FOLLOWERS_ALERTED {
                    return;
                }
                let raised = self.alert_one(
                    sender,
                    message,
                    &mut considered,
                    follower,
                    AlertReason::Thread,
                );
                alerted += usize::from(raised);
            }
            if last_page {
                return;
            }
            after = page.last().cloned();
        }
    }

    /// Queues one alert of a message, and says whether it did. It does
    /// when `person` was not considered for this message before, is a
    /// person who reads the conversation and chose to be alerted by this,
    /// and the alerts of whoever it is charged to are not used up.
    fn alert_one(
        &mut self,
        sender: &Sender,
        message: &Message,
        considered: &mut Vec<PrincipalId>,
        person: &PrincipalId,
        why: AlertReason,
    ) -> bool {
        if considered.contains(person) {
            return false;
        }
        considered.push(person.clone());
        let now_ms = self.context.now_ms;
        let place = self.host.conversation_ref(&message.conversation);
        let is_person = self
            .host
            .facts
            .principal(person)
            .is_some_and(|facts| facts.kind.is(PrincipalKind::PERSON));
        let muted = self
            .host
            .muted_for(person, &message.author, &message.on_behalf_of);
        let pref = self.host.pref(person, &message.conversation);
        let wanted = is_person
            && alerts(why, &pref, muted, now_ms)
            && self
                .host
                .may(person, action::CONVERSATION_READ, &place, now_ms);
        if !wanted {
            return false;
        }
        // What is wholly the alerted person's own request costs nobody.
        // Any other alert is paid for by the person whose backend sent the
        // message: as their own, or from a second budget of theirs when
        // their agent wrote it on someone else's request. So a teammate
        // who asks their agent for a lot uses up none of the alerts their
        // own messages raise. The person a delivery names never pays: that
        // is the sending backend's own word.
        let sending = self.host.sent_by(sender);
        let budget = match reach_used(sender, &sending, Some(person)) {
            Paid::Nobody => None,
            Paid::Own(_) => Some(&MEMBER_ALERTS),
            Paid::Relayed(_) => Some(&MEMBER_RELAY_ALERTS),
        };
        if let Some(budget) = budget {
            let gate = self.gate(budget, Some(&sending), None);
            if !self.admission(&gate, 1).is_accepted() {
                return false;
            }
            self.count(&gate);
        }
        self.changes.push(Change::Alert(Alert {
            principal: person.clone(),
            conversation: message.conversation.clone(),
            seq: message.seq,
            why,
            at_ms: now_ms,
        }));
        true
    }
}

/// Decides, at `now_ms`, whether a queued alert still goes out, and with
/// what. Between a post and its alert the message can be deleted, the
/// person can lose their place or mute what it came from: so everything
/// that allowed the alert is asked again here, and the message is read as
/// it is now.
pub fn announce(host: &Host<'_>, alert: &Alert, now_ms: i64) -> Option<Notice> {
    let place = host.conversation_ref(&alert.conversation);
    let devices = match host.may_on(&alert.principal, action::CONVERSATION_READ, &place, now_ms) {
        Allowed::Nowhere => return None,
        Allowed::Anywhere => None,
        Allowed::On(devices) => Some(devices),
    };
    let message = host
        .facts
        .message(&alert.conversation, alert.seq)
        .filter(|message| message.deleted_at_ms.is_none())?;
    // A thread's alert goes only to someone who follows the thread still.
    let follows = alert.why != AlertReason::Thread
        || message
            .thread_root
            .and_then(|root| host.facts.message(&alert.conversation, root))
            .is_some_and(|root| host.following(&alert.principal, &root));
    let muted = host.muted_for(&alert.principal, &message.author, &message.on_behalf_of);
    let pref = host.pref(&alert.principal, &alert.conversation);
    (follows && alerts(alert.why, &pref, muted, now_ms)).then(|| Notice {
        alert: alert.clone(),
        message,
        devices,
    })
}
