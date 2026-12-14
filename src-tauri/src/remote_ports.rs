//! Ports on a remote Host: the ones its user's processes listen on, and this
//! computer's forwards to them.
//!
//! `hmux_ssh_transport` lists the ports and runs each forward on the Host's
//! shared SSH connection. This adapter keeps which forwards the app has open,
//! at most one per Host and port, for as long as the app runs.

use crate::remote_hmux::build_config;
use crate::ssh::target::SshTargetRequest;
use hmux_ssh_transport::{
    list_listening_ports_over_ssh, ForwardFailure, ForwardTarget, ListeningPort, LocalForward,
};
use serde::{Deserialize, Serialize};
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::State;

const LISTING_TIMEOUT: Duration = Duration::from_secs(20);

/// The app's open forwards, by Host and the port on the Host.
#[derive(Default)]
pub(crate) struct RemotePortForwards {
    open: Mutex<BTreeMap<(String, u16), OpenForward>>,
}

struct OpenForward {
    remote_address: IpAddr,
    /// The Host as the app last described it; each dial reads it, so an
    /// edited Host is reached as it is now.
    target: Arc<Mutex<SshTargetRequest>>,
    forward: LocalForward,
}

impl RemotePortForwards {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<(String, u16), OpenForward>> {
        self.open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Every open forward of `host_id` dials the Host as `target` from now on.
    fn describe(&self, target: &SshTargetRequest) {
        for ((host_id, _), open) in self.lock().iter() {
            if *host_id == target.host_id {
                *open
                    .target
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = target.clone();
            }
        }
    }

    fn views(&self, host_id: &str) -> Vec<RemotePortForwardView> {
        self.lock()
            .iter()
            .filter(|((host, _), _)| host == host_id)
            .map(|((host, port), open)| RemotePortForwardView::of(host, *port, open))
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemotePortsReceipt {
    schema_version: u32,
    host_id: String,
    ports: Vec<RemoteListeningPortView>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct RemoteListeningPortView {
    port: u16,
    addresses: Vec<String>,
    /// Where a forward to this port connects on the Host.
    forward_address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    process: Option<RemoteProcessView>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct RemoteProcessView {
    pid: u32,
    name: String,
}

impl From<ListeningPort> for RemoteListeningPortView {
    fn from(port: ListeningPort) -> Self {
        Self {
            port: port.port,
            forward_address: port.forward_address().to_string(),
            addresses: port.addresses.iter().map(ToString::to_string).collect(),
            process: port.process.map(|process| RemoteProcessView {
                pid: process.pid,
                name: process.name,
            }),
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemotePortForwardView {
    host_id: String,
    remote_port: u16,
    remote_address: String,
    /// The port on this computer's loopback.
    local_port: u16,
    /// Why the last connection through it did not reach the Host.
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<RemotePortForwardFailure>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct RemotePortForwardFailure {
    code: String,
    message: String,
}

impl RemotePortForwardView {
    fn of(host_id: &str, remote_port: u16, open: &OpenForward) -> Self {
        Self {
            host_id: host_id.to_string(),
            remote_port,
            remote_address: open.remote_address.to_string(),
            local_port: open.forward.local_port(),
            failure: open
                .forward
                .last_failure()
                .map(|failure| RemotePortForwardFailure {
                    code: failure.code,
                    message: failure.message,
                }),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemotePortForwardOpenRequest {
    target: SshTargetRequest,
    remote_port: u16,
    /// An address on the Host: what the listing gave as `forwardAddress`.
    remote_address: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemotePortForwardCloseRequest {
    host_id: String,
    remote_port: u16,
}

/// The TCP ports the Host user's own processes listen on.
#[tauri::command]
pub(crate) async fn remote_ports_list(
    forwards: State<'_, RemotePortForwards>,
    request: SshTargetRequest,
) -> Result<RemotePortsReceipt, String> {
    request.validate()?;
    forwards.describe(&request);
    let host_id = request.host_id.clone();
    let ports = tauri::async_runtime::spawn_blocking(move || {
        let config = build_config(&request)?;
        list_listening_ports_over_ssh(config, LISTING_TIMEOUT)
            .map_err(|error| format!("{}: {error}", error.code()))
    })
    .await
    .map_err(|error| format!("remote_ports_task_failed: {error}"))??;
    Ok(RemotePortsReceipt {
        schema_version: 1,
        host_id,
        ports: ports.into_iter().map(Into::into).collect(),
    })
}

/// The Host's open forwards.
#[tauri::command]
pub(crate) fn remote_port_forwards(
    forwards: State<'_, RemotePortForwards>,
    host_id: String,
) -> Vec<RemotePortForwardView> {
    forwards.views(&host_id)
}

/// Forwards a loopback port here to `remote_port` on the Host: the same
/// number when it is free here, otherwise another. Answers with the forward
/// already open for that port, if there is one.
#[tauri::command]
pub(crate) async fn remote_port_forward_open(
    forwards: State<'_, RemotePortForwards>,
    request: RemotePortForwardOpenRequest,
) -> Result<RemotePortForwardView, String> {
    let RemotePortForwardOpenRequest {
        target,
        remote_port,
        remote_address,
    } = request;
    target.validate()?;
    let remote_address: IpAddr = remote_address.parse().map_err(|_| {
        "remote_port_forward_invalid: the address on the Host is not an IP address".to_string()
    })?;
    if remote_port == 0 {
        return Err("remote_port_forward_invalid: the port on the Host is 0".into());
    }
    forwards.describe(&target);
    let key = (target.host_id.clone(), remote_port);
    if let Some(open) = forwards.lock().get(&key) {
        return Ok(RemotePortForwardView::of(&key.0, remote_port, open));
    }
    let target = Arc::new(Mutex::new(target));
    let dial = {
        let target = Arc::clone(&target);
        Arc::new(move || {
            let target = target
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            build_config(&target).map_err(|error| failure_of(&error))
        })
    };
    let to = ForwardTarget {
        host: remote_address.to_string(),
        port: remote_port,
    };
    // Choosing a free port asks loopback ports whether anything answers.
    let forward =
        tauri::async_runtime::spawn_blocking(move || LocalForward::open(dial, to, remote_port))
            .await
            .map_err(|error| format!("remote_port_forward_task_failed: {error}"))?
            .map_err(|error| format!("remote_port_forward_unavailable: {error}"))?;
    let open = OpenForward {
        remote_address,
        target,
        forward,
    };
    // Another open of the same port may have finished first: the one already
    // kept stays, and this one closes, outside the lock.
    let (view, unused) = match forwards.lock().entry(key) {
        Entry::Occupied(kept) => (
            RemotePortForwardView::of(&kept.key().0, remote_port, kept.get()),
            Some(open),
        ),
        Entry::Vacant(slot) => {
            let host_id = slot.key().0.clone();
            let kept = slot.insert(open);
            (RemotePortForwardView::of(&host_id, remote_port, kept), None)
        }
    };
    drop(unused);
    Ok(view)
}

/// Closes the forward and every connection it carries.
#[tauri::command]
pub(crate) async fn remote_port_forward_close(
    forwards: State<'_, RemotePortForwards>,
    request: RemotePortForwardCloseRequest,
) -> Result<(), String> {
    let closed = forwards
        .lock()
        .remove(&(request.host_id, request.remote_port));
    // Dropping joins the forward's thread: outside the lock, and off the
    // thread that answers commands.
    tauri::async_runtime::spawn_blocking(move || drop(closed))
        .await
        .map_err(|error| format!("remote_port_forward_task_failed: {error}"))
}

/// `code: message`, the shape every remote command's error has.
fn failure_of(error: &str) -> ForwardFailure {
    match error.split_once(": ") {
        Some((code, message)) if !code.contains(' ') => ForwardFailure {
            code: code.to_string(),
            message: message.to_string(),
        },
        _ => ForwardFailure {
            code: "remote_port_forward_unavailable".to_string(),
            message: error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_port_says_where_its_forward_connects() {
        let view = RemoteListeningPortView::from(ListeningPort {
            port: 8000,
            addresses: vec!["0.0.0.0".parse().unwrap(), "::".parse().unwrap()],
            process: Some(hmux_ssh_transport::ListeningProcess {
                pid: 812,
                name: "python3".to_string(),
            }),
        });
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({
                "port": 8000,
                "addresses": ["0.0.0.0", "::"],
                "forwardAddress": "127.0.0.1",
                "process": { "pid": 812, "name": "python3" },
            })
        );
    }

    #[test]
    fn a_remote_error_keeps_its_code() {
        assert_eq!(
            failure_of("remote_hmux_key_unavailable: could not read private key"),
            ForwardFailure {
                code: "remote_hmux_key_unavailable".to_string(),
                message: "could not read private key".to_string(),
            }
        );
        assert_eq!(
            failure_of("no code here: just words").code,
            "remote_port_forward_unavailable"
        );
    }

    #[test]
    fn an_open_request_names_its_host_and_port_only() {
        let request: Result<RemotePortForwardOpenRequest, _> =
            serde_json::from_value(serde_json::json!({
                "target": {
                    "hostId": "saved-host", "host": "example.test", "port": 22,
                    "user": "developer", "auth": "auto",
                    "hostKeyFingerprints": ["SHA256:abcdefghijklmnop"]
                },
                "remotePort": 8000,
                "remoteAddress": "127.0.0.1",
                "localPort": 9000
            }));
        assert!(
            request.is_err(),
            "the local port is not the caller's to pick"
        );
    }
}
