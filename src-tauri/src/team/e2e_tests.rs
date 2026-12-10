//! The team space end to end (#1402 with #1422, evidence for #1286): this
//! computer's real backend hosts a team organization behind a relay this
//! test runs on 127.0.0.1, and two devices on this app's real Rust side,
//! each in a home of its own with the test keystore, take it through
//! create, invite, join, admit, chat, take down and remove.
//!
//! Ignored: it needs a debug `dure-control-plane` and real Hmux binaries, and
//! it runs only inside a disposable root. The runner sets:
//! - `DURE_QA_TEAM_E2E_ROOT`: the disposable root; `HOME` is inside it,
//!   `DURE_HOME` inside `HOME`, and `HMUX_DISCOVERY_ROOT` is
//!   `$HOME/hmux-discovery`;
//! - `DURE_QA_CONTROL_PLANE`: a debug `dure-control-plane`, which offers the
//!   team link only with `DURE_QA_TEAM_LINK=1`;
//! - `DURE_QA_HMUX`, `DURE_QA_HMUX_RUNTIME`: the Hmux the backend is served
//!   with.
//!
//! No deployed or shared relay is ever dialed: the relay is this process's.

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dure_phone_hub::host::LOCAL_PROFILE;
use serde_json::{json, Value};

use crate::dure_backend_transport::DureBackendTransportState;
use crate::hub::{BackendHub, BackendHubError, PhoneHubRequests};

/// The roots the runner made, checked before anything is started: nothing
/// here ever reaches the person's own app, hub or hosts.
struct Roots {
    home: PathBuf,
    dure_home: PathBuf,
    discovery: PathBuf,
}

impl Roots {
    fn checked() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .unwrap_or_else(|| panic!("{name} is set by the runner"))
        };
        let root = var("DURE_QA_TEAM_E2E_ROOT");
        let home = var("HOME");
        let dure_home = var("DURE_HOME");
        let discovery = var("HMUX_DISCOVERY_ROOT");
        assert!(
            home.starts_with(&root),
            "HOME is inside the disposable root"
        );
        assert!(dure_home.starts_with(&home), "DURE_HOME is inside HOME");
        assert_eq!(discovery, home.join("hmux-discovery"));
        if let Some(account) = crate::app_home::account_app_root() {
            assert!(
                !dure_home.starts_with(&account),
                "never the account's own app root"
            );
        }
        for path in [&dure_home, &discovery] {
            std::fs::create_dir_all(path).unwrap();
        }
        Self {
            home,
            dure_home,
            discovery,
        }
    }

    /// A device's own app root, as a second app on this computer has.
    fn device(&self, name: &str) -> PathBuf {
        let root = self.home.join("devices").join(name);
        std::fs::create_dir_all(&root).unwrap();
        root
    }
}

/// A relay of this process's own, on a loopback port.
fn relay() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Arc::new(dure_relay::Relay::new());
    std::thread::Builder::new()
        .name("qa-relay".into())
        .spawn(move || dure_relay::serve(&listener, &relay))
        .unwrap();
    address
}

/// The real backend, started for this test and stopped with it: only the
/// process it started.
struct Backend {
    child: Child,
}

impl Backend {
    fn start(roots: &Roots) -> Self {
        let var = |name: &str| {
            std::env::var_os(name).unwrap_or_else(|| panic!("{name} is set by the runner"))
        };
        let descriptor = roots.dure_home.join("backend/control-plane.json");
        let child = Command::new(var("DURE_QA_CONTROL_PLANE"))
            .arg("serve")
            .arg("--home")
            .arg(&roots.dure_home)
            .arg("--hmux-bin")
            .arg(var("DURE_QA_HMUX"))
            .arg("--hmux-runtime-bin")
            .arg(var("DURE_QA_HMUX_RUNTIME"))
            .arg("--hmux-discovery-root")
            .arg(&roots.discovery)
            .env("HOME", &roots.home)
            .env("DURE_HOME", &roots.dure_home)
            .env("HMUX_DISCOVERY_ROOT", &roots.discovery)
            .env("DURE_QA_TEAM_LINK", "1")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let mut backend = Self { child };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !descriptor.exists() {
            if let Some(status) = backend.child.try_wait().unwrap() {
                panic!("the backend exited before it served: {status}");
            }
            assert!(
                Instant::now() < deadline,
                "the backend did not serve in time"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        backend.write_profile(&descriptor, &roots.dure_home);
        backend
    }

    /// This app's local profile, toward the backend just started.
    fn write_profile(&self, descriptor: &Path, dure_home: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let served: Value = loop {
            if let Ok(text) = std::fs::read_to_string(descriptor) {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    break value;
                }
            }
            assert!(Instant::now() < deadline, "the backend's descriptor reads");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(served["processId"], json!(self.child.id()));
        // What the backend declares, as the app's own profile would carry it.
        let capabilities = served
            .get("capabilities")
            .filter(|listed| listed.is_array())
            .cloned()
            .unwrap_or_else(|| json!(["phone_hub.v1", "backend.connection.persistent"]));
        let profiles = json!({
            "schemaVersion": 1,
            "kind": "dure.backend_profiles",
            "profiles": [{
                "id": LOCAL_PROFILE,
                "default": true,
                "transport": {
                    "kind": "local",
                    "endpoint": { "kind": "unix_socket", "path": served["socketPath"] }
                },
                "auth": { "kind": "peer" },
                "trust": { "kind": "local_peer" },
                "expected": {
                    "backendId": served["backendId"],
                    "generation": served["generation"],
                    "protocol": {
                        "minimum": { "major": 1, "minor": 0 },
                        "maximum": { "major": 1, "minor": 0 }
                    },
                    "capabilities": capabilities
                },
                "deadlineMs": 10_000
            }]
        });
        let path = dure_home.join("backend-profiles.json");
        std::fs::write(&path, format!("{profiles}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The backend's phone hub, over this app's own transport on the local
/// profile, as the app reaches it.
struct Transport(DureBackendTransportState);

impl PhoneHubRequests for Transport {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        self.0
            .request_result(LOCAL_PROFILE, operation, body)
            .await
            .map_err(|error| BackendHubError::Failed {
                code: error.code().to_string(),
                message: error.message().to_string(),
            })
    }
}

fn hub() -> BackendHub<Transport> {
    BackendHub::new(
        Transport(DureBackendTransportState::default()),
        "stable".into(),
    )
}

/// Step 1: the backend turns its hub on toward this test's relay, and
/// answers the team operations an owner's app creates with.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn the_backend_hosts_toward_a_relay_this_test_runs() {
    let roots = Roots::checked();
    let relay = relay();
    let _backend = Backend::start(&roots);
    let hub = hub();
    let status = tauri::async_runtime::block_on(hub.enable(&relay.to_string())).unwrap();
    assert_eq!(
        status.relay.endpoint.as_deref(),
        Some(relay.to_string().as_str())
    );
    let transport = Transport(DureBackendTransportState::default());
    let listed = tauri::async_runtime::block_on(
        transport.request("phone_hub.team_list", json!({ "schemaVersion": 1 })),
    )
    .unwrap();
    eprintln!("qa: team_list answered {listed}");
    assert!(listed.is_object(), "{listed}");
    let _ = roots.device("owner");
}
