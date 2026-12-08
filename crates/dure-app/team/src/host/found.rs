//! Making a team organization, in two steps.
//!
//! Ids are the host's and certificates cover them, so an owner cannot
//! certify themselves before they know theirs. First the organization is
//! founded, and the host names its owner and their device. Then the owner
//! seals it with what they signed about both. Until then it has nobody in
//! it.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::{Arrival, Newcomer};
use super::{Caller, Change, Host, IdSource, Refusal, Reply};
use crate::conversation::check_called;
use crate::id::{DeviceId, Handle, PrincipalId, RoleName};
use crate::identity::{DeviceCertificate, MemberCertificate};
use crate::member::Charter;
use crate::names::role;
use crate::policy::{Attested, Context, DenyReason};
use crate::principal::OrganizationKind;

/// How long an organization waits to be sealed: ten minutes. One that was
/// not is deleted by whatever runs the host.
pub const SEAL_WITHIN_MS: i64 = 10 * 60 * 1_000;

/// What a team organization is founded with. It names no id: the store it is
/// founded in was made for a new one.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Founding {
    pub name: String,
    #[serde(flatten)]
    pub owner: Newcomer,
}

/// An organization that was decided on: what to write for it, and what its
/// owner signs to seal it.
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
    check_called(&founding.name).map_err(|why| Refusal::InvalidName(why.into()))?;
    founding.owner.check(host)?;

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
        name: founding.name.clone(),
        kind: OrganizationKind::Team,
        owner: principal.clone(),
    }));
    let handle = draft.take_in(Arrival {
        principal: &principal,
        device: &device,
        newcomer: &founding.owner,
        waits_until_ms: now_ms.saturating_add(SEAL_WITHIN_MS),
        certificate: None,
        join: None,
    });
    Ok(Founded {
        principal,
        device,
        handle,
        changes: draft.finish(),
    })
}

impl Draft<'_> {
    /// Seals the organization its caller founded. Nobody is in it yet who
    /// the policy could be asked about, so what managing an organization
    /// needs of a person is asked here.
    pub(super) fn seal(
        &mut self,
        owner_certificate: &MemberCertificate,
        device_certificate: &DeviceCertificate,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        let organization = host.facts.organization(host.organization);
        match organization.map(|found| found.kind) {
            Some(OrganizationKind::Team) => {}
            Some(OrganizationKind::Personal) => {
                return Err(DenyReason::PersonalOrganization.into());
            }
            Some(OrganizationKind::Unknown) | None => {
                return Err(DenyReason::UnknownOrganization.into());
            }
        }
        let owner = host
            .owner()
            .filter(|owner| owner.id == self.caller.principal && self.caller.acting.is_none())
            .ok_or(DenyReason::NoGrant)?;
        let device = host
            .devices_of(&owner.id)
            .into_iter()
            .find(|device| Some(&device.id) == self.caller.device.as_ref())
            .ok_or(DenyReason::Device)?;
        host.policy
            .proved(Some(&device.keystore), self.context.attested)
            .suffices(true)?;

        // Sealed already: the same words again change nothing, and no other
        // ones take their place.
        if let Some(certified) = &owner.certificate {
            return if certified == owner_certificate
                && device.certificate.as_ref() == Some(device_certificate)
            {
                Ok(Reply::Done)
            } else {
                Err(Refusal::AlreadyFounded)
            };
        }
        if host.ran_out(&owner.id, self.context.now_ms) {
            return Err(DenyReason::UnknownPrincipal.into());
        }

        let as_owner: RoleName = role::of(role::ORGANIZATION_OWNER);
        self.certify(&owner, as_owner, owner_certificate)?;
        if device_certificate.statement != device.certified()
            || !device_certificate.holds(host.organization, &owner.key, host.keys)
        {
            return Err(Refusal::InvalidSignature("device_certificate".into()));
        }
        self.changes
            .push(Change::CertifyDevice(device_certificate.clone()));
        // An owner is a member too: what an open channel gives members, and
        // what a conversation asks of one, holds for them.
        self.grant_to(
            &owner.id,
            role::ORGANIZATION_MEMBER,
            &host.organization_ref(),
        )?;
        Ok(Reply::Done)
    }
}
