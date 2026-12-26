//! The only destination for a paired phone's secret is this backend's
//! holder. There is no personal command, screen link, box lookup or gateway
//! in this path. A backend which cannot itself serve the agent must refuse.

use crate::devices::DeviceRegistry;
use crate::identity::{self, DeviceToken};
use crate::server::ConnectionRegistration;
use dure_hub_protocol::secret::{self, ReadError, Refusal, Reply, Request};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// Only a definite refusal is a reply. An interrupted commit ends the
/// connection so the sender checks the card before acting again.
pub enum Failure {
    Refused(Refusal),
    Unconfirmed,
}

impl From<Refusal> for Failure {
    fn from(reason: Refusal) -> Self {
        Self::Refused(reason)
    }
}

pub type Outcome = Result<Reply, Failure>;

/// See [`LocalSecrets::budget`].
pub const REQUEST_BUDGET: Duration = Duration::from_secs(10);

/// The holder resolves this workspace's direct conversation and the agent's
/// proven local session on inspection and again at commit. It orders give,
/// release and take-back under one lock. Check the phone before reserving
/// a card, then release the registry before touching the store. Install,
/// retry and take-back run inside [`SecretPhone::at_write`], taking the
/// holder lock second. Neither lock spans a store or network wait.
pub trait LocalSecrets: Send + Sync {
    /// How long a phone has to send its request, and then how long it has
    /// here until its answer.
    fn budget(&self) -> Duration {
        REQUEST_BUDGET
    }

    fn request(&self, phone: &SecretPhone<'_>, request: Request) -> Outcome;
}

/// Borrowed only for this request. The phone supplies no part of this proof.
pub struct SecretPhone<'a> {
    registry: &'a DeviceRegistry,
    device: &'a DeviceToken,
    connection: &'a ConnectionRegistration,
    until: Instant,
}

/// The source to bind to a card and its retry record.
pub struct Origin<'a> {
    pub device_id: &'a str,
    pub name: &'a str,
}

impl Origin<'_> {
    /// Use the same short line as pairing, including for older device records.
    pub fn card_name(&self) -> String {
        let visible: String = self
            .name
            .chars()
            .filter(|c| !dure_hub_protocol::notice::is_unseen_character(*c))
            .collect();
        crate::pairing_codes::phone_label(&visible)
            .filter(|name| secret::agent_ok(name))
            .unwrap_or_else(|| "Phone".into())
    }
}

impl SecretPhone<'_> {
    pub fn remaining(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Read the current device for this request only. Never retain the
    /// registry lock while preparing a card.
    pub fn authorized<T>(&self, read: impl FnOnce(Origin<'_>) -> T) -> Result<T, Refusal> {
        self.at_write(read).map_err(|failure| match failure {
            Failure::Unconfirmed => Refusal::TargetUnavailable,
            Failure::Refused(reason) => reason,
        })
    }

    /// Serialize with removal and answer permission changes. The callback
    /// must only commit the already resolved operation, with no network I/O.
    pub fn at_write<T>(&self, read: impl FnOnce(Origin<'_>) -> T) -> Result<T, Failure> {
        let refused = Refusal::PermissionRequired;
        let _lock = self
            .registry
            .writer_until(self.until)
            .map_err(|_| refused)?
            .ok_or(Failure::Unconfirmed)?;
        let devices = self.registry.load().map_err(|_| refused)?;
        let device = identity::authenticate(&self.device.token, &devices).ok_or(refused)?;
        if self.remaining().is_zero() {
            return Err(Failure::Unconfirmed);
        }
        if device.device_id != self.device.device_id
            || device.answers_allowed_at_ms.is_none()
            || !self.connection.permission().holds()
        {
            return Err(refused.into());
        }
        Ok(read(Origin {
            device_id: &device.device_id,
            name: &device.label,
        }))
    }
}

pub(super) fn serve(
    stream: &mut (impl Read + Write),
    registry: &DeviceRegistry,
    device: &DeviceToken,
    connection: &ConnectionRegistration,
    holder: Option<&dyn LocalSecrets>,
) {
    let Some(holder) = holder else {
        let _ = secret::write_reply(
            stream,
            &Reply::Refused {
                reason: Refusal::Unsupported,
            },
        );
        return;
    };
    if device.answers_allowed_at_ms.is_none() {
        let _ = secret::write_reply(
            stream,
            &Reply::Refused {
                reason: Refusal::PermissionRequired,
            },
        );
        return;
    }
    if secret::write_reply(stream, &Reply::Ready {}).is_err() {
        return;
    }
    // The connection sweeper also interrupts reads inside a partial TLS
    // record. A socket timeout alone restarts with each arriving byte.
    let budget = holder.budget();
    connection.allow(budget);
    let Some(request) = receive(stream, Instant::now() + budget) else {
        return;
    };
    connection.allow(crate::roundtrip::ROUND_TRIP_DEADLINE.max(budget));
    let phone = SecretPhone {
        registry,
        device,
        connection,
        until: Instant::now() + budget,
    };
    let result = match request {
        Err(reason) => Err(reason.into()),
        Ok(request) => {
            // Check before resolving even an inspection. A take-back is
            // itself a write, with no separate preparation step.
            let permission = if matches!(request, Request::TakeBack { .. }) {
                phone.at_write(|_| ())
            } else {
                phone.authorized(|_| ()).map_err(Failure::from)
            };
            permission.and_then(|()| holder.request(&phone, request))
        }
    };
    let reply = match result {
        Ok(reply) => reply,
        Err(Failure::Refused(reason)) => Reply::Refused { reason },
        Err(Failure::Unconfirmed) => return,
    };
    let _ = secret::write_reply(stream, &reply);
}

fn receive(stream: &mut impl Read, until: Instant) -> Option<Result<Request, Refusal>> {
    let read = secret::read_request(stream);
    if Instant::now() >= until {
        return None;
    }
    match read {
        Ok(request) => Some(Ok(request)),
        Err(ReadError::Invalid) => Some(Err(Refusal::InvalidInput)),
        Err(ReadError::Incomplete) => None,
    }
}

#[cfg(test)]
mod tests;
