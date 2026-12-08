//! This device's calls to the host of an organization it belongs to
//! (contract D0, section 9): a question and a change.
//!
//! Every call opens a TLS session of its own through the relay and proves
//! the device with a `dk1` credential signed over that session's exported
//! value, so a credential seen once opens nothing else. Before each hello
//! goes out, the device's count of its own hellos is saved in its sealed
//! record (3.2). The host's count in its `open` frame then tells the app
//! whether its key was used somewhere else.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, MutexGuard};

use base64::Engine as _;
use dure_hub_client::team::{CommandCall, QueryCall, TeamClocks, TeamHost};
use dure_hub_client::{HubAddress, HubClientError, HubPin};
use dure_hub_protocol::team::SessionValue;
use dure_team::frame::{FromHost, ToHost};
use dure_team::host::{Command, Query, Reply};
use dure_team::id::ClientId;
use dure_team::identity::{
    Attestation, Credential, HostFingerprint, KeyUses, Opener, SentCommand, SentHello, Session, Use,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::keys::KeysError;
use super::record::{Joined, Kept, Organizations, RecordError};

/// Signs the hello of one call over the session's exported value. The hub
/// client calls it last, just before the hello goes out.
pub(super) type Signer<'a> = Box<dyn FnOnce(&SessionValue) -> Result<String, String> + 'a>;

/// How far one call came.
pub(super) struct Called {
    /// The host's `open` frame, once the session came that far.
    pub(super) opened: Option<Vec<u8>>,
    /// The frame that ended the exchange, or why none did.
    pub(super) ended: Result<Vec<u8>, HubClientError>,
}

/// The calls of a device, as frames of bytes: the hub client's in the app,
/// and a host of a test's own in the tests.
pub(super) trait Calls: Send + Sync {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called;

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called;
}

/// The calls, through the relay to the host.
struct Hub;

impl Calls for Hub {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called {
        match QueryCall::open(host, sign) {
            Ok(call) => Called {
                opened: Some(call.opened().to_vec()),
                ended: call.ask(query),
            },
            Err(error) => Called {
                opened: None,
                ended: Err(error),
            },
        }
    }

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called {
        match CommandCall::open(host, client_id, sign) {
            Ok(call) => Called {
                opened: Some(call.opened().to_vec()),
                ended: call.send(command, attestation),
            },
            Err(error) => Called {
                opened: None,
                ended: Err(error),
            },
        }
    }
}

/// What a call brought back, and what the host's count said about this
/// device's key.
#[derive(Debug, Eq, PartialEq)]
pub struct Answered<T> {
    pub document: T,
    pub key_use: Use,
}

#[derive(Debug, PartialEq)]
pub enum ClientError {
    /// The record could not be read or written, or failed its check.
    Record(RecordError),
    Keys(KeysError),
    /// The device's key could not sign.
    NotSigned,
    /// The record names no host a call can reach.
    Host,
    /// The host wrote a frame that does not belong where it came.
    Frame,
    /// The host refused, and said why in this document.
    Refused(Value),
    /// The host was not reached, or the call ended without its last frame.
    Hub(HubClientError),
}

impl fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(error) => error.fmt(formatter),
            Self::Keys(error) => error.fmt(formatter),
            Self::NotSigned => formatter.write_str("the device's key could not sign"),
            Self::Host => formatter.write_str("the workspace's host cannot be reached as kept"),
            Self::Frame => formatter.write_str("the host wrote something else"),
            Self::Refused(_) => formatter.write_str("the host refused"),
            Self::Hub(error) => formatter.write_str(error.code()),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<RecordError> for ClientError {
    fn from(error: RecordError) -> Self {
        Self::Record(error)
    }
}

impl From<KeysError> for ClientError {
    fn from(error: KeysError) -> Self {
        Self::Keys(error)
    }
}

/// This device's side of every organization it belongs to.
pub struct DeviceClient {
    organizations: Organizations,
    calls: Box<dyn Calls>,
    /// Each record's count of its hellos while the app runs, by record id.
    /// The record keeps it while the app does not.
    uses: Mutex<HashMap<String, KeyUses>>,
}

impl DeviceClient {
    pub fn new(organizations: Organizations) -> Self {
        Self::with_calls(organizations, Box::new(Hub))
    }

    pub(super) fn with_calls(organizations: Organizations, calls: Box<dyn Calls>) -> Self {
        Self {
            organizations,
            calls,
            uses: Mutex::new(HashMap::new()),
        }
    }

    /// Asks the host one question. `requires` names the features it relies
    /// on. The answer is read as `A`.
    pub fn query<A: DeserializeOwned>(
        &self,
        kept: &Kept,
        requires: &[&str],
        query: &Query,
    ) -> Result<Answered<A>, ClientError> {
        let frame = written(&ToHost::Query {
            requires: names(requires),
            document: query,
        })?;
        self.call(
            kept,
            |calls, host, sign| calls.query(host, sign, &frame),
            |answer| match answer {
                FromHost::Answer { document } => Some(document),
                _ => None,
            },
        )
    }

    /// Makes one change. The device attests to it before the call opens.
    /// A change whose call ended without a reply may have happened: send it
    /// again only with the same `client_id` and the same command.
    pub fn command(
        &self,
        kept: &Kept,
        requires: &[&str],
        command: &Command,
        client_id: &ClientId,
    ) -> Result<Answered<Reply>, ClientError> {
        let joined = kept.joined();
        let keys = self.organizations.keys(kept)?;
        let frame = written(&ToHost::Command {
            requires: names(requires),
            document: command,
        })?;
        let sent = SentCommand {
            organization: &joined.organization,
            client_id,
            bytes: &frame,
        };
        // Presence comes with the system's prompt for it, a step of its own.
        let attestation = Attestation::sign(
            &sent,
            joined.device.clone(),
            false,
            &keys,
            &joined.device_key,
        )
        .map_err(|_| ClientError::NotSigned)?;
        let attestation = written(&ToHost::<Value>::Attestation(attestation))?;
        self.call(
            kept,
            |calls, host, sign| calls.command(host, client_id.as_str(), sign, &frame, &attestation),
            |reply| match reply {
                FromHost::Reply { document } => Some(document),
                _ => None,
            },
        )
    }

    fn call<T: DeserializeOwned>(
        &self,
        kept: &Kept,
        run: impl FnOnce(&dyn Calls, &TeamHost, Signer<'_>) -> Called,
        last: fn(FromHost<T, Value>) -> Option<T>,
    ) -> Result<Answered<T>, ClientError> {
        let joined = kept.joined();
        let keys = self.organizations.keys(kept)?;
        let host = team_host(joined)?;
        let fingerprint = host_fingerprint(&joined.host.fingerprint)?;

        let mut sent = None;
        let mut not_counted = None;
        let sign: Signer<'_> = Box::new(|exported| {
            let hello = self.send(kept).map_err(|error| {
                let text = error.to_string();
                not_counted = Some(error);
                text
            })?;
            sent = Some(hello);
            let session = Session {
                organization: joined.organization.clone(),
                host: fingerprint,
                exported: *exported,
            };
            let opener = Opener::Device(joined.device.clone());
            Credential::sign(opener, &session, &keys, &joined.device_key)
                .map(|credential| credential.to_string())
                .map_err(|error| error.to_string())
        });
        let called = run(self.calls.as_ref(), &host, sign);

        if let Some(error) = not_counted {
            return Err(error.into());
        }
        // Without a signed hello nothing went out, and there is nothing to
        // count.
        let Some(hello) = sent else {
            return Err(called
                .ended
                .map_or_else(ClientError::Hub, |_| ClientError::Frame));
        };
        let Some(count) = called.opened.as_deref().and_then(open_count) else {
            self.ledger().ended(kept, |uses| uses.unanswered(hello));
            return Err(match called.ended {
                Err(HubClientError::Refused(frame)) => refusal(&frame),
                Err(error) if called.opened.is_none() => ClientError::Hub(error),
                _ => ClientError::Frame,
            });
        };
        let key_use = self.ledger().ended(kept, |uses| uses.opened(hello, count));
        let frame = match called.ended {
            Ok(frame) => frame,
            Err(HubClientError::Refused(frame)) => return Err(refusal(&frame)),
            Err(error) => return Err(ClientError::Hub(error)),
        };
        let document = serde_json::from_slice(&frame)
            .ok()
            .and_then(last)
            .ok_or(ClientError::Frame)?;
        Ok(Answered { document, key_use })
    }

    /// A hello is about to go out: counted, and saved before it does. One
    /// that was sent and forgotten would look like someone else's.
    ///
    /// Only this is saved. How a hello ended is kept in memory, and the next
    /// hello's save takes it along. Until then the record counts the hello
    /// as one that went unanswered, which can explain a use of the key but
    /// never make the app's own use look like someone else's.
    fn send(&self, kept: &Kept) -> Result<SentHello, RecordError> {
        let mut ledger = self.ledger();
        let mut hello = None;
        let saved = self.organizations.update_progress(kept, |progress| {
            let uses = ledger
                .0
                .entry(kept.id().to_owned())
                .or_insert(progress.uses);
            hello = Some(uses.send());
            progress.uses = *uses;
        });
        match (saved, hello) {
            (Ok(_), Some(hello)) => Ok(hello),
            (Ok(_), None) => unreachable!("the change runs before the write"),
            (Err(error), None) => Err(error),
            // Counted and not saved: it goes nowhere, and ends unanswered.
            (Err(error), Some(hello)) => {
                ledger.ended(kept, |uses| uses.unanswered(hello));
                Err(error)
            }
        }
    }

    fn ledger(&self) -> Ledger<'_> {
        Ledger(
            self.uses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

struct Ledger<'a>(MutexGuard<'a, HashMap<String, KeyUses>>);

impl Ledger<'_> {
    /// A hello this app sent ended. It was counted when it was sent, so its
    /// record has an entry.
    fn ended<T>(&mut self, kept: &Kept, end: impl FnOnce(&mut KeyUses) -> T) -> T {
        end(self.0.entry(kept.id().to_owned()).or_default())
    }
}

fn names(requires: &[&str]) -> Vec<String> {
    requires.iter().map(|name| (*name).to_owned()).collect()
}

fn written(frame: &impl serde::Serialize) -> Result<Vec<u8>, ClientError> {
    serde_json::to_vec(frame).map_err(|_| ClientError::Frame)
}

/// The use count in the host's `open` frame. A device's session always has
/// one.
fn open_count(frame: &[u8]) -> Option<u64> {
    match serde_json::from_slice::<FromHost<Value, Value>>(frame).ok()? {
        FromHost::Open { uses } => uses,
        _ => None,
    }
}

fn refusal(frame: &[u8]) -> ClientError {
    match serde_json::from_slice::<FromHost<Value, Value>>(frame) {
        Ok(FromHost::Refused { document }) => ClientError::Refused(document),
        _ => ClientError::Frame,
    }
}

/// Where the record says its organization's host is.
fn team_host(joined: &Joined) -> Result<TeamHost, ClientError> {
    let host = &joined.host;
    Ok(TeamHost {
        address: HubAddress {
            relay_endpoint: host.relay_endpoint.clone(),
            server_id: host.server_id.clone(),
            pin: HubPin::new(host.fingerprint.as_str()).map_err(|_| ClientError::Host)?,
        },
        organization_id: joined.organization.as_str().to_owned(),
        clocks: TeamClocks::default(),
    })
}

/// The pin as signed bytes carry it: the certificate's SHA-256 itself.
fn host_fingerprint(pin: &str) -> Result<HostFingerprint, ClientError> {
    pin.strip_prefix(dure_hub_protocol::fingerprint::PREFIX)
        .and_then(|digest| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(digest)
                .ok()
        })
        .and_then(|digest| <[u8; 32]>::try_from(digest).ok())
        .map(HostFingerprint::new)
        .ok_or(ClientError::Host)
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
