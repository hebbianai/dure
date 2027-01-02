//! A computer's complete list is a record of its grants. Only changes to
//! that record may replace entries the person edited or deleted here.

use crate::hub_store::{self, HubEntry};
use crate::identity_store;
use crate::pairing::{self, PairedHost};
use crate::server_store::{self, Changes, ServerDocument, Source};
use crate::CommandError;
use dure_hub_protocol::catalog::DirectHost;
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, serde::Serialize)]
pub struct FailedServer {
    pub id: String,
    pub label: String,
}

impl From<DirectHost> for PairedHost {
    fn from(row: DirectHost) -> Self {
        Self {
            id: row.id,
            name: row.name,
            host: row.host,
            port: row.port,
            user: row.user,
            installed: row.installed,
            host_key_fingerprint: row.host_key_fingerprint,
            failure: None,
        }
    }
}

/// Called under the device mutation guard for the newest Work answer only.
/// The snapshot goes last. A failed write leaves the next read free to retry.
pub(crate) fn receive(
    document: &mut hub_store::HubDocument,
    servers: &Path,
    keys: &Path,
    id: &str,
    token: &str,
    rows: &[DirectHost],
    failed: &mut Vec<FailedServer>,
) -> bool {
    let Some(computer) = document
        .hubs
        .iter_mut()
        .find(|hub| hub.is_computer(id, token))
    else {
        return false;
    };
    let hosts: Vec<_> = rows.iter().cloned().map(PairedHost::from).collect();
    *failed = hosts
        .iter()
        .filter(|host| !host.is_usable() && !host.is_loopback())
        .map(|host| FailedServer {
            id: host.id.clone(),
            label: host.label(),
        })
        .collect();
    if computer.direct_hosts.as_deref() == Some(rows) {
        return false;
    }
    if apply(servers, keys, computer, rows.iter().zip(hosts)).is_err() {
        return false;
    }
    computer.direct_hosts = Some(rows.to_vec());
    true
}

fn apply<'a>(
    servers: &Path,
    keys: &Path,
    computer: &HubEntry,
    hosts: impl Iterator<Item = (&'a DirectHost, PairedHost)>,
) -> Result<(), CommandError> {
    let mut document = server_store::load(servers)?;
    let before = document.clone();
    let Changes { incoming, gone } = changes(&mut document, computer, hosts)?;
    if !incoming.is_empty() {
        let device = crate::pairing_identity(keys)?;
        crate::store_attach_keys(keys, &incoming, &device)?;
    }
    for id in gone {
        identity_store::forget(keys, &id)?;
    }
    if document != before {
        server_store::save(servers, &document)?;
        crate::bump_host_labels_revision();
    }
    Ok(())
}

/// Drop only this computer's withdrawn grants. An invitation may have
/// installed entries before we ever received a list from the computer. After a
/// pairing that sent the key, the servers of an earlier one arrive one by one,
/// so a server stays until a list has spoken about it.
fn changes<'a>(
    document: &mut ServerDocument,
    computer: &HubEntry,
    hosts: impl Iterator<Item = (&'a DirectHost, PairedHost)>,
) -> Result<Changes, CommandError> {
    let mut incoming = Vec::new();
    let mut listed = HashSet::new();
    let mut granted = HashSet::new();
    for (row, host) in hosts {
        listed.insert(row.id.as_str());
        if !host.can_adopt(true) {
            continue;
        }
        let entry = pairing::to_entry(&host, Some(&computer.id));
        if entry.validate().is_err() {
            continue;
        }
        granted.insert(row.id.as_str());
        if computer
            .direct_hosts
            .as_ref()
            .is_none_or(|previous| !previous.contains(row))
        {
            incoming.push(entry);
        }
    }
    let source = if computer.direct_hosts.is_none() {
        Source::FirstList
    } else {
        Source::List
    };
    let mut changes = server_store::adopt_into(document, incoming, source)?;
    changes.gone.extend(server_store::take_back_where(
        document,
        &computer.id,
        false,
        |server| {
            let id = server.computer_id();
            let spoken = listed.contains(id)
                || computer
                    .direct_hosts
                    .as_ref()
                    .is_none_or(|previous| previous.iter().any(|row| row.id == id));
            server.paired && spoken && !granted.contains(id)
        },
    ));
    Ok(changes)
}

#[cfg(test)]
mod tests;
