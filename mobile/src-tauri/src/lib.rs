//! Dure mobile attach client.
//!
//! A Tauri 2 app so the hmux protocol client is *the same Rust code* the
//! desktop runs. A Swift/Kotlin client would be a second implementation of a
//! versioned protocol, and keeping two in lockstep is precisely the drift the
//! protocol-contract work exists to prevent.
//!
//! ## Why the long work runs on threads
//!
//! Tauri runs a non-`async` command on the main thread, and an SSH dial has a
//! 15-second budget. Both long commands here are `async` and hand the blocking
//! call to `spawn_blocking`, so a phone on a bad network gets a spinner rather
//! than a frozen UI.

/// Run by the iOS notification service extension; tested everywhere.
#[cfg(any(target_os = "ios", test))]
mod alert_content;
mod alert_line;
pub mod attach;
pub mod catalog;
pub mod census;
mod clipboard;
#[cfg(target_os = "ios")]
mod clipboard_ios;
pub mod credential_store;
mod device_backup;
pub mod device_identity;
pub mod device_key;
pub mod device_reset;
mod direct_hosts;
mod foreground;
mod held_hosts;
mod hub_agent_context;
mod hub_agent_spawn;
pub mod hub_client;
pub mod hub_conversation;
pub mod hub_folder_questions;
pub mod hub_key_asks;
mod hub_pairing;
pub mod hub_personal;
mod hub_secret;
pub mod hub_store;
mod hub_transport;
pub mod hub_watch;
pub mod identity_store;
pub mod install_source;
mod key_slot;
pub mod layout_store;
mod limit_alert;
mod networks;
mod offline_pairing;
pub mod pairing;
pub mod push;
#[cfg(target_os = "ios")]
mod push_ios;
pub mod push_key;
/// Run by the iOS push sync; tested everywhere.
#[cfg(any(target_os = "ios", test))]
mod push_sync;
mod received_file;
pub mod relay;
pub mod server_conversation;
mod server_follow;
mod server_key;
pub mod server_store;
pub mod session_paste;
pub mod shared_config;
pub mod source_control;
pub mod standalone;
mod terminal_attach;
#[cfg(test)]
mod test_desk;
mod unpair;
mod work_catalog;

use catalog::{CatalogEnum, DiscoveredSession, RemoteSession};
use census::{CensusTarget, ProbeOutcome, ServerReport};
use device_key::DeviceKeyError;
use hmux_client::TerminalSurfaceAccess;
use hmux_ssh_transport::session_resolution::{self, SessionResolution};
use identity_store::{IdentityStoreError, KeyRole};
use pairing::PairingError;
use rand::rngs::SysRng;
use rand_core::TryRng;
use relay::{RelayError, RelayTarget};
use serde::Serialize;
use server_store::{ServerDocument, ServerEntry, ServerStoreError};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use terminal_attach::{AttachedSession, LiveAttach};

/// Error shape crossing the command boundary.
///
/// The store errors are not `Serialize` on purpose — they carry `io::Error` —
/// so every projection into this type is an explicit decision about what the
/// webview is allowed to render.
#[derive(Debug, Serialize)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl From<ServerStoreError> for CommandError {
    fn from(error: ServerStoreError) -> Self {
        let code = match error {
            ServerStoreError::Unreadable { .. } => "server_store_unreadable",
            ServerStoreError::UnsupportedVersion { .. } => "server_store_unsupported_version",
            ServerStoreError::DuplicateId { .. } => "server_store_duplicate_id",
            ServerStoreError::InvalidEntry { .. } => "server_store_invalid_entry",
            ServerStoreError::Io { .. } => "server_store_io",
        };
        Self {
            code: code.to_string(),
            message: error.to_string(),
        }
    }
}

impl From<IdentityStoreError> for CommandError {
    fn from(error: IdentityStoreError) -> Self {
        let code = match error {
            IdentityStoreError::Missing { .. } => "identity_missing",
            IdentityStoreError::NotAPrivateKey => "identity_not_a_private_key",
            IdentityStoreError::NotKept(_) => "identity_not_kept",
            IdentityStoreError::Io { .. } => "identity_io",
        };
        Self {
            code: code.to_string(),
            message: error.to_string(),
        }
    }
}

/// The QR's failures by their own stable codes; what this device did not
/// keep as its store's, so an offline pairing the phone's secure store
/// refuses says to reset the device, as online pairing does.
impl From<offline_pairing::CompleteError> for CommandError {
    fn from(error: offline_pairing::CompleteError) -> Self {
        match error {
            offline_pairing::CompleteError::Payload(error) => Self {
                code: offline_pairing_code(&error).to_string(),
                message: error.to_string(),
            },
            offline_pairing::CompleteError::Key(error) => error.into(),
            offline_pairing::CompleteError::Servers(error) => error.into(),
        }
    }
}

impl From<RelayError> for CommandError {
    fn from(error: RelayError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

impl From<hmux_ssh_transport::CatalogError> for CommandError {
    fn from(error: hmux_ssh_transport::CatalogError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

impl From<dure_hub_protocol::OfferError> for CommandError {
    fn from(error: dure_hub_protocol::OfferError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

impl From<PairingError> for CommandError {
    fn from(error: PairingError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

impl From<DeviceKeyError> for CommandError {
    fn from(error: DeviceKeyError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

impl From<device_reset::DeviceResetError> for CommandError {
    fn from(error: device_reset::DeviceResetError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

/// What this build of the client speaks, reported to the UI.
#[derive(Debug, Serialize)]
pub struct RuntimeInfo {
    /// From the protocol crate, not a hand-written string — the point of
    /// embedding hmux-client is that there is one source for this.
    pub protocol_major: u16,
    pub protocol_minor: u16,
    /// Capabilities this client refuses to request over a relay.
    pub withheld_over_relay: Vec<&'static str>,
    /// What this build still cannot do, for the standing notice.
    pub limitations: Vec<attach::LimitationReport>,
    /// Where this copy came from: where Update sends the person.
    pub install_source: install_source::InstallSource,
}

#[must_use]
pub fn runtime_info() -> RuntimeInfo {
    let version = hmux_host::local_protocol::PROTOCOL_V1;
    RuntimeInfo {
        protocol_major: version.major,
        protocol_minor: version.minor,
        withheld_over_relay: attach::WITHHELD_OVER_RELAY.to_vec(),
        // The conservative shape, because this is the build-level report and
        // no attach exists yet. A live attach carries its own authority in
        // `AttachedSession::role`, and that is what the session screen reads.
        limitations: attach::limitation_reports(false),
        install_source: install_source::install_source(),
    }
}

/// A server row as the list screen needs it: the entry, plus whether keys
/// exist — never the key material itself.
#[derive(Debug, Serialize)]
pub struct ServerListing {
    pub version: u32,
    pub servers: Vec<ServerRow>,
}

#[derive(Debug, Serialize)]
pub struct ServerRow {
    #[serde(flatten)]
    pub entry: ServerEntry,
    /// Only for display. The edit form reads the stored label.
    pub display_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_hub_id: Option<String>,
    pub has_attach_key: bool,
    pub has_list_key: bool,
}

/// The device configuration directory. On iOS it is shared with the
/// notification service extension ([`shared_config`]).
fn config_root(app: &AppHandle) -> Result<PathBuf, CommandError> {
    let own = app.path().app_config_dir().map_err(|error| CommandError {
        code: "app_config_dir_unavailable".to_string(),
        message: error.to_string(),
    })?;
    Ok(shared_config::config_root(own))
}

fn store_path(app: &AppHandle) -> Result<PathBuf, CommandError> {
    Ok(config_root(app)?.join(server_store::STORE_FILE))
}

/// This install's push key folder ([`push_key::root_for`]): in the app's own
/// sandbox, outside the configuration directory that may move into the App
/// Group, so the notification service extension never holds the key's epoch,
/// or the key itself where the platform has no credential store.
fn push_root(app: &AppHandle) -> Result<PathBuf, CommandError> {
    let error = |message: String| CommandError {
        code: "push_root_unavailable".to_string(),
        message,
    };
    let own = app
        .path()
        .app_config_dir()
        .map_err(|failure| error(failure.to_string()))?;
    let local = app
        .path()
        .app_local_data_dir()
        .map_err(|failure| error(failure.to_string()))?;
    push_key::root_for(&own, &local).ok_or_else(|| error("The app folder has no name".into()))
}

/// The keypair this install pairs with, minted on first use and kept until the
/// last computer that knows it removes this phone ([`unpair::take_back_grant`])
/// or a device reset takes the whole config directory with it.
fn pairing_identity(keys: &Path) -> Result<device_key::DeviceKeypair, CommandError> {
    let stored = identity_store::pairing_identity(keys, || {
        device_key::generate(device_key::DEVICE_KEY_COMMENT)
            .map(|minted| minted.private_openssh.to_string())
            .map_err(|error| identity_store::IdentityStoreError::Io {
                operation: "mint this device's pairing key",
                source: std::io::Error::other(error.to_string()),
            })
    })?;
    Ok(device_key::imported(&stored)?)
}

fn key_root(app: &AppHandle) -> Result<PathBuf, CommandError> {
    Ok(identities_dir(&config_root(app)?))
}

/// Where the SSH keys are kept, in the configuration directory `root`.
fn identities_dir(root: &Path) -> PathBuf {
    root.join("identities")
}

/// 페어링한 허브 목록. SSH 서버 목록(`servers.json`)과 다른 파일이다 — 담는
/// 것도 전송도 다르고, 한쪽 형식이 바뀔 때 다른 쪽을 끌고 가지 않는다.
fn hub_store_path(app: &AppHandle) -> Result<PathBuf, CommandError> {
    Ok(config_root(app)?.join(hub_store::HUB_STORE_FILE))
}

fn pairing_stores(app: &AppHandle) -> Result<unpair::PairingStores, CommandError> {
    Ok(unpair::PairingStores {
        servers: store_path(app)?,
        keys: key_root(app)?,
        hubs: hub_store_path(app)?,
        layouts: layout_store_path(app)?,
        push: push_root(app)?,
    })
}

/// 노트북 사이드바의 묶음을 기억하는 파일. 허브 목록(`hubs.json`)과 다른 파일인
/// 이유는 [`layout_store`] 머리말에 있다 — 저쪽은 기기 토큰을 담는다.
fn layout_store_path(app: &AppHandle) -> Result<PathBuf, CommandError> {
    Ok(config_root(app)?.join("layouts.json"))
}

impl From<hub_store::HubStoreError> for CommandError {
    fn from(error: hub_store::HubStoreError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

impl From<layout_store::LayoutStoreError> for CommandError {
    fn from(error: layout_store::LayoutStoreError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

fn listing(app: &AppHandle) -> Result<ServerListing, CommandError> {
    let path = store_path(app)?;
    let document = server_store::load(&path)?;
    let keys = key_root(app)?;
    Ok(ServerListing {
        version: document.version,
        servers: server_rows(&path, &keys, &document),
    })
}

fn server_rows(path: &Path, keys: &Path, document: &ServerDocument) -> Vec<ServerRow> {
    let hubs =
        hub_store::read_file(&path.with_file_name(hub_store::HUB_STORE_FILE)).unwrap_or_default();
    document
        .servers
        .iter()
        .map(|entry| {
            let label = document.display_label(entry, &hubs.hubs);
            ServerRow {
                has_attach_key: identity_store::has_key(keys, &entry.id, KeyRole::Attach),
                has_list_key: identity_store::has_key(keys, &entry.id, KeyRole::List),
                display_label: label.text,
                display_hub_id: label.hub_id,
                entry: entry.clone(),
            }
        })
        .collect()
}

fn target_for(app: &AppHandle, server_id: &str) -> Result<(ServerEntry, PathBuf), CommandError> {
    let document: ServerDocument = server_store::load(&store_path(app)?)?;
    let entry = document
        .servers
        .into_iter()
        .find(|entry| entry.id == server_id)
        .ok_or_else(|| CommandError {
            code: "server_not_found".to_string(),
            message: format!("등록되지 않은 서버입니다: {server_id}"),
        })?;
    Ok((entry, key_root(app)?))
}

fn relay_target(entry: &ServerEntry) -> RelayTarget {
    RelayTarget {
        host: entry.host.clone(),
        port: entry.port,
        username: entry.username.clone(),
        host_key_fingerprint: entry.host_key_fingerprint.clone(),
    }
}

#[tauri::command]
fn list_servers(app: AppHandle) -> Result<ServerListing, CommandError> {
    listing(&app)
}

#[tauri::command]
fn save_server(
    app: AppHandle,
    entry: ServerEntry,
    label_edit: Option<server_store::LabelEdit>,
) -> Result<ServerListing, CommandError> {
    let generation = device_reset::current_generation();
    let _guard = device_reset::mutation_guard(generation)?;
    let edit = label_edit.unwrap_or(server_store::LabelEdit::Keep);
    let fallback_boxes = if matches!(edit, server_store::LabelEdit::Clear) && entry.paired {
        hub_store_path(&app)
            .ok()
            .and_then(|path| hub_store::load(&path).ok())
            .map(|document| hub_store::named_box_labels(&document))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    server_store::save_edit(&store_path(&app)?, entry, edit, &fallback_boxes)?;
    listing(&app)
}

/// A host somebody typed in, before it is a [`ServerEntry`].
///
/// The host key is missing on purpose: it is not something a person knows, and
/// asking for it is why this screen used to have a field nobody could fill.
/// [`add_ssh_host`] reads it from the host instead.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostDraft {
    pub id: String,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub auth: SshHostAuth,
}

/// How the phone will get in, as the 인증 section offers it.
///
/// No `Debug`, here or on the draft that holds it: a password that can print
/// itself is how one reaches a log, and this crosses an async boundary.
#[derive(Default, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SshHostAuth {
    /// A key made here and left for the person to install. Nothing is proven
    /// beyond the address answering — see [`add_ssh_host`].
    #[default]
    Device,
    /// A key the person already has, chosen from the system file picker. The
    /// host knows it already, so this proves the whole way in.
    #[serde(rename_all = "camelCase")]
    Imported { private_key_pem: String },
    /// A password, for the one job of installing this phone's key. It is used
    /// once and never stored — see [`relay::RelayCredential`].
    Password { password: String },
}

/// What the phone knows once a typed-in host has been reached.
///
/// No public key rides along: the stored private key is the one authority for
/// it, and [`server_public_key`] reads it back from there whenever a screen
/// needs the line. Carrying a copy here would give the key two writers.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostAdded {
    pub listing: ServerListing,
}

/// Reads one private key the person chose in the system file picker.
///
/// # Why the path comes from the picker and the read happens here
///
/// The picker is the grant: iOS hands this process one file because a person
/// pointed at it, and nothing else on the device becomes readable. Reading it
/// in Rust rather than through a filesystem plugin keeps it that way — there
/// is no path this command will open that a picker did not just return, and
/// the webview never gets a general "read a file" call.
///
/// The text is checked here for being a key at all, so a wrong file is refused
/// at the moment it is chosen rather than at the moment it fails to connect.
#[tauri::command]
async fn read_ssh_private_key(path: String) -> Result<String, CommandError> {
    let text = tauri::async_runtime::spawn_blocking(move || std::fs::read_to_string(&path))
        .await
        .map_err(|error| CommandError {
            code: "ssh_key_read_join_failed".to_string(),
            message: error.to_string(),
        })?
        .map_err(|error| CommandError {
            code: "ssh_key_unreadable".to_string(),
            message: format!("키 파일을 읽지 못했습니다: {error}"),
        })?;
    identity_store::validate_private_key(&text)?;
    Ok(text)
}

/// Adds a host by asking it who it is.
///
/// # What is proven, and what is not
///
/// The dial proves the address answers and pins the key it answered *with* —
/// nothing else, because the host key is checked before authentication and the
/// key this phone generates here is not in anybody's `authorized_keys` yet.
/// So this is the SSH client's own first-connection trust: whoever answers the
/// address at this moment is who the phone will talk to from now on, and a
/// later imposter is refused. It is entered by hand by the owner of both ends,
/// which is the one channel a pairing QR cannot cover.
#[tauri::command]
async fn add_ssh_host(app: AppHandle, draft: SshHostDraft) -> Result<SshHostAdded, CommandError> {
    let generation = device_reset::current_generation();
    let host = draft.host.trim().to_string();
    let username = draft.username.trim().to_string();
    let port = draft.port;

    // The key this host will see from now on. An imported one is the person's
    // own — already in that host's `authorized_keys`, which is what makes it
    // the one path here that proves the whole way in. The other two use a key
    // made here.
    let device = match &draft.auth {
        SshHostAuth::Imported { private_key_pem } => {
            identity_store::validate_private_key(private_key_pem)?;
            device_key::imported(private_key_pem)?
        }
        _ => device_key::generate(device_key::DEVICE_KEY_COMMENT)?,
    };

    // Learning the host's key comes first whichever way this goes: it happens
    // before authentication, so it is the one step a password and a key agree
    // on — and it is what makes the install below safe to send a password over.
    let dial = match &draft.auth {
        SshHostAuth::Password { password } => relay::RelayCredential::Password(password.clone()),
        _ => relay::RelayCredential::PrivateKey {
            openssh_pem: device.private_openssh.to_string(),
            passphrase: None,
        },
    };
    let probe_host = host.clone();
    let probe_username = username.clone();
    let fingerprint = tauri::async_runtime::spawn_blocking(move || {
        relay::learn_host_key(&probe_host, port, &probe_username, dial)
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_host_probe_join_failed".to_string(),
        message: error.to_string(),
    })??;

    // Now that the key is pinned, the password has somewhere safe to go — and
    // exactly one place to go. After this it is dropped and the entry carries
    // the key instead.
    if let SshHostAuth::Password { password } = draft.auth {
        let target = relay::RelayTarget {
            host: host.clone(),
            port,
            username: username.clone(),
            host_key_fingerprint: fingerprint.clone(),
        };
        let line = device.public_openssh.clone();
        tauri::async_runtime::spawn_blocking(move || {
            relay::install_authorized_key(&target, password, &line)
        })
        .await
        .map_err(|error| CommandError {
            code: "ssh_host_install_join_failed".to_string(),
            message: error.to_string(),
        })??;
    }

    let entry = ServerEntry {
        id: draft.id,
        computer_id: None,
        label: draft.label.trim().to_string(),
        host,
        port,
        username,
        host_key_fingerprint: fingerprint,
        // Not paired: no laptop vouched for this one, and the confinement note
        // must not claim a forced command nobody installed.
        paired: false,
        // A key nobody confined. `account_wide` would be a claim about a line
        // this phone never wrote; the empty value is what the detail screen
        // reads as "the laptop did not say", and no laptop was here.
        attach_key_confinement: server_store::KeyConfinement(String::new()),
        granted_by: Vec::new(),
        label_given: false,
    };
    let guard = device_reset::mutation_guard(generation)?;
    let keys = key_root(&app)?;
    // The attach slot only. This key is the only one the host will ever see
    // from this phone — listing and attaching are two `authorized_keys` lines
    // on a paired box and one typed-in line here — and `identity_store::load`
    // lists with the attach key when there is no list key. A second copy in
    // the list slot would be a key the SSH 키 screen neither shows nor
    // replaces, and the listing would keep dialing with it after a
    // replacement.
    identity_store::store(&keys, &entry.id, KeyRole::Attach, &device.private_openssh)?;
    server_store::upsert(&store_path(&app)?, entry)?;
    drop(guard);

    Ok(SshHostAdded {
        listing: listing(&app)?,
    })
}

fn forget_server(
    app: &AppHandle,
    id: &str,
    generation: device_reset::ConfigGeneration,
) -> Result<(), CommandError> {
    let _guard = device_reset::mutation_guard(generation)?;
    server_store::remove(&store_path(app)?, id)?;
    identity_store::forget(&key_root(app)?, id)?;
    Ok(())
}

#[tauri::command]
fn delete_server(app: AppHandle, id: String) -> Result<ServerListing, CommandError> {
    let generation = device_reset::current_generation();
    forget_server(&app, &id, generation)?;
    listing(&app)
}

/// The `authorized_keys` line a host must carry before this phone can attach.
///
/// Derived from the stored private key rather than kept beside it: the private
/// key is the one fact, and a stored copy of its public half could only ever
/// agree with it or lie. Attach is the role both a typed-in host and pairing
/// write, so it is the one every server has.
#[tauri::command]
fn server_public_key(app: AppHandle, id: String) -> Result<String, CommandError> {
    let pem = identity_store::load(&key_root(&app)?, &id, KeyRole::Attach)?;
    Ok(device_key::imported(&pem)?.public_openssh)
}

#[tauri::command]
async fn reset_device(app: AppHandle) -> Result<(), CommandError> {
    let config = config_root(&app)?;
    let mut roots = vec![config.clone(), push_root(&app)?];
    roots.extend(received_file::folder(&app));
    tauri::async_runtime::spawn_blocking(move || device_reset::reset(&roots))
        .await
        .map_err(|error| CommandError {
            code: "device_reset_join_failed".to_string(),
            message: error.to_string(),
        })??;
    // The folder went with its exclusion; what a pairing writes next must
    // stay out of backups as well.
    if let Err(error) = device_backup::exclude_from_backup(&config) {
        eprintln!("A device backup may still copy this phone's data: {error}");
    }
    Ok(())
}

#[tauri::command]
fn save_identity(
    app: AppHandle,
    server_id: String,
    role: String,
    private_key_pem: String,
) -> Result<ServerListing, CommandError> {
    let generation = device_reset::current_generation();
    let _guard = device_reset::mutation_guard(generation)?;
    let role = parse_role(&role)?;
    identity_store::store(&key_root(&app)?, &server_id, role, &private_key_pem)?;
    listing(&app)
}

fn parse_role(role: &str) -> Result<KeyRole, CommandError> {
    match role {
        "attach" => Ok(KeyRole::Attach),
        "list" => Ok(KeyRole::List),
        other => Err(CommandError {
            code: "identity_unknown_role".to_string(),
            message: format!("알 수 없는 키 용도입니다: {other}"),
        }),
    }
}

/// Asks a server which sessions it is running.
#[tauri::command]
async fn discover_sessions(
    app: AppHandle,
    server_id: String,
) -> Result<Vec<DiscoveredSession>, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    let target = relay_target(&entry);
    let sessions = tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::List)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        let listing = relay::list_sessions(config)?;
        Ok(catalog::worth_listing(listing.sessions))
    })
    .await
    .map_err(|error| CommandError {
        code: "discover_join_failed".to_string(),
        message: error.to_string(),
    })?;
    census_dial_again(&app, &target);
    sessions
}

fn discovered_resolution(
    result: SessionResolution<RemoteSession>,
) -> SessionResolution<DiscoveredSession> {
    match result {
        SessionResolution::Resolved { session } => SessionResolution::Resolved {
            session: DiscoveredSession::from(session),
        },
        SessionResolution::Pending => SessionResolution::Pending,
        SessionResolution::Unknown => SessionResolution::Unknown,
    }
}

#[tauri::command]
async fn resolve_session_successor(
    app: AppHandle,
    server_id: String,
    session: RemoteSession,
) -> Result<SessionResolution<DiscoveredSession>, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    let source = session.fence().map_err(RelayError::Catalog)?;
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        session_resolution::over_ssh(config, &source, relay::DEFAULT_LIST_BUDGET)
            .map(discovered_resolution)
            .map_err(CommandError::from)
    })
    .await
    .map_err(|error| CommandError {
        code: "session_resolution_join_failed".into(),
        message: error.to_string(),
    })?
}

/// The newest messages of an agent session on a server, asked of the server
/// itself over this phone's SSH connection (#384), so Chat needs no computer.
///
/// The attach key, not the list key: a key pinned to `--list` answers nothing
/// but a listing.
#[tauri::command]
async fn ssh_conversation_transcript(
    app: AppHandle,
    server_id: String,
    session: RemoteSession,
    limit: Option<u32>,
    after: Option<dure_hub_protocol::conversation::ConversationCursor>,
) -> Result<dure_hub_protocol::conversation::HubConversationTranscriptResult, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        server_conversation::transcript(config, &session, limit, after)
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_conversation_join_failed".into(),
        message: error.to_string(),
    })?
}

/// Follow the transcript of an agent session on a server while its chat is
/// shown and the agent works, asked of the server itself over this phone's
/// SSH connection (#2006): one exec channel whose documents are the answers a
/// transcript request would get, each read on from the one before, from
/// `after`. Answers once the stream opened, with the id `hub_unwatch` stops
/// it by; each answer, then `ended`, arrive on `channel`. The attach key, as
/// for the transcript.
#[tauri::command]
async fn ssh_conversation_follow(
    app: AppHandle,
    server_id: String,
    session: RemoteSession,
    limit: Option<u32>,
    after: Option<dure_hub_protocol::conversation::ConversationCursor>,
    channel: tauri::ipc::Channel<server_follow::FollowNotice>,
) -> Result<u64, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    server_follow::hold(
        app,
        move |notice| channel.send(notice).is_ok(),
        Box::new(move |opened, each| {
            let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
            let config =
                relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
            server_conversation::follow(
                config,
                &session,
                limit,
                after,
                |interrupt| opened(server_follow::stop_channel(interrupt)),
                each,
            )
        }),
    )
    .await
}

/// The images of one message a server's transcript answer named, asked of
/// the server itself over this phone's SSH connection, from the conversation
/// that answer was from (#951), or with `attached` its pictures attached as
/// files (#1749): each answer by its place or line. The attach key, as for
/// the transcript.
#[tauri::command]
async fn ssh_conversation_images(
    app: AppHandle,
    server_id: String,
    session: RemoteSession,
    conversation_id: String,
    record: u64,
    attached: Option<bool>,
) -> Result<Vec<dure_hub_protocol::conversation::AttachedPictureAnswer>, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        if attached == Some(true) {
            server_conversation::attachments(config, &session, conversation_id, record)
        } else {
            server_conversation::images(config, &session, conversation_id, record)
        }
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_conversation_join_failed".into(),
        message: error.to_string(),
    })?
}

/// Type one prompt into an agent on a server through its Host's admission,
/// over this phone's SSH connection (#384): at an idle prompt, and during a
/// turn too where the provider's prompt takes typed input
/// (`accepts_input_while_working`, #2007). A refusal is an answer; an error
/// means nothing was written.
#[tauri::command]
async fn ssh_agent_prompt(
    app: AppHandle,
    server_id: String,
    session: RemoteSession,
    text: String,
    expected_terminal_epoch: String,
    expected_conversation_id: Option<String>,
    accepts_input_while_working: bool,
) -> Result<server_conversation::ServerAgentPromptResult, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        server_conversation::prompt(
            config,
            &session,
            &text,
            &expected_terminal_epoch,
            expected_conversation_id.as_deref(),
            accepts_input_while_working,
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_agent_prompt_join_failed".into(),
        message: error.to_string(),
    })?
}

#[tauri::command]
async fn resolve_hub_session_successor(
    app: AppHandle,
    hub_id: String,
    box_id: String,
    session: RemoteSession,
) -> Result<SessionResolution<DiscoveredSession>, CommandError> {
    let entry = hub_target(&app, &hub_id)?;
    let source = session.fence().map_err(RelayError::Catalog)?;
    tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::resolve_session_successor(
            relay,
            &entry.fingerprint,
            &entry.token,
            &box_id,
            &source,
        )
        .map(discovered_resolution)
        .map_err(|error| CommandError {
            code: error.code().to_string(),
            message: error.to_string(),
        })
    })
    .await
    .map_err(|error| CommandError {
        code: "session_resolution_join_failed".into(),
        message: error.to_string(),
    })?
}

/// Asks every server, directly, and reports on every one it asks.
///
/// This is the screen the goal is written in terms of: one list of sessions
/// across every machine, each labelled with the machine it lives on, built by
/// this device talking to those machines — no laptop in the path, no index, no
/// broker. See [`census`] for what the bounds are for,
/// [`census::CensusMemory`] for the servers it does not dial again at once, and
/// [`census::HubCoverage`] for those a paired computer is already listing.
#[tauri::command]
async fn take_session_census(app: AppHandle) -> Result<Vec<ServerReport>, CommandError> {
    // A server a paired computer is already listing for this phone comes from
    // that computer; the census does not dial it too.
    let servers = server_store::load(&store_path(&app)?)?;
    let hubs = hub_store::read_file(&hub_store_path(&app)?).unwrap_or_default();
    let targets: Vec<CensusTarget> = {
        let coverage = app.state::<census::HubCoverage>();
        servers
            .servers
            .iter()
            .filter(|entry| !coverage.covers(entry))
            .map(|entry| CensusTarget {
                server_id: entry.id.clone(),
                server_label: servers.display_label(entry, &hubs.hubs).text,
            })
            .collect()
    };
    let keys = key_root(&app)?;
    let servers = servers.servers;

    tauri::async_runtime::spawn_blocking(move || {
        let memory = app.state::<census::CensusMemory>();
        memory.on_networks(networks::current());
        census::take_census(
            &targets,
            census::MAX_PARALLEL_SERVERS,
            census::CENSUS_BUDGET,
            |target, left| {
                let Some(entry) = servers.iter().find(|entry| entry.id == target.server_id) else {
                    // Unreachable: the targets are built from this same list.
                    // Reported rather than panicked, because a panic inside a
                    // worker thread on a phone loses the whole census, and the
                    // one thing this module promises is that no server goes
                    // missing from the report.
                    return ProbeOutcome::NotConfigured {
                        code: "server_not_found".to_string(),
                        detail: target.server_label.clone(),
                    };
                };
                memory.ask(&relay_target(entry).address(), || {
                    probe_server(&keys, entry, left)
                })
            },
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "census_join_failed".to_string(),
        message: error.to_string(),
    })
}

/// The person just dialed this server themselves. Whatever it answered, that
/// is newer than a census miss, so the next census dials it again.
fn census_dial_again(app: &AppHandle, target: &RelayTarget) {
    app.state::<census::CensusMemory>()
        .forget(&target.address());
}

/// One server's listing, classified, inside the census's `left` and its
/// shorter connect bound.
fn probe_server(keys: &std::path::Path, entry: &ServerEntry, left: Duration) -> census::Dialed {
    let key = match identity_store::load(keys, &entry.id, KeyRole::List) {
        Ok(key) => key,
        // A missing key is the phone's problem, not the server's, and it is
        // reported as such rather than as an unreachable box.
        Err(error) => {
            let projected = CommandError::from(error);
            return census::Dialed::answered(ProbeOutcome::NotConfigured {
                code: projected.code,
                detail: projected.message,
            });
        }
    };
    let listing = relay::ssh_config(&relay_target(entry), key, None, relay::gateway_command())
        .and_then(|mut config| {
            config.connect_timeout = census::CONNECT_TIMEOUT;
            relay::list_sessions_within(config, relay::DEFAULT_LIST_BUDGET.min(left))
        });
    match listing {
        Ok(listing) => census::Dialed::answered(ProbeOutcome::Listed {
            sessions: catalog::worth_listing(listing.sessions),
            forced_command_applied: listing.forced_command_applied,
        }),
        Err(error) => census::Dialed::failed(&error, left),
    }
}

/// 스캔한 텍스트가 어느 페어링 흐름인지.
///
/// 화면이 코드 입력을 띄울지 정하는 데 쓴다. 여기서 열지 않는 이유: v2를 열려면
/// 코드가 필요하고, 코드를 묻기 전에 어느 흐름인지 알아야 한다.
#[tauri::command]
fn pairing_flow_for(scanned: String) -> &'static str {
    // 허브 QR 을 먼저 본다. 이름공간(`dure-hub:`)으로 판별하므로 판이 올라가도
    // 여기는 그대로다 — 판을 못 읽는 것은 `decode` 가 "앱이 낡았습니다" 로
    // 말한다. 여기서 판까지 보면 그 문장이 "SSH 페어링" 으로 잘못 갈린다.
    if dure_hub_protocol::offer::is_hub_offer(&scanned) {
        "hub"
    } else if offline_pairing::is_offline_payload(&scanned) {
        "offline"
    } else if is_web_link(&scanned) {
        // 노트북의 1단계는 **앱 설치 페이지**를 QR 로 그린다. 앱을 이미 깐
        // 사람이 그것을 이 스캐너에 대면, 여기서 갈리지 않는 한 SSH 해독기까지
        // 내려가 "hmux 페어링 코드가 아닙니다" 로 끝난다 — 맞는 말이지만
        // 무엇을 해야 하는지는 말하지 않는다(2026-09-04 사용자 보고).
        "link"
    } else {
        "online"
    }
}

/// 사람이 브라우저에 넣을 주소인지.
///
/// 스킴만 본다. 이 판단이 하는 일은 화면이 "이건 페어링 코드가 아니라 설치
/// 페이지" 라고 말할 수 있게 하는 것뿐이고, 그 문장은 주소가 정확히 무엇을
/// 가리키는지와 무관하게 맞다.
fn is_web_link(scanned: &str) -> bool {
    let text = scanned.trim();
    text.starts_with("https://") || text.starts_with("http://")
}

/// 사용자가 입력한 코드가 코드가 될 수 있는지, 64MiB 유도를 걸기 전에.
///
/// 정규화한 값을 돌려주므로 화면이 그것을 보여줄 수도 있다 — `k7f2-q0`을 치면
/// `K7F2Q0`이 되는 것을 눈으로 확인하는 편이, 왜 통과했는지 모르는 것보다 낫다.
#[tauri::command]
fn pairing_code_normalize(typed: String) -> Option<String> {
    offline_pairing::normalize_code(&typed)
}

/// 코드 길이. 화면이 입력 칸을 그린다.
#[tauri::command]
fn pairing_code_length() -> usize {
    offline_pairing::code_length()
}

/// v2 QR과 코드로 페어링을 끝낸다. 어떤 소켓도 열지 않는다.
///
/// `spawn_blocking`인 이유: Argon2id가 64MiB를 쓰며 0.2초쯤 돈다. 그 동안 UI
/// 스레드를 잡으면 사용자에게는 앱이 멈춘 것으로 보인다.
#[tauri::command]
async fn pair_offline(
    app: AppHandle,
    scanned: String,
    code: String,
) -> Result<PairingOutcome, CommandError> {
    let generation = device_reset::current_generation();
    // 유도를 걸기 전에 코드 모양을 본다. 아니면 오타 하나에 0.2초를 쓰고
    // "코드가 맞지 않습니다"를 받는데, 사용자는 코드를 다시 읽는 대신 QR을
    // 다시 스캔하게 된다.
    if offline_pairing::normalize_code(&code).is_none() {
        return Err(CommandError {
            code: "pair_code_malformed".to_string(),
            message: format!(
                "코드는 {}글자입니다 — 노트북 화면의 글자를 다시 확인하세요",
                offline_pairing::code_length()
            ),
        });
    }

    let keys = key_root(&app)?;
    let store = store_path(&app)?;
    let (plan, _seed) = tauri::async_runtime::spawn_blocking(move || {
        let _guard = device_reset::mutation_guard(generation)?;
        offline_pairing::complete(&scanned, &code, &keys, &store).map_err(CommandError::from)
    })
    .await
    .map_err(|error| CommandError {
        code: "pair_offline_join_failed".to_string(),
        message: error.to_string(),
    })??;

    let listing = listing(&app)?;
    let adopted_ids: Vec<String> = plan.adopt.iter().map(|entry| entry.id.clone()).collect();
    Ok(PairingOutcome {
        adopted: listing
            .servers
            .into_iter()
            .filter(|row| adopted_ids.contains(&row.entry.id))
            .collect(),
        refused: plan
            .refused
            .into_iter()
            .map(|host| RefusedHost {
                label: host.label,
                host: host.host,
                // v1 의 `RefusedHost` 에는 포트가 있는데 v2 에서 거부된 항목은
                // 포트가 못 믿을 값일 수 있다(0 인 것이 거부 이유일 수도 있다).
                // 0 을 넣고 화면은 이유 문장을 보여준다.
                port: 0,
                detail: host.detail,
            })
            .collect(),
        // v2 는 노트북이 기기 기록을 갖고 있고 폰은 그 id 를 받지 않는다.
        // `hmux pair revoke` 는 노트북에서 이름으로 고른다.
        device_id: String::new(),
        key_algorithm: device_key::DEVICE_KEY_ALGORITHM,
    })
}

/// 화면이 분기할 수 있는 안정된 코드.
///
/// "코드가 틀렸다"와 "이 QR 이 v2 가 아니다"는 사용자가 할 일이 다르다 — 전자는
/// 여섯 글자를 다시 읽는 것이고 후자는 노트북에서 다른 명령을 쓰는 것이다.
fn offline_pairing_code(error: &hmux_client::offline_pairing::OfflinePairingError) -> &'static str {
    use hmux_client::offline_pairing::OfflinePairingError as Error;
    match error {
        Error::NotThisScheme => "pair_not_offline_qr",
        Error::Malformed(_) => "pair_payload_malformed",
        Error::WrongCodeOrTampered => "pair_code_rejected",
        Error::MalformedContents(_) => "pair_contents_unusable",
    }
}

/// A server the laptop reported on that this device will not dial.
///
/// Reported, never omitted. A server that silently disappears reads exactly like
/// a server that does not exist, and the machine the owner came to the desk for
/// is the one that will have failed.
#[derive(Debug, Serialize)]
pub struct RefusedHost {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub detail: String,
}

/// What one pairing produced.
#[derive(Debug, Serialize)]
pub struct PairingOutcome {
    /// The laptop's own record id for this device, which is what
    /// `hmux pair revoke` takes.
    pub device_id: String,
    /// The servers now in this device's own list, key installed.
    pub adopted: Vec<ServerRow>,
    /// Every server the laptop named and this device cannot use.
    pub refused: Vec<RefusedHost>,
    /// What the device key actually is, so the screen can say it plainly
    /// instead of implying an enclave.
    pub key_algorithm: &'static str,
}

/// A scanned hub QR read **without connecting**.
///
/// This is what the confirm screen (Figma 2865:77049) shows, and needing the
/// fingerprint *before* connecting is why this command exists at all:
/// [`hub_probe`] connects and then saves, so a confirm screen drawn from its
/// result would appear after the connection it is meant to authorise. On a path
/// with no certificate authority, the whole of trust starts at that one
/// comparison of two screens at the desk — a comparison that happens after the
/// connection protects nothing.
///
/// The token is not sent out. The screen has no use for it, and what never
/// leaves is always easier to take back than what does.
#[derive(Debug, Serialize)]
pub struct HubOfferPreview {
    pub box_label: String,
    pub endpoint: String,
    pub fingerprint: String,
    /// Whether the QR carried a relay address. Without one this phone only
    /// reaches the computer on the same network.
    pub relay_offered: bool,
    /// For a full Host's own hub (#2247), the account the phone reaches
    /// there, which the confirm screen names. None for a computer.
    pub account: Option<dure_hub_protocol::offer::HostMachine>,
}

#[tauri::command]
fn hub_preview(scanned: String) -> Result<HubOfferPreview, CommandError> {
    let offer = dure_hub_protocol::offer::decode(&scanned)?;
    Ok(HubOfferPreview {
        box_label: offer.box_label,
        endpoint: offer.endpoint,
        fingerprint: offer.fingerprint,
        relay_offered: offer.relay_endpoint.is_some(),
        account: offer.host.machine,
    })
}

/// Pairs with the computer whose code was scanned, and returns its session
/// list. [`hub_pairing`] says what each kind of code takes and when the
/// computer is saved. From then on [`hub_open`] goes the same way without a
/// scan, and [`hub_list`] lists it.
#[tauri::command]
async fn hub_probe(
    app: AppHandle,
    scanned: String,
    device_label: String,
) -> Result<HubProbe, CommandError> {
    let asked = std::time::Instant::now();
    let generation = device_reset::current_generation();
    let offer = dure_hub_protocol::offer::decode(&scanned)?;
    // 붙는 것은 블로킹이다. 여기서 그대로 돌면 webview 가 그동안 멈춘다.
    let path = hub_store_path(&app)?;
    let label = device_label.clone();
    let keys = key_root(&app).ok();
    let (mut probe, direct_pairing_payload) = tauri::async_runtime::spawn_blocking(move || {
        hub_pairing::pair(
            &offer,
            &label,
            &path,
            || Ok(device_reset::mutation_guard(generation)?),
            || keys.as_deref().and_then(server_key::public_key),
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })??;

    {
        let _guard = device_reset::mutation_guard(generation)?;
        remember_layout(&mut probe, || layout_store_path(&app));
    }
    app.state::<census::HubCoverage>().answered(
        &probe.id,
        asked,
        probe.covered.clone(),
        probe.account.as_ref(),
    );
    if let Some(payload) = direct_pairing_payload {
        let attempt = PairFromScanAttempt {
            scanned: payload,
            device_label,
            granted_by: Some(probe.id.clone()),
            generation,
        };
        match pair_from_scan_attempt(app.clone(), attempt).await {
            Ok(outcome) => probe.direct_pairing = Some(outcome),
            Err(error) => probe.direct_pairing_error = Some(error),
        }
    }
    if let Ok(path) = hub_store_path(&app) {
        if let Ok(_guard) = device_reset::mutation_guard(generation) {
            if let Ok(document) = hub_store::load(&path) {
                let named_boxes = hub_store::named_box_labels(&document);
                rename_servers_from_boxes(&app, &mut probe, &named_boxes);
            }
        }
    }
    Ok(probe)
}

/// 저장된 컴퓨터 하나로 다시 붙는다. 재스캔 없이.
#[tauri::command]
async fn hub_open(app: AppHandle, id: String) -> Result<HubProbe, CommandError> {
    let asked = std::time::Instant::now();
    let opened = open_hub(&app, &id).await;
    // What this computer lists is what the census leaves to it; one that did
    // not answer leaves its servers to the census ([`census::HubCoverage`]).
    let coverage = app.state::<census::HubCoverage>();
    match &opened {
        Ok(probe) => coverage.answered(&id, asked, probe.covered.clone(), probe.account.as_ref()),
        Err(_) => coverage.failed(&id, asked),
    }
    opened
}

async fn open_hub(app: &AppHandle, id: &str) -> Result<HubProbe, CommandError> {
    let app = app.clone();
    let id = id.to_string();
    let generation = device_reset::current_generation();
    let (entry, read) = {
        let _guard = device_reset::mutation_guard(generation)?;
        let entry = hub_target(&app, &id)?;
        let read = work_catalog::WORK.begin(&id, &entry.token, entry.account.as_ref());
        (entry, read)
    };
    let asked_with = entry.token.clone();

    let (mut probe, read, held, entry) = match tauri::async_runtime::spawn_blocking(move || {
        let (ack, held) = read
            .fetch(|request| {
                hub_client::fetch_catalog_with(
                    catalog_relay(&entry),
                    &entry.fingerprint,
                    &entry.token,
                    request,
                )
            })
            .map_err(|error| hub_conversation::client_error(&error))?;
        Ok::<_, CommandError>((
            probe_for(&entry, ack, &held.catalog),
            read,
            std::sync::Arc::new(held),
            entry,
        ))
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })? {
        Ok(probe) => probe,
        Err(refusal) => {
            // 컴퓨터가 이 기기를 취소했다. 이것만은 네트워크 실패가 아니라
            // 답이다 — 저쪽은 이 기기를 모른다고 말했고, 그 말이 사실이면 그
            // 컴퓨터가 준 것들은 전부 죽은 자물쇠다. 지우지 않으면 폰은 열리지
            // 않는 서버 목록을 계속 들고 있고, 사용자가 보는 것은 "지웠는데도
            // 남아 있는 화면" 이다.
            if unpair::takes_back_grant(&refusal.code) {
                let _guard = device_reset::mutation_guard(generation)?;
                unpair::take_back_grant(&pairing_stores(&app)?, &id, &asked_with)?;
            } else {
                remember_failed_read(&app, &id, &refusal.code, generation);
            }
            return Err(refusal);
        }
    };

    let guard = device_reset::mutation_guard(generation)?;
    let newest = read.keep(held.clone(), || {
        remember_layout(&mut probe, || layout_store_path(&app));
        probe.layout_note.is_none()
    });
    // Even an overtaken answer can be shown, but only the latest can change access.
    let direct = held
        .catalog
        .direct_hosts
        .as_deref()
        .filter(|_| newest && entry.account.is_none())
        .map(|rows| (asked_with.as_str(), rows));
    remember_catalog_locked(&app, &mut probe, direct);
    drop(guard);
    if newest && read.key_due(std::time::Instant::now()) {
        let _sender = tauri::async_runtime::spawn_blocking(move || {
            let guard = || device_reset::mutation_guard(generation);
            let saved = match (hub_store_path(&app), key_root(&app)) {
                (Ok(hubs), Ok(keys)) => {
                    server_key::send(&read, &entry, &hubs, &keys, guard, hub_client::dial)
                }
                _ => false,
            };
            read.key_done(saved, std::time::Instant::now());
        });
    }
    Ok(probe)
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Keeps what a failed read of `id` says of since when nobody is there (#2537).
fn remember_failed_read(
    app: &AppHandle,
    id: &str,
    code: &str,
    generation: device_reset::ConfigGeneration,
) {
    if let Ok(path) = hub_store_path(app) {
        let at_unix_ms = now_unix_ms();
        let guard = || device_reset::mutation_guard(generation);
        hub_store::change(&path, guard, |document| {
            hub_store::note_read_outcome(document, id, Some(code), at_unix_ms)
        });
    }
}

/// Keeps what this computer's catalog says of itself on its entry, for the
/// next push sync, and completes `probe` from there ([`HubProbe::teach`]).
///
/// Best effort, like [`remember_layout`]: the connection already succeeded,
/// and a stale value costs one sync in the older version of push registration,
/// or an alert that comes twice ([`held_hosts`]). The notification service
/// extension reads catalogs too, but never writes here: it runs in its own
/// process, outside the reset guard.
pub(crate) fn remember_catalog(
    app: &AppHandle,
    probe: &mut HubProbe,
    generation: device_reset::ConfigGeneration,
) {
    if let Ok(_guard) = device_reset::mutation_guard(generation) {
        remember_catalog_locked(app, probe, None);
    }
}

fn remember_catalog_locked(
    app: &AppHandle,
    probe: &mut HubProbe,
    direct: Option<(&str, &[dure_hub_protocol::catalog::DirectHost])>,
) {
    let mut named_boxes = Vec::new();
    if let Ok(path) = hub_store_path(app) {
        hub_store::change_locked(&path, |document| {
            let mut changed = probe.teach(document);
            named_boxes = hub_store::named_box_labels(document);
            if let Some((token, rows)) = direct {
                if let (Ok(servers), Ok(keys)) = (store_path(app), key_root(app)) {
                    changed |= direct_hosts::receive(
                        document,
                        &servers,
                        &keys,
                        &probe.id,
                        token,
                        rows,
                        &mut probe.failed_servers,
                    );
                }
            }
            changed
        });
    }
    rename_servers_from_boxes(app, probe, &named_boxes);
}

static HOST_LABELS_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn host_labels_revision() -> u64 {
    HOST_LABELS_REVISION.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn bump_host_labels_revision() -> u64 {
    HOST_LABELS_REVISION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn rename_servers_from_boxes(
    app: &AppHandle,
    probe: &mut HubProbe,
    named_boxes: &[dure_hub_protocol::catalog::HubBox],
) {
    if !named_boxes.is_empty() {
        if let Ok(path) = store_path(app) {
            if server_store::rename_from_boxes(&path, named_boxes).unwrap_or(false) {
                bump_host_labels_revision();
            }
        }
    }
    probe.host_labels_revision = host_labels_revision();
}

/// 세션 하나의 변경 목록. 화면이 그대로 그린다.
#[derive(Debug, Serialize)]
pub struct SourceControlOutcome {
    /// 읽어냈는가. 거짓이면 `files` 는 비어 있고 `detail` 이 이유를 말한다 —
    /// 깨끗한 저장소(빈 목록, 참)와 갈라 두어야 한다.
    pub read: bool,
    /// 노트북이 그 순간 읽은 브랜치. 배치표의 캐시보다 이쪽이 우선이다.
    pub branch: Option<String>,
    pub files: Vec<SourceControlOutcomeFile>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub base_ref: Option<String>,
    pub detail: Option<String>,
    /// 파일 목록을 무엇과 비교한 것인가 — `merge_base` 또는 `head`.
    ///
    /// 위의 앞뒤 수는 **다른 질문**(브랜치의 upstream)에 답한다. 한 화면이 그
    /// 둘을 같은 것처럼 그리면 사용자는 40개 앞선 브랜치를 2개 앞섰다고 읽는다.
    pub comparison: Option<String>,
    /// 저장소 뿌리. 세션 디렉토리보다 위일 수 있다.
    pub root: Option<String>,
    /// 화면이 문장이 아니라 상태로 갈라야 하는 거절의 코드. 특히
    /// `unsupported_protocol_version` — 그건 그 상자의 hmux를 갱신하라는 뜻이다.
    pub code: Option<String>,
    /// 파일 목록을 실제로 물어봤나. 커밋 탭과 PR 탭의 답은 파일을 싣지
    /// 않으므로, 그 빈 목록을 "깨끗하다" 로 읽으면 브랜치 카드가 더러운
    /// 워크트리 위에 "0 changed" 라고 쓴다.
    pub files_read: bool,
    /// 리뷰를 부탁할 만한 사람들. 리뷰어 시트가 물었을 때만 채워진다.
    pub reviewers: Vec<SourceControlReviewer>,
    /// 사람 목록을 실제로 물어봤나. 빈 목록("함께 커밋한 사람이 없다")과
    /// 못 물어본 것을 가른다.
    pub reviewers_read: bool,
    /// 커밋 하나의 메시지 본문. 커밋 상세가 물었을 때만, 본문이 있을 때만 온다.
    pub commit_body: Option<String>,
    /// 이 저장소의 브랜치들. 전환 시트가 물었을 때만 채워진다.
    pub branches: Vec<SourceControlBranch>,
    /// 브랜치를 실제로 물어봤나. `commits_read` 와 같은 이유로 따로 있다.
    pub branches_read: bool,
    /// 기준 브랜치 이후의 커밋들. 커밋 탭이 물었을 때만 채워진다.
    pub commits: Vec<SourceControlCommit>,
    /// 커밋을 실제로 물어봤나. `commits` 가 비어 있어도 참이면 "기준 브랜치
    /// 이후 커밋이 없다" 는 뜻이고, 거짓이면 "못 물어봤다" 는 뜻이다.
    ///
    /// `review_read` 와 같은 이유로 따로 있다 — 빈 목록 하나로 두 사실을
    /// 나르면 base 에 그대로 앉은 워크트리가 "아직 안 보냅니다" 로 보인다.
    pub commits_read: bool,
    /// 이 브랜치에 열린 리뷰. Pull Request 탭이 물었을 때만 본다.
    pub review: Option<SourceControlReview>,
    /// 리뷰를 실제로 물어봤나. `review` 가 없어도 참이면 "아직 없다" 는 뜻이고,
    /// 거짓이면 "못 물어봤다" 는 뜻이다 — 화면이 갈라 그려야 하는 두 사실이다.
    pub review_read: bool,
}

/// 이 브랜치에 열린 리뷰.
#[derive(Debug, Serialize)]
pub struct SourceControlReview {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub url: String,
    pub is_draft: bool,
    pub base_ref: String,
    /// 리뷰가 요청된 사람들의 로그인. 팀은 여기 없다.
    pub requested_reviewers: Vec<String>,
    /// 호스트의 리뷰 판정. 아무도 아직 안 봤으면 빈 문자열이다.
    pub review_decision: String,
    /// 호스트의 체크 요약. 못 물어봤으면 없다 — "체크가 없다" 와 다른 사실이다.
    pub checks: Option<SourceControlChecks>,
}

/// 커밋 하나. 화면이 한 줄로 그린다.
#[derive(Debug, Serialize)]
pub struct SourceControlCommit {
    pub short_sha: String,
    pub subject: String,
    pub author: String,
    pub when: String,
}

/// 파일 하나의 변경. 프로토콜 타입을 그대로 내보내지 않고 여기서 한 번 옮기는
/// 이유는 [`HubPlacement`] 와 같다 — 약속과 화면의 모양은 따로 움직인다.
#[derive(Debug, Serialize)]
pub struct SourceControlOutcomeFile {
    pub path: String,
    pub status: String,
    /// 옮겨진 파일의 원래 경로. `R`/`C` 가 아니면 없다.
    pub old_path: Option<String>,
    /// 이진 파일이면 없다. 0 이 아니다.
    pub added: Option<u32>,
    pub deleted: Option<u32>,
    /// 아직 커밋되지 않은 변경이 있나. `None` 은 거짓이 아니라 **안 물어봤다**
    /// 이다 — 목록은 기준 브랜치와의 비교라 이미 커밋된 파일도 들어 있다.
    pub uncommitted: Option<bool>,
}

/// 세션 하나가 무엇을 바꿔 놓았는지 노트북에 묻는다.
///
/// 다른 hub request와 같은 모양이다 — 블로킹 왕복을 다른 스레드에 두고, 노트북이
/// 거절한 것은 예외가 아니라 결과로 돌려준다. 화면이 닫혀 있어서 못 읽은 것과
/// 네트워크가 끊긴 것은 사용자에게 다른 조치를 뜻한다.
#[tauri::command]
async fn hub_git_status(
    app: AppHandle,
    id: String,
    session_id: String,
    want: Option<String>,
) -> Result<SourceControlOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let request = dure_hub_protocol::hello::HubRequest::GitStatus {
        session_id,
        // 모르는 값은 기본(변경 파일)이다. 화면이 새 탭을 배우기 전에 노트북이
        // 먼저 배우는 순서가 정상이라, 여기서 거절하면 그 순서가 막힌다.
        want: match want.as_deref() {
            Some("commits") => dure_hub_protocol::hello::GitStatusWant::Commits,
            Some("pull_request") => dure_hub_protocol::hello::GitStatusWant::PullRequest,
            Some("branches") => dure_hub_protocol::hello::GitStatusWant::Branches,
            Some("reviewers") => dure_hub_protocol::hello::GitStatusWant::Reviewers,
            _ => dure_hub_protocol::hello::GitStatusWant::Changes,
        },
    };

    // 붙는 것은 블로킹이다. 여기서 그대로 돌면 웹뷰가 그동안 멈춘다.
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_git_status(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;

    Ok(hub_outcome(result))
}

/// 리뷰를 부탁할 수 있는 사람 하나.
#[derive(Debug, Serialize)]
pub struct SourceControlReviewer {
    pub login: String,
    /// 커밋이 들고 있는 이름. 없으면 화면이 로그인만 그린다.
    pub name: String,
}

/// 리뷰의 체크 요약. 시안의 "체크 2/2 통과".
#[derive(Debug, Serialize)]
pub struct SourceControlChecks {
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

/// 브랜치 하나. 전환 시트가 한 줄로 그린다.
#[derive(Debug, Serialize)]
pub struct SourceControlBranch {
    pub name: String,
    pub current: bool,
    /// 다른 워크트리가 쓰고 있으면 그 경로. git 이 두 번째 체크아웃을 거절한다.
    pub checked_out_at: Option<String>,
    pub when: Option<String>,
}

/// 허브가 돌려준 결과를 화면이 그리는 모양으로.
///
/// 읽기와 만들기가 같은 답을 받는다 — 리뷰를 연 뒤에도 화면이 알아야 하는
/// 것은 "지금 이 브랜치의 리뷰" 하나뿐이라, 두 명령이 같은 옮김을 쓴다.
fn hub_outcome(result: dure_hub_protocol::HubGitStatusResult) -> SourceControlOutcome {
    SourceControlOutcome {
        read: result.read,
        branch: result.branch,
        files: result
            .files
            .into_iter()
            .map(|file| SourceControlOutcomeFile {
                path: file.path,
                status: file.status,
                old_path: file.old_path,
                added: file.added,
                deleted: file.deleted,
                uncommitted: file.uncommitted,
            })
            .collect(),
        ahead: result.ahead,
        behind: result.behind,
        base_ref: result.base_ref,
        detail: result.detail,
        files_read: result.files_read,
        // 노트북은 merge-base 기준으로 목록을 만든다(`agent_diff_stat`).
        comparison: Some("merge_base".to_string()),
        root: None,
        commits: result
            .commits
            .into_iter()
            .map(|commit| SourceControlCommit {
                short_sha: commit.short_sha,
                subject: commit.subject,
                author: commit.author,
                when: commit.when,
            })
            .collect(),
        commits_read: result.commits_read,
        review: result.review.map(|review| SourceControlReview {
            number: review.number,
            title: review.title,
            state: review.state,
            url: review.url,
            is_draft: review.is_draft,
            base_ref: review.base_ref,
            requested_reviewers: review.requested_reviewers,
            review_decision: review.review_decision,
            checks: review.checks.map(|checks| SourceControlChecks {
                total: checks.total,
                passed: checks.passed,
                failed: checks.failed,
                pending: checks.pending,
            }),
        }),
        review_read: result.review_read,
        commit_body: result.commit_body,
        reviewers: result
            .reviewers
            .into_iter()
            .map(|reviewer| SourceControlReviewer {
                login: reviewer.login,
                name: reviewer.name,
            })
            .collect(),
        reviewers_read: result.reviewers_read,
        branches: result
            .branches
            .into_iter()
            .map(|branch| SourceControlBranch {
                name: branch.name,
                current: branch.current,
                checked_out_at: branch.checked_out_at,
                when: branch.when,
            })
            .collect(),
        branches_read: result.branches_read,
        // 거절의 종류. 화면이 문장이 아니라 이 값으로 분기한다 — 특히
        // `session_elsewhere` 는 포기가 아니라 "그 상자에 직접 물어라" 다.
        code: result.code,
    }
}

/// 이 브랜치에 리뷰를 열어 달라고 노트북에 부탁한다.
///
/// 폰이 일으키는 유일한 **바깥으로 나가는** 일이다. 값 셋만 보내고, 저장소와
/// 브랜치와 argv 는 전부 노트북이 정한다.
#[tauri::command]
async fn hub_create_pull_request(
    app: AppHandle,
    id: String,
    session_id: String,
    title: String,
    body: String,
    draft: bool,
) -> Result<SourceControlOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let request = dure_hub_protocol::hello::HubRequest::CreatePullRequest {
        session_id,
        title,
        body,
        draft,
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_git_status(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_create_pull_request".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(hub_outcome(result))
}

#[derive(Debug, Serialize)]
pub struct FolderBrowserOutcome {
    pub ok: bool,
    pub path: Option<String>,
    pub entries: Vec<FolderBrowserEntry>,
    pub detail: Option<String>,
    pub code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FolderBrowserEntry {
    pub name: String,
    pub path: String,
}

async fn folder_browser_request(
    app: AppHandle,
    id: String,
    request: dure_hub_protocol::hello::HubRequest,
) -> Result<FolderBrowserOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_folder_browser(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(FolderBrowserOutcome {
        ok: result.ok,
        path: result.path,
        entries: result
            .entries
            .into_iter()
            .map(|entry| FolderBrowserEntry {
                name: entry.name,
                path: entry.path,
            })
            .collect(),
        detail: result.detail,
        code: result.code,
    })
}

#[tauri::command]
async fn hub_browse_folder(
    app: AppHandle,
    id: String,
    path: Option<String>,
) -> Result<FolderBrowserOutcome, CommandError> {
    folder_browser_request(
        app,
        id,
        dure_hub_protocol::hello::HubRequest::BrowseFolder { path },
    )
    .await
}

#[tauri::command]
async fn hub_create_folder(
    app: AppHandle,
    id: String,
    parent: String,
    name: String,
) -> Result<FolderBrowserOutcome, CommandError> {
    folder_browser_request(
        app,
        id,
        dure_hub_protocol::hello::HubRequest::CreateFolder { parent, name },
    )
    .await
}

/// One session's provider account, as the paired computer's selector sees it.
///
/// A refusal is a result, not an exception — `code` is what the sheet branches
/// on. Transport failures stay errors, as for every other hub request.
#[derive(Debug, Serialize)]
pub struct SessionAccountOutcome {
    pub outcome: dure_hub_protocol::session_account::SessionAccountOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub accounts: Vec<dure_hub_protocol::session_account::SessionAccountChoice>,
    pub detail: Option<String>,
    pub code: Option<String>,
}

impl From<dure_hub_protocol::session_account::HubSessionAccountResult> for SessionAccountOutcome {
    fn from(result: dure_hub_protocol::session_account::HubSessionAccountResult) -> Self {
        Self {
            outcome: result.outcome,
            session_id: result.session_id,
            accounts: result.accounts,
            detail: result.detail,
            code: result.code,
        }
    }
}

async fn session_account_request(
    app: AppHandle,
    id: String,
    request: dure_hub_protocol::hello::HubRequest,
) -> Result<SessionAccountOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_session_account(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(result.into())
}

/// The account sheet opened: which account the session runs on, the others it
/// could move to, and the usage the computer's selector shows for each.
#[tauri::command]
async fn hub_session_accounts(
    app: AppHandle,
    id: String,
    session_id: String,
) -> Result<SessionAccountOutcome, CommandError> {
    session_account_request(
        app,
        id,
        dure_hub_protocol::hello::HubRequest::SessionAccountsV1 { session_id },
    )
    .await
}

/// A confirmed account switch. `action_id` names the press, from the screen,
/// so a retry after a lost answer reaches the same switch.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchSessionAccountInput {
    session_id: String,
    action_id: String,
    account_id: Option<String>,
    confirm_restart: bool,
    #[serde(default)]
    confirm_outside_project: Option<dure_hub_protocol::session_account::OutsideProjectConfirm>,
}

#[tauri::command]
async fn hub_switch_session_account(
    app: AppHandle,
    id: String,
    input: SwitchSessionAccountInput,
) -> Result<SessionAccountOutcome, CommandError> {
    let SwitchSessionAccountInput {
        session_id,
        action_id,
        account_id,
        confirm_restart,
        confirm_outside_project,
    } = input;
    session_account_request(
        app,
        id,
        dure_hub_protocol::hello::HubRequest::SwitchSessionAccountV1 {
            session_id,
            action_id,
            account_id,
            confirm_restart,
            confirm_outside_project,
        },
    )
    .await
}

/// What the phone asks about another provider for an agent (#2857): the read, a
/// confirmed move, or the Cancel of exactly the move that waits. No permission
/// mode and no consent: the computer decides those as it does for itself.
#[derive(serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ProviderMoveInput {
    Read {
        session_id: String,
    },
    Move {
        session_id: String,
        action_id: String,
        agent_id: String,
        from_provider: String,
        to_provider: String,
        account_id: Option<String>,
    },
    Cancel {
        session_id: String,
        action_id: String,
        agent_id: String,
        change_id: String,
    },
}

impl From<ProviderMoveInput> for dure_hub_protocol::hello::HubRequest {
    fn from(input: ProviderMoveInput) -> Self {
        match input {
            ProviderMoveInput::Read { session_id } => Self::ProviderMovesV1 { session_id },
            ProviderMoveInput::Move {
                session_id,
                action_id,
                agent_id,
                from_provider,
                to_provider,
                account_id,
            } => Self::MoveToProviderV1 {
                session_id,
                action_id,
                agent_id,
                from_provider,
                to_provider,
                account_id,
            },
            ProviderMoveInput::Cancel {
                session_id,
                action_id,
                agent_id,
                change_id,
            } => Self::CancelProviderMoveV1 {
                session_id,
                action_id,
                agent_id,
                change_id,
            },
        }
    }
}

/// The computer's answer goes to the screen as it came: a refusal is a result.
#[tauri::command]
async fn hub_provider_move(
    app: AppHandle,
    id: String,
    input: ProviderMoveInput,
) -> Result<dure_hub_protocol::provider_move::HubProviderMoveResult, CommandError> {
    let entry = hub_target(&app, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_provider_move(relay, &entry.fingerprint, &entry.token, input.into())
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })
}

/// The computer's answer to a read mark. A refusal is a result, not an
/// exception: `code` is what the phone branches on.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentReadOutcome {
    pub applied: bool,
    /// The count's mark as the computer holds it now.
    pub read_through: Option<u64>,
    pub code: Option<dure_hub_protocol::agent_read::AgentReadRefusal>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkAgentReadInput {
    /// The row's agent.
    agent_id: String,
    /// The count the row's `presentation.read` names.
    terminal_epoch: String,
    read_through: u64,
}

/// Raise an agent's read mark on the paired computer, where its row says
/// `mark_read`: the person read its results here (#2056).
#[tauri::command]
async fn hub_mark_agent_read(
    app: AppHandle,
    id: String,
    input: MarkAgentReadInput,
) -> Result<AgentReadOutcome, CommandError> {
    let MarkAgentReadInput {
        agent_id,
        terminal_epoch,
        read_through,
    } = input;
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_agent_read(
            relay,
            &entry.fingerprint,
            &entry.token,
            dure_hub_protocol::hello::HubRequest::MarkAgentReadV1 {
                agent_id,
                terminal_epoch,
                read_through,
            },
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(AgentReadOutcome {
        applied: result.applied,
        read_through: result.read_through,
        code: result.code,
    })
}

/// The computer's answer to a choice for an agent that goes on after a fault.
#[derive(Debug, Serialize)]
pub struct FaultChoiceAnswer {
    pub outcome: dure_hub_protocol::fault_choice::FaultChoiceOutcome,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettleFaultInput {
    attempt_id: String,
    go_on: bool,
}

/// Make an agent that waits after a passing fault go on now, or leave it
/// stopped, where its row's `presentation.recoveryFault` names the attempt
/// (#4529).
#[tauri::command]
async fn hub_settle_fault(
    app: AppHandle,
    id: String,
    input: SettleFaultInput,
) -> Result<FaultChoiceAnswer, CommandError> {
    let SettleFaultInput { attempt_id, go_on } = input;
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_fault_choice(
            relay,
            &entry.fingerprint,
            &entry.token,
            dure_hub_protocol::hello::HubRequest::SettleFaultV1 { attempt_id, go_on },
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(FaultChoiceAnswer {
        outcome: result.outcome,
    })
}

/// The computer's answer to dismissing an unfinished-agent notice ("It's fine").
#[derive(Debug, Serialize)]
pub struct DismissUnfinishedAnswer {
    pub outcome: dure_hub_protocol::agent_unfinished::DismissUnfinishedOutcome,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DismissUnfinishedInput {
    agent_id: String,
    episode: String,
}

/// Dismiss an unfinished-agent notice for its current episode on the paired
/// computer (`DismissUnfinishedV1`, #4859).
#[tauri::command]
async fn hub_dismiss_unfinished(
    app: AppHandle,
    id: String,
    input: DismissUnfinishedInput,
) -> Result<DismissUnfinishedAnswer, CommandError> {
    let DismissUnfinishedInput { agent_id, episode } = input;
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_dismiss_unfinished(
            relay,
            &entry.fingerprint,
            &entry.token,
            dure_hub_protocol::hello::HubRequest::DismissUnfinishedV1 { agent_id, episode },
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(DismissUnfinishedAnswer {
        outcome: result.outcome,
    })
}

/// The computer's answer to a setting change. A refusal is a result, not an
/// exception: `code` is what the phone branches on.
#[derive(Debug, Serialize)]
pub struct AgentSettingOutcome {
    pub applied: bool,
    pub detail: Option<String>,
    pub code: Option<dure_hub_protocol::agent_setting::AgentSettingRefusal>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetAgentSettingInput {
    /// The row's `presentation.agentId`.
    agent_id: String,
    setting: dure_hub_protocol::agent_setting::AgentSetting,
}

/// Change one setting of an agent on the paired computer, where its row's
/// `presentation.agentSettings` lists the kind.
#[tauri::command]
async fn hub_set_agent_setting(
    app: AppHandle,
    id: String,
    input: SetAgentSettingInput,
) -> Result<AgentSettingOutcome, CommandError> {
    let SetAgentSettingInput { agent_id, setting } = input;
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_agent_setting(
            relay,
            &entry.fingerprint,
            &entry.token,
            dure_hub_protocol::hello::HubRequest::SetAgentSettingV1 { agent_id, setting },
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(AgentSettingOutcome {
        applied: result.applied,
        detail: result.detail,
        code: result.code,
    })
}

/// The computer's answer to an agent removal request. A refusal is a result,
/// not an exception: `code` is what the phone branches on.
#[derive(Debug, Serialize)]
pub struct AgentRemoveOutcome {
    pub removed: bool,
    pub detail: Option<String>,
    pub code: Option<dure_hub_protocol::agent_remove::AgentRemoveRefusal>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveAgentInput {
    agent_id: String,
    action_id: String,
}

/// Stop and remove an agent on the paired computer while preserving its
/// workspace and history, where its row's `presentation.removable` is true.
#[tauri::command]
async fn hub_remove_agent(
    app: AppHandle,
    id: String,
    input: RemoveAgentInput,
) -> Result<AgentRemoveOutcome, CommandError> {
    let RemoveAgentInput {
        agent_id,
        action_id,
    } = input;
    let entry = hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_agent_remove(
            relay,
            &entry.fingerprint,
            &entry.token,
            dure_hub_protocol::hello::HubRequest::RemoveAgentV1 {
                agent_id,
                action_id,
            },
        )
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(AgentRemoveOutcome {
        removed: result.removed,
        detail: result.detail,
        code: result.code,
    })
}

/// 세션 하나가 무엇을 바꿔 놓았는지 그 상자에 직접 묻는다.
///
/// [`hub_git_status`] 와 같은 질문에 대한 두 번째 답이다. 짝지은 노트북이 그
/// 세션을 아는 경우가 아니면 — SSH 로만 닿는 상자가 그렇다 — 물어볼 곳은 그
/// 상자 자신뿐이다. 페어링 키는 `command="…",restrict` 라 거기서 명령을 돌릴 수
/// 없고, 돌릴 수 있어서도 안 된다: 게이트웨이의 타입 있는 문서 하나로만 묻는다.
///
/// 거절은 예외가 아니라 결과다. 특히 그 상자의 `hmux` 가 이 질문을 모르는 경우가
/// 정상 경로에 있고, 그건 사용자가 할 일이 있는 상태(그 상자를 갱신)라
/// `code` 로 갈라 준다.
#[tauri::command]
async fn ssh_git_status(
    app: AppHandle,
    server_id: String,
    session_id: String,
    workspace_id: String,
    want: Option<String>,
) -> Result<SourceControlOutcome, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    let request_id = format!("scm-{}", entry.id);
    // 모르는 낱말은 변경 탭이다. 화면이 새 탭을 붙이고 여기를 안 고치면 그
    // 탭은 다른 탭의 답을 그리게 되는데, 그건 빈 화면보다 나쁘다 — 하지만
    // 여기서 거절하면 낡은 화면이 아무것도 못 읽는다. 낱말은 닫힌 집합이라
    // 새 낱말은 이 표에 같이 들어온다.
    let want = match want.as_deref() {
        Some("commits") => source_control::Want::Commits,
        Some("pull_request") => source_control::Want::PullRequest,
        _ => source_control::Want::Changes,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::List)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        let answered = relay::source_control_status_within(
            config,
            &request_id,
            &session_id,
            &workspace_id,
            want,
            relay::DEFAULT_SOURCE_CONTROL_BUDGET,
        );
        Ok(source_control_outcome(answered))
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_git_status".to_string(),
        message: error.to_string(),
    })?
}

/// 한 번의 생성이 쓸 임의 토큰.
///
/// 시계나 카운터가 아니라 난수인 이유: 이 토큰에서 나온 `request_id` 와
/// `bridge_nonce` 가 영수증이 **이 요청의 것인지** 가르는 값이다. 예측 가능한
/// 값이면 같은 상자에서 동시에 만든 두 세션이 서로의 영수증을 받아들일 수 있고,
/// 그건 남의 세션에 붙는 길이 된다.
fn create_token() -> Result<String, CommandError> {
    let mut bytes = [0u8; 12];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|error| CommandError {
            code: "create_token_unavailable".to_string(),
            message: format!("기기의 난수 생성기를 쓸 수 없습니다: {error}"),
        })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 그 상자에서 방금 시작한 세션.
///
/// 실패도 결과다 — 가장 흔한 실패가 "이 키로는 만들 수 없다"이고, 그건 상자의
/// `authorized_keys`에서 사람이 켜야 하는 상태다. 그래서 `code`로 갈라 주고
/// 문장은 상자가 쓴 그대로 싣는다(어느 플래그를 켜야 하는지 그 문장이 말한다).
#[derive(Debug, Serialize)]
pub struct CreatedSessionOutcome {
    pub started: bool,
    /// 만들어진 세션. 화면은 이걸로 곧장 붙는다 — fence 요소가 다 들어 있다.
    pub session: Option<catalog::RemoteSession>,
    pub code: Option<String>,
    pub detail: Option<String>,
}

/// 이 상자에서 세션 하나를 시작한다.
///
/// # 왜 노트북 없이 되는가
///
/// 폰은 이 상자에 SSH로 직접 닿는다. 지금까지 시작만은 노트북을 거쳤는데, 그건
/// 게이트웨이가 강제 명령 키의 생성 요청을 거절했기 때문이다. 운영자가 그 줄에
/// `--allow-create`를 켜면 이 경로가 열린다. 켜지 않은 상자는 전과 같이
/// 거절하고, 그 문장이 무엇을 켜야 하는지 말한다.
///
/// `cwd`가 없으면 상자의 홈에서 시작한다 — 폰은 그 상자의 폴더 목록을 모르고,
/// 모르는 채로 경로를 지어내는 것보다 홈이 정직하다.
#[tauri::command]
async fn ssh_create_session(
    app: AppHandle,
    server_id: String,
    cwd: Option<String>,
) -> Result<CreatedSessionOutcome, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    // 붙기와 같은 키다. 목록 키는 읽기 전용 자리라 생성에 쓰지 않는다.
    let ids = standalone::CreateIds::from_token(&create_token()?);
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        let created = relay::create_session_within(
            config,
            &ids,
            cwd.as_deref(),
            relay::DEFAULT_CREATE_BUDGET,
        );
        Ok(match created {
            Ok(receipt) => CreatedSessionOutcome {
                started: true,
                session: Some(receipt.session),
                code: None,
                detail: None,
            },
            Err(error) => CreatedSessionOutcome {
                started: false,
                session: None,
                code: Some(error.code().to_string()),
                detail: Some(error.to_string()),
            },
        })
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_create_session".to_string(),
        message: error.to_string(),
    })?
}

/// 파일 하나의 패치. 화면이 그리는 모양으로.
#[derive(Debug, Serialize)]
pub struct FileDiffOutcome {
    /// 읽어냈는가. 실패했으면 `patch` 가 없고 `detail` 이 이유를 말한다.
    pub read: bool,
    /// 물어본 경로 그대로. 화면이 답과 줄을 맞춘다.
    pub path: String,
    /// 통합 diff 본문. 이진 파일이면 없다 — 빈 문자열이 아니다. 빈 본문은
    /// "이 파일에서 바뀐 게 없다" 라는 다른 답이다.
    pub patch: Option<String>,
    /// 본문이 상한에 걸려 잘렸나. 조용히 자르면 화면은 파일의 끝을 본 줄 안다.
    pub truncated: bool,
    /// 이진 파일인가. 참이면 본문이 없고, 그것은 실패가 아니다.
    pub binary: bool,
    pub added: Option<u32>,
    pub deleted: Option<u32>,
    /// 거절의 종류. 화면이 문장이 아니라 이 값으로 분기한다.
    pub code: Option<String>,
    pub detail: Option<String>,
}

impl FileDiffOutcome {
    fn refused(path: String, detail: String, code: Option<String>) -> Self {
        Self {
            read: false,
            path,
            patch: None,
            truncated: false,
            binary: false,
            added: None,
            deleted: None,
            code,
            detail: Some(detail),
        }
    }
}

/// 패치를 못 읽은 이유를 사람 말로.
///
/// 커밋·리뷰와 따로 두는 이유는 같다 — 같은 `timed_out` 이라도 사용자가 볼
/// 곳이 다르고, `path_not_listed` 는 아예 다른 조치(목록 새로고침)다.
fn file_diff_detail(reason: &str) -> String {
    match reason {
        "path_not_listed" => "그 파일은 이 비교에 더 이상 없습니다. 목록을 새로 고쳐 보세요",
        "commit_unreadable" => "그 상자가 읽을 수 있는 커밋 식별자가 아닙니다",
        "not_versioned" => "이 세션의 디렉토리는 저장소가 아닙니다",
        "directory_missing" => "그 세션의 디렉토리가 상자에 없습니다",
        "working_directory_unknown" => "그 상자가 이 세션의 디렉토리를 모릅니다",
        "host_unreachable" => "그 상자에서 이 세션이 답하지 않습니다",
        "reader_missing" => "그 상자에 git 이 없습니다",
        "timed_out" => "그 상자가 제한 시간 안에 패치를 읽지 못했습니다",
        "output_too_large" => "이 파일의 diff 가 너무 커서 그 상자가 보내지 못합니다",
        _ => "그 상자가 이 파일을 읽지 못했습니다",
    }
    .to_string()
}

/// 노트북이 돌려준 패치를 화면이 그리는 모양으로.
fn hub_file_diff_outcome(result: dure_hub_protocol::HubFileDiffResult) -> FileDiffOutcome {
    FileDiffOutcome {
        read: result.read,
        path: result.path,
        patch: result.patch,
        truncated: result.truncated,
        binary: result.binary,
        added: result.added,
        deleted: result.deleted,
        code: result.code,
        detail: result.detail,
    }
}

/// 한 번의 SSH 패치 왕복을 화면이 그리는 모양으로.
fn file_diff_outcome(
    path: String,
    answered: Result<source_control::FileDiffDocument, relay::RelayError>,
) -> FileDiffOutcome {
    let document = match answered {
        Ok(document) => document,
        Err(error) => {
            let code = error.code().to_string();
            return FileDiffOutcome::refused(path, error.to_string(), Some(code));
        }
    };
    match document.body {
        source_control::FileDiffBody::Read { patch, truncated } => FileDiffOutcome {
            read: true,
            path: document.path,
            patch: Some(patch),
            truncated,
            binary: false,
            added: document.added,
            deleted: document.deleted,
            code: None,
            detail: None,
        },
        source_control::FileDiffBody::Binary => FileDiffOutcome {
            read: true,
            path: document.path,
            patch: None,
            truncated: false,
            binary: true,
            added: None,
            deleted: None,
            code: None,
            detail: None,
        },
        source_control::FileDiffBody::Unavailable { reason } => FileDiffOutcome::refused(
            document.path,
            file_diff_detail(&reason),
            Some(format!("diff_{reason}")),
        ),
    }
}

/// 폰이 부탁할 수 있는 저장소 변경, 전부.
///
/// 약속의 갈래를 그대로 받지 않고 한 벌 더 쓴다 — 화면이 부르는 이름과 약속이
/// 부르는 이름은 따로 움직인다. 두 벌이 갈리면 `serde` 가 경계에서 거절하고,
/// 그것이 조용히 다른 일을 하는 것보다 낫다.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScmWriteAction {
    Commit { paths: Vec<String>, message: String },
    Discard { paths: Vec<String> },
    Checkout { branch: String },
    CreateBranch { name: String },
    Push,
}

impl ScmWriteAction {
    fn into_protocol(self) -> dure_hub_protocol::hello::SourceControlAction {
        use dure_hub_protocol::hello::SourceControlAction as Wire;
        match self {
            Self::Commit { paths, message } => Wire::Commit { paths, message },
            Self::Discard { paths } => Wire::Discard { paths },
            Self::Checkout { branch } => Wire::Checkout { branch },
            Self::CreateBranch { name } => Wire::CreateBranch { name },
            Self::Push => Wire::Push,
        }
    }
}

/// 이 리뷰의 리뷰어를 바꿔 달라고 노트북에 부탁한다.
///
/// `hub_scm_write` 와 나뉘어 있는 이유는 `hello.rs` 의 `SetReviewers` 에 있다 —
/// 저장소를 바꾸는 것과 코드 호스트에 부탁하는 것은 성공했을 때 화면이 해야
/// 하는 일이 다르다.
#[tauri::command]
async fn hub_set_reviewers(
    app: AppHandle,
    id: String,
    session_id: String,
    action_id: String,
    number: u64,
    add: Vec<String>,
    remove: Vec<String>,
) -> Result<SourceControlOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let request = dure_hub_protocol::hello::HubRequest::SetReviewers {
        session_id,
        action_id,
        number,
        add,
        remove,
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_git_status(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_set_reviewers".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(hub_outcome(result))
}

/// 커밋 하나가 무엇을 했는지 노트북에 묻는다.
///
/// 목록의 `want` 가 아니라 자기 요청인 이유는 `hello.rs` 의 `CommitDetail` 에
/// 있다 — 목록 요청의 모양이 "리비전을 이름 짓지 않는다" 는 약속이다.
#[tauri::command]
async fn hub_commit_detail(
    app: AppHandle,
    id: String,
    session_id: String,
    commit: String,
) -> Result<SourceControlOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let request = dure_hub_protocol::hello::HubRequest::CommitDetail { session_id, commit };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_git_status(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_commit_detail".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(hub_outcome(result))
}

/// 저장소를 바꿔 달라고 노트북에 부탁한다.
///
/// # 왜 SSH 짝은 없나
///
/// 폰이 상자에 직접 쓰는 길은 없고, 있어서도 안 된다. 페어링 키는
/// `command="…",restrict` 라 게이트웨이의 타입 있는 문서 하나로만 말할 수 있고,
/// 그 문서 어휘의 쓰기는 전부 forced command 에서 거절된다. 그래서 이 명령은
/// 짝지은 노트북이 그 세션을 아는 경우에만 존재한다.
///
/// 답은 바뀐 뒤의 변경 목록이다 — 읽기와 같은 문서라 화면이 한 번 더 묻지
/// 않는다.
#[tauri::command]
async fn hub_scm_write(
    app: AppHandle,
    id: String,
    session_id: String,
    action_id: String,
    action: ScmWriteAction,
) -> Result<SourceControlOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let request = dure_hub_protocol::hello::HubRequest::SourceControlWrite {
        session_id,
        action_id,
        action: action.into_protocol(),
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_git_status(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_scm_write".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;
    Ok(hub_outcome(result))
}

/// 파일 하나의 패치를 노트북에 묻는다.
///
/// [`hub_git_status`] 와 같은 왕복이다. 다른 것은 경로 하나가 실린다는 점이고,
/// 그것을 거르는 자리는 폰도 노트북 화면도 아닌 **저장소 옆**이다 — 답하는
/// 쪽이 자기 목록을 먼저 읽고, 그 목록에 없는 경로는 거절한다.
#[tauri::command]
async fn hub_file_diff(
    app: AppHandle,
    id: String,
    session_id: String,
    path: String,
    commit: Option<String>,
) -> Result<FileDiffOutcome, CommandError> {
    let entry = hub_target(&app, &id)?;
    let request = dure_hub_protocol::hello::HubRequest::FileDiff {
        session_id,
        path,
        commit,
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        hub_client::send_file_diff(relay, &entry.fingerprint, &entry.token, request)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_join".to_string(),
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        code: error.code().to_string(),
        message: error.to_string(),
    })?;

    Ok(hub_file_diff_outcome(result))
}

/// 파일 하나의 패치를 그 상자에 직접 묻는다.
///
/// [`ssh_git_status`] 와 같은 이유로 존재한다 — 짝지은 노트북이 그 세션을
/// 모르면 물어볼 곳은 그 상자 자신뿐이다.
#[tauri::command]
async fn ssh_file_diff(
    app: AppHandle,
    server_id: String,
    session_id: String,
    workspace_id: String,
    path: String,
    commit: Option<String>,
) -> Result<FileDiffOutcome, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    let request_id = format!("diff-{}", entry.id);
    let echo = path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::List)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        let answered = relay::file_diff_within(
            config,
            &request_id,
            &session_id,
            &workspace_id,
            &path,
            commit.as_deref(),
            relay::DEFAULT_SOURCE_CONTROL_BUDGET,
        );
        Ok(file_diff_outcome(echo, answered))
    })
    .await
    .map_err(|error| CommandError {
        code: "ssh_file_diff".to_string(),
        message: error.to_string(),
    })?
}

/// 커밋을 못 읽은 이유를 사람 말로.
///
/// 변경 목록의 표와 따로 두는 이유는, 같은 `timed_out` 이라도 사용자가 볼 곳이
/// 다르기 때문이다 — 파일이 너무 많은 것과 커밋이 너무 많은 것은 다른 저장소
/// 상태다.
fn commits_detail(reason: &str) -> String {
    match reason {
        "not_versioned" => "이 세션의 디렉토리는 저장소가 아닙니다",
        "reader_missing" => "그 상자에 git 이 없습니다",
        "timed_out" => "그 상자가 제한 시간 안에 커밋을 읽지 못했습니다",
        "output_too_large" => "커밋이 너무 많아 그 상자가 읽기를 멈췄습니다",
        _ => "그 상자가 커밋을 읽지 못했습니다",
    }
    .to_string()
}

/// 리뷰를 못 읽은 이유를 사람 말로.
///
/// 셋은 서로 다른 곳으로 사람을 보낸다: 설치, 로그인, 그리고 "이 저장소는
/// 그 호스트에 없다". 하나로 접으면 로그인만 하면 되는 사람이 설치를 뒤진다.
fn review_detail(reason: &str) -> String {
    match reason {
        "reader_missing" => "그 상자에 gh 가 설치되어 있지 않습니다",
        "not_authenticated" => "그 상자의 gh 가 로그인되어 있지 않습니다",
        "not_hosted" => "그 상자의 이 저장소에는 리뷰를 물어볼 원격이 없습니다",
        "timed_out" => "그 상자가 제한 시간 안에 리뷰를 읽지 못했습니다",
        _ => "그 상자가 리뷰를 읽지 못했습니다",
    }
    .to_string()
}

/// 한 번의 SSH 왕복을 화면이 그리는 모양으로.
///
/// 실패는 던지지 않는다 — 기다리는 화면은 회색으로 남고, 사용자는 앱이 멈춘
/// 것으로 읽는다. 못 읽은 이유는 결과 안에 들어간다.
fn source_control_outcome(
    answered: Result<source_control::SourceControlDocument, relay::RelayError>,
) -> SourceControlOutcome {
    let refused = |detail: String, code: Option<String>| SourceControlOutcome {
        read: false,
        branch: None,
        files: Vec::new(),
        ahead: None,
        behind: None,
        base_ref: None,
        detail: Some(detail),
        comparison: None,
        root: None,
        code,
        files_read: false,
        commit_body: None,
        reviewers: Vec::new(),
        reviewers_read: false,
        branches: Vec::new(),
        branches_read: false,
        commits: Vec::new(),
        commits_read: false,
        review: None,
        review_read: false,
    };
    let document = match answered {
        Ok(document) => document,
        Err(error) => {
            let code = error.code().to_string();
            return refused(error.to_string(), Some(code));
        }
    };
    match document.body {
        source_control::SourceControlBody::Read(snapshot) => {
            // 세 상태를 두 값으로 접는다: `Some` 이면 물어봤다는 뜻이고, 그 안이
            // 비어 있으면 "없다" 는 답이다. 못 읽은 경우는 `None` 으로 접히고
            // 아래에서 이유가 붙은 거절이 된다.
            let commits = match &snapshot.commits {
                Some(source_control::SourceControlCommits::Read { commits, .. }) => Some(
                    commits
                        .iter()
                        .map(|commit| SourceControlCommit {
                            short_sha: commit.short_sha.clone(),
                            subject: commit.subject.clone(),
                            author: commit.author.clone(),
                            when: commit.when.clone(),
                        })
                        .collect::<Vec<_>>(),
                ),
                Some(source_control::SourceControlCommits::Unavailable { reason }) => {
                    return refused(commits_detail(reason), Some(format!("commits_{reason}")));
                }
                None => None,
            };
            let review = match &snapshot.review {
                Some(source_control::SourceControlReview::Open {
                    number,
                    title,
                    state,
                    url,
                    is_draft,
                    base_ref,
                }) => Some(Some(SourceControlReview {
                    number: *number,
                    title: title.clone(),
                    state: state.clone(),
                    url: url.clone(),
                    is_draft: *is_draft,
                    base_ref: base_ref.clone(),
                    // 상자의 게이트웨이는 체크도 리뷰어도 읽지 않는다.
                    requested_reviewers: Vec::new(),
                    review_decision: String::new(),
                    checks: None,
                })),
                // 물어봤고, 아직 없다. 만들기 버튼이 존재하는 상태다.
                Some(source_control::SourceControlReview::None) => Some(None),
                Some(source_control::SourceControlReview::Unavailable { reason }) => {
                    return refused(review_detail(reason), Some(format!("review_{reason}")));
                }
                None => None,
            };
            // 물어봤는가는 값이 아니라 `Option` 의 유무다. 값을 옮기기 전에 읽어
            // 둔다 — 옮기고 나면 그 사실은 사라진다.
            let commits_read = commits.is_some();
            let review_read = review.is_some();
            SourceControlOutcome {
                read: true,
                branch: snapshot.branch,
                ahead: snapshot.ahead,
                behind: snapshot.behind,
                base_ref: snapshot.base_ref,
                detail: None,
                comparison: Some(snapshot.comparison),
                root: Some(snapshot.root),
                code: None,
                // 상자가 무엇을 읽었는지 그대로 옮긴다. 물어보지 않은 탭은 `_read`
                // 가 거짓이고, 화면은 "없다" 가 아니라 그 사실을 말한다.
                files_read: snapshot.files_read,
                // 상자는 브랜치 목록을 답하지 않는다 — 그 목록으로 할 수 있는 일(전환)이
                // 그 경로에는 없기 때문이다. 안 물어봤다고 말하는 것이 맞다.
                commit_body: None,
                reviewers: Vec::new(),
                reviewers_read: false,
                branches: Vec::new(),
                branches_read: false,
                commits_read,
                commits: commits.unwrap_or_default(),
                review_read,
                review: review.flatten(),
                files: snapshot
                    .files
                    .into_iter()
                    .map(|file| SourceControlOutcomeFile {
                        path: file.path,
                        status: file.status,
                        old_path: file.old_path,
                        added: file.added,
                        deleted: file.deleted,
                        // 상자는 HEAD 대비 비교를 하지 않는다. 모른다고 말한다 —
                        // 어차피 쓰기는 이 경로로 갈 수 없다(페어링 키는 읽기 전용).
                        uncommitted: None,
                    })
                    .collect(),
            }
        }
        // 저장소가 아닌 디렉토리는 사실이다. 빈 목록으로 그리면 "바뀐 게 없다"
        // 가 되고, 그건 다른 말이다.
        source_control::SourceControlBody::NotVersioned => refused(
            "이 세션의 디렉토리는 저장소가 아닙니다".to_string(),
            Some("not_versioned".to_string()),
        ),
        source_control::SourceControlBody::Unavailable { reason } => refused(
            match reason.as_str() {
                "working_directory_unknown" => "그 상자가 이 세션의 디렉토리를 모릅니다",
                "host_unreachable" => "그 상자에서 이 세션이 응답하지 않습니다",
                "directory_missing" => "이 세션의 디렉토리가 그 상자에 없습니다",
                "reader_missing" => "그 상자에 git 이 없습니다",
                "timed_out" => "그 상자가 제한 시간 안에 읽지 못했습니다",
                "output_too_large" => "변경이 너무 많아 그 상자가 읽기를 멈췄습니다",
                _ => "그 상자가 변경 목록을 읽지 못했습니다",
            }
            .to_string(),
            Some(reason),
        ),
    }
}

fn hub_target(app: &AppHandle, id: &str) -> Result<hub_store::HubEntry, CommandError> {
    hub_store::load(&hub_store_path(app)?)?
        .hubs
        .into_iter()
        .find(|row| row.id == id)
        .ok_or_else(|| CommandError {
            code: "hub_unknown".to_string(),
            message: "저장된 컴퓨터가 아닙니다. 다시 스캔하세요".to_string(),
        })
}

/// 받은 묶음을 폰에 기억시키고, 그 결과를 결과 안에 적어 돌려준다.
///
/// # 왜 실패해도 오류가 아닌가
///
/// 이 시점에서 **연결은 이미 성공했다.** 돌려주는 결과 안에 방금 받은 묶음이
/// 그대로 들어 있으므로 지금 화면은 완전히 맞다. 여기서 오류를 던지면 화면은
/// "연결 실패" 를 말하고, 그건 사용자에게 하는 거짓말이다 — 실패한 것은 다음에
/// 노트북이 꺼져 있을 때를 위한 기억뿐이다.
///
/// 그렇다고 삼키지도 않는다. 삼키면 읽을 수 없게 된 파일 하나 때문에 오프라인
/// 묶음이 영영 죽어 있고 아무 데도 그 이유가 안 나온다. [`HubProbe::layout_note`]
/// 로 화면까지 올라간다.
/// Called under the device mutation guard, only for a received layout or a retry.
fn remember_layout(probe: &mut HubProbe, path: impl FnOnce() -> Result<PathBuf, CommandError>) {
    // 못 받았으면 아무것도 안 한다. 파일을 열지도 않는다 — `None` 은 "사이드바가
    // 비었다" 가 아니라 "화면이 아직 안 보냈다" 이고, 그 사실로는 기억을 바꿀
    // 것이 없다(`layout_store::remember` 머리말).
    let Some(layout) = probe.layout.clone() else {
        return;
    };
    let remembered = path().map_err(|error| error.message).and_then(|path| {
        let mut document = layout_store::load_or_reset(&path).map_err(|error| error.to_string())?;
        layout_store::remember(
            &mut document,
            &probe.id,
            Some(layout_store::HubLayout {
                placements: layout
                    .placements
                    .into_iter()
                    .map(|(session_id, seat)| {
                        (
                            session_id,
                            layout_store::Placement {
                                desktop: seat.desktop,
                                project: seat.project,
                                order: seat.order,
                                branch: seat.branch,
                            },
                        )
                    })
                    .collect(),
                desktop_order: layout.desktop_order,
            }),
        )
        .map_err(|error| error.to_string())?;
        layout_store::save(&path, &document).map_err(|error| error.to_string())
    });
    probe.layout_note = remembered.err();
}

/// 저장된 컴퓨터 목록. 토큰은 나가지 않는다.
#[tauri::command]
fn hub_list(app: AppHandle) -> Result<Vec<HubRow>, CommandError> {
    let document = hub_store::load(&hub_store_path(&app)?)?;
    Ok(document
        .hubs
        .into_iter()
        .map(|entry| HubRow {
            id: entry.id,
            box_label: entry.box_label,
            endpoint: entry.endpoint,
            relay_offered: entry.relay_endpoint.is_some(),
            account: entry.account,
            offline_since_unix_ms: entry.offline_since_unix_ms,
        })
        .collect())
}

/// 지운다. 지운 것이 있었으면 `true`.
///
/// 노트북 쪽 등록까지 지우지는 않는다 — 그건 노트북의 기기 목록에서 취소한다.
/// 여기서 지우는 것은 이 폰이 기억하고 있던 것뿐이다.
///
/// Alerts from that computer end too (#660). Before the entry goes, the
/// computer is asked to stop sending them, best effort and briefly
/// ([`push::stop_alerts_before_forget`]): an unreachable computer never holds
/// up the forget. The removal then raises the push epoch
/// ([`unpair::unpair_hub`]), and the screen's sync to the computers still
/// paired carries it to the push service, which then refuses the grant the
/// forgotten one may keep.
#[tauri::command]
async fn hub_forget(app: AppHandle, id: String) -> Result<bool, CommandError> {
    let generation = device_reset::current_generation();
    if let Ok(entry) = hub_target(&app, &id) {
        push::stop_alerts_before_forget(entry).await;
    }
    let _guard = device_reset::mutation_guard(generation)?;
    // A forgotten computer lists nothing for this phone any more.
    app.state::<census::HubCoverage>()
        .failed(&id, std::time::Instant::now());
    unpair::unpair_hub(&pairing_stores(&app)?, &id)
}

/// 폰이 기억하고 있는 묶음 전체. 허브 id → 그 노트북의 사이드바 모양.
///
/// 노트북에 붙지 않고 읽는다. 그것이 이 명령이 있는 이유다 — 노트북이 꺼져 있어도
/// SSH 로 붙는 서버 세션은 살아 있고, 그 목록은 사용자가 만든 묶음대로 서야 한다.
#[tauri::command]
fn hub_layouts(app: AppHandle) -> Result<BTreeMap<String, HubLayout>, CommandError> {
    let document = layout_store::load_or_reset(&layout_store_path(&app)?)?;
    Ok(document
        .hubs
        .into_iter()
        .map(|(hub_id, layout)| {
            (
                hub_id,
                HubLayout {
                    placements: layout
                        .placements
                        .into_iter()
                        .map(|(session_id, seat)| {
                            (
                                session_id,
                                HubPlacement {
                                    desktop: seat.desktop,
                                    project: seat.project,
                                    order: seat.order,
                                    branch: seat.branch,
                                },
                            )
                        })
                        .collect(),
                    desktop_order: layout.desktop_order,
                },
            )
        })
        .collect())
}

/// 저장된 항목 하나로 붙어 목록을 받는다. [`hub_probe`] 와 같은 길이다.
fn connect_to(entry: &hub_store::HubEntry) -> Result<HubProbe, CommandError> {
    hub_client::fetch_catalog(catalog_relay(entry), &entry.fingerprint, &entry.token)
        .map(|(ack, catalog)| probe_for(entry, ack, &catalog))
        .map_err(|error| hub_conversation::client_error(&error))
}

fn catalog_relay(entry: &hub_store::HubEntry) -> Option<(&str, &str)> {
    entry
        .relay_endpoint
        .as_deref()
        .zip(entry.server_id.as_deref())
}

fn probe_for(
    entry: &hub_store::HubEntry,
    ack: dure_hub_protocol::HubHelloAck,
    catalog: &dure_hub_protocol::HubCatalog,
) -> HubProbe {
    let mut probe = HubProbe {
        account: entry.account.clone(),
        ..describe(
            &entry.id,
            &entry.box_label,
            entry.relay_endpoint.is_some(),
            ack,
            catalog,
        )
    };
    // On a directly-paired full Host, its own sessions ("this-laptop")
    // take the Host's stored display name (#2690) instead of its own
    // hostname so Session Info and screen headers never show stale
    // pairing labels or "<old> via <new>".
    if entry.account.is_some() && !entry.box_label.trim().is_empty() {
        for session in &mut probe.sessions {
            if session.box_id == hub_personal::OWN_BOX {
                session.box_label = entry.box_label.clone();
            }
        }
    }
    probe
}

/// 붙은 결과 하나를 화면이 그릴 모양으로 옮긴다.
///
/// [`hub_probe`] 와 [`hub_open`] 이 **같은 함수**를 쓴다. 두 벌로 두면 목록에
/// 필드를 하나 더할 때 한쪽만 고치게 되고, 그 차이는 "스캔하면 보이는데 저장된
/// 것으로 열면 안 보인다" 라는 재현하기 나쁜 증상으로 나타난다 — 실제로 이 두
/// 함수는 그렇게 복제된 채로 한 세대를 보냈다.
fn describe(
    id: &str,
    box_label: &str,
    relay_offered: bool,
    ack: dure_hub_protocol::hello::HubHelloAck,
    catalog: &dure_hub_protocol::catalog::HubCatalog,
) -> HubProbe {
    HubProbe {
        now_unix_ms: catalog.now_unix_ms,
        id: id.to_string(),
        box_label: box_label.to_string(),
        device_id: ack.device_id,
        account: None,
        device_label: ack.device_label,
        relay_offered,
        sessions: catalog
            .sessions
            .iter()
            .map(|entry| HubProbeSession {
                session: RemoteSession {
                    session_id: entry.session_id.clone(),
                    session_name: entry
                        .display_title
                        .clone()
                        .or_else(|| entry.session_name.clone()),
                    workspace_id: entry.workspace_id.clone(),
                    session_class: CatalogEnum(entry.session_class.clone()),
                    lifecycle: CatalogEnum(entry.lifecycle.clone()),
                    provider_id: entry.provider_id.clone(),
                    launch_program: entry.launch_program.clone(),
                    host_liveness: None,
                    runner_principal: entry.runner_principal.clone(),
                    runner_instance: entry.runner_instance.clone(),
                    channel_epoch: entry.channel_epoch.clone(),
                    host_instance_id: entry.host_instance_id.clone(),
                    terminal_epoch: entry.terminal_epoch.clone(),
                    capabilities: entry.capabilities.clone(),
                    failure: entry.failure.clone(),
                },
                // 뜻을 붙이는 곳은 한 군데다. SSH 경로가 `DiscoveredSession` 에서
                // 같은 상수를 쓰고, 두 목록이 같은 세션을 다르게 그리면 그건
                // 취향이 아니라 사실이 어긋난 것이다. 모르는 lifecycle 은 붙을 수
                // 없는 쪽으로 떨어진다 — 새 "terminating" 이 생겨도 열 수 있는
                // 것처럼 보이지 않는다.
                ready: entry.lifecycle == catalog::LIFECYCLE_READY,
                conversation: entry.conversation,
                background_work: entry.background_work,
                agent_chat: false,
                chat_watch: entry.conversation_watch,
                approval_answer: entry.approval_answer,
                question_answer: entry.question_answer,
                prompt_while_working: entry.prompt_while_working,
                prompt_images: entry.prompt_images,
                paste_images: entry.paste_images,
                last_conversation: entry.last_conversation,
                resume_session: entry.resume_session,
                mark_read: entry.mark_read,
                runs_on: None,
                box_id: entry.box_id.clone(),
                box_label: entry.box_label.clone(),
                presentation: entry.presentation.clone(),
                hmux_session_name: entry.session_name.clone(),
            })
            .chain(catalog.chat_sessions.iter().map(chat_session_row))
            .collect(),
        // 사용자가 앱에서 만든 묶음 전체. 현재 카탈로그에 없는 세션의 자리도
        // 직접 SSH 경로가 복원할 수 있게 함께 들어 있다.
        layout: catalog.layout.clone().map(|layout| HubLayout {
            placements: layout
                .placements
                .into_iter()
                .map(|(session_id, seat)| {
                    (
                        session_id,
                        HubPlacement {
                            desktop: seat.desktop,
                            project: seat.project,
                            order: seat.order,
                            branch: seat.branch,
                        },
                    )
                })
                .collect(),
            desktop_order: layout.desktop_order,
        }),
        // 이 함수는 저장하지 않는다. 채우는 곳은 [`remember_layout`] 한 군데다.
        layout_note: None,
        direct_pairing: None,
        sent_server_key: false,
        failed_servers: Vec::new(),
        direct_pairing_error: None,
        list_error: None,
        // 대답하지 못한 상자를 숨기지 않는다 — 사라진 상자는 없는 상자로 읽히고,
        // 폰을 꺼낸 이유가 그 상자일 수 있다.
        unreachable: catalog
            .unreachable
            .iter()
            .map(|box_| format!("{}: {}", box_.box_label, box_.detail))
            .collect(),
        push_registration: catalog.push_registration,
        covered: catalog
            .sessions
            .iter()
            .map(|entry| entry.box_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        newer_phone_feature: Some(ack.newest_phone_feature)
            .filter(|&feature| feature > dure_hub_protocol::hello::NEWEST_PHONE_FEATURE),
        ssh_key_asks: catalog
            .ssh_key_asks
            .iter()
            .map(hub_key_asks::HubProbeKeyAsk::from)
            .collect(),
        ssh_key_answer: catalog.ssh_key_answer,
        // The screen draws both alike: each on a server says so itself, and one
        // that doesn't would read as the computer's own folder.
        folder_questions: catalog
            .folder_questions
            .iter()
            .chain(
                catalog
                    .server_folder_questions
                    .iter()
                    .filter(|asked| asked.server.is_some()),
            )
            .cloned()
            .collect(),
        folder_answer: catalog.folder_answer,
        agent_spawn: catalog.agent_spawn.clone(),
        personal: catalog.personal.is_some_and(|served| served.readable()),
        secret_v1: catalog
            .personal
            .is_some_and(|served| served.readable() && served.secret_v1),
        secret_until_v1: catalog
            .personal
            .is_some_and(|served| served.readable() && served.secret_v1 && served.secret_until_v1),
        personal_answers: catalog
            .personal
            .is_some_and(|served| served.readable() && served.answers),
        personal_search_v1: catalog
            .personal
            .is_some_and(|served| served.readable() && served.search_v1),
        messages_replace_v1: catalog
            .personal
            .is_some_and(|served| served.readable() && served.messages_replace_v1),
        boxes: catalog.boxes.clone(),
        held_hosts: catalog.held_hosts,
        host_labels_revision: host_labels_revision(),
    }
}

/// A chat-owned agent as a row of the list (#562).
///
/// It is not an Hmux session, so it has no fence to attach with: the screen
/// opens it on Chat only, by `agent_chat`, and never attaches. Its row key is
/// the agent id, which is also the key of its seat in the layout. It is
/// always openable while the computer answers; the chat itself says when the
/// agent cannot take input.
fn chat_session_row(entry: &dure_hub_protocol::agent_chat::HubChatSession) -> HubProbeSession {
    HubProbeSession {
        session: RemoteSession {
            session_id: entry.agent_id.clone(),
            session_name: entry.display_title.clone(),
            workspace_id: String::new(),
            session_class: CatalogEnum("chat_owned".to_string()),
            lifecycle: CatalogEnum(catalog::LIFECYCLE_READY.to_string()),
            provider_id: entry.provider_id.clone(),
            launch_program: None,
            host_liveness: None,
            runner_principal: String::new(),
            runner_instance: String::new(),
            channel_epoch: String::new(),
            host_instance_id: String::new(),
            terminal_epoch: String::new(),
            capabilities: Vec::new(),
            // Not an Hmux session: the Host records no exit for it.
            failure: None,
        },
        ready: true,
        conversation: false,
        background_work: false,
        agent_chat: true,
        chat_watch: entry.watch,
        approval_answer: false,
        question_answer: false,
        prompt_while_working: false,
        prompt_images: false,
        paste_images: false,
        last_conversation: false,
        resume_session: false,
        mark_read: entry.mark_read,
        runs_on: entry.runs_on.clone(),
        box_id: entry.box_id.clone(),
        box_label: entry.box_label.clone(),
        presentation: entry.presentation.clone(),
        hmux_session_name: None,
    }
}

/// 목록 화면이 그리는 한 줄. **토큰도 지문도 나가지 않는다** — 화면이 쓸 일이
/// 없고, 나가지 않는 것이 나가는 것보다 언제나 되돌리기 쉽다. A full Host's
/// own hub's account does, with its host keys' fingerprints, as a server's
/// host key does: the screen tells that account's rows by them.
#[derive(Debug, Serialize)]
pub struct HubRow {
    pub id: String,
    pub box_label: String,
    pub endpoint: String,
    pub relay_offered: bool,
    /// For a full Host's own hub (#2247), the account it runs as, from its
    /// code: which rows are that account's. None for a computer.
    pub account: Option<dure_hub_protocol::offer::HostMachine>,
    /// When this phone first found nobody at the relay for this hub since its
    /// last answer (`hub_computer_offline`, #2537), in Unix milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offline_since_unix_ms: Option<u64>,
}

/// 폰 화면이 그리는 것.
#[derive(Debug, Serialize)]
pub struct HubProbe {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now_unix_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_spawn: Option<dure_hub_protocol::agent_spawn::AgentSpawnCapability>,
    /// 이 결과가 어느 저장된 컴퓨터의 것인지. [`HubRow::id`] 와 같은 값이고,
    /// 곧 인증서 지문이다.
    ///
    /// 라벨이 아니라 이것을 돌려주는 이유: 스캔 직후 화면은 방금 저장된 줄을
    /// 목록에서 찾아 자기 신원으로 삼는데, 라벨로 찾으면 이름이 같은 컴퓨터
    /// 두 대에서 틀린 줄을 집는다. 그리고 그 상태는 "붙었는데 다른 기계가
    /// 열린다" 로 나타난다.
    pub id: String,
    pub box_label: String,
    /// 허브가 이 폰을 무엇으로 인식했는지. 화면이 스스로 기억한 값이 아니라
    /// 붙은 결과로 저쪽이 알려준 값이다.
    pub device_label: String,
    pub relay_offered: bool,
    pub sessions: Vec<HubProbeSession>,
    /// 사용자가 노트북 앱에서 만든 묶음. 화면이 아직 안 보냈으면 없다.
    ///
    /// `null` 과 빈 표는 다른 사실이다 — 앞은 "아직 못 받았다", 뒤는 "사이드바가
    /// 비었다". 화면이 그 둘을 같게 그리면 사용자는 자기가 정리한 것이 사라졌다고
    /// 읽는다.
    pub layout: Option<HubLayout>,
    /// 묶음을 폰에 기억시키지 못한 이유. 성공했으면 없다.
    ///
    /// 연결은 성공했고 위 `layout` 도 맞다 — 실패한 것은 **다음에 노트북이 꺼져
    /// 있을 때를 위한 기억**뿐이다. 그래서 오류가 아니라 쪽지다.
    pub layout_note: Option<String>,
    pub direct_pairing: Option<PairingOutcome>,
    pub direct_pairing_error: Option<CommandError>,
    /// Only the result of redeeming a code with the key starts pairing feedback.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sent_server_key: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed_servers: Vec<direct_hosts::FailedServer>,
    /// Why the first session list of a computer that has just been paired
    /// could not be read ([`hub_pairing`]). `sessions` is then unread, not
    /// empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_error: Option<CommandError>,
    pub unreachable: Vec<String>,
    /// The catalog's `push_registration`, for [`remember_catalog`].
    /// The screen has no use for it.
    #[serde(skip)]
    pub push_registration: Option<u16>,
    /// The device the computer knows this phone by, from its acknowledgement,
    /// for [`remember_catalog`]. The screen has no use for it.
    #[serde(skip)]
    pub device_id: String,
    /// The account a full Host's own hub runs as, for
    /// [`census::HubCoverage`]. The screen has it from the hub list.
    #[serde(skip)]
    pub account: Option<dure_hub_protocol::offer::HostMachine>,
    /// The boxes this computer listed sessions for, for
    /// [`census::HubCoverage`]. The screen has no use for it.
    #[serde(skip)]
    pub covered: Vec<String>,
    /// The newest phone feature this computer serves, while this phone shows
    /// less ([`dure_hub_protocol::hello::NEWEST_PHONE_FEATURE`]). The screen
    /// then says once that Dure should be updated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub newer_phone_feature: Option<u16>,
    /// Server keys that wait on the person, from the catalog's
    /// `ssh_key_asks` (#1787). None from an older computer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ssh_key_asks: Vec<hub_key_asks::HubProbeKeyAsk>,
    /// The computer takes an answer to them (`ssh_key_answer`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ssh_key_answer: bool,
    /// Starts that wait for the person to trust their folder (#3460). None
    /// from an older computer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folder_questions: Vec<dure_hub_protocol::folder_question::HubFolderQuestion>,
    /// The computer takes an answer to them (`folder_answer`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub folder_answer: bool,
    /// The computer serves what its agents say to the person, in the version
    /// this phone reads (`HubCatalog::personal`, #2824).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub personal: bool,
    /// It takes what the person chose or filled in for an agent's question
    /// (`HubPersonal::answers`): the phone offers the choices only here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub personal_answers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub personal_search_v1: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secret_v1: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secret_until_v1: bool,
    /// It says which message is a newer version of which, to a question that
    /// names that (`HubPersonal::messages_replace_v1`, #4573).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub messages_replace_v1: bool,
    /// The account the computer reached each of its boxes as, from the
    /// catalog's `boxes` (#2247): the screen tells by it which of the
    /// computer's rows a full Host's own hub brings too. None from an older
    /// computer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<dure_hub_protocol::catalog::HubBox>,
    /// The computer takes the list of Hosts this phone holds itself
    /// (`HubCatalog::held_hosts`, #2247), for [`Self::teach`]. The screen has
    /// no use for it.
    #[serde(skip)]
    pub held_hosts: bool,
    /// Monotonic revision bumped whenever a desktop catalog changes a stored
    /// directly-paired full Host or SSH server (#2690), so the screen reconciles
    /// level-triggered even when another path (`push`, reconnect, pairing) saved
    /// the rename first.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub host_labels_revision: u64,
}

/// 세션 하나가 사이드바에서 앉아 있는 자리.
#[derive(Clone, Debug, Serialize)]
pub struct HubPlacement {
    pub desktop: String,
    pub project: String,
    pub order: u32,
    /// 그 세션이 올라앉은 git 브랜치. 노트북이 모르면 `None` — 화면은 그때
    /// 아무것도 그리지 않는다.
    pub branch: Option<String>,
}

/// 사이드바 묶음 전체.
///
/// 프로토콜 타입을 그대로 내보내지 않고 여기서 한 번 옮긴다. 프로토콜은 두 앱이
/// 맞춰 놓은 약속이고 이것은 이 앱 화면의 모양이라, 한쪽이 바뀔 때 다른 쪽이
/// 조용히 따라 바뀌면 안 된다 — [`HubProbeSession`] 이 같은 이유로 같은 모양이다.
#[derive(Clone, Debug, Serialize)]
pub struct HubLayout {
    /// hmux 세션 id → 자리. 이 허브가 나르지 않는 세션의 자리도 들어 있다.
    pub placements: std::collections::HashMap<String, HubPlacement>,
    pub desktop_order: Vec<String>,
}

impl HubProbe {
    /// Puts what this answer says of its computer on the computer's entry, and
    /// takes from there what the computer last said of a box it could not read
    /// now. `true` when it said something new.
    pub(crate) fn teach(&mut self, document: &mut hub_store::HubDocument) -> bool {
        // Older desktops omit HubBox.box_label; backfill from any session row
        // on the same box through the protocol sanitizer (#2690).
        for boxed in &mut self.boxes {
            if boxed.box_label.is_none() {
                if let Some(label) = self.sessions.iter().find_map(|row| {
                    (row.box_id == boxed.box_id)
                        .then(|| {
                            dure_hub_protocol::catalog::clean_box_label(Some(row.box_label.clone()))
                        })
                        .flatten()
                }) {
                    boxed.box_label = Some(label);
                }
            }
        }
        let used_boxes: Vec<&str> = self
            .sessions
            .iter()
            .flat_map(|row| [Some(row.box_id.as_str()), row.runs_on.as_deref()])
            .flatten()
            .collect();
        let learned = hub_store::Learned {
            push_registration: self.push_registration,
            device_id: &self.device_id,
            held_hosts: self.held_hosts,
            boxes: &self.boxes,
            used_boxes: &used_boxes,
        };
        let learned_changed = hub_store::learn(document, &self.id, learned);
        let hosts_renamed = hub_store::apply_box_labels(document);
        self.host_labels_revision = if hosts_renamed {
            bump_host_labels_revision()
        } else {
            host_labels_revision()
        };
        if let Some(row) = document.hubs.iter().find(|row| row.id == self.id) {
            self.boxes.clone_from(&row.boxes);
            if row.account.is_some() && self.box_label != row.box_label {
                self.box_label.clone_from(&row.box_label);
                for session in &mut self.sessions {
                    if session.box_id == hub_personal::OWN_BOX {
                        session.box_label.clone_from(&row.box_label);
                    }
                }
            }
        }
        learned_changed || hosts_renamed
    }
}

#[derive(Debug, Serialize)]
pub struct HubProbeSession {
    pub presentation: Option<dure_hub_protocol::catalog::SessionPresentation>,
    /// The row's session, with the Host's exit record the computer copied
    /// (`HubCatalogEntry::failure`) as its `failure`: the screen's
    /// needs-person authority decides whether it describes the current
    /// process.
    #[serde(flatten)]
    pub session: RemoteSession,
    /// 붙일 수 있는지. `lifecycle` 문자열을 화면이 다시 해석하지 않는다는 뜻이고,
    /// 그 규칙은 SSH 경로의 [`catalog::DiscoveredSession`] 과 같다.
    pub ready: bool,
    /// The computer serves this session's conversation and takes a prompt for
    /// it (`HubCatalogEntry::conversation`): the session opens on Chat. False
    /// from an older computer, for shells and for remote sessions.
    pub conversation: bool,
    /// The computer lists this session's running background work
    /// (`HubCatalogEntry::background_work`). False from an older computer.
    pub background_work: bool,
    /// A chat-owned agent from the catalog's `chat_sessions`: it opens on its
    /// chat (`AgentChatTimelineV1`) and has no terminal to attach.
    pub agent_chat: bool,
    /// The computer tells this row's chat when what it shows changes: a
    /// chat-owned agent's conversation (`HubChatSession::watch`,
    /// `AgentChatWatchV1`), or a terminal agent's transcript while it works
    /// (`HubCatalogEntry::conversation_watch`, `ConversationWatchV1`). False
    /// from an older computer and for every other row.
    pub chat_watch: bool,
    /// The computer answers this session's approvals from the chat card
    /// (`HubCatalogEntry::approval_answer`). False from an older computer.
    pub approval_answer: bool,
    /// The computer takes the answer to this session's question from the chat
    /// card (`HubCatalogEntry::question_answer`). False from an older one.
    pub question_answer: bool,
    /// The computer asks the session's Host to take a prompt during a turn
    /// too (`HubCatalogEntry::prompt_while_working`). False from an older
    /// computer, from a Host that predates it and for providers whose prompt
    /// takes input only when idle.
    pub prompt_while_working: bool,
    /// The computer takes pictures with a prompt for this session
    /// (`HubCatalogEntry::prompt_images`, `AgentPromptV2`). False from an
    /// older computer and for every row it does not offer them for.
    pub prompt_images: bool,
    /// The computer saves a picture pasted into this session's terminal
    /// itself (`HubCatalogEntry::paste_images`, `StageSessionFileV2`). False
    /// from an older computer, for a remote box's session and for a
    /// chat-owned agent, which has no terminal.
    pub paste_images: bool,
    /// The session's Host ended, and the computer reads its agent's last
    /// conversation, read only (`HubCatalogEntry::last_conversation`): the
    /// row opens on that chat. False from an older computer, for a remote
    /// box's session and for a chat-owned agent.
    pub last_conversation: bool,
    pub resume_session: bool,
    /// The computer raises the read mark of the row's agent
    /// (`HubCatalogEntry::mark_read`, `HubChatSession::mark_read`,
    /// `MarkAgentReadV1`, #2056). False from an older computer and for a
    /// remote box's row.
    pub mark_read: bool,
    /// For a chat-owned agent, the box it runs on when that is a server
    /// (`HubChatSession::runs_on`): its row is on the computer itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs_on: Option<String>,
    pub box_id: String,
    pub box_label: String,
    /// 세션의 hmux 이름. `session.session_name` 은 노트북 사이드바 제목이 있으면
    /// 그것으로 바뀌므로, 컴퓨터의 CLI 가 부르는 이름은 여기에만 남는다. 세션 정보
    /// 시트가 같은 제목의 두 줄을 가르는 데 쓴다(#227).
    pub hmux_session_name: Option<String>,
}

struct PairFromScanAttempt {
    scanned: String,
    device_label: String,
    /// The computer whose QR carried this pairing ([`ServerEntry::granted_by`]).
    granted_by: Option<String>,
    generation: device_reset::ConfigGeneration,
}

/// Scans once, at the desk, and is done with the laptop.
///
/// The order is the security argument, and it is not interchangeable:
///
/// 1. parse and validate the code — an unpinnable fingerprint never becomes a
///    dial, and an expired QR never becomes a packet;
/// 2. generate the keypair **here**, so the private half exists only on this
///    device;
/// 3. exchange with the laptop, whose answer is refused unless it proves it
///    holds the pairing token;
/// 4. store the private key, then adopt the inventory.
///
/// Keys before servers, deliberately. A server row with no key is a row that
/// renders as "connect" and fails; a key with no server row is an unreferenced
/// file that the next successful pairing overwrites. If the process dies between
/// the two, the second is the state to be in.
///
/// **One keypair, not two.** An earlier draft generated an attach key and a
/// separate list key, because a forced command cannot append `--list`. The
/// landed `hmux pair` wire carries exactly one `public_key`
/// (`hmux_client::online_pairing::PairingRequest`) and writes exactly one
/// `authorized_keys` line, so a second keypair would be a private key on this
/// phone that no server has ever heard of — worse than the limitation it was
/// trying to work around. The key is stored under [`KeyRole::Attach`] and the
/// listing path reaches it through `identity_store::load`'s one-directional
/// fallback. The consequence is real and is in the report: under the forced
/// command that pairing installs, one key cannot serve both modes.
#[tauri::command]
async fn pair_from_scan(
    app: AppHandle,
    scanned: String,
    device_label: String,
) -> Result<PairingOutcome, CommandError> {
    pair_from_scan_attempt(
        app,
        PairFromScanAttempt {
            scanned,
            device_label,
            granted_by: None,
            generation: device_reset::current_generation(),
        },
    )
    .await
}

async fn pair_from_scan_attempt(
    app: AppHandle,
    attempt: PairFromScanAttempt,
) -> Result<PairingOutcome, CommandError> {
    let PairFromScanAttempt {
        scanned,
        device_label,
        granted_by,
        generation,
    } = attempt;
    let invitation = pairing::parse_invitation(&scanned)?;
    // Checked here rather than inside `enroll` so the clock stays an argument to
    // the pure function and a phone with a wrong clock produces a refusal that
    // names the expiry instead of a connection error that names the network.
    pairing::refuse_if_expired(&invitation, std::time::SystemTime::now())?;
    // The identity this install pairs with, not a new one per scan: the laptop
    // groups a phone's records by fingerprint, and a phone that mints a key per
    // pairing leaves one key behind on every server for each pairing it ever
    // did — keys its own "remove this phone" then cannot reach.
    let keys = key_root(&app)?;
    let device = pairing_identity(&keys)?;
    let public_key = device.public_openssh.clone();

    let answer = tauri::async_runtime::spawn_blocking(move || {
        pairing::enroll(&invitation, &device_label, &public_key)
    })
    .await
    .map_err(|error| CommandError {
        code: "pair_join_failed".to_string(),
        message: error.to_string(),
    })??;

    let through_computer = granted_by.is_some();
    let entries: Vec<ServerEntry> = answer
        .adopted(through_computer)
        .map(|host| pairing::to_entry(host, granted_by.as_deref()))
        .collect();
    let guard = device_reset::mutation_guard(generation)?;
    let adopted = adopt_pairing(
        &store_path(&app)?,
        &keys,
        entries,
        &device,
        granted_by.as_deref(),
    )?;
    drop(guard);

    Ok(PairingOutcome {
        adopted,
        refused: answer
            .hosts
            .iter()
            .filter_map(|host| {
                host.refusal().map(|detail| RefusedHost {
                    label: host.label(),
                    host: host.host.clone(),
                    port: host.port,
                    detail,
                })
            })
            .collect(),
        device_id: answer.device_id,
        key_algorithm: device_key::DEVICE_KEY_ALGORITHM,
    })
}

fn adopt_pairing(
    path: &Path,
    keys: &Path,
    mut entries: Vec<ServerEntry>,
    device: &device_key::DeviceKeypair,
    computer: Option<&str>,
) -> Result<Vec<ServerRow>, CommandError> {
    let mut document = server_store::load(path)?;
    if computer.is_some() {
        entries.retain(|row| row.computer_id() != hub_personal::OWN_BOX);
    }
    let mut changes =
        server_store::adopt_into(&mut document, entries, server_store::Source::Invitation)?;
    if let Some(computer) = computer {
        // Older pairings also kept the computer's own box before grants
        // were recorded. Keep any box another computer still grants.
        changes.gone.extend(server_store::take_back_where(
            &mut document,
            computer,
            true,
            |row| row.computer_id() == hub_personal::OWN_BOX,
        ));
    }
    store_attach_keys(keys, &changes.incoming, device)?;
    for id in changes.gone {
        identity_store::forget(keys, &id)?;
    }
    server_store::save(path, &document)?;
    Ok(server_rows(path, keys, &document)
        .into_iter()
        .filter(|row| {
            changes
                .incoming
                .iter()
                .any(|added| added.id == row.entry.id)
        })
        .collect())
}

/// Each entry has its own copy so forgetting one server leaves the others usable.
fn store_attach_keys(
    keys: &Path,
    entries: &[ServerEntry],
    device: &device_key::DeviceKeypair,
) -> Result<(), CommandError> {
    for entry in entries {
        identity_store::store(keys, &entry.id, KeyRole::Attach, &device.private_openssh)?;
    }
    Ok(())
}

#[tauri::command]
async fn attach_session(
    app: AppHandle,
    state: tauri::State<'_, LiveAttach>,
    server_id: String,
    session: RemoteSession,
    writable: bool,
) -> Result<AttachedSession, CommandError> {
    let (entry, keys) = target_for(&app, &server_id)?;
    let target = relay_target(&entry);
    let request = state.begin_attach();

    let access = if writable {
        TerminalSurfaceAccess::Writer
    } else {
        TerminalSurfaceAccess::ReadOnly
    };
    let session_id = session.session_id.clone();
    let attaching = session.clone();
    let attachment = tauri::async_runtime::spawn_blocking(move || {
        let key = identity_store::load(&keys, &entry.id, KeyRole::Attach)?;
        let config = relay::ssh_config(&relay_target(&entry), key, None, relay::gateway_command())?;
        relay::open_terminal_surface(config, &attaching, access).map_err(CommandError::from)
    })
    .await
    .map_err(|error| CommandError {
        code: "attach_join_failed".to_string(),
        message: error.to_string(),
    })?;
    census_dial_again(&app, &target);
    let attachment = attachment?;

    terminal_attach::activate_terminal_surface(&state, request, session_id, access, attachment)
}

#[tauri::command]
async fn attach_hub_session(
    app: AppHandle,
    state: tauri::State<'_, LiveAttach>,
    hub_id: String,
    box_id: String,
    session: RemoteSession,
    writable: bool,
) -> Result<AttachedSession, CommandError> {
    let entry = hub_target(&app, &hub_id)?;
    let request = state.begin_attach();

    let access = if writable {
        TerminalSurfaceAccess::Writer
    } else {
        TerminalSurfaceAccess::ReadOnly
    };
    let session_id = session.session_id.clone();
    let attaching = session.clone();
    let attachment = tauri::async_runtime::spawn_blocking(move || {
        let relay = match (&entry.relay_endpoint, &entry.server_id) {
            (Some(endpoint), Some(server_id)) => Some((endpoint.as_str(), server_id.as_str())),
            _ => None,
        };
        let live = app.state::<LiveAttach>();
        let opened = hub_client::open_transport(
            relay,
            &entry.fingerprint,
            &entry.token,
            writable,
            &box_id,
            |interrupt| live.wait_for_outcome(request, interrupt),
        );
        live.outcome_read(request);
        let (transport, interrupt) = opened.map_err(|error| CommandError {
            code: error.code().to_string(),
            message: error.to_string(),
        })?;
        relay::open_relayed_terminal_surface(transport, interrupt, &attaching, access)
            .map_err(CommandError::from)
    })
    .await
    .map_err(|error| CommandError {
        code: "hub_attach_join_failed".to_string(),
        message: error.to_string(),
    })??;

    terminal_attach::activate_terminal_surface(&state, request, session_id, access, attachment)
}

#[tauri::command]
fn device_identity_status() -> device_identity::DeviceIdentityStatus {
    device_identity::status()
}

#[tauri::command]
fn client_runtime_info() -> RuntimeInfo {
    runtime_info()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .manage(LiveAttach::production())
        .manage(census::CensusMemory::default())
        .manage(census::HubCoverage::default())
        .manage(hub_watch::HubWatches::default())
        .manage(push::PushActivations::default());
    // Challenge alerts are caught by the iOS alert delegate (`push_ios`).
    #[cfg(target_os = "ios")]
    let builder = builder.manage(push_sync::PushChallenges::default());

    // The camera scanner exists on Android and iOS only. The desktop shell is
    // what `cargo test` and `tauri build --debug` exercise here, and it keeps
    // working: `pair_from_scan` takes the scanned *text*, so the same pairing
    // path runs from the manual-entry field with no camera at all. That is what
    // makes the flow testable off a phone.
    #[cfg(target_os = "ios")]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    // Android answers the same plugin's commands under its name with the app's
    // own class, which reads the code on the device (`QrScannerPlugin.kt`,
    // #2869). The plugin's Android build reads through Google's ML Kit.
    #[cfg(target_os = "android")]
    let builder = builder.plugin(
        tauri::plugin::Builder::<_, ()>::new("barcode-scanner")
            .setup(|_app, api| {
                api.register_android_plugin("dev.hebbian.ide.mobile", "QrScannerPlugin")?;
                Ok(())
            })
            .build(),
    );
    // The system file picker. Unlike the camera it exists on every target, so
    // there is no `cfg` here — the desktop shell this repo tests on gets the
    // same one dialog.
    let builder = builder.plugin(tauri_plugin_dialog::init());
    // The system browser, for http(s) links: the help site, the feedback form
    // and hyperlinks a terminal prints. The `external-links` capability scopes
    // it to http/https only.
    let builder = builder.plugin(tauri_plugin_opener::init());
    // Clipboard writes for the device public key and selected terminal text.
    let builder = builder.plugin(tauri_plugin_clipboard_manager::init());
    // Impact feedback on a gesture. Exists on every target — desktop is a no-op.
    let builder = builder.plugin(tauri_plugin_haptics::init());
    // OS notification permissions and local delivery on targets without APNs.
    let builder = builder.plugin(tauri_plugin_notification::init());
    // Face ID / fingerprint before an approval. Like the camera plugin, the
    // crate is `#![cfg(mobile)]`, so the desktop shell has no `init()`.
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_biometric::init());

    builder
        // Runs inside launch, after the notification plugin set its delegate:
        // a tap that launched the app reaches `push_activations`.
        .setup(|app| {
            #[cfg(target_os = "ios")]
            if let Err(error) = push_ios::install_response_delegate(app.handle()) {
                eprintln!("Alert taps will open the app without their agent: {error}");
            }
            received_file::clear(app);
            // At every start: nothing this phone keeps goes into a device
            // backup, and credentials an older build kept in files move into
            // the platform's credential store.
            if let Ok(own) = app.path().app_config_dir() {
                let root = shared_config::config_root(own.clone());
                // No configuration folder yet: a fresh install, which keeps
                // nothing an earlier install of the app left in the Keychain.
                let fresh = !root.exists() && !own.exists();
                device_backup::keep_out_of_backups(&own, &root);
                if let Err(error) = credential_store::start_clear(&root, fresh) {
                    eprintln!("An earlier install's credentials are cleared later: {error}");
                }
                if let Err(error) = hub_store::move_tokens(&root.join(hub_store::HUB_STORE_FILE)) {
                    eprintln!("Paired computers' tokens stay in their file for now: {error}");
                }
                if let Err(error) = identity_store::move_keys(&identities_dir(&root)) {
                    eprintln!("SSH keys stay in their files for now: {error}");
                }
            }
            if let Ok(push) = push_root(app.handle()) {
                if let Err(error) = push_key::move_key(&push) {
                    eprintln!("This phone's alert key stays in its file for now: {error}");
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_servers,
            save_server,
            add_ssh_host,
            read_ssh_private_key,
            delete_server,
            server_public_key,
            reset_device,
            save_identity,
            discover_sessions,
            resolve_session_successor,
            ssh_conversation_transcript,
            ssh_conversation_follow,
            ssh_conversation_images,
            ssh_agent_prompt,
            resolve_hub_session_successor,
            take_session_census,
            pair_from_scan,
            hub_git_status,
            hub_browse_folder,
            hub_create_folder,
            hub_session_accounts,
            hub_switch_session_account,
            hub_provider_move,
            hub_set_agent_setting,
            hub_remove_agent,
            hub_mark_agent_read,
            hub_settle_fault,
            hub_dismiss_unfinished,
            hub_create_pull_request,
            ssh_git_status,
            ssh_create_session,
            clipboard::read_terminal_clipboard,
            received_file::show_received_file,
            hub_file_diff,
            session_paste::hub_stage_session_file,
            session_paste::ssh_stage_session_file,
            hub_conversation::hub_conversation_transcript,
            hub_conversation::hub_resume_session,
            hub_conversation::hub_agent_prompt,
            hub_conversation::hub_agent_background_work,
            hub_conversation::hub_conversation_image,
            hub_conversation::hub_agent_chat_context,
            hub_conversation::hub_agent_chat_timeline,
            hub_conversation::hub_agent_chat_action,
            hub_agent_context::hub_agent_context,
            hub_watch::hub_agent_chat_watch,
            hub_watch::hub_conversation_watch,
            hub_watch::hub_personal_watch,
            hub_agent_spawn::hub_agent_spawn_offer,
            hub_agent_spawn::hub_agent_spawn_start,
            hub_agent_spawn::hub_agent_spawn_status,
            hub_agent_spawn::hub_agent_spawn_queue_list,
            hub_agent_spawn::hub_agent_spawn_queue_get,
            hub_agent_spawn::hub_agent_spawn_queue_start_now,
            hub_agent_spawn::hub_agent_spawn_queue_reorder,
            hub_agent_spawn::hub_agent_spawn_queue_remove,
            hub_agent_spawn::hub_agent_spawn_queue_undo,
            hub_secret::hub_secret,
            hub_secret::hub_secret_leave,
            hub_personal::hub_personal_query,
            hub_personal::hub_personal_command,
            hub_watch::hub_unwatch,
            hub_conversation::hub_agent_approval_answer,
            hub_conversation::hub_agent_question_answer,
            hub_key_asks::hub_ssh_key_answer,
            hub_folder_questions::hub_folder_answer,
            push::sync_push_notifications,
            push::push_activations,
            push::push_alert_actions,
            push::prepare_chat_alert,
            ssh_file_diff,
            hub_scm_write,
            hub_commit_detail,
            hub_set_reviewers,
            hub_preview,
            hub_probe,
            hub_open,
            hub_list,
            hub_forget,
            hub_layouts,
            pair_offline,
            pairing_flow_for,
            pairing_code_normalize,
            pairing_code_length,
            attach_session,
            attach_hub_session,
            terminal_attach::detach_session,
            terminal_attach::next_terminal_record,
            terminal_attach::send_terminal_record,
            device_identity_status,
            client_runtime_info,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dure mobile");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_and_probe_report_the_same_offer_errors() {
        use dure_hub_protocol::offer;

        #[derive(serde::Deserialize)]
        struct Case {
            case: String,
            pasted: String,
            code: String,
        }
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../testdata/offer-errors-v1.json")).unwrap();
        for entry in cases {
            let preview = hub_preview(entry.pasted.clone()).unwrap_err();
            let probe = CommandError::from(offer::decode(&entry.pasted).unwrap_err());
            for error in [preview, probe] {
                assert_eq!(error.code, entry.code, "{}", entry.case);
                assert!(!error.message.is_empty());
                assert!(
                    !error
                        .message
                        .contains(|c| matches!(c, '\u{AC00}'..='\u{D7A3}')),
                    "{error:?}"
                );
            }
        }
    }

    /// The screen's three questions about another provider reach the computer
    /// as its own requests, a default login as an absent one (#2857).
    #[test]
    fn the_screens_provider_move_becomes_the_computers_request() {
        use dure_hub_protocol::hello::HubRequest;
        let asked = |input: serde_json::Value| {
            HubRequest::from(serde_json::from_value::<ProviderMoveInput>(input).unwrap())
        };
        let session_id = "session-1".to_string();
        assert_eq!(
            asked(serde_json::json!({ "kind": "read", "sessionId": session_id })),
            HubRequest::ProviderMovesV1 {
                session_id: session_id.clone()
            }
        );
        assert_eq!(
            asked(serde_json::json!({
                "kind": "move", "sessionId": session_id, "actionId": "press-1",
                "agentId": "agent-1", "fromProvider": "claude", "toProvider": "codex",
                "accountId": null,
            })),
            HubRequest::MoveToProviderV1 {
                session_id: session_id.clone(),
                action_id: "press-1".into(),
                agent_id: "agent-1".into(),
                from_provider: "claude".into(),
                to_provider: "codex".into(),
                account_id: None,
            }
        );
        assert_eq!(
            asked(serde_json::json!({
                "kind": "cancel", "sessionId": session_id, "actionId": "press-2",
                "agentId": "agent-1", "changeId": "change-1",
            })),
            HubRequest::CancelProviderMoveV1 {
                session_id,
                action_id: "press-2".into(),
                agent_id: "agent-1".into(),
                change_id: "change-1".into(),
            }
        );
    }

    #[test]
    fn pairing_cleans_up_only_its_own_legacy_local_box() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("servers.json");
        let keys = directory.path().join("keys");
        let device = pairing_identity(&keys).unwrap();
        let entry: ServerEntry = serde_json::from_value(serde_json::json!({
            "id":"this-laptop", "label":"Laptop", "host":"localhost", "port":22,
            "username":"dev", "paired":true, "granted_by":["one"]
        }))
        .unwrap();
        let unknown = ServerEntry {
            username: "old".into(),
            granted_by: vec![],
            ..entry.clone()
        };
        let saved = server_store::adopt(&path, vec![entry.clone(), unknown]).unwrap();
        assert_eq!(saved.servers.len(), 2);
        store_attach_keys(&keys, &saved.servers, &device).unwrap();
        let other = ServerEntry {
            label: "Desktop".into(),
            host: "desktop.example".into(),
            granted_by: vec!["two".into()],
            ..entry.clone()
        };
        adopt_pairing(&path, &keys, vec![other], &device, Some("two")).unwrap();
        assert_eq!(server_store::load(&path).unwrap().servers, [entry]);
        assert!(identity_store::has_key(
            &keys,
            &saved.servers[0].id,
            KeyRole::Attach
        ));
        assert!(!identity_store::has_key(
            &keys,
            &saved.servers[1].id,
            KeyRole::Attach
        ));
        adopt_pairing(&path, &keys, vec![], &device, Some("one")).unwrap();
        assert!(server_store::load(&path).unwrap().servers.is_empty());
        assert!(!identity_store::has_key(
            &keys,
            &saved.servers[0].id,
            KeyRole::Attach
        ));
    }

    #[test]
    fn pairing_reports_the_row_that_received_the_key() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("servers.json");
        let keys = directory.path().join("keys");
        let device = pairing_identity(&keys).unwrap();
        let mut entry: ServerEntry = serde_json::from_value(serde_json::json!({
            "id":"build", "label":"Build", "host":"example", "port":22,
            "username":"alice", "paired":true, "granted_by":["one"]
        }))
        .unwrap();
        server_store::adopt(&path, vec![entry.clone()]).unwrap();
        entry.username = "bob".into();
        entry.granted_by = vec!["two".into()];
        let adopted = adopt_pairing(&path, &keys, vec![entry], &device, Some("two")).unwrap();
        assert_eq!(adopted.len(), 1);
        assert_ne!(adopted[0].entry.id, "build");
        assert!(adopted[0].has_attach_key);
        assert!(!identity_store::has_key(&keys, "build", KeyRole::Attach));
        let saved = server_store::load(&path).unwrap().servers;
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1], adopted[0].entry);
    }

    /// A key the phone's secure store does not keep reaches the screen the
    /// same from offline pairing as from online pairing: the store's code
    /// and error, ending in the Reset-device advice. The QR's own failures
    /// keep their codes.
    #[test]
    fn an_offline_pairing_the_store_refuses_reads_as_online_pairing_does() {
        use credential_store::memory::MemoryStore;
        use credential_store::{testing, RESET_ADVICE};
        use hmux_client::offline_pairing::OfflinePairingError;
        use offline_pairing::CompleteError;

        let credentials: &'static MemoryStore = Box::leak(Box::default());
        *credentials.refuse_writes.lock().unwrap() = true;
        let _platform = testing::use_store(credentials);
        let keys = tempfile::tempdir().unwrap();
        let refused = || {
            let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nkey\n-----END OPENSSH PRIVATE KEY-----";
            identity_store::store(keys.path(), "gate1", KeyRole::Attach, key).unwrap_err()
        };

        let online = CommandError::from(refused());
        let offline = CommandError::from(CompleteError::Key(refused()));
        assert_eq!(offline.code, "identity_not_kept");
        assert_eq!(
            (offline.code.as_str(), offline.message.as_str()),
            (online.code.as_str(), online.message.as_str())
        );
        assert!(
            offline.message.ends_with(RESET_ADVICE),
            "{}",
            offline.message
        );

        let rejected = CommandError::from(CompleteError::Payload(
            OfflinePairingError::WrongCodeOrTampered,
        ));
        assert_eq!(rejected.code, "pair_code_rejected");
    }

    /// A chat-owned agent reaches the screen as a row it opens on Chat, keyed
    /// by the agent id its layout seat uses, after the computer's sessions.
    #[test]
    fn a_chat_owned_agent_is_listed_as_a_chat_row() {
        let catalog = dure_hub_protocol::catalog::HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            layout: None,
            push_registration: None,
            chat_sessions: vec![dure_hub_protocol::agent_chat::HubChatSession {
                runs_on: None,
                agent_id: "agent-1".into(),
                provider_id: "claude".into(),
                display_title: Some("Fix the build".into()),
                presentation: None,
                box_id: "this-laptop".into(),
                box_label: "Laptop".into(),
                watch: true,
                mark_read: false,
            }],
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let ack = dure_hub_protocol::hello::HubHelloAck {
            agent_load_v1: false,
            attach_outcome: false,
            hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
            device_id: "device-1".into(),
            device_label: "phone".into(),
            newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
        };
        let probe = describe("hub-1", "Laptop", false, ack, &catalog);
        assert_eq!(probe.sessions.len(), 1);
        let row = &probe.sessions[0];
        assert!(row.agent_chat && row.chat_watch && row.ready && !row.conversation);
        assert_eq!(row.session.session_id, "agent-1");
        assert_eq!(row.session.session_name.as_deref(), Some("Fix the build"));
        assert_eq!(row.box_id, "this-laptop");
        let value = serde_json::to_value(row).expect("serializes");
        assert_eq!(value["agent_chat"], true);
        assert_eq!(value["session_id"], "agent-1");
    }

    /// A computer whose hub serves a newer phone feature than this phone
    /// shows tells the screen so; one at this phone's feature or older, or
    /// one that predates the number, tells it nothing.
    #[test]
    fn a_computer_that_serves_newer_phone_features_says_so() {
        use dure_hub_protocol::hello::{HubHelloAck, HUB_HELLO_VERSION, NEWEST_PHONE_FEATURE};
        let catalog = dure_hub_protocol::catalog::HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            layout: None,
            push_registration: None,
            chat_sessions: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let newer = |newest_phone_feature| {
            let ack = HubHelloAck {
                agent_load_v1: false,
                attach_outcome: false,
                hub_hello_version: HUB_HELLO_VERSION,
                device_id: "device-1".into(),
                device_label: "phone".into(),
                newest_phone_feature,
            };
            let probe = describe("hub-1", "Laptop", false, ack, &catalog);
            let value = serde_json::to_value(&probe).expect("serializes");
            (
                probe.newer_phone_feature,
                value.get("newer_phone_feature").cloned(),
            )
        };
        assert_eq!(
            newer(NEWEST_PHONE_FEATURE + 1),
            (
                Some(NEWEST_PHONE_FEATURE + 1),
                Some(serde_json::json!(NEWEST_PHONE_FEATURE + 1))
            )
        );
        for quiet in [NEWEST_PHONE_FEATURE, 0] {
            assert_eq!(newer(quiet), (None, None), "{quiet}");
        }
    }

    /// A computer is asked for what its agents say only where it serves that
    /// in this phone's version.
    #[test]
    fn the_screen_hears_whether_a_computer_serves_what_agents_say() {
        use dure_hub_protocol::personal::{HubPersonal, HUB_PERSONAL_VERSION};
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/personal-v1.json"
        ))
        .unwrap();
        let catalog: dure_hub_protocol::catalog::HubCatalog =
            serde_json::from_value(vector["catalog"].clone()).unwrap();
        let later = HubPersonal {
            version: HUB_PERSONAL_VERSION + 1,
            secret_v1: false,
            secret_until_v1: false,
            answers: true,
            messages_replace_v1: true,
            search_v1: true,
        };
        let before: dure_hub_protocol::catalog::HubCatalog =
            serde_json::from_value(vector["catalog_before_answers"].clone()).unwrap();
        let yes = Some(serde_json::json!(true));
        for (personal, told, answers) in [
            (catalog.personal, yes.clone(), yes.clone()),
            (before.personal, yes, None),
            (Some(later), None, None),
            (None, None, None),
        ] {
            let ack = dure_hub_protocol::hello::HubHelloAck {
                agent_load_v1: false,
                attach_outcome: false,
                hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
                device_id: "device-1".into(),
                device_label: "phone".into(),
                newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
            };
            let catalog = dure_hub_protocol::catalog::HubCatalog {
                personal,
                ..catalog.clone()
            };
            let probe = describe("hub-1", "Laptop", false, ack, &catalog);
            let value = serde_json::to_value(&probe).unwrap();
            assert_eq!(value.get("personal").cloned(), told, "{personal:?}");
            assert_eq!(
                value.get("personal_answers").cloned(),
                answers,
                "{personal:?}"
            );
            assert_eq!(
                value.get("personal_search_v1").cloned(),
                answers,
                "{personal:?}"
            );
            // Named since the same version as the answers here.
            assert_eq!(
                value.get("messages_replace_v1").cloned(),
                answers,
                "{personal:?}"
            );
        }
    }

    /// So do the folders an agent waits to start in.
    #[test]
    fn the_folders_that_wait_on_the_person_reach_the_screen() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/folder-question-v1.json"
        ))
        .unwrap();
        let mut catalog: dure_hub_protocol::catalog::HubCatalog =
            serde_json::from_value(vector["catalog"].clone()).unwrap();
        // One on no server is nobody's: it isn't shown as this computer's folder.
        let mut nameless = catalog.server_folder_questions[0].clone();
        nameless.server = None;
        catalog.server_folder_questions.push(nameless);
        let ack = dure_hub_protocol::hello::HubHelloAck {
            agent_load_v1: false,
            attach_outcome: false,
            hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
            device_id: "device-1".into(),
            device_label: "phone".into(),
            newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
        };
        let value =
            serde_json::to_value(describe("hub-1", "Laptop", false, ack, &catalog)).unwrap();
        assert_eq!(value["folder_answer"], true);
        let asked = |field: &str| vector["catalog"][field].as_array().unwrap().clone();
        assert_eq!(
            value["folder_questions"],
            serde_json::Value::from(
                [asked("folder_questions"), asked("server_folder_questions")].concat()
            )
        );
    }

    /// The server keys that wait on the person reach the screen as the
    /// catalog carries them, and say nothing from an older computer.
    #[test]
    fn the_keys_that_wait_on_the_person_reach_the_screen() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/ssh-key-ask-v1.json"
        ))
        .unwrap();
        let catalog: dure_hub_protocol::catalog::HubCatalog =
            serde_json::from_value(vector["catalog"].clone()).unwrap();
        let ack = || dure_hub_protocol::hello::HubHelloAck {
            agent_load_v1: false,
            attach_outcome: false,
            hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
            device_id: "device-1".into(),
            device_label: "phone".into(),
            newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
        };
        let probe = describe("hub-1", "Laptop", false, ack(), &catalog);
        let value = serde_json::to_value(&probe).unwrap();
        assert_eq!(value["ssh_key_answer"], true);
        assert_eq!(value["ssh_key_asks"][0]["host_id"], "host-1");
        assert_eq!(value["ssh_key_asks"][0]["asked_by"], "builder-2");
        assert_eq!(value["ssh_key_asks"][1]["plain"], false);

        let older = dure_hub_protocol::catalog::HubCatalog {
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
            ..catalog
        };
        let value =
            serde_json::to_value(describe("hub-1", "Laptop", false, ack(), &older)).unwrap();
        assert!(value.get("ssh_key_asks").is_none() && value.get("ssh_key_answer").is_none());
    }

    /// Home's relations and needs-person cards read what the computer said:
    /// the row's Agent and manager ids in its presentation, and the Host's
    /// exit record beside it. A chat-owned agent has no Host exit to carry.
    #[test]
    fn a_row_carries_its_agent_ids_and_the_hosts_exit_record() {
        use dure_hub_protocol::catalog::{
            HubCatalogEntry, SessionFailureSummary, SessionPresentation,
        };
        let presentation = SessionPresentation {
            agent_id: Some("agent-worker".into()),
            manager_agent_id: Some("agent-lead".into()),
            ..Default::default()
        };
        let failure = SessionFailureSummary {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "terminal-7".into(),
            occurred_unix_ms: "1700000000000".into(),
        };
        let catalog = dure_hub_protocol::catalog::HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: vec![HubCatalogEntry {
                session_id: "session-1".into(),
                session_name: Some("codex-14".into()),
                display_title: Some("Fix the build".into()),
                presentation: Some(presentation.clone()),
                workspace_id: "workspace-1".into(),
                session_class: "managed".into(),
                lifecycle: "exited".into(),
                provider_id: "claude".into(),
                runner_principal: "me".into(),
                runner_instance: "runner".into(),
                channel_epoch: "1".into(),
                host_instance_id: "host".into(),
                terminal_epoch: "terminal-7".into(),
                capabilities: Vec::new(),
                launch_program: None,
                conversation: false,
                background_work: false,
                approval_answer: false,
                question_answer: false,
                conversation_watch: false,
                prompt_while_working: true,
                prompt_images: true,
                paste_images: true,
                mark_read: false,
                last_conversation: true,
                resume_session: true,
                failure: Some(failure.clone()),
                box_id: "this-laptop".into(),
                box_label: "Laptop".into(),
            }],
            unreachable: Vec::new(),
            layout: None,
            push_registration: None,
            chat_sessions: vec![dure_hub_protocol::agent_chat::HubChatSession {
                runs_on: None,
                agent_id: "agent-chat".into(),
                provider_id: "claude".into(),
                display_title: None,
                presentation: Some(presentation),
                box_id: "this-laptop".into(),
                box_label: "Laptop".into(),
                watch: true,
                mark_read: false,
            }],
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let ack = dure_hub_protocol::hello::HubHelloAck {
            agent_load_v1: false,
            attach_outcome: false,
            hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
            device_id: "device-1".into(),
            device_label: "phone".into(),
            newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
        };
        let probe = describe("hub-1", "Laptop", false, ack, &catalog);
        let [session, chat] = &probe.sessions[..] else {
            panic!("two rows: {:?}", probe.sessions);
        };
        assert!(!session.ready);
        assert_eq!(session.session.failure.as_ref(), Some(&failure));
        assert_eq!(chat.session.failure, None);
        assert!(session.prompt_while_working);
        assert!(!chat.prompt_while_working);
        assert!(session.prompt_images);
        assert!(!chat.prompt_images);
        assert!(session.paste_images);
        assert!(!chat.paste_images);
        assert!(session.last_conversation);
        assert!(!chat.last_conversation);
        assert!(session.resume_session);
        assert!(!chat.resume_session);
        let value = serde_json::to_value(session).expect("serializes");
        assert_eq!(value["presentation"]["agentId"], "agent-worker");
        assert_eq!(value["presentation"]["managerAgentId"], "agent-lead");
        assert_eq!(
            value["failure"],
            serde_json::json!({
                "code": "provider_exited_at_sign_in",
                "terminal_epoch": "terminal-7",
                "occurred_unix_ms": "1700000000000",
            })
        );
        assert_eq!(
            serde_json::to_value(chat).unwrap()["failure"],
            serde_json::Value::Null
        );
    }

    fn build_box() -> dure_hub_protocol::offer::HostMachine {
        dure_hub_protocol::offer::HostMachine {
            user: "dev".into(),
            host_key_fingerprints: vec![format!("SHA256:{}", "A".repeat(43))],
        }
    }

    fn catalog_with_a_chat_agent() -> dure_hub_protocol::HubCatalog {
        dure_hub_protocol::HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: dure_hub_protocol::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            layout: None,
            push_registration: None,
            chat_sessions: vec![dure_hub_protocol::agent_chat::HubChatSession {
                runs_on: None,
                agent_id: "agent-chat".into(),
                provider_id: "claude".into(),
                display_title: None,
                presentation: None,
                box_id: "this-laptop".into(),
                box_label: "Laptop".into(),
                watch: true,
                mark_read: false,
            }],
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        }
    }

    fn probe_of(catalog: &dure_hub_protocol::HubCatalog) -> HubProbe {
        let ack = dure_hub_protocol::hello::HubHelloAck {
            agent_load_v1: false,
            attach_outcome: false,
            hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
            device_id: "device-1".into(),
            device_label: "phone".into(),
            newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
        };
        describe("hub-1", "Laptop", false, ack, catalog)
    }

    #[test]
    fn an_unchanged_layout_retries_a_failed_write_then_never_opens_the_file() {
        use dure_hub_protocol::catalog_changes::{answer, Mark};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("layouts.json");
        let temporary = path.with_extension("json.tmp");
        std::fs::create_dir(&temporary).unwrap();
        let mut list = catalog_with_a_chat_agent();
        list.layout = Some(Default::default());
        let cache = work_catalog::Catalogs::default();
        let mut snapshot = None;
        for step in 0..4 {
            let read = cache.begin("hub-1", "token", None);
            let (wire, next) = answer(&list, Mark(step.to_string()), snapshot.as_ref()).unwrap();
            let (_, held) = read.fetch(|_| Ok(((), wire.clone()))).unwrap();
            let mut probe = probe_of(&held.catalog);
            assert!(read.keep(held, || {
                remember_layout(&mut probe, || {
                    assert!(step < 3, "no file access after a successful write");
                    Ok(path.clone())
                });
                probe.layout_note.is_none()
            }));
            assert_eq!(probe.layout_note.is_some(), step < 2);
            if step == 1 {
                std::fs::remove_dir(&temporary).unwrap();
            }
            if step == 2 {
                assert!(layout_store::load(&path)
                    .unwrap()
                    .hubs
                    .contains_key("hub-1"));
            }
            snapshot = Some(next);
        }
    }

    #[test]
    fn catalog_answer_clock_reaches_the_phone_only_when_sent() {
        let catalog = catalog_with_a_chat_agent();
        let mut older = serde_json::to_value(probe_of(&catalog)).unwrap();
        assert!(older.get("now_unix_ms").is_none());
        let mut wire = serde_json::to_value(catalog).unwrap();
        wire["now_unix_ms"] = serde_json::json!(1_750_000_000_000_u64);
        let newer = serde_json::from_value(wire).unwrap();
        let mut shown = serde_json::to_value(probe_of(&newer)).unwrap();
        assert_eq!(shown["now_unix_ms"].take(), 1_750_000_000_000_u64);
        shown.as_object_mut().unwrap().remove("now_unix_ms");
        // The host label revision is one counter for the whole process, and
        // tests running beside this one rename hosts and move it on between
        // the two descriptions; it is not what the catalog's clock changes.
        for description in [&mut older, &mut shown] {
            description
                .as_object_mut()
                .unwrap()
                .remove("host_labels_revision");
        }
        assert_eq!(shown, older);
    }

    #[test]
    fn working_turn_reaches_the_phone_for_chat_agents() {
        let mut catalog = catalog_with_a_chat_agent();
        let wire = serde_json::json!({
            "displayState": "working", "workingSinceMs": 42,
            "progressUnconfirmed": true, "programReport": "Running tests"
        });
        catalog.chat_sessions[0].presentation = Some(serde_json::from_value(wire.clone()).unwrap());
        let shown = serde_json::to_value(probe_of(&catalog)).unwrap();
        assert_eq!(shown["sessions"][0]["presentation"], wire);
    }

    /// Which account a computer reached its boxes as, and where its chat
    /// agents run, reach the screen as it reads them (`hostAccounts.ts`). A
    /// computer that says neither sends neither.
    #[test]
    fn a_computer_s_boxes_reach_the_screen() {
        let mut catalog = catalog_with_a_chat_agent();
        let shown = |catalog: &dure_hub_protocol::HubCatalog| {
            serde_json::to_value(probe_of(catalog)).unwrap()
        };
        let older = shown(&catalog);
        assert_eq!(older.get("boxes"), None);
        assert_eq!(older["sessions"][0].get("runs_on"), None);

        catalog.name_box("ssh:build-box".into(), build_box());
        catalog.chat_sessions[0].runs_on = Some("ssh:build-box".into());
        let named = shown(&catalog);
        assert_eq!(
            named["boxes"],
            serde_json::json!([{
                "box_id": "ssh:build-box",
                "user": "dev",
                "host_key_fingerprints": build_box().host_key_fingerprints,
            }])
        );
        assert_eq!(named["sessions"][0]["runs_on"], "ssh:build-box");
    }

    /// What a catalog says of its computer is kept on the computer's entry, and
    /// the screen gets a box the computer could not read this time from there.
    #[test]
    fn a_catalog_teaches_its_computer_s_entry_and_is_completed_from_it() {
        let mut catalog = catalog_with_a_chat_agent();
        catalog.name_box("ssh:build-box".into(), build_box());
        catalog.chat_sessions[0].runs_on = Some("ssh:build-box".into());
        catalog.held_hosts = true;
        let entry = serde_json::json!({
            "id": "hub-1", "box_label": "Laptop", "endpoint": "192.168.0.12:47823",
            "fingerprint": "hub-1", "token": "token-1",
        });
        let mut document = hub_store::HubDocument::default();
        document.hubs.push(serde_json::from_value(entry).unwrap());
        let mut read = |catalog: &dure_hub_protocol::HubCatalog| {
            let mut probe = probe_of(catalog);
            (probe.teach(&mut document), probe.boxes)
        };
        let named = catalog.boxes.clone();
        assert_eq!(read(&catalog), (true, named.clone()));
        catalog.boxes.clear();
        assert_eq!(read(&catalog), (false, named.clone()));
        catalog.held_hosts = false;
        assert_eq!(read(&catalog), (true, named.clone()));
        let hub = &document.hubs[0];
        assert_eq!(hub.device_id.as_deref(), Some("device-1"));
        assert_eq!((hub.held_hosts, &hub.boxes), (false, &named));
    }

    #[test]
    fn runtime_info_reports_the_protocol_version_from_the_embedded_client() {
        let info = runtime_info();

        assert_eq!(info.protocol_major, 1);
        assert_eq!(info.withheld_over_relay.len(), 3);
    }

    /// The standing notice is the only thing between a working attach and a
    /// screen that reads as a finished remote terminal.
    #[test]
    fn runtime_info_carries_the_limitations_the_ui_must_show() {
        let info = runtime_info();

        assert!(!info.limitations.is_empty());
    }

    /// The sheet reads the protocol's own shapes: the default account stays
    /// id- and label-less, and the outcome is the word the screen branches on.
    #[test]
    fn an_account_answer_reaches_the_screen_in_the_protocol_shape() {
        use dure_hub_protocol::session_account::{
            AccountUsage, HubSessionAccountResult, SeparateLimitUsage, SessionAccountChoice,
            SessionAccountOutcome as Outcome, UsageWindow,
        };
        let mut result = HubSessionAccountResult::answered(
            Outcome::InProgress,
            vec![
                SessionAccountChoice {
                    account_id: None,
                    label: None,
                    current: false,
                    pending: false,
                    usage: None,
                    separate_limits: Vec::new(),
                    agent_ran: None,
                    unnamed: false,
                    signed_out: None,
                    login_expires_at_ms: None,
                    outside_project: None,
                    outside_project_confirm: None,
                },
                SessionAccountChoice {
                    account_id: Some("account-work".into()),
                    label: Some("Work".into()),
                    current: true,
                    pending: false,
                    usage: Some(AccountUsage {
                        used_percent: 97,
                        window: UsageWindow::FiveHour,
                        resets_in: Some("1h 5m".into()),
                    }),
                    separate_limits: vec![SeparateLimitUsage {
                        name: Some("Fable 5.1".into()),
                        used_percent: 100,
                        window: Some(UsageWindow::Weekly),
                        resets_in: Some("1d 2h".into()),
                    }],
                    agent_ran: Some(false),
                    unnamed: false,
                    signed_out: None,
                    login_expires_at_ms: None,
                    outside_project: None,
                    outside_project_confirm: None,
                },
            ],
        );
        let older = serde_json::to_value(SessionAccountOutcome::from(result.clone())).unwrap();
        assert!(older.get("session_id").is_none());
        result.session_id = Some("session-2".into());
        let outcome = SessionAccountOutcome::from(result);
        let value = serde_json::to_value(outcome).expect("serializes");
        assert_eq!(value["outcome"], "in_progress");
        assert_eq!(value["session_id"], "session-2");
        assert_eq!(value["accounts"], older["accounts"]);
        assert_eq!(
            value["accounts"][0],
            serde_json::json!({ "current": false, "pending": false })
        );
        assert_eq!(value["accounts"][1]["usage"]["window"], "five_hour");
        assert_eq!(value["accounts"][1]["agent_ran"], false);
        assert_eq!(
            value["accounts"][1]["separate_limits"],
            serde_json::json!([
                { "name": "Fable 5.1", "used_percent": 100, "window": "weekly", "resets_in": "1d 2h" }
            ])
        );
        assert_eq!(value["detail"], serde_json::Value::Null);
    }

    #[test]
    fn a_switch_input_reads_the_screen_s_camel_case() {
        let input: SwitchSessionAccountInput = serde_json::from_value(serde_json::json!({
            "sessionId": "session-1",
            "actionId": "press-1",
            "accountId": null,
            "confirmRestart": true,
        }))
        .expect("reads");
        assert_eq!(input.session_id, "session-1");
        assert_eq!(input.account_id, None);
        assert!(input.confirm_restart);
    }

    #[test]
    fn an_unknown_key_role_is_refused_rather_than_defaulted() {
        let error = parse_role("controller").expect_err("an unknown role must be refused");

        assert_eq!(error.code, "identity_unknown_role");
    }

    #[test]
    fn the_two_key_roles_parse() {
        assert_eq!(parse_role("attach").expect("attach"), KeyRole::Attach);
        assert_eq!(parse_role("list").expect("list"), KeyRole::List);
    }

    /// 노트북의 1단계 QR 은 설치 페이지 주소다. 그것을 SSH 해독기로 흘려보내면
    /// "hmux 페어링 코드가 아닙니다" 로 끝나고, 사용자는 무엇을 해야 하는지
    /// 모른다 — 그래서 주소는 주소로 갈린다.
    #[test]
    fn a_web_address_is_told_apart_from_a_pairing_code() {
        assert_eq!(
            pairing_flow_for("https://github.com/hebbianai/releases/latest".into()),
            "link"
        );
        assert_eq!(
            pairing_flow_for("  http://example.test/app ".into()),
            "link"
        );
    }

    /// 갈래는 페어링 코드를 하나도 가로채지 않는다.
    #[test]
    fn pairing_codes_keep_their_own_flows() {
        assert_eq!(pairing_flow_for("dure-hub:3?o=abc".into()), "hub");
        assert_eq!(pairing_flow_for("dure-hub:4?o=abc".into()), "hub");
        assert_eq!(
            pairing_flow_for("hmux-pair:1?a=192.168.0.12&p=47821".into()),
            "online"
        );
    }

    #[test]
    fn hub_probe_teach_sanitizes_older_desktop_backfill_and_rewrites_own_box_label() {
        let account = dure_hub_protocol::offer::HostMachine {
            user: "dev".into(),
            host_key_fingerprints: vec!["SHA256:host-key".into()],
        };
        let mut document = hub_store::HubDocument::default();
        hub_store::upsert(
            &mut document,
            hub_store::HubEntry {
                id: "SHA256:laptop".into(),
                box_label: "MacBook".into(),
                endpoint: "10.0.0.1:4000".into(),
                fingerprint: "SHA256:laptop".into(),
                token: "tok-laptop".into(),
                relay_endpoint: None,
                server_id: None,
                push_registration: None,
                device_id: None,
                account: None,
                held_hosts: false,
                boxes: Vec::new(),
                told_hosts: Vec::new(),
                offline_since_unix_ms: None,
                direct_hosts: None,
            },
        )
        .expect("laptop");
        hub_store::upsert(
            &mut document,
            hub_store::HubEntry {
                id: "SHA256:host".into(),
                box_label: "Old Host".into(),
                endpoint: "10.0.0.2:4000".into(),
                fingerprint: "SHA256:host".into(),
                token: "tok-host".into(),
                relay_endpoint: None,
                server_id: None,
                push_registration: None,
                device_id: None,
                account: Some(account.clone()),
                held_hosts: false,
                boxes: Vec::new(),
                told_hosts: Vec::new(),
                offline_since_unix_ms: None,
                direct_hosts: None,
            },
        )
        .expect("host");

        let before_revision = host_labels_revision();
        let mut laptop_catalog = catalog_with_a_chat_agent();
        laptop_catalog.chat_sessions[0].box_id = "box-1".into();
        laptop_catalog.chat_sessions[0].box_label = "  Prod\u{202E}\u{0007} Box  ".into();
        laptop_catalog.boxes = vec![dure_hub_protocol::catalog::HubBox {
            box_id: "box-1".into(),
            box_label: None,
            account,
        }];
        let mut laptop_probe = probe_of(&laptop_catalog);
        laptop_probe.id = "SHA256:laptop".into();

        assert!(laptop_probe.teach(&mut document));
        assert!(laptop_probe.host_labels_revision > before_revision);
        assert_eq!(
            document
                .hubs
                .iter()
                .find(|row| row.id == "SHA256:host")
                .map(|row| row.box_label.as_str()),
            Some("Prod Box")
        );

        let mut host_catalog = catalog_with_a_chat_agent();
        host_catalog.chat_sessions[0].box_id = hub_personal::OWN_BOX.into();
        host_catalog.chat_sessions[0].box_label = "Old Host".into();
        let mut host_probe = probe_of(&host_catalog);
        host_probe.id = "SHA256:host".into();
        host_probe.box_label = "Old Host".into();

        host_probe.teach(&mut document);
        assert_eq!(host_probe.box_label, "Prod Box");
        assert_eq!(host_probe.sessions[0].box_label, "Prod Box");
    }
}
