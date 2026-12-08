//! A command as this device sends it: one frame, and the device's word on
//! exactly its bytes (contract D0, sections 7 and 9.2).

use dure_hub_protocol::team::MAX_TEAM_REQUEST_BYTES;
use dure_team::frame::ToHost;
use dure_team::host::Command;
use dure_team::id::{ClientId, DeviceId, OrgId};
use dure_team::identity::{Attestation, SentCommand};

use super::client::{names, written, ClientError};
use super::keys::OrganizationKeys;
use super::presence::Presence;

/// This device in one organization.
#[derive(Clone, Copy)]
pub(super) struct Sender<'a> {
    pub organization: &'a OrgId,
    pub device: &'a DeviceId,
    pub keys: &'a OrganizationKeys,
}

/// A command frame, and the attestation that goes after it. It can be sent
/// again as it is when the answer to it was lost (contract D0, 9.4).
#[derive(Clone, Debug)]
pub struct Attested {
    pub client_id: ClientId,
    pub frame: Vec<u8>,
    pub attestation: Attestation,
}

impl Sender<'_> {
    /// Frames and attests `command`. This is the only place that says the
    /// person was there, and it takes their approval to say so.
    pub(super) fn attest(
        &self,
        requires: &[&str],
        command: &Command,
        client_id: &ClientId,
        approved: Option<Presence>,
    ) -> Result<Attested, ClientError> {
        let frame = written(
            &ToHost::Command {
                requires: names(requires),
                document: command,
            },
            MAX_TEAM_REQUEST_BYTES,
        )?;
        let sent = SentCommand {
            organization: self.organization,
            client_id,
            bytes: &frame,
        };
        let (device, present) = (self.device.clone(), approved.is_some());
        let attestation = Attestation::sign(&sent, device, present, self.keys, self.keys.device())
            .map_err(|_| ClientError::NotSigned)?;
        Ok(Attested {
            client_id: client_id.clone(),
            frame,
            attestation,
        })
    }
}
