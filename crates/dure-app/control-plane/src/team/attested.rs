//! A command a device signed (team contract D0, section 7), as the host
//! carries it out: the attestation is checked against the key the host has
//! for that device, in the transaction that decides the command, and the
//! command is decided as that device's, attested as far as its signature
//! says. The host never takes "signed" or "present" from anything else.

use dure_team::frame::ToHost;
use dure_team::host::{
    Caller, Command, Host, IdSource, Refusal, Reply, Served, serve_framed_command,
};
use dure_team::id::ClientId;
use dure_team::identity::{Attestation, SentCommand};
use dure_team::policy::{Attested, Context};

/// A frame that is not a command frame.
#[derive(Debug)]
pub(crate) struct NotACommand(pub(crate) String);

/// A command as it came: the exact bytes of its frame, which the attestation
/// covers, and what was read from them.
pub(crate) struct SignedCommand {
    pub(crate) client_id: ClientId,
    pub(crate) bytes: Vec<u8>,
    pub(crate) command: Command,
    /// The features the command relies on, as its frame names them.
    requires: Vec<String>,
    pub(crate) attestation: Attestation,
}

impl SignedCommand {
    /// Reads a command frame (D0 9.2). The bytes are kept as they came: the
    /// attestation is checked against exactly them.
    pub(crate) fn read(
        client_id: ClientId,
        bytes: Vec<u8>,
        attestation: Attestation,
    ) -> Result<Self, NotACommand> {
        let frame: ToHost<Command> =
            serde_json::from_slice(&bytes).map_err(|error| NotACommand(error.to_string()))?;
        let ToHost::Command { requires, document } = frame else {
            return Err(NotACommand("not a command frame".to_string()));
        };
        Ok(Self {
            client_id,
            bytes,
            command: document,
            requires,
            attestation,
        })
    }

    /// Decides the command as the device that signed it, or refuses it when
    /// the signature does not hold: never as a command nobody attested.
    pub(crate) fn serve(
        &self,
        host: &Host<'_>,
        ids: &mut dyn IdSource,
        now_ms: i64,
    ) -> Served<Reply> {
        let sent = SentCommand {
            organization: host.organization,
            client_id: &self.client_id,
            bytes: &self.bytes,
        };
        let refused = |refusal| Served {
            answer: Err(refusal),
            changes: Vec::new(),
            effects: Vec::new(),
        };
        let device = host.facts.device_record(&self.attestation.device);
        let Some(device) =
            device.filter(|device| self.attestation.holds(&sent, &device.key, host.keys))
        else {
            return refused(Refusal::InvalidSignature("attestation".into()));
        };
        // What the device signed is checked first; then whether the command
        // names the request it came with (7). Whether this host offers what
        // its frame relies on (D0 9.2) is asked as the core asks what the
        // command relies on: once where the device's person stands is
        // settled, so that someone gone or waiting is told that.
        if self
            .command
            .client_id()
            .is_some_and(|named| named != &self.client_id)
        {
            return refused(Refusal::ClientIdMismatch);
        }
        let caller = Caller {
            principal: device.principal,
            device: Some(device.id),
            // A device reaches the host by itself: it is no backend, and acts
            // for no agent.
            home: None,
            acting: None,
            context: Context {
                now_ms,
                attested: if self.attestation.presence {
                    Attested::Present
                } else {
                    Attested::Signed
                },
            },
        };
        serve_framed_command(host, ids, &caller, &self.command, &self.requires)
    }
}
