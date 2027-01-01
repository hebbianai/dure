//! A running hub and a paired phone, for tests that cross the real path:
//! each request goes through a relay on loopback and over TLS with the device
//! token, as the phone sends it.

use super::catalog::{HUB_CATALOG_VERSION, HubCatalog};
use super::devices::DeviceRegistry;
use super::identity::{self, DeviceToken};
use super::listener;
use super::pairing_codes::PairingCodes;
use super::relay_dial::{self, RelayLink};
use super::server::{CatalogSource, GatewayProcess, HubServices, LiveConnections};
use super::test_phone;
use dure_hub_protocol::hello::{self, HubRequest};
use hmux_client::SessionDescriptor;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

/// The box this hub serves itself.
pub const BOX_ID: &str = "this-laptop";

mod list_changes;

/// The phone's end of one request's stream.
pub type PhoneStream = test_phone::PhoneStream;

#[test]
fn catalog_answer_clock_dates_the_reply_only() {
    let hub = TestHub::start(|services| services);
    let before = super::devices::now_ms();
    let reply = dure_hub_protocol::catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
    let stamp = serde_json::to_value(reply).unwrap()["now_unix_ms"]
        .as_u64()
        .unwrap();
    assert!((before..=super::devices::now_ms()).contains(&stamp));
    assert!(
        serde_json::to_value(NoSessions.catalog())
            .unwrap()
            .get("now_unix_ms")
            .is_none()
    );
}

pub struct NoSessions;

impl CatalogSource for NoSessions {
    fn catalog(&self) -> HubCatalog {
        HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        }
    }
}

/// A hub registered at a relay on loopback with one paired phone. Stops when
/// dropped.
pub struct TestHub {
    link: Arc<RelayLink>,
    relay: dure_relay::OnLoopback,
    server_id: String,
    registry: Arc<DeviceRegistry>,
    phone: DeviceToken,
    fingerprint: String,
    /// The codes this hub redeems.
    pub codes: Arc<PairingCodes>,
    root: Arc<tempfile::TempDir>,
}

impl TestHub {
    /// Serve [`BOX_ID`] with what `serve` attaches to its services.
    pub fn start(serve: impl FnOnce(HubServices) -> HubServices) -> Self {
        Self::start_in(Arc::new(tempfile::tempdir().unwrap()), serve)
    }

    pub fn start_in(
        root: Arc<tempfile::TempDir>,
        serve: impl FnOnce(HubServices) -> HubServices,
    ) -> Self {
        static RAISED: std::sync::Once = std::sync::Once::new();
        // Each request holds four sockets through the relay, as at a host,
        // which raises its limit as it starts.
        RAISED.call_once(super::open_files::raise_at_startup);
        let _ = rustls::crypto::ring::default_provider().install_default();
        let certificate = Arc::new(identity::load_or_create_certificate(root.path()).unwrap());
        let server_id = identity::load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let phone = registry
            .load()
            .unwrap()
            .into_iter()
            .next()
            .unwrap_or_else(|| registry.register("test phone".into()).unwrap());
        registry.record_connection(&phone.device_id).unwrap();
        registry.decide_answers(&phone.device_id, true).unwrap();
        let codes = Arc::new(PairingCodes::default());
        let services = serve(
            HubServices::with_gateway(
                Arc::new(NoSessions),
                GatewayProcess::new(
                    BOX_ID.to_string(),
                    std::path::PathBuf::new(),
                    root.path().to_path_buf(),
                ),
            )
            .redeeming(Arc::clone(&codes))
            .accepting_server_keys(),
        );
        // A real relay counts how often one address dials one computer
        // (`dure_relay::DIAL_RATE`), which the relay's own tests check. A test
        // here may dial through it more than that burst within a second, as
        // the permission test does with every request it tries three ways, and
        // would then pass only where the burst has time to refill. So this one
        // lets every dial through.
        let relay = dure_relay::OnLoopback::serve(dure_relay::Relay::with_limits(
            dure_relay::RelayLimits {
                dial_rate: dure_relay::DialRate {
                    every: Duration::ZERO,
                    ..dure_relay::DIAL_RATE
                },
                ..dure_relay::RelayLimits::default()
            },
        ))
        .unwrap();
        let link = Arc::new(RelayLink::default());
        relay_dial::start_with_gateway(
            &link,
            relay.endpoint().to_string(),
            server_id.clone(),
            Arc::clone(&certificate),
            listener::server_config(&certificate).unwrap(),
            Arc::clone(&registry),
            services,
        );
        test_phone::wait_registered(&link);
        Self {
            link,
            relay,
            server_id,
            registry,
            phone,
            fingerprint: certificate.fingerprint(),
            codes,
            root,
        }
    }

    /// The hub's device list.
    pub fn registry(&self) -> &DeviceRegistry {
        &self.registry
    }

    /// The paired phone's device id.
    pub fn phone_id(&self) -> &str {
        &self.phone.device_id
    }

    /// The paired phone's device token.
    pub fn token(&self) -> &str {
        &self.phone.token
    }

    /// The hub's certificate fingerprint, as its phone pins it.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// What the hub holds open.
    pub(super) fn connections(&self) -> Arc<LiveConnections> {
        self.link.connections()
    }

    /// Remove the paired phone, as the person does on this computer.
    pub fn remove_phone(&self) {
        assert!(
            self.registry
                .revoke(&self.phone.device_id)
                .unwrap()
                .is_some()
        );
    }

    /// The same, with its connections cut as the hub's host does it.
    pub fn remove_phone_now(&self) {
        self.remove_phone();
        self.link.disconnect_device(self.phone_id());
    }

    /// Rename the device list aside, as the backend does to the app's copy
    /// when it takes the hub (`phone_hub::home::adopt`), while this hub runs.
    pub fn move_device_list_away(&self) {
        let list = self.root.path().join("hub-devices.json");
        let mut moved = list.clone().into_os_string();
        moved.push(super::app_host::app_data::MOVED_SUFFIX);
        std::fs::rename(list, moved).unwrap();
    }

    /// The labels of the devices registered now.
    pub fn devices(&self) -> Vec<String> {
        self.registry()
            .list(None)
            .unwrap()
            .into_iter()
            .map(|device| device.label)
            .collect()
    }

    /// Greet the hub with `request` as the paired phone; the stream is left
    /// just past the acknowledgement.
    pub fn ask(&self, request: HubRequest) -> PhoneStream {
        self.ask_as(self.token(), request)
    }

    /// The same as the phone that holds `token`.
    pub fn ask_as(&self, token: &str, request: HubRequest) -> PhoneStream {
        let mut tls = self.connect();
        tls.write_all(&hello::encode_phone_hello_for(token, request).unwrap())
            .unwrap();
        tls.flush().unwrap();
        hello::read_ack(&mut tls).unwrap();
        tls
    }

    /// Send `greeting` over TLS, whatever it holds. The hub's answer is unread.
    pub fn send(&self, greeting: &[u8]) -> PhoneStream {
        let mut tls = self.connect();
        tls.write_all(greeting).unwrap();
        tls.flush().unwrap();
        tls
    }

    /// A TLS connection to the hub that has not greeted it yet.
    pub fn connect(&self) -> PhoneStream {
        let socket = test_phone::through_relay(self.relay.endpoint(), &self.server_id).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        test_phone::pinned(socket, &self.fingerprint)
    }
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.link.stop();
        // A test that failed may leave a request's thread waiting on it. It
        // fails rather than wait for that thread.
        if !std::thread::panicking() {
            self.link.join();
        }
    }
}

/// `SessionDescriptor` 는 `Deserialize` 가 아니라 구조체 리터럴로 만든다.
///
/// 이게 오히려 낫다: 매니페스트에 필드가 하나 늘면 이 픽스처가 컴파일되지
/// 않고, 그때 `catalog::entry_from` 의 허용 목록을 다시 보게 된다. JSON 픽스처였다면 새 필드는
/// 조용히 무시되고, 그 필드가 비밀이어도 아무도 묻지 않는다.
pub fn descriptor() -> SessionDescriptor {
    SessionDescriptor {
        launch_program: None,
        schema_version: 1,
        session_id: "standalone_abc".into(),
        session_name: Some("feat/mobile".into()),
        workspace_id: "workspace_1".into(),
        session_class: hmux_client::SessionClass::Standalone,
        lifecycle: hmux_client::SessionLifecycle::Ready,
        provider_id: "claude-code".into(),
        runtime_host: None,
        worktree_alias: None,
        branch: None,
        runner_principal: "local-user".into(),
        runner_instance: "runner_1".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host_1".into(),
        terminal_epoch: "terminal_1".into(),
        output_seq: "0".into(),
        host_build_version: "0.1.4".into(),
        supported_protocol: hmux_client::VersionRange {
            minimum: hmux_client::ProtocolVersion { major: 1, minor: 0 },
            maximum: hmux_client::ProtocolVersion { major: 1, minor: 0 },
        },
        capabilities: vec!["live_output".into(), "screen_snapshot".into()],
        retirement_policy: None,
        host_process: hmux_client::ProcessDescriptor {
            process_id: 4242,
            start_marker: "4242-1".into(),
        },
        provider_process: hmux_client::ProcessDescriptor {
            process_id: 4243,
            start_marker: "4243-1".into(),
        },
        // 소켓 주소는 폰의 커널에서 아무 뜻도 없다. 나가지 않는 것을
        // `catalog.rs` 의 시험이 확인한다.
        endpoint: hmux_client::EndpointDescriptor {
            kind: hmux_client::EndpointKind::UnixSocket,
            address: "/tmp/hmux/abc.sock".into(),
        },
        created_unix_ms: "1".into(),
        lifecycle_changed_unix_ms: "1".into(),
        exit: None,
        failure: None,
    }
}
