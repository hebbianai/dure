//! Greeting a device: what the host says of the organization, of itself and
//! of the device that asks. It is the first thing an app asks, and the only
//! question a device that waits to be let in is answered.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::directory::Place;
use super::{Caller, Change, Host, Refusal};
use crate::id::{DeviceId, OrgId, PrincipalId};
use crate::identity::{JoinAnswer, LogEntry};
use crate::names::action;
use crate::policy::{Actor, DenyReason};
use crate::principal::Standing;

/// What this build does for a member, by the contract's names. An app shows
/// no control for what is not here.
pub const FEATURES: &[&str] = &[
    "conversations.read.v1",
    "conversations.manage.v1",
    "messages.post.v1",
    "threads.v1",
    "reactions.v1",
    "mentions.people.v1",
    "read_state.v1",
    "members.v1",
    "join.v1",
    "watch.v1",
    "signatures.v1",
];

/// Checks that this build does everything a request relies on. The first
/// thing it does not do is named.
pub fn speaks(requires: &[String]) -> Result<(), Refusal> {
    let missing = requires
        .iter()
        .find(|feature| !FEATURES.contains(&feature.as_str()));
    missing.map_or(Ok(()), |feature| {
        Err(Refusal::FeatureMissing {
            feature: feature.clone(),
        })
    })
}

/// How a host is reached, as it says itself. An app keeps this route, and
/// not the one of the link it came with.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub server_id: String,
    pub relay: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Hello {
    pub organization: Greeting,
    pub host: Route,
    pub you: You,
    /// While the caller waits: what the owner who invited them answered,
    /// once they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Answered>,
    /// The caller's member certificate, once they are a member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<LogEntry>,
    /// The number of the membership log's newest entry.
    pub log: u64,
    pub features: Vec<Cow<'static, str>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Greeting {
    pub id: OrgId,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct You {
    pub principal: PrincipalId,
    pub device: DeviceId,
    pub standing: Standing,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Answered {
    pub answer: JoinAnswer,
}

/// A connection that was opened with a device's key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Greeted {
    pub changes: Vec<Change>,
    /// How often one was, this one included: what the host's first frame
    /// tells the device.
    pub uses: u64,
}

/// Counts a connection that was opened with the key of `device`, as the
/// transport proved. Whatever the host answers then, the key was used: so
/// this is asked first, also for a device whose person waits, was turned away
/// or is gone.
pub fn greeted(host: &Host<'_>, device: &DeviceId) -> Result<Greeted, Refusal> {
    let found = host.facts.device_record(device);
    let uses = found.ok_or(DenyReason::Device)?.uses.saturating_add(1);
    let changes = host.taken(vec![Change::UseDevice {
        device: device.clone(),
        uses,
    }])?;
    Ok(Greeted { changes, uses })
}

impl Host<'_> {
    pub(super) fn hello(
        &self,
        place: Place,
        actor: &Actor,
        caller: &Caller,
    ) -> Result<Hello, Refusal> {
        if caller.acting.is_some() {
            return Err(Refusal::PersonOnly);
        }
        let standing = match place {
            Place::Waits => Standing::Pending,
            Place::Asked => {
                self.allow(
                    actor,
                    action::of(action::ORGANIZATION_READ),
                    &self.organization_ref(),
                    &caller.context,
                )?;
                Standing::Active
            }
        };
        let device = self.own_device(caller)?.id;
        let charter = self
            .facts
            .charter()
            .ok_or(DenyReason::UnknownOrganization)?;
        let person = self
            .facts
            .person_record(&caller.principal)
            .ok_or(Refusal::UnknownPrincipal)?;
        let certificate = self.certificate_of(&person);
        let answer = person.join.and_then(|join| join.answer);
        Ok(Hello {
            organization: Greeting {
                id: self.organization.clone(),
                name: charter.name,
            },
            host: self.route.clone(),
            you: You {
                principal: person.id,
                device,
                standing,
            },
            join: answer
                .filter(|_| certificate.is_none())
                .map(|answer| Answered { answer }),
            certificate,
            log: self.facts.head().seq,
            features: FEATURES.iter().map(|name| Cow::Borrowed(*name)).collect(),
        })
    }
}
