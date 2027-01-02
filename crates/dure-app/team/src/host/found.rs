//! Making a team organization, in two steps, and a personal one in one.
//!
//! Ids are the host's and certificates cover them, so whoever creates an
//! organization cannot certify themselves before they know theirs. First it
//! is founded, and the host names them and their device. Then they seal it,
//! with the first entry of its membership log and their word on their
//! device. Until then it has nobody in it.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::Newcomer;
use super::{Caller, Change, Host, IdSource, Refusal, Reply};
use crate::conversation::check_called;
use crate::id::{DeviceId, Handle, PrincipalId};
use crate::identity::{self, DeviceCertificate, LogEntry, Member, MemberDevice};
use crate::member::Charter;
use crate::names::role;
use crate::policy::{Attested, Context, DenyReason};
use crate::principal::OrganizationKind;

/// How long an organization waits to be sealed: ten minutes. One that was
/// not is deleted by whatever runs the host.
pub const SEAL_WITHIN_MS: i64 = 10 * 60 * 1_000;

/// The name is required at every hop. An older app or backend expecting a
/// string rejects a Work request, even if it ignores new optional fields.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum FoundingName {
    Team(String),
    Questions {
        #[serde(rename = "agentQuestions")]
        name: String,
    },
}

impl FoundingName {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Team(name) | Self::Questions { name } => name,
        }
    }

    pub fn kind(&self) -> OrganizationKind {
        match self {
            Self::Team(_) => OrganizationKind::Team,
            Self::Questions { .. } => OrganizationKind::AgentQuestions,
        }
    }
}

/// What a team organization is founded with. It names no id: the store it is
/// founded in was made for a new one.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Founding {
    pub name: FoundingName,
    /// Whoever creates it, and is its first owner.
    #[serde(flatten)]
    pub root: Newcomer,
}

/// An organization that was decided on: what to write for it, and what its
/// first owner signs to seal it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Founded {
    pub principal: PrincipalId,
    pub device: DeviceId,
    pub handle: Handle,
    pub changes: Vec<Change>,
}

/// Decides a new team organization, in a store that holds none yet. A store
/// that holds an organization is left as it is, whoever asks.
pub fn found(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    now_ms: i64,
    founding: &Founding,
) -> Result<Founded, Refusal> {
    if host.facts.organization(host.organization).is_some() {
        return Err(Refusal::AlreadyFounded);
    }
    let root = &founding.root;
    check_called(founding.name.as_str()).map_err(|why| Refusal::InvalidName(why.into()))?;
    root.check_keys(host)?;
    root.check_said()?;

    let (principal, device) = (ids.principal(), ids.device());
    let caller = Caller {
        principal: principal.clone(),
        device: Some(device.clone()),
        home: None,
        acting: None,
        context: Context {
            now_ms,
            attested: Attested::No,
        },
    };
    let mut draft = Draft::new(host, ids, &caller);
    draft.changes.push(Change::Found(Charter {
        name: founding.name.as_str().to_owned(),
        kind: founding.name.kind(),
        root: principal.clone(),
    }));
    let handle = draft.free_handle(&root.display_name);
    let member = Member {
        principal: principal.clone(),
        person_key: root.person_key,
        role: role::of(role::ORGANIZATION_OWNER),
        handle: handle.clone(),
        display_name: root.display_name.clone(),
    };
    draft.put_on_record(&member, now_ms.saturating_add(SEAL_WITHIN_MS), None);
    let comes_on = MemberDevice {
        principal: principal.clone(),
        device: device.clone(),
        device_key: root.device_key,
        device_kind: root.device_kind.clone(),
        keystore_class: root.keystore_class.clone(),
    };
    draft.add_device(comes_on, None);
    Ok(Founded {
        principal,
        device,
        handle,
        changes: draft.finish()?,
    })
}

/// A personal organization that was decided on: who its person is, and what
/// to write for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoundedPersonal {
    pub person: PrincipalId,
    pub changes: Vec<Change>,
}

/// Decides the personal organization of the person a backend serves
/// (#2651): that person and the agents they own, nobody else, ever. Nobody
/// signs there and nobody comes by a membership log, so there is nothing to
/// seal: its charter makes its person, who owns it from then on. A store
/// that holds an organization is left as it is.
pub fn found_personal(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    now_ms: i64,
    name: &str,
) -> Result<FoundedPersonal, Refusal> {
    if host.facts.organization(host.organization).is_some() {
        return Err(Refusal::AlreadyFounded);
    }
    check_called(name).map_err(|why| Refusal::InvalidName(why.into()))?;
    let person = ids.principal();
    let caller = Caller {
        principal: person.clone(),
        device: None,
        home: None,
        acting: None,
        context: Context {
            now_ms,
            attested: Attested::No,
        },
    };
    let mut draft = Draft::new(host, ids, &caller);
    draft.changes.push(Change::Found(Charter {
        name: name.to_string(),
        kind: OrganizationKind::Personal,
        root: person.clone(),
    }));
    let organization = host.organization_ref();
    for role in [role::ORGANIZATION_OWNER, role::ORGANIZATION_MEMBER] {
        draft.grant_to(&person, role, &organization)?;
    }
    Ok(FoundedPersonal {
        person,
        changes: draft.finish()?,
    })
}

impl Draft<'_> {
    /// Seals the organization its caller founded. Nobody is in it yet whom
    /// the policy could be asked about, so what managing an organization
    /// needs of a person is asked here.
    pub(super) fn seal(
        &mut self,
        certificate: &LogEntry,
        device_certificate: &DeviceCertificate,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        let organization = host.facts.organization(host.organization);
        match organization.map(|found| found.kind) {
            Some(OrganizationKind::Team | OrganizationKind::AgentQuestions) => {}
            Some(OrganizationKind::Personal) => {
                return Err(DenyReason::PersonalOrganization.into());
            }
            Some(OrganizationKind::Unknown) | None => {
                return Err(DenyReason::UnknownOrganization.into());
            }
        }
        let root = host
            .facts
            .charter()
            .filter(|charter| charter.root == self.caller.principal)
            .filter(|_| self.caller.acting.is_none())
            .and_then(|charter| host.facts.person_record(&charter.root))
            .ok_or(DenyReason::NoGrant)?;
        let device = host.own_device(self.caller)?;
        host.policy
            .proved(Some(&device.keystore), self.context.attested)
            .suffices(true)?;

        // Sealed already: the same words again change nothing, and no other
        // ones take their place.
        if root.came.is_some() {
            let same = host.certificate_of(&root).as_ref() == Some(certificate)
                && device.certificate.as_ref() == Some(device_certificate);
            return if same {
                Ok(Reply::Done)
            } else {
                Err(Refusal::AlreadyFounded)
            };
        }
        let theirs = match &certificate.statement.change {
            identity::Change::Member { member, .. } => member == &root.member(),
            _ => false,
        };
        if !theirs {
            return Err(Refusal::InvalidSignature("member_certificate".into()));
        }
        if device_certificate.statement != device.certified()
            || !device_certificate.holds(host.organization, &root.key, host.keys)
        {
            return Err(Refusal::InvalidSignature("device_certificate".into()));
        }
        self.let_in(&root.id, &root.role, certificate)?;
        self.changes
            .push(Change::CertifyDevice(device_certificate.clone()));
        Ok(Reply::Done)
    }
}
