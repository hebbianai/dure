//! End-to-end against a real SSH server, in this process.
//!
//! The unit tests drive a scripted channel because that is the only way to ask
//! for a failure after exactly five committed bytes. What they cannot check is
//! the binding itself: that the exec request carries the gateway command, that
//! **no PTY is requested**, that stream 2 is drained separately from stream 0,
//! and that a wrong host key is refused before anything else happens. Those are
//! statements about russh, so they get a russh server.
//!
//! The server is bound to loopback on an ephemeral port and lives for one
//! connection. No fixtures, no daemon, no network.

use hmux_client::gateway_invocation::runtime_invocation;
use hmux_runtime_contract::{
    MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
    ManagedStopBrokerResponse, ManagedStopOutcome, ManagedStopReceipt, ManagedStopReconcileRequest,
    ManagedStopRequest,
};
use hmux_session_protocol::transport::{FrameReader, FrameWriter};
use hmux_session_protocol::{
    Detach, ErrorCode, ErrorFrame, FrameBody, FrameCodec, FrameLimits, InputReceiptState,
    PROTOCOL_V1, RetryPosture, SessionFence, WireFrame,
};
use hmux_ssh_transport::conversation::{self, ConversationImagesRequest, ImagesAnswerLimits};
use hmux_ssh_transport::{
    DEFAULT_GATEWAY_COMMAND, HostKeyPolicy, RemoteHostLiveness, RemoteSessionClass,
    RemoteSessionFailure, RemoteSessionInputRequest, RemoteUnpresentedCreationAbandonRequest,
    SessionRetirementPolicy, SessionRetirementReceiptReason, SessionRetirementReceiptState,
    SshAuthentication, SshEndpoint, SshExecConfig, SshExecDialer, SshTransportError,
    abandon_unpresented_creation_over_ssh, execute_bounded_over_ssh, list_sessions_over_ssh,
    list_sessions_with_facts_over_ssh, observe_server_host_key, reconcile_managed_stop_over_ssh,
    stop_managed_over_ssh, write_session_input_over_ssh,
};
use russh::keys::{Algorithm, HashAlg, PrivateKey, ssh_key};
use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Server, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, Pty};
use std::io::Read;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[path = "ssh_loopback/frames.rs"]
mod frames;

/// What the fake gateway does once it is exec'd.
#[derive(Clone, Copy)]
enum Behaviour {
    /// Return one bounded read-only command receipt without reading stdin.
    BoundedCommand,
    /// Exceed the fixed stdout budget.
    BoundedCommandOversize,
    /// Accept the command but never produce a terminal outcome.
    BoundedCommandStall,
    /// Echo stream 0 back, which is enough to prove frames survive the round
    /// trip through a real channel.
    Echo,
    /// Behave like a box where the gateway is not installed.
    NotInstalled,
    /// Answer the gateway's versioned catalog request, then exit cleanly.
    Catalog,
    /// Answer every listing a current gateway serves: catalog v5 with each
    /// session's failure record, v4 and the shipped v3.
    CatalogWithSessionFacts,
    /// A gateway that predates the failure listing: it refuses request 17 by
    /// version and answers request 6 with catalog v4.
    CatalogWithGatewayBuild,
    /// Answer the already-shipped v3 session-facts shape, before the gateway
    /// build id was added to that same catalog version, and refuse every
    /// newer listing by version.
    CatalogWithShippedSessionFacts,
    /// A gateway that predates session facts: it answers request 2 with
    /// catalog v2 and refuses every newer listing by version.
    CatalogWithoutSessionFacts,
    /// Answer the proof-gated unpresented creation abandon request.
    AbandonUnpresentedCreation,
    /// Answer one exact, receipt-confirmed session input request.
    SessionInput,
    /// Return one exact managed-stop receipt.
    ManagedStop,
    /// Return a valid receipt for the same operation and Host/terminal, but a
    /// different runner generation.
    ManagedStopWrongRunnerFence,
    /// Reconcile one journaled managed-stop intent or receipt.
    ManagedStopReconcile,
    /// Reconcile to a valid receipt for a different runner generation.
    ManagedStopReconcileWrongRunnerFence,
    /// Apply the request but lose its receipt before SSH close.
    ManagedStopNoReceipt,
    /// Answer a message's images request with two documents, the first the
    /// size of the largest image, sent in pieces that together take longer
    /// than the answer's first bytes had.
    ConversationImages,
    /// Follow a transcript: after a pause, two documents, then a clean exit.
    ConversationFollow,
    /// A gateway that predates the follow request: its typed refusal.
    ConversationFollowPredated,
}

/// How long the fake gateway takes to its first followed document.
const FOLLOW_FIRST_DOCUMENT_AFTER: Duration = Duration::from_millis(300);

/// One length-prefixed gateway document.
fn framed(value: &serde_json::Value) -> Vec<u8> {
    let payload = serde_json::to_vec(value).expect("gateway document encodes");
    let mut encoded = Vec::with_capacity(payload.len() + 4);
    encoded.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    encoded.extend_from_slice(&payload);
    encoded
}

/// A gateway's typed refusal of a request version it does not serve.
fn version_refusal(message: &str) -> Vec<u8> {
    framed(
        &serde_json::to_value(WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id: 1,
            body: FrameBody::Error(ErrorFrame {
                origin_code: None,
                code: ErrorCode::UnsupportedProtocolVersion,
                message: message.into(),
                retry: RetryPosture::Never,
                required_capability: None,
                supported_versions: None,
                in_reply_to_request_id: None,
            }),
        })
        .expect("version refusal encodes"),
    )
}

/// One document of a followed transcript, without an answer.
fn follow_event(signal: &str) -> Vec<u8> {
    framed(&serde_json::json!({ "hub_conversation_version": 1, "signal": signal }))
}

/// The pieces a paced answer is sent in, and the pause between them.
const PACED_PIECE_BYTES: usize = 1024 * 1024;
const PACED_GAP: Duration = Duration::from_millis(350);

/// The paced images answer: the largest image, then one the phone can't
/// show, framed. Made once, before a test's clock starts, so a debug build's
/// encoding of 14 MB is not counted against the answer's first bytes.
static PACED_ANSWER: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
    [
        serde_json::json!({
            "hub_conversation_version": 1,
            "outcome": "image",
            "media_type": "image/png",
            "data_b64": "A".repeat(LARGEST_IMAGE_B64_BYTES),
        }),
        serde_json::json!({ "hub_conversation_version": 1, "outcome": "unavailable" }),
    ]
    .iter()
    .flat_map(|document| {
        let payload = serde_json::to_vec(document).unwrap();
        [(payload.len() as u32).to_be_bytes().to_vec(), payload].concat()
    })
    .collect()
});

/// The largest image answer's base64, as a server sends it: 10 MiB decoded.
const LARGEST_IMAGE_B64_BYTES: usize = (10 * 1024 * 1024usize).div_ceil(3) * 4;

#[derive(Clone)]
struct Observed {
    authentication_attempted: Arc<AtomicBool>,
    requested_pty: Arc<AtomicBool>,
    exec_command: Arc<Mutex<Option<String>>>,
    exec_commands: Arc<Mutex<Vec<String>>>,
    request_bytes: Arc<Mutex<Vec<u8>>>,
    request_documents: Arc<Mutex<Vec<Vec<u8>>>>,
    catalog_answered: Arc<AtomicBool>,
    /// TCP connections the server has accepted.
    connections: Arc<AtomicUsize>,
    /// Exec channels the client has closed.
    channels_closed: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct FakeGateway {
    behaviour: Behaviour,
    observed: Observed,
    delays: GatewayDelays,
}

#[derive(Clone, Copy, Default)]
struct GatewayDelays {
    authentication: Duration,
    exec: Duration,
}

impl Server for FakeGateway {
    type Handler = Self;

    fn new_client(&mut self, _peer: Option<SocketAddr>) -> Self {
        self.observed.connections.fetch_add(1, Ordering::AcqRel);
        self.clone()
    }
}

impl Handler for FakeGateway {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        self.observed
            .authentication_attempted
            .store(true, Ordering::Release);
        Ok(Auth::reject())
    }

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        tokio::time::sleep(self.delays.authentication).await;
        self.observed
            .authentication_attempted
            .store(true, Ordering::Release);
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(
        &mut self,
        _channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.observed.channels_closed.fetch_add(1, Ordering::AcqRel);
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
        self.observed.requested_pty.store(true, Ordering::Release);
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        tokio::time::sleep(self.delays.exec).await;
        let command = String::from_utf8_lossy(command).into_owned();
        *self.observed.exec_command.lock().expect("command lock") = Some(command.clone());
        self.observed
            .exec_commands
            .lock()
            .expect("commands lock")
            .push(command.clone());
        session.channel_success(channel)?;
        if let Behaviour::NotInstalled = self.behaviour {
            // SSH can end stdout before publishing the command's exit status.
            session.extended_data(channel, 1, b"bash: hmux: command not found\n".to_vec())?;
            session.eof(channel)?;
            let handle = session.handle();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let _ = handle.exit_status_request(channel, 127).await;
                let _ = handle.close(channel).await;
            });
        } else if let Behaviour::BoundedCommand = self.behaviour {
            session.data(
                channel,
                br#"{"schemaVersion":2,"capabilities":["managed_rehost_exact_fence_v1"]}"#.to_vec(),
            )?;
            session.extended_data(channel, 1, b"read-only diagnostic\n".to_vec())?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
        } else if let Behaviour::BoundedCommandOversize = self.behaviour {
            session.data(channel, vec![b'x'; 256 * 1024 + 1])?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
        }
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.behaviour {
            Behaviour::Echo => session.data(channel, data.to_vec())?,
            Behaviour::BoundedCommand
            | Behaviour::BoundedCommandOversize
            | Behaviour::BoundedCommandStall => {}
            Behaviour::Catalog
            | Behaviour::CatalogWithSessionFacts
            | Behaviour::CatalogWithGatewayBuild
            | Behaviour::CatalogWithShippedSessionFacts
            | Behaviour::CatalogWithoutSessionFacts
            | Behaviour::AbandonUnpresentedCreation
            | Behaviour::SessionInput
            | Behaviour::ManagedStop
            | Behaviour::ManagedStopWrongRunnerFence
            | Behaviour::ManagedStopReconcile
            | Behaviour::ManagedStopReconcileWrongRunnerFence
            | Behaviour::ManagedStopNoReceipt
            | Behaviour::ConversationImages
            | Behaviour::ConversationFollow
            | Behaviour::ConversationFollowPredated => {
                let mut request = self.observed.request_bytes.lock().expect("request lock");
                request.extend_from_slice(data);
                let complete = request
                    .get(..4)
                    .map(|prefix| {
                        let length =
                            u32::from_be_bytes(prefix.try_into().expect("four-byte prefix"))
                                as usize;
                        request.len() == length + 4
                    })
                    .unwrap_or(false);
                let multiple_answers = matches!(
                    self.behaviour,
                    Behaviour::CatalogWithGatewayBuild
                        | Behaviour::CatalogWithShippedSessionFacts
                        | Behaviour::CatalogWithoutSessionFacts
                );
                if complete
                    && (multiple_answers
                        || !self.observed.catalog_answered.swap(true, Ordering::AcqRel))
                {
                    let request_document = request.clone();
                    if multiple_answers {
                        request.clear();
                    }
                    drop(request);
                    self.observed
                        .request_documents
                        .lock()
                        .expect("request document lock")
                        .push(request_document.clone());
                    let request_version = matches!(
                        self.behaviour,
                        Behaviour::CatalogWithSessionFacts
                            | Behaviour::CatalogWithGatewayBuild
                            | Behaviour::CatalogWithShippedSessionFacts
                            | Behaviour::CatalogWithoutSessionFacts
                            | Behaviour::ConversationFollowPredated
                    )
                    .then(|| {
                        serde_json::from_slice::<serde_json::Value>(
                            request_document
                                .get(4..)
                                .expect("the complete request has a length prefix"),
                        )
                        .expect("gateway request decodes")["gateway_request_version"]
                            .as_u64()
                            .expect("gateway request version")
                    });
                    // The newest request version each older gateway here
                    // serves: it refuses a newer one by version, as a real
                    // gateway does, in place of an answer.
                    let newest_served = match self.behaviour {
                        Behaviour::CatalogWithGatewayBuild => Some(16),
                        Behaviour::CatalogWithShippedSessionFacts => Some(5),
                        Behaviour::CatalogWithoutSessionFacts => Some(2),
                        Behaviour::ConversationFollowPredated => Some(15),
                        _ => None,
                    };
                    let refused = newest_served
                        .zip(request_version)
                        .filter(|(newest, version)| version > newest);
                    if let Some((newest, version)) = refused {
                        session.data(
                            channel,
                            version_refusal(&format!(
                                "this gateway serves gateway_request_version \
                                 1..={newest}, not {version}"
                            )),
                        )?;
                        session.exit_status_request(channel, 1)?;
                        session.eof(channel)?;
                        session.close(channel)?;
                        return Ok(());
                    }
                    let response = match self.behaviour {
                        Behaviour::Catalog => serde_json::json!({
                            "gateway_catalog_version": 2,
                            "session": {
                                "session_id": "remote-session",
                                "session_name": "remote-shell",
                                "workspace_id": "remote-workspace",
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
                                "capabilities": ["screen_snapshot", "session_retirement_v1"],
                                "retirement_policy": {
                                    "kind": "after_graceful_last_client_departure_v1",
                                    "grace_period_ms": "2000"
                                }
                            }
                        }),
                        Behaviour::CatalogWithSessionFacts
                        | Behaviour::CatalogWithGatewayBuild
                        | Behaviour::CatalogWithShippedSessionFacts
                        | Behaviour::CatalogWithoutSessionFacts => {
                            let catalog_version =
                                match request_version.expect("catalog request version") {
                                    17 => 5,
                                    6 => 4,
                                    4 => 3,
                                    2 => 2,
                                    other => panic!("no listing at request version {other}"),
                                };
                            let mut document = serde_json::json!({
                                "gateway_catalog_version": catalog_version,
                                "session": {
                                    "session_id": "remote-session",
                                    "session_name": "remote-shell",
                                    "workspace_id": "remote-workspace",
                                    "session_class": "managed",
                                    "lifecycle": "ready",
                                    "provider_id": "codex",
                                    "runner_principal": "principal",
                                    "runner_instance": "instance",
                                    "channel_epoch": "7",
                                    "host_instance_id": "host-instance",
                                    "terminal_epoch": "terminal-epoch",
                                    "supported_protocol": {
                                        "minimum": { "major": 1, "minor": 0 },
                                        "maximum": { "major": 1, "minor": 0 }
                                    },
                                    "capabilities": ["screen_snapshot", "terminal_input"]
                                }
                            });
                            if catalog_version >= 3 {
                                document["session"]["launch_program"] = "codex".into();
                                document["session"]["host_liveness"] = "live".into();
                            }
                            if catalog_version >= 4 {
                                document["gateway_build_id"] = "build-current".into();
                            }
                            if catalog_version == 5 {
                                document["session"]["failure"] = serde_json::json!({
                                    "code": "provider_exited_at_sign_in",
                                    "terminal_epoch": "terminal-epoch",
                                    "occurred_unix_ms": "1700000000000",
                                });
                            }
                            document
                        }
                        Behaviour::AbandonUnpresentedCreation => serde_json::json!({
                            "gateway_abandon_version": 1,
                            "request_id": "request-1",
                            "session_id": "remote-session",
                            "workspace_id": "remote-workspace",
                            "receipt": {
                                "request_id": "host-retirement-1",
                                "state": "refused",
                                "reason": "generation_changed"
                            }
                        }),
                        Behaviour::SessionInput => serde_json::json!({
                            "gateway_input_version": 1,
                            "request_id": "request-input-1",
                            "session_id": "remote-session",
                            "workspace_id": "remote-workspace",
                            "receipt": {
                                "request_id": "external-input-1",
                                "controller_generation": "9",
                                "state": "written_to_pty",
                                "reason": null
                            }
                        }),
                        Behaviour::ManagedStop | Behaviour::ManagedStopReconcile => {
                            let request = ManagedStopRequest::new(
                                "managed-stop-1",
                                "managed-session-1",
                                "managed-workspace-1",
                            )
                            .expect("managed stop request")
                            .with_expected_fence(
                                "principal-1",
                                "runner-1",
                                7,
                                "host-1",
                                "terminal-1",
                            )
                            .expect("managed stop fence");
                            serde_json::to_value(ManagedStopBrokerResponse::Completed(Box::new(
                                ManagedStopReceipt::from_request(
                                    &request,
                                    ManagedStopOutcome::Stopped,
                                    "managed_provider_stop",
                                )
                                .expect("managed stop receipt"),
                            )))
                            .expect("managed stop response")
                        }
                        Behaviour::ManagedStopWrongRunnerFence
                        | Behaviour::ManagedStopReconcileWrongRunnerFence => {
                            let request = ManagedStopRequest::new(
                                "managed-stop-1",
                                "managed-session-1",
                                "managed-workspace-1",
                            )
                            .expect("changed-runner managed stop request")
                            .with_expected_fence(
                                "principal-other",
                                "runner-other",
                                8,
                                "host-1",
                                "terminal-1",
                            )
                            .expect("changed-runner managed stop fence");
                            serde_json::to_value(ManagedStopBrokerResponse::Completed(Box::new(
                                ManagedStopReceipt::from_request(
                                    &request,
                                    ManagedStopOutcome::Stopped,
                                    "managed_provider_stop",
                                )
                                .expect("changed-runner managed stop receipt"),
                            )))
                            .expect("changed-runner managed stop response")
                        }
                        Behaviour::ManagedStopNoReceipt => {
                            session.exit_status_request(channel, 0)?;
                            session.eof(channel)?;
                            session.close(channel)?;
                            return Ok(());
                        }
                        Behaviour::ConversationImages => {
                            let handle = session.handle();
                            tokio::spawn(async move {
                                for piece in PACED_ANSWER.chunks(PACED_PIECE_BYTES) {
                                    let _ = handle.data(channel, piece.to_vec()).await;
                                    tokio::time::sleep(PACED_GAP).await;
                                }
                                let _ = handle.exit_status_request(channel, 0).await;
                                let _ = handle.eof(channel).await;
                                let _ = handle.close(channel).await;
                            });
                            return Ok(());
                        }
                        Behaviour::ConversationFollow => {
                            let handle = session.handle();
                            tokio::spawn(async move {
                                tokio::time::sleep(FOLLOW_FIRST_DOCUMENT_AFTER).await;
                                for signal in ["watching", "changed"] {
                                    let _ = handle.data(channel, follow_event(signal)).await;
                                }
                                let _ = handle.exit_status_request(channel, 0).await;
                                let _ = handle.eof(channel).await;
                                let _ = handle.close(channel).await;
                            });
                            return Ok(());
                        }
                        Behaviour::Echo
                        | Behaviour::NotInstalled
                        | Behaviour::ConversationFollowPredated
                        | Behaviour::BoundedCommand
                        | Behaviour::BoundedCommandOversize
                        | Behaviour::BoundedCommandStall => {
                            unreachable!("only document behaviours reach this branch")
                        }
                    };
                    let payload = serde_json::to_vec(&response).expect("gateway response encodes");
                    let mut encoded = Vec::with_capacity(payload.len() + 4);
                    encoded.extend_from_slice(&(payload.len() as u32).to_be_bytes());
                    encoded.extend_from_slice(&payload);
                    session.data(channel, encoded)?;
                    session.exit_status_request(channel, 0)?;
                    session.eof(channel)?;
                    session.close(channel)?;
                } else {
                    drop(request);
                }
            }
            Behaviour::NotInstalled => {}
        }
        Ok(())
    }
}

#[test]
fn bounded_command_is_pinned_no_pty_and_captures_separate_streams() {
    let fixture = start(Behaviour::BoundedCommand);
    let mut config = config_for(&fixture, &fixture.host_fingerprint);
    config.command = r#""$HOME/.local/bin/hmux" capabilities --json"#.to_string();
    let output = execute_bounded_over_ssh(config, Duration::from_secs(2))
        .expect("bounded command completes");

    assert_eq!(output.exit_status, 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["schemaVersion"],
        2
    );
    assert_eq!(output.stderr, b"read-only diagnostic\n");
    assert!(!fixture.observed.requested_pty.load(Ordering::Acquire));
    assert_eq!(
        fixture.observed.exec_command.lock().unwrap().as_deref(),
        Some(r#""$HOME/.local/bin/hmux" capabilities --json"#)
    );
    assert!(fixture.observed.request_bytes.lock().unwrap().is_empty());
}

#[test]
fn bounded_command_rejects_output_pressure_and_stall() {
    let overflow = start(Behaviour::BoundedCommandOversize);
    let mut config = config_for(&overflow, &overflow.host_fingerprint);
    config.command = "read-only-overflow".to_string();
    let error = execute_bounded_over_ssh(config, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_output_too_large");

    let stalled = start(Behaviour::BoundedCommandStall);
    let mut config = config_for(&stalled, &stalled.host_fingerprint);
    config.command = "read-only-stall".to_string();
    let error = execute_bounded_over_ssh(config, Duration::from_millis(50)).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_timed_out");

    let wrong_key = start(Behaviour::BoundedCommand);
    let other_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let other_fingerprint = other_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let mut config = config_for(&wrong_key, &other_fingerprint);
    config.command = "read-only-preflight".to_string();
    let error = execute_bounded_over_ssh(config, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_host_key_rejected");
    assert!(wrong_key.observed.exec_command.lock().unwrap().is_none());
    assert!(wrong_key.observed.request_bytes.lock().unwrap().is_empty());

    let missing = start(Behaviour::NotInstalled);
    let mut config = config_for(&missing, &missing.host_fingerprint);
    config.command = "read-only-preflight".to_string();
    let output = execute_bounded_over_ssh(config, Duration::from_secs(2)).unwrap();
    assert_eq!(output.exit_status, 127);
    assert!(String::from_utf8_lossy(&output.stderr).contains("command not found"));
    assert!(missing.observed.request_bytes.lock().unwrap().is_empty());
}

/// The keys pinned for a host under the address it was saved with, written as
/// a profile's own owner-only known_hosts file.
fn pinned_under(directory: &std::path::Path, name: &str, key: &str) -> std::path::PathBuf {
    let path = directory.join("known_hosts");
    std::fs::write(&path, format!("{name} {key}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    path
}

#[test]
fn keys_pinned_under_another_address_of_the_host_admit_it_by_that_name() {
    // A profile saved at 192.0.2.1:2222 dials the address its alias leads to
    // now (here the loopback server) and finds its pins under the saved name.
    let fixture = start(Behaviour::BoundedCommand);
    let directory = tempfile::tempdir().unwrap();
    let known_hosts = pinned_under(
        directory.path(),
        "[192.0.2.1]:2222",
        &fixture.host_public_key,
    );
    let trust = HostKeyPolicy::from_known_hosts_file("192.0.2.1", 2222, &known_hosts).unwrap();
    let mut config = config_trusting(&fixture, trust);
    config.command = "read-only-preflight".to_string();
    let output = execute_bounded_over_ssh(config, Duration::from_secs(2)).unwrap();
    assert_eq!(output.exit_status, 0);

    // A server with another key at that address is refused before it runs anything.
    let stranger = start(Behaviour::BoundedCommand);
    let trust = HostKeyPolicy::from_known_hosts_file("192.0.2.1", 2222, &known_hosts).unwrap();
    let mut config = config_trusting(&stranger, trust);
    config.command = "read-only-preflight".to_string();
    let error = execute_bounded_over_ssh(config, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_host_key_rejected");
    assert!(stranger.observed.exec_command.lock().unwrap().is_none());

    // The dialled address itself names no key in that file.
    let error =
        HostKeyPolicy::from_known_hosts_file("127.0.0.1", fixture.port, &known_hosts).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_host_trust_unavailable");
}

struct Fixture {
    port: u16,
    host_fingerprint: String,
    /// The host key as a known_hosts line writes it, without a name.
    host_public_key: String,
    client_key: String,
    observed: Observed,
}

/// Starts a bounded-connection SSH server on loopback and returns how to reach it.
fn start(behaviour: Behaviour) -> Fixture {
    start_with_delays(behaviour, GatewayDelays::default())
}

fn start_with_delays(behaviour: Behaviour, delays: GatewayDelays) -> Fixture {
    // One connection for each listing a gateway refuses before it answers.
    let connections = match behaviour {
        Behaviour::CatalogWithoutSessionFacts => 4,
        Behaviour::CatalogWithShippedSessionFacts => 3,
        Behaviour::CatalogWithGatewayBuild => 2,
        _ => 1,
    };
    serve(behaviour, delays, connections)
}

/// Serves `connections` connections, each until its client hangs up, at the
/// same time as a real sshd would.
fn serve(behaviour: Behaviour, delays: GatewayDelays, connections: usize) -> Fixture {
    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("host key");
    let host_fingerprint = host_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let host_public_key = host_key
        .public_key()
        .to_openssh()
        .expect("host key encodes");
    let client_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("client key");
    let client_pem = client_key
        .to_openssh(ssh_key::LineEnding::LF)
        .expect("client key encodes")
        .to_string();

    let observed = Observed {
        authentication_attempted: Arc::new(AtomicBool::new(false)),
        requested_pty: Arc::new(AtomicBool::new(false)),
        exec_command: Arc::new(Mutex::new(None)),
        exec_commands: Arc::new(Mutex::new(Vec::new())),
        request_bytes: Arc::new(Mutex::new(Vec::new())),
        request_documents: Arc::new(Mutex::new(Vec::new())),
        catalog_answered: Arc::new(AtomicBool::new(false)),
        connections: Arc::new(AtomicUsize::new(0)),
        channels_closed: Arc::new(AtomicUsize::new(0)),
    };

    let (ready, port) = std::sync::mpsc::sync_channel(1);
    let server_observed = observed.clone();
    thread::Builder::new()
        .name("fake-gateway".to_string())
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
                    .expect("port is reported");

                let config = Arc::new(russh::server::Config {
                    keys: vec![host_key],
                    ..russh::server::Config::default()
                });
                let mut server = FakeGateway {
                    behaviour,
                    observed: server_observed,
                    delays,
                };
                let mut sessions = tokio::task::JoinSet::new();
                for _ in 0..connections {
                    let (stream, _peer) = listener.accept().await.expect("expected connection");
                    let session =
                        russh::server::run_stream(config.clone(), stream, server.new_client(None))
                            .await
                            .expect("server session");
                    // Runs until the client hangs up, which is what keeps the
                    // channel alive for the duration of the test.
                    sessions.spawn(async move {
                        let _ = session.await;
                    });
                }
                while sessions.join_next().await.is_some() {}
            });
        })
        .expect("server thread");

    Fixture {
        port: port.recv().expect("the server reports its port"),
        host_fingerprint,
        host_public_key,
        client_key: client_pem,
        observed,
    }
}

fn config_for(fixture: &Fixture, pinned: &str) -> SshExecConfig {
    config_trusting(fixture, HostKeyPolicy::pinned([pinned.to_string()]))
}

fn config_trusting(fixture: &Fixture, trust: HostKeyPolicy) -> SshExecConfig {
    let mut config = SshExecConfig::new(
        SshEndpoint {
            host: "127.0.0.1".to_string(),
            port: fixture.port,
        },
        "tester",
        SshAuthentication::PrivateKey {
            openssh_pem: fixture.client_key.clone(),
            passphrase: None,
        },
        trust,
    );
    config.connect_timeout = Duration::from_secs(20);
    config
}

fn codec() -> FrameCodec {
    FrameCodec::new(FrameLimits::default())
}

fn detach(reason: &str) -> WireFrame {
    WireFrame {
        protocol_version: PROTOCOL_V1,
        frame_id: 1,
        body: FrameBody::Detach(Detach {
            reason: Some(reason.to_string()),
        }),
    }
}

/// Two channels to one box ride one SSH connection: the second attach costs
/// an exec channel, not a TCP connect, key exchange and authentication. Each
/// channel still runs its own gateway command and ends on its own.
#[test]
fn channels_to_the_same_box_share_one_connection() {
    let fixture = start(Behaviour::Echo);
    let config = config_for(&fixture, &fixture.host_fingerprint);

    let mut first = SshExecDialer::open_halves(config.clone()).expect("first channel");
    let mut second = SshExecDialer::open_halves(config).expect("second channel");
    assert_eq!(fixture.observed.connections.load(Ordering::Acquire), 1);
    assert_eq!(
        fixture
            .observed
            .exec_commands
            .lock()
            .expect("commands lock")
            .len(),
        2
    );

    // Both channels carry frames independently.
    let codec = codec();
    let frame = detach("first");
    let encoded = codec.encode(&frame).expect("frame encodes");
    first.writer.write_frame(&encoded).expect("first write");
    let decoded = first
        .reader
        .read_frame(&codec)
        .expect("first channel echoes")
        .expect("not a clean close");
    assert_eq!(decoded.frame(), &frame);

    // Dropping one pane's halves closes its channel — and so its gateway —
    // while the connection stays up for the other.
    drop(first);
    let closed_by = std::time::Instant::now() + Duration::from_secs(5);
    while fixture.observed.channels_closed.load(Ordering::Acquire) == 0 {
        assert!(
            std::time::Instant::now() < closed_by,
            "the first channel was never closed"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let frame = detach("second");
    let encoded = codec.encode(&frame).expect("frame encodes");
    second.writer.write_frame(&encoded).expect("second write");
    let decoded = second
        .reader
        .read_frame(&codec)
        .expect("the second channel outlives the first")
        .expect("not a clean close");
    assert_eq!(decoded.frame(), &frame);
    assert_eq!(fixture.observed.connections.load(Ordering::Acquire), 1);
}

/// A pooled connection is reused only for the key it authenticated with: a
/// second key to the same user on the same box opens its own connection.
#[test]
fn a_second_key_to_the_same_user_and_box_gets_its_own_connection() {
    let fixture = serve(Behaviour::Echo, GatewayDelays::default(), 2);
    let config = config_for(&fixture, &fixture.host_fingerprint);
    let other_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("other key");
    let mut other = config.clone();
    other.authentication = SshAuthentication::PrivateKey {
        openssh_pem: other_key
            .to_openssh(ssh_key::LineEnding::LF)
            .expect("other key encodes")
            .to_string(),
        passphrase: None,
    };

    let _first = SshExecDialer::open_halves(config.clone()).expect("first key's channel");
    let _again = SshExecDialer::open_halves(config).expect("first key's second channel");
    assert_eq!(fixture.observed.connections.load(Ordering::Acquire), 1);
    let _second = SshExecDialer::open_halves(other).expect("second key's channel");
    assert_eq!(fixture.observed.connections.load(Ordering::Acquire), 2);
}

#[test]
fn catalog_discovery_uses_the_same_no_pty_exec_channel() {
    let fixture = start(Behaviour::Catalog);
    let sessions = list_sessions_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_secs(5),
    )
    .expect("the remote catalog is listed");

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, "remote-session");
    assert_eq!(sessions[0].workspace_id, "remote-workspace");
    assert_eq!(sessions[0].session_class, RemoteSessionClass::Standalone);
    assert_eq!(
        sessions[0].retirement_policy,
        Some(
            SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 {
                grace_period_ms: 2_000,
            }
        )
    );
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "catalog discovery must not request an SSH PTY"
    );
    assert_eq!(
        fixture
            .observed
            .exec_command
            .lock()
            .expect("command lock")
            .as_deref(),
        Some(DEFAULT_GATEWAY_COMMAND)
    );
    let request = fixture.observed.request_bytes.lock().expect("request lock");
    let length = u32::from_be_bytes(request[..4].try_into().unwrap()) as usize;
    assert_eq!(length, request.len() - 4);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&request[4..]).unwrap(),
        serde_json::json!({
            "gateway_request_version": 2,
            "request": "list_sessions"
        })
    );
}

#[test]
fn catalog_deadline_is_shared_by_authentication_and_exec_open() {
    let fixture = start_with_delays(
        Behaviour::Catalog,
        GatewayDelays {
            authentication: Duration::from_millis(700),
            exec: Duration::from_millis(700),
        },
    );
    // Each fits the deadline alone, both don't; the handshake has 500 ms.
    let result = list_sessions_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_millis(1_200),
    );
    assert_eq!(result.unwrap_err().code(), "hmux_ssh_timed_out");
    assert!(
        fixture
            .observed
            .authentication_attempted
            .load(Ordering::Acquire)
    );
    assert!(
        fixture
            .observed
            .request_documents
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn catalog_version_fallback_keeps_the_original_deadline() {
    let fixture = start_with_delays(
        Behaviour::CatalogWithShippedSessionFacts,
        GatewayDelays {
            authentication: Duration::from_millis(100),
            exec: Duration::from_millis(800),
        },
    );
    // The first ask fits with 600 ms to spare; a second one can't.
    let result = list_sessions_with_facts_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_millis(1_500),
    );
    assert_eq!(result.unwrap_err().code(), "hmux_ssh_timed_out");
    assert_eq!(fixture.observed.request_documents.lock().unwrap().len(), 1);
}

#[test]
fn expired_channel_open_preserves_other_channels_on_the_shared_connection() {
    let fixture = start_with_delays(
        Behaviour::Echo,
        GatewayDelays {
            authentication: Duration::ZERO,
            exec: Duration::from_millis(100),
        },
    );
    let config = config_for(&fixture, &fixture.host_fingerprint);
    let mut existing = SshExecDialer::open_halves(config.clone()).unwrap();
    let result = SshExecDialer::open_halves_before(
        config.clone(),
        std::time::Instant::now() + Duration::from_millis(30),
    );
    assert!(matches!(result, Err(SshTransportError::Timeout { .. })));
    let frame = detach("the existing pane still works");
    existing
        .writer
        .write_frame(&codec().encode(&frame).unwrap())
        .unwrap();
    existing
        .reader
        .set_first_byte_timeout(Some(Duration::from_secs(2)));
    assert_eq!(
        existing
            .reader
            .read_frame(&codec())
            .unwrap()
            .unwrap()
            .frame(),
        &frame
    );
    let _next = SshExecDialer::open_halves(config).unwrap();
    assert_eq!(fixture.observed.connections.load(Ordering::Acquire), 1);
}

#[test]
fn session_facts_catalog_crosses_a_real_no_pty_ssh_channel() {
    let fixture = start(Behaviour::CatalogWithSessionFacts);
    let sessions = list_sessions_with_facts_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_secs(5),
    )
    .expect("the remote session-facts catalog is listed");

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_class, RemoteSessionClass::Managed);
    assert_eq!(
        sessions[0].gateway_build_id.as_deref(),
        Some("build-current")
    );
    assert_eq!(sessions[0].launch_program.as_deref(), Some("codex"));
    assert_eq!(
        sessions[0].failure,
        Some(RemoteSessionFailure {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "terminal-epoch".into(),
            occurred_unix_ms: "1700000000000".into(),
        })
    );
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "session-facts discovery must not request an SSH PTY"
    );
    let request = fixture.observed.request_bytes.lock().expect("request lock");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&request[4..]).unwrap(),
        serde_json::json!({
            "gateway_request_version": 17,
            "request": "list_sessions"
        })
    );
}

/// Listing request versions the fixture's gateway was sent, in order.
fn listing_versions(fixture: &Fixture) -> Vec<u64> {
    fixture
        .observed
        .request_documents
        .lock()
        .expect("request documents lock")
        .iter()
        .map(|document| {
            serde_json::from_slice::<serde_json::Value>(&document[4..]).unwrap()
                ["gateway_request_version"]
                .as_u64()
                .unwrap()
        })
        .collect()
}

/// A box whose `hmux` predates the failure listing refuses it by version and
/// lists exactly as before, with no failure record.
#[test]
fn a_gateway_without_the_failure_listing_answers_the_v4_catalog_over_real_ssh() {
    let fixture = start(Behaviour::CatalogWithGatewayBuild);
    let sessions = list_sessions_with_facts_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_secs(5),
    )
    .expect("an older gateway still lists");

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].failure, None);
    assert_eq!(
        sessions[0].gateway_build_id.as_deref(),
        Some("build-current")
    );
    assert_eq!(sessions[0].host_liveness, Some(RemoteHostLiveness::Live));
    assert_eq!(listing_versions(&fixture), vec![17, 6]);
}

#[test]
fn current_client_typed_falls_back_to_the_shipped_v3_catalog_over_real_ssh() {
    let fixture = start(Behaviour::CatalogWithShippedSessionFacts);
    let sessions = list_sessions_with_facts_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_secs(5),
    )
    .expect("the shipped v3 session-facts catalog remains compatible");

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_class, RemoteSessionClass::Managed);
    assert_eq!(sessions[0].gateway_build_id, None);
    assert_eq!(sessions[0].launch_program.as_deref(), Some("codex"));
    assert_eq!(sessions[0].host_liveness, Some(RemoteHostLiveness::Live));
    assert_eq!(sessions[0].failure, None);
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "session-facts discovery must not request an SSH PTY"
    );
    assert_eq!(listing_versions(&fixture), vec![17, 6, 4]);
}

/// A box whose `hmux` predates session facts still lists, without them.
#[test]
fn a_gateway_without_session_facts_lists_at_request_2_over_real_ssh() {
    let fixture = start(Behaviour::CatalogWithoutSessionFacts);
    let sessions = list_sessions_with_facts_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_secs(5),
    )
    .expect("a gateway that predates session facts still lists");

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, "remote-session");
    assert_eq!(sessions[0].session_class, RemoteSessionClass::Managed);
    assert_eq!(sessions[0].launch_program, None);
    assert_eq!(sessions[0].host_liveness, None);
    assert_eq!(sessions[0].gateway_build_id, None);
    assert_eq!(sessions[0].failure, None);
    assert_eq!(listing_versions(&fixture), vec![17, 6, 4, 2]);
}

/// Four asks of 500 ms each don't fit 1.8 seconds, so request 2 is sent only if
/// a step is given time of its own. Which error ends the walk depends on where
/// the time ran out.
#[test]
fn the_last_listing_step_keeps_the_original_deadline() {
    let fixture = start_with_delays(
        Behaviour::CatalogWithoutSessionFacts,
        GatewayDelays {
            authentication: Duration::ZERO,
            exec: Duration::from_millis(500),
        },
    );
    let result = list_sessions_with_facts_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        Duration::from_millis(1_800),
    );
    assert!(result.is_err());
    assert!(!listing_versions(&fixture).contains(&2));
}

#[test]
fn shipped_v3_client_reads_the_current_gateway_compatibility_catalog_over_real_ssh() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ShippedV3CatalogDocument {
        gateway_catalog_version: u16,
        #[serde(default)]
        forced_command_applied: bool,
        session: serde_json::Value,
    }

    let fixture = start(Behaviour::CatalogWithSessionFacts);
    let mut transport = SshExecDialer::open_halves(config_for(&fixture, &fixture.host_fingerprint))
        .expect("the frozen client opens the gateway");
    let payload = br#"{"gateway_request_version":4,"request":"list_sessions"}"#;
    let mut request = Vec::with_capacity(payload.len() + 4);
    request.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    request.extend_from_slice(payload);
    transport
        .writer
        .write_frame(&request)
        .expect("the frozen v3 listing request is sent");
    transport.writer.close_write().expect("request EOF is sent");

    let mut prefix = [0_u8; 4];
    transport
        .reader
        .read_exact(&mut prefix)
        .expect("the compatibility catalog has a length prefix");
    let mut response = vec![0_u8; u32::from_be_bytes(prefix) as usize];
    transport
        .reader
        .read_exact(&mut response)
        .expect("the compatibility catalog is complete");
    let document = serde_json::from_slice::<ShippedV3CatalogDocument>(&response)
        .expect("the strict shipped v3 envelope accepts the current gateway response");
    assert_eq!(document.gateway_catalog_version, 3);
    assert!(!document.forced_command_applied);
    assert_eq!(document.session["host_liveness"], "live");
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "the frozen compatibility listing must not request an SSH PTY"
    );
}

#[test]
fn unpresented_creation_abandon_uses_a_typed_v3_no_pty_transaction() {
    let fixture = start(Behaviour::AbandonUnpresentedCreation);
    let receipt = abandon_unpresented_creation_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        RemoteUnpresentedCreationAbandonRequest {
            request_id: "request-1".into(),
            session_id: "remote-session".into(),
            workspace_id: "remote-workspace".into(),
            launch_owner_proof: "launch-proof-1".into(),
        },
        Duration::from_secs(5),
    )
    .expect("the remote gateway returns a typed abandon receipt");

    assert_eq!(receipt.request_id, "request-1");
    assert_eq!(receipt.session_id, "remote-session");
    assert_eq!(receipt.workspace_id, "remote-workspace");
    assert_eq!(
        receipt.receipt.state,
        SessionRetirementReceiptState::Refused
    );
    assert_eq!(
        receipt.receipt.reason,
        Some(SessionRetirementReceiptReason::GenerationChanged)
    );
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "unpresented creation abandon must not request an SSH PTY"
    );
    let request = fixture.observed.request_bytes.lock().expect("request lock");
    let length = u32::from_be_bytes(request[..4].try_into().unwrap()) as usize;
    assert_eq!(length, request.len() - 4);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&request[4..]).unwrap(),
        serde_json::json!({
            "gateway_request_version": 3,
            "request": {
                "abandon_unpresented_creation": {
                    "request_id": "request-1",
                    "session_id": "remote-session",
                    "workspace_id": "remote-workspace",
                    "launch_owner_proof": "launch-proof-1"
                }
            }
        })
    );
}

#[test]
fn exact_session_input_uses_a_typed_v5_no_pty_transaction() {
    let fixture = start(Behaviour::SessionInput);
    let receipt = write_session_input_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        RemoteSessionInputRequest {
            request_id: "request-input-1".into(),
            expected_fence: SessionFence {
                workspace_id: "remote-workspace".into(),
                session_id: "remote-session".into(),
                runner_principal: "principal".into(),
                runner_instance: "instance".into(),
                channel_epoch: 7,
                host_instance_id: "host-instance".into(),
                terminal_epoch: "terminal-epoch".into(),
            },
            bytes: b"status\r".to_vec(),
        },
        Duration::from_secs(5),
    )
    .expect("the remote gateway returns a written-to-PTY input receipt");

    assert_eq!(receipt.request_id, "request-input-1");
    assert_eq!(receipt.session_id, "remote-session");
    assert_eq!(receipt.workspace_id, "remote-workspace");
    assert_eq!(receipt.receipt.request_id, "external-input-1");
    assert_eq!(receipt.receipt.state, InputReceiptState::WrittenToPty);
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "exact input must not request an SSH PTY"
    );
    assert_eq!(
        fixture
            .observed
            .exec_command
            .lock()
            .expect("command lock")
            .as_deref(),
        Some(DEFAULT_GATEWAY_COMMAND)
    );
    let request = fixture.observed.request_bytes.lock().expect("request lock");
    let length = u32::from_be_bytes(request[..4].try_into().unwrap()) as usize;
    assert_eq!(length, request.len() - 4);
    let value: serde_json::Value = serde_json::from_slice(&request[4..]).unwrap();
    assert_eq!(value["gateway_request_version"], 5);
    assert_eq!(
        value["request"]["write_session_input"]["request_id"],
        "request-input-1"
    );
    assert_eq!(
        value["request"]["write_session_input"]["expected_fence"]["terminal_epoch"],
        "terminal-epoch"
    );
    assert_eq!(
        value["request"]["write_session_input"]["bytes"],
        serde_json::json!([115, 116, 97, 116, 117, 115, 13])
    );
}

/// A message's images cross a real SSH channel whole, one document each:
/// the largest image is many ordinary frames, and the whole answer takes
/// longer than its first bytes had, which is allowed while it keeps moving.
#[test]
fn a_messages_images_cross_real_ssh_while_they_keep_moving() {
    let fixture = start(Behaviour::ConversationImages);
    let request = ConversationImagesRequest {
        expected_fence: SessionFence {
            workspace_id: "remote-workspace".into(),
            session_id: "remote-session".into(),
            runner_principal: "principal".into(),
            runner_instance: "instance".into(),
            channel_epoch: 7,
            host_instance_id: "host-instance".into(),
            terminal_epoch: "terminal-epoch".into(),
        },
        expected_conversation_id: "conversation-1".into(),
        record: 4_096,
    };
    let limits = ImagesAnswerLimits {
        document_bytes: LARGEST_IMAGE_B64_BYTES + 4 * 1024,
        documents: 20,
        first_bytes_within: Duration::from_secs(2),
        idle: Duration::from_secs(5),
    };
    let pieces = PACED_ANSWER.len().div_ceil(PACED_PIECE_BYTES) as u32;
    assert!(PACED_GAP * pieces > 2 * limits.first_bytes_within);
    let answers: Vec<serde_json::Value> = conversation::images_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        &request,
        &limits,
    )
    .expect("the whole answer crosses the channel");
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0]["outcome"], "image");
    assert_eq!(
        answers[0]["data_b64"].as_str().map(str::len),
        Some(LARGEST_IMAGE_B64_BYTES)
    );
    assert_eq!(answers[1]["outcome"], "unavailable");
    assert!(LARGEST_IMAGE_B64_BYTES > 10 * FrameLimits::default().max_frame_bytes);
    assert!(
        !fixture.observed.requested_pty.load(Ordering::Acquire),
        "an images read must not request an SSH PTY"
    );
    let sent = fixture.observed.request_bytes.lock().expect("request lock");
    let value: serde_json::Value = serde_json::from_slice(&sent[4..]).unwrap();
    assert_eq!(value["gateway_request_version"], 13);
    assert_eq!(
        value["request"]["conversation_images"],
        serde_json::json!({
            "expected_fence": request.expected_fence,
            "expected_conversation_id": "conversation-1",
            "record": 4_096,
        })
    );
}

fn follow_question() -> conversation::ConversationTranscriptRequest<serde_json::Value> {
    conversation::ConversationTranscriptRequest {
        expected_fence: SessionFence {
            workspace_id: "remote-workspace".into(),
            session_id: "remote-session".into(),
            runner_principal: "principal".into(),
            runner_instance: "instance".into(),
            channel_epoch: 7,
            host_instance_id: "host-instance".into(),
            terminal_epoch: "terminal-epoch".into(),
        },
        limit: Some(100),
        after: None,
    }
}

const FOLLOW_LIMITS: conversation::FollowLimits = conversation::FollowLimits {
    first_bytes_within: Duration::from_secs(5),
    idle: Duration::from_secs(5),
};

/// A followed transcript is handed what stops it only once the gateway took
/// the question (its first document), then each document in order, over one
/// exec channel.
#[test]
fn a_followed_transcript_opens_on_its_first_document_and_hands_on_each() {
    let fixture = start(Behaviour::ConversationFollow);
    let heard = Mutex::new(Vec::new());
    let asked = std::time::Instant::now();
    conversation::follow_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        &follow_question(),
        FOLLOW_LIMITS,
        |_| {
            assert!(asked.elapsed() >= FOLLOW_FIRST_DOCUMENT_AFTER);
            heard.lock().unwrap().push("opened".to_string());
        },
        |document: serde_json::Value| {
            heard
                .lock()
                .unwrap()
                .push(document["signal"].as_str().unwrap().to_string());
            true
        },
    )
    .expect("the stream ends cleanly");
    assert_eq!(
        heard.into_inner().unwrap(),
        ["opened", "watching", "changed"]
    );
    let sent = fixture.observed.request_bytes.lock().expect("request lock");
    let value: serde_json::Value = serde_json::from_slice(&sent[4..]).unwrap();
    assert_eq!(
        value["gateway_request_version"],
        conversation::FOLLOW_REQUEST_VERSION
    );
    assert_eq!(value["request"]["conversation_follow"]["limit"], 100);
}

/// A gateway that predates the follow refuses it in place of a first
/// document: the caller learns which refusal, and the stream never opened.
#[test]
fn a_gateway_that_predates_the_follow_refuses_it_before_it_opens() {
    let fixture = start(Behaviour::ConversationFollowPredated);
    let opened = AtomicBool::new(false);
    let error = conversation::follow_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        &follow_question(),
        FOLLOW_LIMITS,
        |_| opened.store(true, Ordering::SeqCst),
        |_: serde_json::Value| true,
    )
    .expect_err("an older gateway refuses the follow");
    assert!(error.is_unsupported_protocol_version(), "{error}");
    assert!(!opened.load(Ordering::SeqCst));
}

fn managed_stop_request() -> ManagedStopRequest {
    ManagedStopRequest::new("managed-stop-1", "managed-session-1", "managed-workspace-1")
        .unwrap()
        .with_expected_fence("principal-1", "runner-1", 7, "host-1", "terminal-1")
        .unwrap()
}

#[test]
fn remote_managed_stop_applies_the_complete_fence_without_a_pty() {
    let fixture = start(Behaviour::ManagedStop);
    let stopped = stop_managed_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        managed_stop_request(),
        Duration::from_secs(5),
    )
    .expect("the exact complete-fence stop succeeds");
    assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
    assert_eq!(
        fixture
            .observed
            .exec_command
            .lock()
            .expect("command lock")
            .as_deref(),
        Some(runtime_invocation(MANAGED_STOP_BROKER_SUBCOMMAND).as_str())
    );
    assert!(!fixture.observed.requested_pty.load(Ordering::Acquire));
}

#[test]
fn remote_managed_stop_receipt_loss_is_ambiguous_not_success() {
    let fixture = start(Behaviour::ManagedStopNoReceipt);

    let error = stop_managed_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        managed_stop_request(),
        Duration::from_secs(5),
    )
    .expect_err("missing receipt cannot be inferred as successful stop");

    assert_eq!(error.code(), "hmux_remote_managed_stop_outcome_unknown");
    assert!(error.to_string().contains("no receipt"));
}

#[test]
fn remote_managed_stop_rejects_a_receipt_with_a_changed_runner_fence() {
    let fixture = start(Behaviour::ManagedStopWrongRunnerFence);

    let error = stop_managed_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        managed_stop_request(),
        Duration::from_secs(5),
    )
    .expect_err("a changed runner fence cannot acknowledge the exact stop");

    assert_eq!(error.code(), "hmux_remote_managed_stop_outcome_unknown");
    assert!(error.to_string().contains("exact request fence"));
}

#[test]
fn remote_managed_stop_reconcile_requires_no_pty() {
    let fixture = start(Behaviour::ManagedStopReconcile);
    let receipt = reconcile_managed_stop_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        ManagedStopReconcileRequest::from_stop_request(&managed_stop_request()).unwrap(),
        Duration::from_secs(5),
    )
    .expect("the durable stop receipt replays without catalog state");

    assert_eq!(receipt.outcome(), ManagedStopOutcome::Stopped);
    assert_eq!(
        fixture
            .observed
            .exec_command
            .lock()
            .expect("command lock")
            .as_deref(),
        Some(runtime_invocation(MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND).as_str())
    );
    assert!(!fixture.observed.requested_pty.load(Ordering::Acquire));
}

#[test]
fn remote_managed_stop_reconcile_rejects_a_changed_runner_fence() {
    let fixture = start(Behaviour::ManagedStopReconcileWrongRunnerFence);
    let error = reconcile_managed_stop_over_ssh(
        config_for(&fixture, &fixture.host_fingerprint),
        ManagedStopReconcileRequest::from_stop_request(&managed_stop_request()).unwrap(),
        Duration::from_secs(5),
    )
    .expect_err("reconcile cannot replay a receipt for another runner generation");

    assert_eq!(error.code(), "hmux_remote_managed_stop_outcome_unknown");
    assert!(error.to_string().contains("generation fence"));
}

/// A relayed transport proves nothing about where the peer is, and the type
/// system is what has to say so: no colocation witness is reachable, for any
/// session, so the operations that signal pids cannot compile against it.
///
/// The variant itself is asserted, not only its answer. `SshExecDialer::open`
/// is `pub` and not test-gated, so a shipped dialer reporting `Simulated` --
/// documented as something no shipped dialer produces -- would leave a false
/// invariant written down for whoever builds the next gate on it. Both variants
/// refuse today, so nothing but this assertion can tell them apart.
#[test]
fn a_relayed_transport_yields_no_colocation_witness() {
    use hmux_client::{PeerAttestation, SessionScope};

    let fixture = start(Behaviour::Echo);
    let transport = SshExecDialer::open(config_for(&fixture, &fixture.host_fingerprint))
        .expect("the transport opens");

    assert!(matches!(transport.attestation(), PeerAttestation::Relayed));
    assert!(!transport.attestation().is_colocated());
    assert!(
        transport
            .attestation()
            .witness_for(&SessionScope::new("workspace-1", "session-1", "host-1"))
            .is_err()
    );
}

/// The failure a real deployment hits first. Without stream 2 this is an empty
/// pipe that closed for no stated reason, and the user has nothing to act on.
#[test]
fn a_missing_gateway_reports_its_stderr_rather_than_an_empty_pipe() {
    let fixture = start(Behaviour::NotInstalled);
    let codec = codec();

    let mut transport = SshExecDialer::open_halves(config_for(&fixture, &fixture.host_fingerprint))
        .expect("sshd accepted the exec; the command is what failed");

    let error = transport
        .reader
        .read_frame(&codec)
        .expect_err("a gateway that never started is not a clean detach");
    let message = error.to_string();
    assert!(
        message.contains("command not found"),
        "unexpected message {message}"
    );
    assert!(message.contains("127"), "unexpected message {message}");
}

/// Host key pinning is the only mode this transport has. A relay carries a
/// session's entire input stream, so accepting whoever answers the address
/// hands that stream to whoever answers the address.
#[test]
fn an_unpinned_host_key_is_refused() {
    let fixture = start(Behaviour::Echo);
    let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .expect("another key")
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();

    let mut naming = config_for(&fixture, &other);
    naming.host_key = naming.host_key.naming_refused_keys();
    let error = SshExecDialer::open(naming).expect_err("an unpinned host key must not connect");

    match &error {
        SshTransportError::HostKeyRejected {
            target,
            fingerprint,
            advice,
        } => {
            // Naming what was offered is what makes a rebuilt box actionable
            // rather than mysterious, for a person's own device.
            assert_eq!(fingerprint, &fixture.host_fingerprint);
            assert_eq!(target, &format!("127.0.0.1:{}", fixture.port));
            // No OpenSSH enrolled this pin, so nothing on file says what to do.
            assert_eq!(advice, &None);
        }
        other => panic!("expected a host key refusal, got {other}"),
    }
    assert_eq!(error.code(), "hmux_ssh_host_key_rejected");

    // Elsewhere, where nothing keeps a record of the key, the refusal leaves
    // it out: one printed unrecorded could be passed off as a checked one.
    let unnamed = start(Behaviour::Echo);
    let error = SshExecDialer::open(config_for(&unnamed, &other))
        .expect_err("an unpinned host key must not connect");
    match &error {
        SshTransportError::HostKeyRejected { fingerprint, .. } => assert_eq!(fingerprint, ""),
        other => panic!("expected a host key refusal, got {other}"),
    }
    assert!(!error.to_string().contains("SHA256:"), "{error}");
    assert_eq!(error.code(), "hmux_ssh_host_key_rejected");
}

#[test]
fn host_key_observation_stops_before_opening_an_exec_channel() {
    let fixture = start(Behaviour::Echo);

    let observed = observe_server_host_key(
        SshEndpoint {
            host: "127.0.0.1".to_string(),
            port: fixture.port,
        },
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(observed.algorithm(), "ssh-ed25519");
    assert_eq!(observed.fingerprint(), fixture.host_fingerprint);
    assert!(
        !fixture
            .observed
            .authentication_attempted
            .load(Ordering::Acquire)
    );
    assert!(fixture.observed.exec_command.lock().unwrap().is_none());
    assert!(fixture.observed.request_bytes.lock().unwrap().is_empty());
}
