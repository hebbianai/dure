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
/// release and take-back under one lock. Both writes call
/// [`SecretPhone::at_write`] inside that lock, including on an ID retry.
/// A reply to a repeated submission can only acknowledge its original card.
pub trait LocalSecrets: Send + Sync {
    fn request(&self, phone: &SecretPhone<'_>, request: Request) -> Reply;
}

/// Borrowed only for this request. The phone supplies no part of this proof.
pub struct SecretPhone<'a> {
    registry: &'a DeviceRegistry,
    device: &'a DeviceToken,
    connection: &'a ConnectionRegistration,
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
        let refused = Reply::Refused {
            reason: Refusal::PermissionRequired,
        };
        let Ok(_lock) = self.registry.writer() else {
            return refused;
        };
        let Ok(devices) = self.registry.load() else {
            return refused;
        };
        let Some(device) = identity::authenticate(&self.device.token, &devices) else {
            return refused;
        };
        if device.device_id != self.device.device_id
            || device.answers_allowed_at_ms.is_none()
            || !self.connection.permission().holds()
        {
            return refused;
        }
        commit(Origin {
            device_id: &device.device_id,
            name: &device.label,
        })
    }
}

pub(super) fn serve(
    stream: &mut (impl Read + Write),
    registry: &DeviceRegistry,
    device: &DeviceToken,
    connection: &ConnectionRegistration,
    holder: Option<&dyn LocalSecrets>,
) {
    let phone = SecretPhone {
        registry,
        device,
        connection,
    };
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
    connection.allow(crate::roundtrip::ROUND_TRIP_DEADLINE);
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
    let _ = secret::write_reply(stream, &response);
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
