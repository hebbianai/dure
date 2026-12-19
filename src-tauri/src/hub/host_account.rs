//! The account a full Host's own hub runs as (#2247), as this computer
//! reached it: the user its backend profile logs in as, and the one host key
//! the machine proved that it holds ([`OneMachine`]).
//!
//! The same rule as for a box in this computer's catalog
//! (`SshTargetRequest::account`): only the key that was checked, since the
//! pins may file other machines' keys under the same name. Nothing the Host
//! says of itself counts.

use super::host_hub::HostHubFailure;
use crate::dure_backend_transport::{OneMachine, ProvenServer};
use base64::Engine as _;
use dure_backend_client::pinned_keys::PinnedKey;
use dure_backend_client::{ProfileEndpoint, ProfileTransport, SelectedProfile};
use dure_hub_protocol::fingerprint;
use dure_hub_protocol::offer::HostMachine;
use std::collections::BTreeMap;

/// Where a Host's backend runs.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct HostAccount {
    pub machine: HostMachine,
    /// The address the profile was saved with.
    pub address: String,
}

/// The profile says nothing about the account its backend runs as.
const NOT_A_SERVER: &str = "host_hub_not_a_server";
/// The key or the user is of a kind a phone can't tell the machine by.
const ACCOUNT_UNKNOWN: &str = "host_hub_account_unknown";

impl HostAccount {
    /// The account `machine` is.
    pub(super) fn reached_by(machine: &OneMachine) -> Result<Self, HostHubFailure> {
        Self::of(machine.selected(), machine.key())
    }

    fn of(selected: &SelectedProfile, host_key: &PinnedKey) -> Result<Self, HostHubFailure> {
        // Over SSH the gateway hands the request to a socket of the login
        // user's own, and both ends of it check that. A forwarded port proves
        // neither the user nor the machine behind it.
        let ProfileTransport::Ssh {
            host,
            user,
            endpoint: ProfileEndpoint::UnixSocket { .. },
            ..
        } = &selected.profile.transport
        else {
            return Err(HostHubFailure::new(
                NOT_A_SERVER,
                "Phones can't pair with this backend: it isn't one this computer logs in to",
            ));
        };
        let machine = HostMachine {
            user: user.clone(),
            // As OpenSSH prints it: the SHA-256 of the key itself.
            host_key_fingerprints: base64::engine::general_purpose::STANDARD
                .decode(&host_key.blob)
                .map(|key| vec![fingerprint::of_der(&key)])
                .unwrap_or_default(),
        };
        // The phone refuses a code that names such an account.
        if let Some(flaw) = machine.flaw() {
            return Err(HostHubFailure::new(ACCOUNT_UNKNOWN, flaw));
        }
        Ok(Self {
            machine,
            address: host.clone(),
        })
    }
}

/// Tells this computer's hub the account of each server that proved its host
/// key to this app, as that changes, for as long as the app runs (#2247).
pub(super) async fn tell_proven(app: tauri::AppHandle) {
    use tauri::Manager as _;
    let mut proven = app
        .state::<crate::dure_backend_transport::DureBackendTransportState>()
        .proven_servers();
    while proven.changed().await.is_ok() {
        let accounts = accounts_of(&proven.borrow_and_update());
        let hub = app.state::<super::commands::HubState>();
        hub.screen.accounts_are(&hub.layout, accounts);
    }
}

/// The account of each server in `proven` that has one, by its profile.
fn accounts_of(proven: &BTreeMap<String, ProvenServer>) -> BTreeMap<String, HostMachine> {
    proven
        .iter()
        .filter_map(|(profile, server)| {
            let account = HostAccount::of(&server.selected, &server.key).ok()?;
            Some((profile.clone(), account.machine))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_backend_client::test_support::ssh_selected;

    fn over_a_socket() -> ProfileEndpoint {
        ProfileEndpoint::UnixSocket {
            path: "/home/dure_runner/.dure/backend.sock".into(),
        }
    }

    /// A key and what `ssh-keygen -l` says of it.
    const KEY: (&str, &str) = (
        "AAAAC3NzaC1lZDI1NTE5AAAAINWLeHNJEN/7zmjn/FeKdY0fGoMJWFeu856OVHje5TzP",
        "SHA256:cb5TtTuyh+n9azClyx0WFMQbAfeJbHoIG/bieRdONxc",
    );

    fn held(blob: &str) -> PinnedKey {
        PinnedKey {
            key_type: "ssh-ed25519".into(),
            blob: blob.into(),
        }
    }

    #[test]
    fn the_account_is_the_login_and_the_one_key_that_was_proven() {
        assert_eq!(
            HostAccount::of(&ssh_selected(over_a_socket()), &held(KEY.0)).unwrap(),
            HostAccount {
                machine: HostMachine {
                    user: "dure_runner".into(),
                    host_key_fingerprints: vec![KEY.1.into()],
                },
                address: "build.example.test".into(),
            }
        );
    }

    /// The phone would refuse the code, so none is drawn.
    #[test]
    fn an_account_a_phone_can_t_tell_is_none() {
        let refused = HostAccount::of(&ssh_selected(over_a_socket()), &held("not base64"));
        assert_eq!(refused.unwrap_err().code, ACCOUNT_UNKNOWN);
    }

    /// The login says nothing about what listens behind a forwarded port, and
    /// this computer's own backend is no server.
    #[test]
    fn only_a_backend_behind_the_login_itself_has_its_account() {
        let forwarded = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let mut local = ssh_selected(over_a_socket());
        local.profile.transport = ProfileTransport::Local {
            endpoint: over_a_socket(),
        };
        for selected in [forwarded, local] {
            let refused = HostAccount::of(&selected, &held(KEY.0));
            assert_eq!(refused.unwrap_err().code, NOT_A_SERVER);
        }
    }
}
