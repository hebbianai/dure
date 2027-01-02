//! One connection to one server's backend, for a caller that says which
//! machine answered it.
//!
//! The app's other requests each go over whichever connection to a profile is
//! free. An address can lead to more than one machine, and a profile can pin
//! the keys of several under one name, so two such connections need not end at
//! the same one. Here every request goes over the one connection, and `ssh`
//! was given a single key for it: whoever answers holds [`OneMachine::key`].
//! Nothing the server says or sends is asked for that.

use super::{
    app_root, coordinator_error, parse_response, request_id, selected_profile, serialize_request,
    DureBackendTransportError, DureBackendTransportState, PersistentConnection, ProvenServer,
    RuntimeConfig, SelectedProfile, SupportedOperation,
};
use dure_backend_client::pinned_keys::PinnedKey;
use dure_backend_client::{pinned_keys_of, run_script_pinned_to, ssh_references};
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Dropping it ends its `ssh`.
pub(crate) struct OneMachine {
    root: PathBuf,
    config: RuntimeConfig,
    selected: SelectedProfile,
    key: PinnedKey,
    connection: Mutex<PersistentConnection>,
}

impl DureBackendTransportState {
    /// A connection of the caller's own to the server of `profile_id`, which
    /// has answered on it. Only a server has a key to be known by: this
    /// computer's own backend is refused.
    ///
    /// Each key the profile pins is tried in turn, until the server proves
    /// that it holds one. That is the first, but for a server that has no key
    /// of that type or an address that changed hands.
    pub(crate) async fn one_machine(
        &self,
        profile_id: &str,
    ) -> Result<OneMachine, DureBackendTransportError> {
        self.one_machine_in(app_root()?, profile_id, None).await
    }

    pub(crate) async fn one_machine_in(
        &self,
        root: PathBuf,
        profile_id: &str,
        proof: Option<&ProvenServer>,
    ) -> Result<OneMachine, DureBackendTransportError> {
        self.recovery
            .wait_for_startup()
            .await
            .map_err(coordinator_error)?;
        let selected = selected_profile(&root, &self.config, Some(profile_id))?;
        let deadline = Instant::now() + selected.profile.deadline();
        let mut refused = ssh_references::not_pinned();
        // A caller checking an existing proof can only use that exact login.
        for key in pinned_keys_of(&selected)? {
            if proof
                .is_some_and(|p| p.key != key || !p.selected.same_connection_identity(&selected))
            {
                continue;
            }
            let connection =
                PersistentConnection::connect_pinned_to(&selected, &self.config, deadline, &key)
                    .await?;
            let machine = OneMachine {
                root: root.clone(),
                config: self.config.clone(),
                selected: selected.clone(),
                key,
                connection: Mutex::new(connection),
            };
            let asked = machine
                .exchange("backend.ping", json!({ "schemaVersion": 1 }), deadline)
                .await;
            match asked {
                Ok(_) => return Ok(machine),
                // This pin proved the server's identity. Trying other pins
                // cannot fix a refused login and may hide it behind a mismatch.
                Err(error) if error.login_denied() => return Err(error),
                // `ssh` ended: another key, or no way there at all. It doesn't
                // say which, so the time for all of them is one request's.
                Err(error) if error.code() == "backend_transport_ssh_failed" => refused = error,
                Err(error) => return Err(error),
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        Err(refused)
    }
}

impl OneMachine {
    /// The profile it was reached by.
    pub(crate) fn selected(&self) -> &SelectedProfile {
        &self.selected
    }

    /// The host key the machine proved that it holds.
    pub(crate) fn key(&self) -> &PinnedKey {
        &self.key
    }

    pub(crate) fn matches_server(&self, proof: &ProvenServer) -> bool {
        self.key == proof.key && self.selected.same_connection_identity(&proof.selected)
    }

    /// One request, answered with the operation's result. The connection is
    /// not made again: what comes after it might be another machine.
    pub(crate) async fn request_result(
        &self,
        operation: &str,
        body: Value,
    ) -> Result<Value, DureBackendTransportError> {
        let deadline = Instant::now() + self.selected.profile.deadline();
        let answer = self.exchange(operation, body, deadline).await?;
        // A key the person stopped trusting meanwhile proves nothing any more.
        let now = selected_profile(&self.root, &self.config, Some(&self.selected.profile.id))?;
        if !now.same_connection_identity(&self.selected) {
            return Err(DureBackendTransportError::new(
                "backend_transport_generation_changed",
                "the selected backend changed while the request was in flight",
            ));
        }
        Ok(answer)
    }

    /// Run `script` in a shell of the account the backend runs as, on this very
    /// machine. What it printed, once it succeeded.
    pub(crate) async fn run_script(
        &self,
        script: &str,
    ) -> Result<String, DureBackendTransportError> {
        let deadline = Instant::now() + self.selected.profile.deadline();
        run_script_pinned_to(&self.selected, &self.config, deadline, &self.key, script).await
    }

    async fn exchange(
        &self,
        operation: &str,
        body: Value,
        deadline: Instant,
    ) -> Result<Value, DureBackendTransportError> {
        let operation = SupportedOperation::parse(operation, &body)?;
        let required = operation.required(&self.selected, &body)?;
        let id = request_id()?;
        let request =
            serialize_request(&self.selected, &id, operation.name, &body, &required, None)?;
        let mut connection = self.connection.lock().await;
        let answer = connection.exchange(&request, deadline).await?;
        parse_response(&answer, &id, &self.selected, &required).map(|answered| answered.result)
    }
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use dure_backend_client::test_support::{write_catalog, write_owner_file};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    pub(in super::super) const FIRST: &str = "AAAAfirst";
    pub(in super::super) const SECOND: &str = "AAAAsecond";

    /// A server whose `ssh` stand-in accepts it only while the known_hosts it
    /// is given holds `held`, and then answers every request. While there is a
    /// file `once`, it ends after its first answer.
    pub(in super::super) fn server(
        root: &Path,
        held: &str,
        copy: &str,
    ) -> DureBackendTransportState {
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let copy_file = root.join("known-hosts");
        write_owner_file(&copy_file, copy.as_bytes(), false);
        let ssh = root.join("ssh-fixture");
        write_owner_file(
            &ssh,
            format!(
                r#"#!/bin/sh
for argument in "$@"; do
  case "$argument" in
    UserKnownHostsFile=*) known_hosts=${{argument#UserKnownHostsFile=}} ;;
  esac
done
cat "$known_hosts" >> '{tried}'
grep -q ' {held}$' "$known_hosts" || exit 255
if [ -e '{deny}' ]; then echo 'Permission denied (publickey).' >&2; exit 255; fi
while IFS= read -r line; do
  request_id=$(printf '%s\n' "$line" | sed -E 's/.*"requestId":"([^"]+)".*/\1/')
  printf '{{"schemaVersion":1,"apiVersion":"dure.backend-transport/v1","kind":"dure.backend.response","requestId":"%s","backend":{{"id":"remote-backend","generation":"remote-v1","protocol":{{"major":1,"minor":0}},"capabilities":["backend.connection.persistent","backend.transport.ssh_gateway","phone_hub.v1"],"observedAtMs":%s}},"result":{{"schemaVersion":1}}}}\n' "$request_id" "$(($(date +%s) * 1000))"
  [ -e '{once}' ] && exit 255
done
"#,
                deny = root.join("deny").display(),
                tried = root.join("tried").display(),
                once = root.join("once").display(),
            )
            .as_bytes(),
            true,
        );
        write_catalog(
            root,
            json!({
                "id": "remote",
                "default": true,
                "transport": {
                    "kind": "ssh", "host": "build.example.test", "port": 22,
                    "user": "dure_runner",
                    "endpoint": { "kind": "unix_socket", "path": "/srv/dure/control-plane.sock" },
                },
                "auth": { "kind": "ssh_agent" },
                "trust": { "kind": "known_hosts", "reference": "known-hosts-profile:remote" },
                "expected": {
                    "backendId": "remote-backend",
                    "generation": "remote-v1",
                    "protocol": {
                        "minimum": { "major": 1, "minor": 0 },
                        "maximum": { "major": 1, "minor": 0 },
                    },
                    "capabilities": [
                        "backend.connection.persistent",
                        "backend.transport.ssh_gateway",
                        "phone_hub.v1",
                    ],
                },
            }),
        );
        DureBackendTransportState {
            config: RuntimeConfig {
                ssh_command: ssh,
                ssh_reference_profile_override: Some("remote".into()),
                known_hosts_override: Some(copy_file),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        }
    }

    pub(in super::super) fn home() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("dure-one-machine-")
            .tempdir_in("/tmp")
            .unwrap()
    }

    pub(in super::super) fn both() -> String {
        ["ssh-ed25519 AAAAfirst", "ssh-rsa AAAAsecond"]
            .map(|key| format!("build.example.test {key}\n"))
            .concat()
    }

    async fn status(machine: &OneMachine) -> Result<Value, String> {
        machine
            .request_result("phone_hub.status", json!({ "schemaVersion": 1 }))
            .await
            .map_err(|error| error.code().to_owned())
    }

    /// The key named is one `ssh` was given alone, so the server behind the
    /// connection has proved that it holds it, and not merely one of several.
    #[tokio::test]
    async fn the_machine_is_known_by_the_key_it_alone_was_held_to() {
        for (held, tried) in [(FIRST, 1), (SECOND, 2)] {
            let home = home();
            let state = server(home.path(), held, &both());
            let machine = state
                .one_machine_in(home.path().to_owned(), "remote", None)
                .await
                .unwrap();
            assert_eq!(machine.key().blob, held);
            let mut proof = ProvenServer {
                selected: machine.selected().clone(),
                key: machine.key().clone(),
            };
            assert!(machine.matches_server(&proof));
            proof.key.blob = if held == FIRST { SECOND } else { FIRST }.into();
            assert!(!machine.matches_server(&proof));
            assert_eq!(status(&machine).await, Ok(json!({ "schemaVersion": 1 })));
            let given = std::fs::read_to_string(home.path().join("tried")).unwrap();
            assert_eq!(given.lines().count(), tried, "{given}");
        }
    }

    #[tokio::test]
    async fn a_later_host_key_mismatch_cannot_hide_a_login_refusal() {
        let home = home();
        let state = server(home.path(), FIRST, &both());
        std::fs::write(home.path().join("deny"), "").unwrap();
        let error = state
            .one_machine_in(home.path().to_owned(), "remote", None)
            .await
            .err()
            .unwrap();
        assert_eq!(error.details, Some(json!({"login": "denied"})));
    }

    #[tokio::test]
    async fn a_server_that_holds_no_pinned_key_is_not_reached() {
        for (copy, code) in [
            (both(), "backend_transport_ssh_failed"),
            (
                "* ssh-ed25519 AAAAanyone\n".to_owned(),
                "backend_transport_host_key_not_pinned",
            ),
        ] {
            let home = home();
            let state = server(home.path(), "AAAAstranger", &copy);
            let refused = state
                .one_machine_in(home.path().to_owned(), "remote", None)
                .await
                .err()
                .expect("nothing there is known");
            assert_eq!(refused.code(), code);
        }
    }

    /// The person stops trusting the key while the connection is up: what it
    /// answers after that counts for nothing.
    #[tokio::test]
    async fn a_key_that_is_no_longer_pinned_ends_the_machine_s_word() {
        let home = home();
        let state = server(home.path(), FIRST, &both());
        let machine = state
            .one_machine_in(home.path().to_owned(), "remote", None)
            .await
            .unwrap();
        let next = home.path().join("next");
        write_owner_file(&next, b"build.example.test ssh-rsa AAAAsecond\n", false);
        std::fs::rename(next, home.path().join("known-hosts")).unwrap();
        assert_eq!(
            status(&machine).await,
            Err("backend_transport_generation_changed".to_owned())
        );
    }
}
