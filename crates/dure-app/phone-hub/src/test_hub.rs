//! A running hub and a paired phone, for tests that cross the real listener:
//! each request goes over TLS with the device token, as the phone sends it.

use super::catalog::{HUB_CATALOG_VERSION, HubCatalog};
use super::devices::DeviceRegistry;
use super::identity::{self, DeviceToken};
use super::pairing_codes::PairingCodes;
use super::server::{CatalogSource, GatewayProcess, HubServer, HubServices};
use dure_hub_protocol::hello::{self, HubRequest};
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
            chat_sessions: Vec::new(),
            hub_catalog_version: HUB_CATALOG_VERSION,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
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

    /// The paired phone's device token.
    pub fn token(&self) -> &str {
        &self.phone.token
    }

    /// Remove the paired phone, as the person does on this computer.
    pub fn remove_phone(&self) {
        assert!(self.registry.revoke(&self.phone.device_id).unwrap());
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
            .list()
            .unwrap()
            .into_iter()
            .map(|device| device.label)
            .collect()
    }

    /// Greet the hub with `request` as the paired phone; the stream is left
    /// just past the acknowledgement.
    pub fn ask(&self, request: HubRequest) -> PhoneStream {
        let mut tls = self.connect();
        tls.write_all(&hello::encode_phone_hello_for(self.token(), request).unwrap())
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
