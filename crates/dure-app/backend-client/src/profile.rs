//! The profile catalog (`backend-profiles.json`): what each profile names,
//! how it is validated and read, and which profile a caller selects.
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app_protocol::MAX_ACCEPTED_BACKEND_CAPABILITIES_V1;
use dure_private_files::{Entry, open_without_following};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::kept_file::{FileState, owner_only_regular};
use crate::{
    DureBackendTransportError, PERSISTENT_CAPABILITY, SSH_GATEWAY_CAPABILITY, host_links,
    route_authority, ssh_references,
};

// Profiles store their backend's capability list, so the profile catalog is
// read up to the size the CLI accepts (`MAX_BACKEND_PROFILES_READ_BYTES`).
pub const MAX_PROFILE_CATALOG_BYTES: u64 = 1024 * 1024;
pub const MAX_SSH_REFERENCE_CATALOG_BYTES: u64 = 64 * 1024;
pub const MAX_PROFILES: usize = 32;

// Keep the desktop reader aligned with cli/lib/backend-profiles.mjs, which is
// the canonical writer for local and remote backend profile deadlines.
// Recovery-class operations (rehost, credential switch, provider relaunch)
// get 180s at the control plane; the transport backstop sits just above so
// the backend's own deadline always fires first with its cleaner error.
pub const MAX_DEADLINE_MS: u64 = 190_000;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackendCatalog {
    pub schema_version: u16,
    pub kind: String,
    pub profiles: Vec<BackendProfile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackendProfile {
    pub id: String,
    #[serde(default)]
    pub default: bool,
    pub transport: ProfileTransport,
    #[serde(default, deserialize_with = "present")]
    pub ssh: Option<Box<ProfileSsh>>,
    pub auth: ProfileAuth,
    pub trust: ProfileTrust,
    pub expected: ExpectedBackend,
    #[serde(default = "default_deadline_ms")]
    pub deadline_ms: u64,
}

/// The optional SSH record replaces all three side catalogs together. A
/// missing link or alias in this record must stay missing during rollback.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileSsh {
    pub known_hosts_file: PathBuf,
    #[serde(default, deserialize_with = "present")]
    pub identity_file: Option<PathBuf>,
    #[serde(default, deserialize_with = "present")]
    pub ssh_config_alias: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub host_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub generation: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub instance_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub release: Option<String>,
    pub last_automatic_repin: Option<serde_json::Value>,
}

// Explicit null must not silently select an older route or side catalog.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl ProfileSsh {
    fn valid_for(&self, profile: &BackendProfile) -> bool {
        matches!(profile.transport, ProfileTransport::Ssh { .. })
            && ssh_references::valid_path(&self.known_hosts_file)
            && self.identity_file.is_some()
                == matches!(profile.auth, ProfileAuth::IdentityFile { .. })
            && self
                .identity_file
                .as_deref()
                .is_none_or(ssh_references::valid_path)
            && self
                .ssh_config_alias
                .as_deref()
                .is_none_or(crate::ssh_route::is_ssh_host_word)
            && self
                .host_id
                .as_deref()
                .is_none_or(dure_app_protocol::valid_app_ssh_host_id)
    }
}

impl BackendProfile {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn deadline(&self) -> Duration {
        Duration::from_millis(self.deadline_ms)
    }

    pub fn same_profile_id(&self, other: &Self) -> bool {
        self.id == other.id
    }

    pub fn matches_reconcile_receipt(
        &self,
        profile_id: &str,
        transport_kind: &str,
        backend_id: &str,
        generation: &str,
    ) -> bool {
        self.id == profile_id
            && matches!(
                (&self.transport, transport_kind),
                (ProfileTransport::Local { .. }, "local")
            )
            && self.expected.backend_id == backend_id
            && self.expected.generation == generation
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProfileTransport {
    Local {
        endpoint: ProfileEndpoint,
    },
    Ssh {
        host: String,
        port: u16,
        user: String,
        endpoint: ProfileEndpoint,
        #[serde(default = "default_true", rename = "batchMode")]
        batch_mode: bool,
        #[serde(
            default = "default_strict_host_key_checking",
            rename = "strictHostKeyChecking"
        )]
        strict_host_key_checking: String,
        #[serde(default, rename = "connectTimeoutMs")]
        connect_timeout_ms: Option<u64>,
    },
}

impl ProfileTransport {
    /// Where a backend on this computer listens
    /// ([`ProfileEndpoint::local_address`]). Nothing for a server's.
    #[must_use]
    pub fn local_address(&self) -> Option<&Path> {
        match self {
            Self::Local { endpoint } => endpoint.local_address(),
            Self::Ssh { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProfileEndpoint {
    UnixSocket { path: PathBuf },
    WindowsNamedPipe { name: String },
    Tcp { host: String, port: u16 },
}

impl ProfileEndpoint {
    /// Where a backend on this computer listens: the path of its socket, and
    /// on Windows the name of its pipe. Nothing for an endpoint that no
    /// backend has on this system.
    #[must_use]
    pub fn local_address(&self) -> Option<&Path> {
        #[cfg(unix)]
        return match self {
            Self::UnixSocket { path } => Some(path.as_path()).filter(|path| is_socket_path(path)),
            Self::WindowsNamedPipe { .. } | Self::Tcp { .. } => None,
        };
        #[cfg(windows)]
        match self {
            Self::WindowsNamedPipe { name } => {
                Some(Path::new(name)).filter(|name| crate::local_stream::is_pipe_of_a_backend(name))
            }
            Self::UnixSocket { .. } | Self::Tcp { .. } => None,
        }
    }
}

/// Whether `path` can be a socket on a macOS or Linux computer, whichever
/// system asks.
fn is_socket_path(path: &Path) -> bool {
    let path = path.to_string_lossy();
    path.starts_with('/') && path.len() <= 1_024 && !path.chars().any(char::is_control)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProfileAuth {
    Peer,
    SshAgent,
    IdentityFile { reference: String },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProfileTrust {
    LocalPeer,
    KnownHosts { reference: String },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedBackend {
    pub backend_id: String,
    pub generation: String,
    pub protocol: ProtocolRange,
    #[serde(deserialize_with = "sorted_capabilities")]
    pub capabilities: Vec<String>,
}

pub fn sorted_capabilities<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut capabilities = Vec::<String>::deserialize(deserializer)?;
    capabilities.sort();
    Ok(capabilities)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProtocolRange {
    pub minimum: ProtocolVersion,
    pub maximum: ProtocolVersion,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    pub path: PathBuf,
    pub digest: [u8; 32],
    pub state: FileState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshReferences {
    pub known_hosts_file: FileIdentity,
    pub identity_file: Option<FileIdentity>,
    /// The SSH config alias the profile follows when it dials
    /// ([`crate::ssh_route`]), recorded beside the reference catalog.
    pub ssh_config_alias: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedProfile {
    pub profile: BackendProfile,
    pub ssh_references: Option<SshReferences>,
    /// The app SSH Host an SSH profile is the backend of
    /// ([`crate::host_links`]); none where its link can't be read.
    pub app_host_id: Option<String>,
    pub catalog_profile_ids: BTreeSet<String>,
}

impl SelectedProfile {
    pub fn same_connection_identity(&self, other: &Self) -> bool {
        route_authority::authority_for(self).same_route(&route_authority::authority_for(other))
    }

    pub fn same_observation_target(&self, other: &Self) -> bool {
        self.profile.id == other.profile.id
            && self.profile.expected.backend_id == other.profile.expected.backend_id
            && match (&self.profile.transport, &other.profile.transport) {
                (ProfileTransport::Local { .. }, ProfileTransport::Local { .. }) => true,
                (
                    ProfileTransport::Ssh {
                        host: left_host,
                        port: left_port,
                        user: left_user,
                        ..
                    },
                    ProfileTransport::Ssh {
                        host: right_host,
                        port: right_port,
                        user: right_user,
                        ..
                    },
                ) => left_host == right_host && left_port == right_port && left_user == right_user,
                _ => false,
            }
    }
}

#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    pub ssh_command: PathBuf,
    /// The Hmux whose `ssh-route-stdio` carries a profile that follows an SSH
    /// config alias over that alias's route. Without one, such a profile is
    /// refused.
    pub route_command: Option<PathBuf>,
    pub profile_selector_override: Option<String>,
    pub ssh_reference_profile_override: Option<String>,
    pub known_hosts_override: Option<PathBuf>,
    pub identity_override: Option<PathBuf>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            ssh_command: crate::ssh::profile_ssh_program(),
            route_command: None,
            profile_selector_override: None,
            ssh_reference_profile_override: None,
            known_hosts_override: None,
            identity_override: None,
        }
    }
}

pub fn default_true() -> bool {
    true
}

pub fn default_strict_host_key_checking() -> String {
    "yes".into()
}

pub fn default_deadline_ms() -> u64 {
    10_000
}

pub fn effective_connect_timeout_ms(profile: &BackendProfile) -> u64 {
    match &profile.transport {
        ProfileTransport::Ssh {
            connect_timeout_ms, ..
        } => connect_timeout_ms.unwrap_or_else(|| 5_000.min(profile.deadline_ms)),
        ProfileTransport::Local { .. } => profile.deadline_ms,
    }
}

pub fn valid_profile_id(value: &str) -> bool {
    dure_app_protocol::valid_backend_profile_id(value)
}

pub fn valid_token(value: &str, maximum: usize) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= maximum
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

pub fn valid_capability(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && (bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

pub fn valid_ssh_host(value: &str) -> bool {
    dure_app_protocol::valid_ssh_host(value)
}

pub fn valid_ssh_user(value: &str) -> bool {
    dure_app_protocol::valid_ssh_user(value)
}

pub fn validate_reference(reference: &str, prefix: &str) -> bool {
    reference.strip_prefix(prefix).is_some_and(valid_profile_id)
}

pub fn compare_version(left: &ProtocolVersion, right: &ProtocolVersion) -> std::cmp::Ordering {
    (left.major, left.minor).cmp(&(right.major, right.minor))
}

pub fn validate_profile(profile: &BackendProfile) -> Result<(), DureBackendTransportError> {
    let capabilities = profile
        .expected
        .capabilities
        .iter()
        .collect::<BTreeSet<_>>();
    if profile
        .ssh
        .as_ref()
        .is_some_and(|ssh| !ssh.valid_for(profile))
        || !valid_profile_id(&profile.id)
        || !valid_profile_id(&profile.expected.backend_id)
        || !valid_token(&profile.expected.generation, 128)
        || compare_version(
            &profile.expected.protocol.minimum,
            &profile.expected.protocol.maximum,
        )
        .is_gt()
        || profile.expected.capabilities.len() > MAX_ACCEPTED_BACKEND_CAPABILITIES_V1
        || capabilities.len() != profile.expected.capabilities.len()
        || profile
            .expected
            .capabilities
            .iter()
            .any(|capability| !valid_capability(capability))
        || profile.deadline_ms == 0
        || profile.deadline_ms > MAX_DEADLINE_MS
    {
        return Err(DureBackendTransportError::new(
            "backend_transport_profile_invalid",
            "the selected backend profile is invalid",
        ));
    }
    match (&profile.transport, &profile.auth, &profile.trust) {
        (ProfileTransport::Local { endpoint }, ProfileAuth::Peer, ProfileTrust::LocalPeer)
            if endpoint.local_address().is_some() =>
        {
            Ok(())
        }
        (
            ProfileTransport::Ssh {
                host,
                port,
                user,
                endpoint:
                    ProfileEndpoint::Tcp {
                        host: endpoint_host,
                        port: endpoint_port,
                    },
                batch_mode,
                strict_host_key_checking,
                connect_timeout_ms,
            },
            auth,
            ProfileTrust::KnownHosts { reference },
        ) if valid_ssh_host(host)
            && *port > 0
            && valid_ssh_user(user)
            && valid_ssh_host(endpoint_host)
            && *endpoint_port > 0
            && *batch_mode
            && strict_host_key_checking == "yes"
            && connect_timeout_ms
                .is_none_or(|timeout| timeout > 0 && timeout <= profile.deadline_ms)
            && validate_reference(reference, "known-hosts-profile:")
            && (matches!(auth, ProfileAuth::SshAgent)
                || matches!(auth, ProfileAuth::IdentityFile { reference } if validate_reference(reference, "credential-profile:"))) =>
        {
            Ok(())
        }
        (
            ProfileTransport::Ssh {
                host,
                port,
                user,
                endpoint: ProfileEndpoint::UnixSocket { path },
                batch_mode,
                strict_host_key_checking,
                connect_timeout_ms,
            },
            auth,
            ProfileTrust::KnownHosts { reference },
        ) if valid_ssh_host(host)
            && *port > 0
            && valid_ssh_user(user)
            && is_socket_path(path)
            && profile
                .expected
                .capabilities
                .iter()
                .any(|capability| capability == SSH_GATEWAY_CAPABILITY)
            && *batch_mode
            && strict_host_key_checking == "yes"
            && connect_timeout_ms
                .is_none_or(|timeout| timeout > 0 && timeout <= profile.deadline_ms)
            && validate_reference(reference, "known-hosts-profile:")
            && (matches!(auth, ProfileAuth::SshAgent)
                || matches!(auth, ProfileAuth::IdentityFile { reference } if validate_reference(reference, "credential-profile:"))) =>
        {
            Ok(())
        }
        _ => Err(DureBackendTransportError::new(
            "backend_transport_profile_invalid",
            "the selected backend profile is invalid",
        )),
    }
}

/// A catalog that is there and can't be opened or read: no permission, a
/// symlink, too many open files, an I/O error. It says nothing of which
/// backends this computer has, unlike a missing one
/// (`backend_transport_profile_unavailable`), which has none (#4302).
fn unreadable() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_profile_unreadable",
        "the backend profile catalog could not be read",
    )
}

pub fn read_owner_file(path: &Path) -> Result<Vec<u8>, DureBackendTransportError> {
    // Whatever is wrong with it is told by opening it.
    let _ = Entry::closed_at(path);
    let mut file =
        open_without_following(path, OpenOptions::new().read(true)).map_err(|error| match error
            .kind()
        {
            std::io::ErrorKind::NotFound => DureBackendTransportError::new(
                "backend_transport_profile_unavailable",
                "the backend profile catalog is unavailable",
            ),
            _ => unreadable(),
        })?;
    let before = Entry::of(&file).map_err(|_| unreadable())?;
    if !owner_only_regular(&before, MAX_PROFILE_CATALOG_BYTES) {
        return Err(DureBackendTransportError::new(
            "backend_transport_profile_untrusted",
            before
                .way_out()
                .unwrap_or("the backend profile catalog is not an owner-only regular file"),
        ));
    }
    let before = FileState::of(&before);
    let mut source = Vec::with_capacity(before.size as usize);
    (&mut file)
        .take(MAX_PROFILE_CATALOG_BYTES + 1)
        .read_to_end(&mut source)
        .map_err(|_| unreadable())?;
    let after = Entry::of(&file).map_err(|_| unreadable())?;
    if source.len() as u64 != before.size || !before.same_content(&FileState::of(&after)) {
        return Err(DureBackendTransportError::new(
            "backend_transport_profile_changed",
            "the backend profile catalog changed while it was read",
        ));
    }
    Ok(source)
}

const CATALOG_FILE: &str = "backend-profiles.json";

/// Whether there is no catalog at `root`: no profile was added, or the last
/// one was removed, which takes the catalog with it.
pub fn has_no_catalog(root: &Path) -> bool {
    std::fs::symlink_metadata(root.join(CATALOG_FILE))
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

pub fn read_catalog(root: &Path) -> Result<BackendCatalog, DureBackendTransportError> {
    let source = read_owner_file(&root.join(CATALOG_FILE))?;
    let catalog: BackendCatalog = serde_json::from_slice(&source).map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_profile_invalid",
            "the backend profile catalog is invalid",
        )
    })?;
    if catalog.schema_version != 1
        || catalog.kind != "dure.backend_profiles"
        || catalog.profiles.is_empty()
        || catalog.profiles.len() > MAX_PROFILES
    {
        return Err(DureBackendTransportError::new(
            "backend_transport_profile_invalid",
            "the backend profile catalog is invalid",
        ));
    }
    let mut ids = BTreeSet::new();
    let mut defaults = Vec::new();
    let mut hosts = BTreeSet::new();
    for profile in &catalog.profiles {
        validate_profile(profile)?;
        if profile
            .ssh
            .as_ref()
            .and_then(|ssh| ssh.host_id.as_ref())
            .is_some_and(|host| !hosts.insert(host))
        {
            return Err(DureBackendTransportError::new(
                "backend_transport_profile_invalid",
                "the backend profile catalog contains duplicate Host links",
            ));
        }
        if !ids.insert(profile.id.clone()) {
            return Err(DureBackendTransportError::new(
                "backend_transport_profile_invalid",
                "the backend profile catalog contains duplicate ids",
            ));
        }
        if profile.default {
            defaults.push(profile.id.clone());
        }
    }
    if defaults.len() > 1 {
        return Err(DureBackendTransportError::new(
            "backend_transport_profile_invalid",
            "the backend profile catalog has multiple defaults",
        ));
    }
    Ok(catalog)
}

fn selected_entry<'a>(
    catalog: &'a BackendCatalog,
    config: &RuntimeConfig,
    explicit_selector: Option<&str>,
) -> Result<&'a BackendProfile, DureBackendTransportError> {
    let defaults: Vec<_> = catalog
        .profiles
        .iter()
        .filter(|profile| profile.default)
        .map(|profile| profile.id.clone())
        .collect();
    let selector = explicit_selector
        .map(str::to_owned)
        .or_else(|| config.profile_selector_override.clone())
        .or_else(|| std::env::var("DURE_BACKEND_PROFILE").ok())
        .filter(|selector| !selector.is_empty());
    let selected_id = match selector {
        Some(selector) if valid_profile_id(&selector) => selector,
        Some(_) => {
            return Err(DureBackendTransportError::new(
                "backend_transport_profile_invalid",
                "the backend profile selector is invalid",
            ));
        }
        None if defaults.len() == 1 => defaults[0].clone(),
        None => {
            return Err(DureBackendTransportError::new(
                "backend_transport_profile_unavailable",
                "no unique default backend profile is available",
            ));
        }
    };
    catalog
        .profiles
        .iter()
        .find(|profile| profile.id == selected_id)
        .ok_or_else(|| {
            DureBackendTransportError::new(
                "backend_transport_profile_unavailable",
                "the selected backend profile does not exist",
            )
        })
}

/// Whether `explicit_selector` selects a server. The catalog alone says it: a
/// server whose key was withdrawn is one all the same. Until this computer's
/// backend has started there may be no catalog, and then it is not one.
pub fn names_server(root: &Path, config: &RuntimeConfig, explicit_selector: Option<&str>) -> bool {
    read_catalog(root).is_ok_and(|catalog| {
        selected_entry(&catalog, config, explicit_selector)
            .is_ok_and(|profile| matches!(profile.transport, ProfileTransport::Ssh { .. }))
    })
}

pub fn selected_profile(
    root: &Path,
    config: &RuntimeConfig,
    explicit_selector: Option<&str>,
) -> Result<SelectedProfile, DureBackendTransportError> {
    let catalog = read_catalog(root)?;
    let ids = catalog
        .profiles
        .iter()
        .map(|profile| profile.id.clone())
        .collect();
    let profile = selected_entry(&catalog, config, explicit_selector)?;
    let ssh_references = match (&profile.transport, profile.ssh.as_deref()) {
        (ProfileTransport::Local { .. }, _) => None,
        (ProfileTransport::Ssh { .. }, Some(ssh)) => Some(ssh_references::from_paths(
            &profile.auth,
            ssh.known_hosts_file.clone(),
            ssh.identity_file.clone(),
            ssh.ssh_config_alias.clone(),
        )?),
        (ProfileTransport::Ssh { .. }, None) => Some(ssh_references::resolve(
            root,
            &profile.id,
            &profile.auth,
            &profile.trust,
            ssh_references::Compatibility {
                profile_id: config
                    .ssh_reference_profile_override
                    .clone()
                    .or_else(|| std::env::var("DURE_BACKEND_SSH_REFERENCE_PROFILE").ok())
                    .filter(|value| !value.is_empty()),
                known_hosts_file: config.known_hosts_override.clone().or_else(|| {
                    std::env::var_os("DURE_BACKEND_KNOWN_HOSTS_FILE").map(PathBuf::from)
                }),
                identity_file: config
                    .identity_override
                    .clone()
                    .or_else(|| std::env::var_os("DURE_BACKEND_IDENTITY_FILE").map(PathBuf::from)),
            },
        )?),
    };
    let app_host_id = match &profile.transport {
        ProfileTransport::Local { .. } => None,
        ProfileTransport::Ssh { .. } => host_links::profile_links(root, &catalog.profiles)
            .0
            .into_iter()
            .find(|link| link.profile_id == profile.id)
            .map(|link| link.host_id),
    };
    Ok(SelectedProfile {
        profile: profile.clone(),
        ssh_references,
        app_host_id,
        catalog_profile_ids: ids,
    })
}

pub fn required_capabilities(
    selected: &SelectedProfile,
    operation_capability: &'static str,
) -> Result<Vec<&'static str>, DureBackendTransportError> {
    let mut required = vec![operation_capability];
    if operation_capability != PERSISTENT_CAPABILITY {
        required.push(PERSISTENT_CAPABILITY);
    }
    if matches!(
        &selected.profile.transport,
        ProfileTransport::Ssh {
            endpoint: ProfileEndpoint::UnixSocket { .. },
            ..
        }
    ) {
        required.push(SSH_GATEWAY_CAPABILITY);
    }
    for &capability in &required {
        if !selected
            .profile
            .expected
            .capabilities
            .iter()
            .any(|declared| declared == capability)
        {
            return Err(DureBackendTransportError::with_details(
                "backend_transport_capability_missing",
                "the selected backend does not declare a required capability",
                Some(json!({ "capability": capability })),
            ));
        }
    }
    Ok(required)
}
