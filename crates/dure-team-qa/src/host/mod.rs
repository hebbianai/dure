//! A scripted host: a relay id, a certificate, and a script for every
//! connection.
//!
//! It registers with the relay and takes each connection the relay announces,
//! as the hub does, and hands it to the script before TLS. The script decides
//! everything after that: whether to decline the dial, which TLS versions to
//! serve, what to answer and how to end.

mod identity;
pub mod relay;

pub use identity::HostIdentity;

use crate::credential::EXPORTER_LABEL;
use crate::line::{Cutter, End, Line};
use dure_hub_client::HubAddress;
use dure_hub_protocol::frame::MAX_HELLO_BYTES;
use dure_hub_protocol::hello::{self, HubHello};
use rustls::{ProtocolVersion, ServerConfig, ServerConnection, StreamOwned};
use std::io;
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// One connection the relay announced, before anything is said on it.
pub struct Incoming {
    relay_endpoint: String,
    server_id: String,
    connection_id: String,
}

impl Incoming {
    /// Take the connection: the relay joins it to the client.
    ///
    /// # Errors
    /// When the relay can't be reached, or the client left first.
    pub fn pair(self) -> io::Result<Paired> {
        relay::accept(&self.relay_endpoint, &self.server_id, &self.connection_id).map(Paired)
    }

    /// Turn the dial away before TLS: the relay tells the client `busy`.
    pub fn decline(self) {
        let _ = relay::decline(&self.relay_endpoint, &self.server_id, &self.connection_id);
    }
}

/// A connection the relay joined to a client, before TLS.
pub struct Paired(TcpStream);

impl Paired {
    /// A handle that ends this connection from another thread.
    ///
    /// # Errors
    /// When the socket can't be duplicated.
    pub fn cutter(&self) -> io::Result<Cutter> {
        self.0.try_clone().map(Cutter::new)
    }

    /// Serve TLS with `config`. Each read and write waits at most `wait`.
    ///
    /// # Errors
    /// When the client left, or TLS did not finish.
    pub fn tls(self, config: Arc<ServerConfig>, wait: Duration) -> io::Result<Session> {
        let Self(socket) = self;
        socket.set_read_timeout(Some(wait))?;
        socket.set_write_timeout(Some(wait))?;
        let mut tls = StreamOwned::new(
            ServerConnection::new(config).map_err(io::Error::other)?,
            socket,
        );
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock)?;
        }
        Ok(Session(Line::new(tls)))
    }
}

/// The host's end of one TLS session.
pub struct Session(Line<ServerConnection>);

impl Session {
    /// The TLS version the client and the host agreed on.
    #[must_use]
    pub fn tls_version(&self) -> Option<ProtocolVersion> {
        self.0.connection().protocol_version()
    }

    /// The session value of contract 3.1. Absent on a session that is not
    /// TLS 1.3.
    #[must_use]
    pub fn exporter(&self) -> Option<[u8; 32]> {
        if self.tls_version() != Some(ProtocolVersion::TLSv1_3) {
            return None;
        }
        self.0
            .connection()
            .export_keying_material([0; 32], EXPORTER_LABEL, None)
            .ok()
    }

    /// The client's hello.
    ///
    /// # Errors
    /// How the session ended instead, or [`End::Broken`] when what came is
    /// no hello of this version.
    pub fn read_hello(&mut self, wait: Duration) -> Result<HubHello, End> {
        let bytes = self.0.read(MAX_HELLO_BYTES, wait)?;
        let mut framed = u32::try_from(bytes.len())
            .expect("bounded")
            .to_be_bytes()
            .to_vec();
        framed.extend_from_slice(&bytes);
        hello::read_hello(&mut framed.as_slice()).map_err(|error| End::Broken(error.to_string()))
    }

    /// The hub's acknowledgement: the device id it takes the caller for.
    ///
    /// # Errors
    /// [`End::Lost`] when the connection is gone.
    pub fn ack(&mut self, device_id: &str) -> Result<(), End> {
        let framed =
            hello::encode_ack(device_id, "").map_err(|error| End::Broken(error.to_string()))?;
        self.0.write_raw(&framed)
    }

    #[must_use]
    pub fn line(&mut self) -> &mut Line<ServerConnection> {
        &mut self.0
    }

    /// End with `close_notify` (contract 3.4: the host's silence, when no
    /// frame came before it).
    pub fn close(self) {
        self.0.close();
    }

    /// End without `close_notify`.
    pub fn cut(self) {
        self.0.cut();
    }
}

/// A host registered at a relay. It leaves the relay when dropped, and the
/// relay then answers its id `offline`.
pub struct ScriptedHost {
    address: HubAddress,
    control: TcpStream,
}

impl ScriptedHost {
    /// Register `identity` as `server_id` at `relay_endpoint` and hand every
    /// connection the relay announces to `serve`, each on a thread of its own.
    /// The host is registered when this returns.
    ///
    /// # Errors
    /// When the relay can't be reached or does not take the registration.
    pub fn start(
        relay_endpoint: &str,
        server_id: &str,
        identity: &HostIdentity,
        serve: impl Fn(Incoming) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let control = relay::register(relay_endpoint, server_id, identity)?;
        let mut events = control.try_clone()?;
        let serve = Arc::new(serve);
        let (relay_endpoint, server_id) = (relay_endpoint.to_string(), server_id.to_string());
        let address = HubAddress {
            relay_endpoint: relay_endpoint.clone(),
            server_id: server_id.clone(),
            pin: identity.pin(),
        };
        thread::spawn(move || {
            while let Some(connection_id) = relay::next_incoming(&mut events) {
                let incoming = Incoming {
                    relay_endpoint: relay_endpoint.clone(),
                    server_id: server_id.clone(),
                    connection_id,
                };
                let serve = Arc::clone(&serve);
                thread::spawn(move || serve(incoming));
            }
        });
        Ok(Self { address, control })
    }

    /// Where a device reaches this host, and the certificate it pins.
    #[must_use]
    pub fn address(&self) -> &HubAddress {
        &self.address
    }
}

impl Drop for ScriptedHost {
    fn drop(&mut self) {
        let _ = self.control.shutdown(Shutdown::Both);
    }
}
