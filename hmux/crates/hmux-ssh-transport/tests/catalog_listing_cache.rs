//! Real-SSH tests for per-connection facts-listing version caching (#2433).
//!
//! Each test runs a multi-channel `russh` server over loopback so exec counts,
//! version negotiation order, reconnect resets, and mid-connection refusals
//! are observed over real SSH channels without touching global pool state.

use hmux_session_protocol::{
    ErrorCode, ErrorFrame, FrameBody, FrameCodec, FrameLimits, PROTOCOL_V1, RetryPosture, WireFrame,
};
use hmux_ssh_transport::{
    CatalogError, FAILURE_CATALOG_VERSION, FAILURE_LISTING_REQUEST_VERSION, HostKeyPolicy,
    RemoteSessionFailure, SESSION_PRESENCE_REQUEST_VERSION, SshAuthentication, SshEndpoint,
    SshExecConfig, list_sessions_with_facts_over_ssh, list_sessions_with_standalone_exit_over_ssh,
    session_ended_over_ssh,
};
use russh::keys::{Algorithm, HashAlg, PrivateKey, ssh_key};
use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Server, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, Disconnect, Pty};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const TRANSACTION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GatewayMode {
    Lookup { reply: ExitReply, listed: bool },
    ServeOnly(u16),
    RefuseAuth,
    RefuseAllVersions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExitReply {
    Ended,
    Unknown,
    Refused,
    Late,
}

#[derive(Clone)]
struct ServerState {
    mode: Arc<Mutex<GatewayMode>>,
    connections_accepted: Arc<AtomicUsize>,
    exec_count: Arc<AtomicUsize>,
    requested_versions: Arc<Mutex<Vec<u16>>>,
    disconnect_current: Arc<Notify>,
    /// How long the server takes to answer a request for a channel.
    opening_takes: Arc<Mutex<Duration>>,
}

impl ServerState {
    fn new(initial: GatewayMode) -> Self {
        Self {
            mode: Arc::new(Mutex::new(initial)),
            connections_accepted: Arc::new(AtomicUsize::new(0)),
            exec_count: Arc::new(AtomicUsize::new(0)),
            requested_versions: Arc::new(Mutex::new(Vec::new())),
            disconnect_current: Arc::new(Notify::new()),
            opening_takes: Arc::default(),
        }
    }

    fn set_mode(&self, mode: GatewayMode) {
        *self.mode.lock().expect("mode lock") = mode;
    }

    fn take_requested_versions(&self) -> Vec<u16> {
        std::mem::take(&mut *self.requested_versions.lock().expect("versions lock"))
    }

    fn exec_count(&self) -> usize {
        self.exec_count.load(Ordering::Acquire)
    }

    fn connections_accepted(&self) -> usize {
        self.connections_accepted.load(Ordering::Acquire)
    }

    fn reply_for(&self, version: u16) -> (Vec<u8>, u32) {
        self.requested_versions
            .lock()
            .expect("versions lock")
            .push(version);
        let mode = *self.mode.lock().expect("mode lock");
        match mode {
            GatewayMode::Lookup { listed, .. } if version == FAILURE_LISTING_REQUEST_VERSION => {
                let listing = catalog_document_for_request_version(version);
                if listed {
                    let mut row: serde_json::Value = serde_json::from_slice(&listing[4..]).unwrap();
                    row["session"]["host_liveness"] = "absent".into();
                    (framed_document(row), 0)
                } else {
                    (Vec::new(), 0)
                }
            }
            GatewayMode::Lookup {
                reply: ExitReply::Refused,
                ..
            }
            | GatewayMode::RefuseAuth => (
                error_frame(ErrorCode::AuthorizationDenied, "authorization denied"),
                1,
            ),
            GatewayMode::Lookup { reply, .. } => (
                framed_document(serde_json::json!({
                    "session": shell(),
                    "ended": reply != ExitReply::Unknown,
                })),
                0,
            ),
            GatewayMode::RefuseAllVersions => (
                error_frame(
                    ErrorCode::UnsupportedProtocolVersion,
                    format!("listing version {version} is unsupported"),
                ),
                1,
            ),
            GatewayMode::ServeOnly(accepted) if version == accepted => {
                (catalog_document_for_request_version(version), 0)
            }
            GatewayMode::ServeOnly(accepted) => (
                error_frame(
                    ErrorCode::UnsupportedProtocolVersion,
                    format!("this gateway serves listing version {accepted}, not {version}"),
                ),
                1,
            ),
        }
    }
}

fn error_frame(code: ErrorCode, message: impl Into<String>) -> Vec<u8> {
    let frame = WireFrame {
        protocol_version: PROTOCOL_V1,
        frame_id: 1,
        body: FrameBody::Error(ErrorFrame {
            origin_code: None,
            code,
            message: message.into(),
            retry: RetryPosture::Never,
            required_capability: None,
            supported_versions: None,
            in_reply_to_request_id: None,
        }),
    };
    FrameCodec::new(FrameLimits::default())
        .encode(&frame)
        .expect("error frame encodes")
}

fn catalog_document_for_request_version(request_version: u16) -> Vec<u8> {
    let value = match request_version {
        FAILURE_LISTING_REQUEST_VERSION => serde_json::json!({
            "gateway_catalog_version": FAILURE_CATALOG_VERSION,
            "gateway_build_id": "build-v17",
            "session": {
                "session_id": "session-1",
                "session_name": "shell",
                "workspace_id": "workspace-1",
                "session_class": "standalone",
                "lifecycle": "ready",
                "provider_id": "shell",
                "runner_principal": "principal",
                "runner_instance": "instance",
                "channel_epoch": "7",
                "host_instance_id": "host-instance",
                "terminal_epoch": "terminal-epoch",
                "supported_protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "capabilities": ["screen_snapshot"],
                "launch_program": "zsh",
                "host_liveness": "live",
                "failure": {
                    "code": "provider_exited_at_sign_in",
                    "terminal_epoch": "terminal-epoch",
                    "occurred_unix_ms": "1700000000000"
                }
            }
        }),
        6 => serde_json::json!({
            "gateway_catalog_version": 4,
            "gateway_build_id": "build-v6",
            "session": {
                "session_id": "session-1",
                "session_name": "shell",
                "workspace_id": "workspace-1",
                "session_class": "standalone",
                "lifecycle": "ready",
                "provider_id": "shell",
                "runner_principal": "principal",
                "runner_instance": "instance",
                "channel_epoch": "7",
                "host_instance_id": "host-instance",
                "terminal_epoch": "terminal-epoch",
                "supported_protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "capabilities": ["screen_snapshot"],
                "launch_program": "zsh",
                "host_liveness": "live"
            }
        }),
        4 => serde_json::json!({
            "gateway_catalog_version": 3,
            "session": {
                "session_id": "session-1",
                "session_name": "shell",
                "workspace_id": "workspace-1",
                "session_class": "standalone",
                "lifecycle": "ready",
                "provider_id": "shell",
                "runner_principal": "principal",
                "runner_instance": "instance",
                "channel_epoch": "7",
                "host_instance_id": "host-instance",
                "terminal_epoch": "terminal-epoch",
                "supported_protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "capabilities": ["screen_snapshot"],
                "launch_program": "zsh",
                "host_liveness": "live"
            }
        }),
        other => panic!("unexpected listing version {other}"),
    };
    framed_document(value)
}

fn framed_document(value: serde_json::Value) -> Vec<u8> {
    let payload = serde_json::to_vec(&value).expect("catalog document encodes");
    let mut framed = Vec::with_capacity(payload.len() + 4);
    framed.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    framed.extend_from_slice(&payload);
    framed
}

struct MultiExecGateway {
    state: ServerState,
    buffers: HashMap<ChannelId, Vec<u8>>,
}

impl Server for MultiExecGateway {
    type Handler = Self;

    fn new_client(&mut self, _peer: Option<SocketAddr>) -> Self {
        self.state
            .connections_accepted
            .fetch_add(1, Ordering::AcqRel);
        Self {
            state: self.state.clone(),
            buffers: HashMap::new(),
        }
    }
}

impl Handler for MultiExecGateway {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let takes = *self.state.opening_takes.lock().expect("opening lock");
        tokio::time::sleep(takes).await;
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _columns: u32,
        _rows: u32,
        _pixel_width: u32,
        _pixel_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.state.exec_count.fetch_add(1, Ordering::AcqRel);
        self.buffers.insert(channel, Vec::new());
        session.channel_success(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(buffer) = self.buffers.get_mut(&channel) else {
            return Ok(());
        };
        buffer.extend_from_slice(data);
        let Some(prefix) = buffer.get(..4) else {
            return Ok(());
        };
        let length = u32::from_be_bytes(prefix.try_into().expect("length prefix")) as usize;
        if buffer.len() < length + 4 {
            return Ok(());
        }
        let payload = buffer[4..4 + length].to_vec();
        self.buffers.remove(&channel);

        let request: serde_json::Value =
            serde_json::from_slice(&payload).expect("gateway request JSON");
        let version = u16::try_from(
            request["gateway_request_version"]
                .as_u64()
                .expect("gateway_request_version"),
        )
        .expect("version fits u16");
        if version == SESSION_PRESENCE_REQUEST_VERSION {
            assert_eq!(
                request["request"],
                serde_json::json!({"session_presence": shell()})
            );
        } else {
            assert_eq!(request["request"], "list_sessions");
        }
        let (reply, status) = self.state.reply_for(version);
        if version == SESSION_PRESENCE_REQUEST_VERSION
            && matches!(
                *self.state.mode.lock().unwrap(),
                GatewayMode::Lookup {
                    reply: ExitReply::Late,
                    ..
                }
            )
        {
            tokio::time::sleep(TRANSACTION_TIMEOUT).await;
        }
        session.data(channel, reply)?;
        session.exit_status_request(channel, status)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }
}

struct GatewayFixture {
    port: u16,
    host_fingerprint: String,
    state: ServerState,
}

impl GatewayFixture {
    fn start(initial: GatewayMode) -> Self {
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("host key");
        let host_fingerprint = host_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let state = ServerState::new(initial);
        let server_state = state.clone();
        let (ready, port) = std::sync::mpsc::sync_channel(1);
        thread::Builder::new()
            .name("catalog-listing-cache-fixture".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("server runtime");
                runtime.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                        .await
                        .expect("loopback listener");
                    ready
                        .send(listener.local_addr().expect("listener address").port())
                        .expect("port reported");
                    let config = Arc::new(russh::server::Config {
                        keys: vec![host_key],
                        ..russh::server::Config::default()
                    });
                    let mut server = MultiExecGateway {
                        state: server_state.clone(),
                        buffers: HashMap::new(),
                    };
                    while let Ok((stream, _peer)) = listener.accept().await {
                        let config = Arc::clone(&config);
                        let handler = server.new_client(None);
                        let disconnect = Arc::clone(&server_state.disconnect_current);
                        tokio::spawn(async move {
                            let Ok(session) =
                                russh::server::run_stream(config, stream, handler).await
                            else {
                                return;
                            };
                            let handle = session.handle();
                            tokio::select! {
                                _ = session => {}
                                _ = disconnect.notified() => {
                                    let _ = handle
                                        .disconnect(
                                            Disconnect::ByApplication,
                                            "reset".to_string(),
                                            "en".to_string(),
                                        )
                                        .await;
                                }
                            }
                        });
                    }
                });
            })
            .expect("server thread");
        Self {
            port: port.recv().expect("server port"),
            host_fingerprint,
            state,
        }
    }

    fn fresh_config(&self, user: &str) -> SshExecConfig {
        let client_key =
            PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("client key");
        let client_pem = client_key
            .to_openssh(ssh_key::LineEnding::LF)
            .expect("client key encodes")
            .to_string();
        let mut config = SshExecConfig::new(
            SshEndpoint {
                host: "127.0.0.1".into(),
                port: self.port,
            },
            user,
            SshAuthentication::PrivateKey {
                openssh_pem: client_pem,
                passphrase: None,
            },
            HostKeyPolicy::pinned([self.host_fingerprint.clone()]),
        );
        config.connect_timeout = TRANSACTION_TIMEOUT;
        config
    }
}

fn shell() -> hmux_client::SessionCatalogIdentity {
    hmux_client::SessionCatalogIdentity::new("workspace-1", "session-1").unwrap()
}

#[test]
fn an_older_gateway_leaves_a_missing_session_unconfirmed() {
    let fixture = GatewayFixture::start(GatewayMode::ServeOnly(FAILURE_LISTING_REQUEST_VERSION));
    assert!(
        !session_ended_over_ssh(fixture.fresh_config("older"), &shell(), TRANSACTION_TIMEOUT)
            .unwrap()
    );
    assert_eq!(fixture.state.take_requested_versions(), [18]);
}

#[test]
fn remote_hmux_catalog_propagates_a_refused_or_late_second_request() {
    for (reply, code) in [
        (ExitReply::Refused, "hmux_gateway_catalog_refused"),
        (ExitReply::Late, "hmux_gateway_catalog_response_invalid"),
    ] {
        let fixture = GatewayFixture::start(GatewayMode::Lookup {
            reply,
            listed: false,
        });
        let error = list_sessions_with_standalone_exit_over_ssh(
            fixture.fresh_config("missing"),
            Some(&shell()),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert_eq!(fixture.state.take_requested_versions(), [17, 18]);
        if reply == ExitReply::Late {
            assert!(
                error
                    .to_string()
                    .contains("no Hmux frame arrived over SSH before the deadline")
            );
        }
        assert_eq!(error.code(), code, "{error}");
    }
}

#[test]
fn remote_hmux_catalog_checks_a_missing_shell() {
    for reply in [ExitReply::Unknown, ExitReply::Ended] {
        let fixture = GatewayFixture::start(GatewayMode::Lookup {
            reply,
            listed: false,
        });
        let (sessions, ended) = list_sessions_with_standalone_exit_over_ssh(
            fixture.fresh_config("standalone"),
            Some(&shell()),
            TRANSACTION_TIMEOUT,
        )
        .unwrap();
        assert_eq!(fixture.state.take_requested_versions(), [17, 18]);
        assert_eq!(ended, reply == ExitReply::Ended);
        assert!(sessions.is_empty());
    }
}

#[test]
fn remote_hmux_catalog_keeps_a_ready_row_without_a_second_command() {
    let fixture = GatewayFixture::start(GatewayMode::Lookup {
        reply: ExitReply::Refused,
        listed: true,
    });
    let result = list_sessions_with_standalone_exit_over_ssh(
        fixture.fresh_config("ready"),
        Some(&shell()),
        TRANSACTION_TIMEOUT,
    );
    assert_eq!(fixture.state.take_requested_versions(), [17]);
    let (sessions, ended) = result.unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(!ended);
}

#[test]
fn older_gateway_costs_one_exec_after_first_listing_and_new_connection_asks_newest_again() {
    let fixture = GatewayFixture::start(GatewayMode::ServeOnly(6));
    let config = fixture.fresh_config("older-gateway-user");

    // First listing over the connection tries newest (17) then falls back to 6.
    let first = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].gateway_build_id.as_deref(), Some("build-v6"));
    assert_eq!(fixture.state.take_requested_versions(), vec![17, 6]);
    assert_eq!(fixture.state.exec_count(), 2);
    assert_eq!(fixture.state.connections_accepted(), 1);

    // Subsequent refreshes over the same connection go straight to 6: one exec
    // each, no refused exec per refresh.
    for expected_execs in [3, 4, 5] {
        let listed =
            list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
        assert_eq!(listed[0].gateway_build_id.as_deref(), Some("build-v6"));
        assert_eq!(fixture.state.take_requested_versions(), vec![6]);
        assert_eq!(fixture.state.exec_count(), expected_execs);
        assert_eq!(fixture.state.connections_accepted(), 1);
    }

    // A separate SSH connection (distinct client key) has no memory from the
    // first connection and probes from the newest listing (17) again.
    let separate_connection = fixture.fresh_config("older-gateway-user-second");
    let listed = list_sessions_with_facts_over_ssh(separate_connection, TRANSACTION_TIMEOUT)
        .expect("fresh connection lists cleanly");
    assert_eq!(listed[0].gateway_build_id.as_deref(), Some("build-v6"));
    assert_eq!(fixture.state.take_requested_versions(), vec![17, 6]);
    assert_eq!(fixture.state.connections_accepted(), 2);

    // If the first SSH connection drops and reconnects, the new connection
    // starts from the newest listing (17) again and discovers an upgraded hmux.
    fixture.state.set_mode(GatewayMode::ServeOnly(17));
    fixture.state.disconnect_current.notify_waiters();
    let deadline = Instant::now() + TRANSACTION_TIMEOUT;
    let reconnected = loop {
        // Wait until the client observes the server's disconnect and opens a
        // fresh SSH connection for the same config. An in-flight attempt that
        // races the server's TCP teardown can fail before the client reconnects.
        match list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT) {
            Ok(sessions) => {
                let versions = fixture.state.take_requested_versions();
                if fixture.state.connections_accepted() >= 3 {
                    break (sessions, versions);
                }
            }
            Err(error) if fixture.state.connections_accepted() >= 3 => {
                panic!("listing failed after reconnecting: {error}");
            }
            Err(_) => {
                let _ = fixture.state.take_requested_versions();
            }
        }
        assert!(
            Instant::now() < deadline,
            "connection did not reconnect after server disconnect"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        reconnected.0[0].gateway_build_id.as_deref(),
        Some("build-v17")
    );
    assert_eq!(reconnected.1, vec![17]);
}

#[test]
fn refusal_of_remembered_listing_resets_and_renegotiates_on_same_connection() {
    let fixture = GatewayFixture::start(GatewayMode::ServeOnly(6));
    let config = fixture.fresh_config("renegotiate-user");

    let initial = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(initial[0].gateway_build_id.as_deref(), Some("build-v6"));
    assert_eq!(fixture.state.take_requested_versions(), vec![17, 6]);

    // Remembered version 6 is used directly.
    let cached = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(cached[0].gateway_build_id.as_deref(), Some("build-v6"));
    assert_eq!(fixture.state.take_requested_versions(), vec![6]);

    // Now the server refuses the remembered version (6) and serves 4 instead.
    // The client resets, tries from the top (17), skips already-refused 6,
    // falls back to 4, and remembers 4 for subsequent refreshes.
    fixture.state.set_mode(GatewayMode::ServeOnly(4));
    let downgraded =
        list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(downgraded[0].gateway_build_id, None);
    assert_eq!(fixture.state.take_requested_versions(), vec![6, 17, 4]);

    let cached_v4 = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(cached_v4[0].gateway_build_id, None);
    assert_eq!(fixture.state.take_requested_versions(), vec![4]);

    // Now the server refuses 4 and serves the newest (17) instead: resetting
    // from the top immediately discovers 17 and remembers it.
    fixture.state.set_mode(GatewayMode::ServeOnly(17));
    let upgraded = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(upgraded[0].gateway_build_id.as_deref(), Some("build-v17"));
    assert_eq!(
        upgraded[0].failure,
        Some(RemoteSessionFailure {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "terminal-epoch".into(),
            occurred_unix_ms: "1700000000000".into(),
        })
    );
    assert_eq!(fixture.state.take_requested_versions(), vec![4, 17]);

    let cached_v17 =
        list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(cached_v17[0].gateway_build_id.as_deref(), Some("build-v17"));
    assert_eq!(fixture.state.take_requested_versions(), vec![17]);

    // A non-version refusal (authorization denied) does not step down or wipe
    // the remembered listing version.
    fixture.state.set_mode(GatewayMode::RefuseAuth);
    let auth_err = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT)
        .expect_err("auth denial must not step down");
    assert!(matches!(
        auth_err,
        CatalogError::Refused {
            code: ErrorCode::AuthorizationDenied,
            ..
        }
    ));
    assert_eq!(fixture.state.take_requested_versions(), vec![17]);

    // If all listing versions are refused, memory is cleared so the next
    // listing starts cleanly from the top (17).
    fixture.state.set_mode(GatewayMode::ServeOnly(6));
    let fallback = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(fallback[0].gateway_build_id.as_deref(), Some("build-v6"));
    assert_eq!(fixture.state.take_requested_versions(), vec![17, 6]);

    fixture.state.set_mode(GatewayMode::RefuseAllVersions);
    let version_err = list_sessions_with_facts_over_ssh(config.clone(), TRANSACTION_TIMEOUT)
        .expect_err("refusing every version must fail");
    assert!(version_err.is_unsupported_protocol_version());
    assert_eq!(fixture.state.take_requested_versions(), vec![6, 17, 4, 2]);

    fixture.state.set_mode(GatewayMode::ServeOnly(17));
    let recovered = list_sessions_with_facts_over_ssh(config, TRANSACTION_TIMEOUT).unwrap();
    assert_eq!(recovered[0].gateway_build_id.as_deref(), Some("build-v17"));
    assert_eq!(fixture.state.take_requested_versions(), vec![17]);

    // Every single exchange above reused the one shared SSH connection.
    assert_eq!(fixture.state.connections_accepted(), 1);
}

/// A server may still set up the login when it is first asked for a channel.
#[test]
fn a_new_connection_gets_the_whole_time_for_its_first_channel() {
    let fixture = GatewayFixture::start(GatewayMode::ServeOnly(FAILURE_LISTING_REQUEST_VERSION));
    let mut config = fixture.fresh_config("slow-login-user");
    config.connect_timeout = Duration::from_secs(20);
    *fixture.state.opening_takes.lock().unwrap() = Duration::from_secs(7);
    let listed = list_sessions_with_facts_over_ssh(config, Duration::from_secs(20)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(fixture.state.connections_accepted(), 1);
}
