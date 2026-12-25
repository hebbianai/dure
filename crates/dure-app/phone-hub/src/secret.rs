//! The only destination for a paired phone's secret is this backend's
//! holder. There is no personal command, screen link, box lookup or gateway
//! in this path. A backend which cannot itself serve the agent must refuse.

use crate::devices::DeviceRegistry;
use crate::identity::{self, DeviceToken};
use crate::server::ConnectionRegistration;
use dure_hub_protocol::secret::{self, ReadError, Refusal, Reply, Request};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// The holder resolves this workspace's direct conversation and the agent's
/// proven local session on inspection and again at commit. It orders give,
/// release and take-back under one lock. Check the phone before reserving
/// a card, then release the registry before touching the store. Install,
/// retry and take-back run inside [`SecretPhone::at_write`], taking the
/// holder lock second. Neither lock spans a store or network wait.
pub trait LocalSecrets: Send + Sync {
    fn request(&self, phone: &SecretPhone<'_>, request: Request) -> Reply;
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

impl SecretPhone<'_> {
    /// Serialize with removal and answer permission changes. The callback
    /// must only commit the already resolved operation, with no network I/O.
    pub fn at_write(&self, commit: impl FnOnce(Origin<'_>) -> Reply) -> Reply {
        self.authorized(commit)
            .unwrap_or_else(|reason| Reply::Refused { reason })
    }

    pub fn remaining(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Read the current device for this request only. Never retain the
    /// registry lock while preparing a card.
    pub fn authorized<T>(&self, read: impl FnOnce(Origin<'_>) -> T) -> Result<T, Refusal> {
        let refused = Refusal::PermissionRequired;
        let _lock = self.registry.writer().map_err(|_| refused)?;
        let devices = self.registry.load().map_err(|_| refused)?;
        let device = identity::authenticate(&self.device.token, &devices).ok_or(refused)?;
        if device.device_id != self.device.device_id
            || device.answers_allowed_at_ms.is_none()
            || !self.connection.permission().holds()
            || self.remaining().is_zero()
        {
            return Err(refused);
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
    let budget = Duration::from_secs(10);
    connection.allow(budget);
    let Some(request) = receive(stream, Instant::now() + budget) else {
        return;
    };
    connection.allow(budget);
    let phone = SecretPhone {
        registry,
        device,
        connection,
        until: Instant::now() + budget,
    };
    let response = match request {
        Err(reason) => Reply::Refused { reason },
        Ok(request) => {
            // Check before handing even an inspection to the holder. At
            // commit the holder must check again, after resolving the target.
            let permission = phone.at_write(|_| Reply::Ready {});
            if matches!(permission, Reply::Ready {}) {
                holder.request(&phone, request)
            } else {
                permission
            }
        }
    };
    // Once the deadline passes, the sender cannot assume either outcome.
    if !phone.remaining().is_zero() {
        let _ = secret::write_reply(stream, &response);
    }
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
