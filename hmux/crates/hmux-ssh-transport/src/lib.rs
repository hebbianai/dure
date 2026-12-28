//! Hmux frames over an SSH exec channel.
//!
//! This is the transport for a client that is **not on the session's machine**:
//! a phone attaching to an agent running on a box, while the laptop that
//! started it is closed. Everything a local Unix socket bundles into its type —
//! a manifest read under `path_security`, a capability token readable only by
//! this euid, a kernel credential check, a shared process table — is absent
//! here, so this crate produces a transport whose attestation yields **no
//! colocation witness**. Operations that signal pids or scan `/proc` take that
//! witness by argument, and therefore cannot compile against this transport.
//!
//! The far end is `hmux mobile-gateway`, a first-class Hmux client running on
//! the session's machine as the session's user. It performs the filesystem
//! provenance checks locally and dials the local socket itself; this crate
//! moves frames, and never carries the capability token over the network.
//!
//! ## What was hard
//!
//! - **The exec channel has no PTY.** That is a precondition, not an
//!   optimization: a PTY would insert a line discipline that rewrites `\n`
//!   inside frame payloads and interprets control bytes as signals.
//! - **Waking a blocked reader.** A socket gets this from `shutdown`; an SSH
//!   channel has nothing equivalent, so the wake path is explicit
//!   (`inbound.rs`).
//! - **All-or-nothing writes.** The queue holds whole frames and the pump
//!   counts what the channel accepted, so a failure can be classified as "the
//!   peer's stream is still frame-aligned" or "it is not" (`outbound.rs`).
//! - **Not deadlocking.** Both directions can stall at once — a 700 KiB
//!   snapshot arriving during a large paste — so the two directions are
//!   independent futures rather than steps in one loop (`pump.rs`).
//!
//! ## Why russh
//!
//! libssh2 is a C library that brings OpenSSL, which is not something a phone
//! build can carry; and it serializes every channel on one session-wide lock,
//! so a blocking read starves every writer. russh is
//! not quite the pure-Rust library it is often called — it refuses to build
//! without `ring` or `aws-lc-rs`, both of which compile native code — but it
//! builds with an ordinary cross toolchain, which is what actually matters.
//! `aarch64-apple-ios` and `aarch64-linux-android` are both verified.

mod attach;
mod catalog;
mod channel;
mod dialer;
mod error;
mod exec;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, unix))]
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;
mod forward;
mod halt;
#[cfg(test)]
mod harness;
mod host_key;
mod inbound;
mod listening;
mod managed_broker;
mod outbound;
mod pump;
mod route;
mod session;
mod shared;
mod sign_in;
mod standalone_create;
mod transport;

pub use attach::{
    AttachError, OutputBudget, OutputStop, RelayReceipt, RemoteAttach,
    attach_agent_prompt_over_ssh, attach_automated_terminal_surface_over_ssh,
    attach_controller_over_ssh, attach_observer_over_ssh, attach_over_ssh,
    attach_person_agent_prompt_over_ssh, attach_terminal_surface_over_ssh, connect_over_ssh,
    connect_resizer_over_ssh, depart_gracefully_over_ssh, describe_attestation, relay_output,
};
pub use catalog::{
    CatalogError, FAILURE_CATALOG_VERSION, FAILURE_LISTING_REQUEST_VERSION, FileDiffBody,
    FileDiffDocument, MAX_REMOTE_SESSION_INPUT_BYTES, RemoteCatalogSession, RemoteCommandIntercept,
    RemoteHostLiveness, RemoteProtocolVersion, RemoteSessionClass, RemoteSessionFailure,
    RemoteSessionInputReceipt, RemoteSessionInputRequest, RemoteSessionLifecycle,
    RemoteStandaloneCreateReceipt, RemoteStandaloneCreateRequest,
    RemoteUnpresentedCreationAbandonReceipt, RemoteUnpresentedCreationAbandonRequest,
    RemoteVersionRange, SourceControlBody, SourceControlCommit, SourceControlCommits,
    SourceControlDocument, SourceControlFile, SourceControlFileDiffRequest, SourceControlReview,
    SourceControlReviewOpen, SourceControlSnapshot, SourceControlStatusRequest, SourceControlWant,
    abandon_unpresented_creation_over_ssh, create_standalone_over_ssh, file_diff_over_ssh,
    list_sessions_over_ssh, list_sessions_with_facts_over_ssh, source_control_status_over_ssh,
    write_session_input_over_ssh,
};
pub use catalog::{
    SESSION_PRESENCE_REQUEST_VERSION, SessionPresence, conversation,
    list_sessions_with_standalone_exit_over_ssh, session_ended_over_ssh, session_paste,
    session_resolution,
};
pub use channel::{ChannelEvent, ExecChannelReader, ExecChannelWriter};
pub use dialer::{SSH_HANDSHAKE, SshExecDialer, SshTransportHalves, end_connections};
pub use error::{FailedJumpHost, ForwardRefusal, JumpHostFailure, SshTransportError};
pub use exec::{
    ExecBudget, REMOTE_COMMAND, SshExecOutput, execute_bounded_over_ssh,
    execute_bounded_with_input_over_ssh,
};
pub use forward::{ForwardDial, ForwardFailure, ForwardTarget, LocalForward};
pub use host_key::{
    ObservedHostKey, ServerConnection, UnreadHostKey, observe_server_host_key, read_server_host_key,
};
pub use inbound::ChannelCompletion;
pub use listening::{ListeningPort, ListeningProcess, list_listening_ports_over_ssh};
pub use managed_broker::{
    RemoteManagedRehostError, RemoteManagedStopError, reconcile_managed_rehost_over_ssh,
    reconcile_managed_stop_over_ssh, rehost_managed_over_ssh, stop_managed_over_ssh,
};
#[cfg(windows)]
pub use route::computers_config;
pub use route::{
    AcceptedKeys, AcceptedKeysLock, ConnectCommand, Destination, HostKey, JumpHost, KnownHost,
    LearnedRoute, Located, NotLocated, OnFile, OpenSsh, OtherHostKey, Place, Presentation,
    PrintedConfig, ProxyRoute, RejectedKey, RejectedKeyReport, RouteChange, RouteDigest,
    SavedAlias, SavedHost, ShownKey, SshRoute, Untrusted, UntrustedJumpHost, filed_in,
    forget_known_host_lookups, report_rejected_keys_to, tell_learned_routes_to,
    trusted_fingerprints, trusted_keys, types_of,
};
#[cfg(unix)]
pub use route::{Joined, Joint, RouteFolders, Stopper, end_routes};
pub use session::{
    AcceptedKey, DEFAULT_GATEWAY_COMMAND, GatewayLogin, HostKeyPolicy, SshAuthentication,
    SshEndpoint, SshExecConfig, StillWanted, host_key_algorithms, host_key_algorithms_for,
    host_key_type_rank, key_type_of, openssh_host_key_algorithms,
};
pub use standalone_create::{RetainedRemoteStandaloneCreation, create_standalone_durably_over_ssh};
pub use transport::{SshFrameReader, SshFrameWriter, SshInterrupt};

// Re-exported so a caller of this crate can name everything an attach needs
// without also depending on `hmux-client` and `hmux-host` directly. The seam is
// meant to be usable from one dependency edge; two would make the example and
// any future mobile client carry the whole tree's version skew.
pub use hmux_client::{
    AttachReplay, AttachedControllerAttachment, AttachedObserverAttachment,
    AttachedSessionController, AttachedSessionObserver, ClientError, ControllerEvent,
    ControllerInterrupt, ControllerMutationHandle, LocalAttachRole, LocalConnection, ObserverEvent,
    ObserverInterrupt, ObserverMutationHandle, PeerAttestation, SessionFence,
    SessionRetirementPolicy, SessionRetirementReceipt, SessionRetirementReceiptReason,
    SessionRetirementReceiptState, TerminalAgentPromptError, TerminalAgentPromptReceipt,
    TerminalIntentReceipt, TerminalSurfaceAccess, TerminalSurfaceAttachment, TerminalSurfaceEvent,
    TerminalSurfaceFrame,
};
pub use hmux_session_protocol::ReconnectCursor;
