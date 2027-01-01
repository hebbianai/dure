//! The computer chooses access. This phone only sends its own public key.

use crate::hub_client::{self, HubClientError};
use crate::hub_store::{self, HubEntry};
use crate::work_catalog::Read;
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::server_key::{self, ServerKey};
use std::io::Write;
use std::path::Path;

/// The same install identity for redemption, retries and later requests.
pub(crate) fn public_key(keys: &Path) -> Option<ServerKey> {
    let device = crate::pairing_identity(keys).ok()?;
    let mut words = device.public_openssh.split_whitespace();
    format!("{} {}", words.next()?, words.next()?).parse().ok()
}

/// Called on a blocking worker. Neither dialing nor waiting for the answer
/// holds the device lock. Check again after dialing, right up to the write.
pub(crate) fn send<S: std::io::Read + Write, G, E>(
    read: &Read<'_>,
    entry: &HubEntry,
    hubs: &Path,
    keys: &Path,
    guard: impl FnOnce() -> Result<G, E>,
    dial: impl FnOnce(&HubEntry) -> Result<S, HubClientError>,
) -> bool {
    if !read.still_asked() || entry.account.is_some() || entry.token.is_empty() {
        return false;
    }
    let Ok(mut stream) = dial(entry) else {
        return false;
    };
    {
        let Ok(_guard) = guard() else { return false };
        if !read.still_asked()
            || !hub_store::load(hubs).is_ok_and(|document| {
                document
                    .hubs
                    .iter()
                    .any(|live| live.is_computer(&entry.id, &entry.token))
            })
        {
            return false;
        }
        let Some(key) = public_key(keys) else {
            return false;
        };
        let request = HubRequest::ServerKeyV1 {
            public_key: Some(key),
        };
        let greeting = hello::encode_phone_hello_for(&entry.token, request);
        if hub_client::write_greeting(&mut stream, greeting).is_err() {
            return false;
        }
    }
    hello::read_ack(&mut stream).is_ok()
        && server_key::read(&mut stream).is_ok_and(|answer| answer.saved)
}

#[cfg(test)]
mod tests;
