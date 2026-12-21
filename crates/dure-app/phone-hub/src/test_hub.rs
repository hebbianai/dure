//! A running hub and a paired phone, for tests that cross the real listener:
//! each request goes over TLS with the device token, as the phone sends it.

use super::catalog::{HUB_CATALOG_VERSION, HubCatalog};
use super::devices::DeviceRegistry;
use super::identity::{self, DeviceToken};
use super::pairing_codes::PairingCodes;
use super::server::{CatalogSource, GatewayProcess, HubServer, HubServices, LiveConnections};
use dure_hub_protocol::hello::{self, HubRequest};
use hmux_client::SessionDescriptor;
use std::io::Write;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

/// The box this hub serves itself.
pub const BOX_ID: &str = "this-laptop";

/// The phone's end of one request's stream.
pub type PhoneStream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

struct NoSessions;

impl CatalogSource for NoSessions {
    fn catalog(&self) -> HubCatalog {
        HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            chat_sessions: Vec::new(),
            hub_catalog_version: HUB_CATALOG_VERSION,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            personal: None,
            agent_spawn: None,
        }
    }
}

/// A hub listening on a loopback port with one paired phone. Stops when
/// dropped.
pub struct TestHub {
    server: HubServer,
    port: u16,
    registry: Arc<DeviceRegistry>,
    phone: DeviceToken,
    certificate: Vec<u8>,
    /// The codes this hub redeems.
    pub codes: Arc<PairingCodes>,
    root: tempfile::TempDir,
}

impl TestHub {
    /// Serve [`BOX_ID`] with what `serve` attaches to its services.
    pub fn start(serve: impl FnOnce(HubServices) -> HubServices) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let phone = registry.register("test phone".into()).unwrap();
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
            .redeeming(Arc::clone(&codes)),
        );
        let server = HubServer::default();
        let port = server
            .start_with_gateway(
                "127.0.0.1",
                0,
                &certificate,
                Arc::clone(&registry),
                services,
            )
            .unwrap()
            .port
            .unwrap();
        Self {
            server,
            port,
            registry,
            phone,
            certificate: certificate.der,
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

    /// What the listener holds open.
    pub(super) fn connections(&self) -> Arc<LiveConnections> {
        self.server.connections()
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
        self.server.disconnect_device(self.phone_id());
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
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(rustls::pki_types::CertificateDer::from(
                self.certificate.clone(),
            ))
            .unwrap();
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let socket = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        rustls::StreamOwned::new(
            rustls::ClientConnection::new(
                Arc::new(config),
                "hebbian-hub.local".try_into().unwrap(),
            )
            .unwrap(),
            socket,
        )
    }
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.server.stop();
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
