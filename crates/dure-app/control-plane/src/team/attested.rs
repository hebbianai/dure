//! A command a device signed (team contract D0, section 7), as the host
//! carries it out: the attestation is checked against the key the host has
//! for that device, in the transaction that decides the command, and the
//! command is decided as that device's, attested as far as its signature
//! says. The host never takes "signed" or "present" from anything else.

use dure_team::host::{Caller, Command, Host, IdSource, Refusal, Reply, Served, serve_command};
use dure_team::id::ClientId;
use dure_team::identity::{Attestation, SentCommand};
use dure_team::policy::{Attested, Context};
use serde::Deserialize;

/// A command frame as a client writes it: `{ "frame": "command", "requires":
/// [...], "document": <command> }`. Fields this build does not know are
/// passed over (D0 1.2). What `requires` names is not asked yet: the core has
/// no refusal for a missing feature.
#[derive(Debug, Deserialize)]
struct CommandFrame {
    frame: Kind,
    document: Command,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Command,
}

/// A frame that is not a command frame.
#[derive(Debug)]
pub(crate) struct NotACommand(pub(crate) String);

/// A command as it came: the exact bytes of its frame, which the attestation
/// covers, and what was read from them.
pub(crate) struct SignedCommand {
    pub(crate) client_id: ClientId,
    pub(crate) bytes: Vec<u8>,
    pub(crate) command: Command,
    pub(crate) attestation: Attestation,
}

impl SignedCommand {
    /// Reads a command frame. The bytes are kept as they came: the
    /// attestation is checked against exactly them.
    pub(crate) fn read(
        client_id: ClientId,
        bytes: Vec<u8>,
        attestation: Attestation,
    ) -> Result<Self, NotACommand> {
        let frame: CommandFrame =
            serde_json::from_slice(&bytes).map_err(|error| NotACommand(error.to_string()))?;
        let Kind::Command = frame.frame;
        Ok(Self {
            client_id,
            bytes,
            command: frame.document,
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
        let device = host.facts.device_record(&self.attestation.device);
        let Some(device) =
            device.filter(|device| self.attestation.holds(&sent, &device.key, host.keys))
        else {
            return Served {
                answer: Err(Refusal::InvalidSignature("attestation".into())),
                changes: Vec::new(),
                effects: Vec::new(),
            };
        };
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
        serve_command(host, ids, &caller, &self.command)
    }
}
