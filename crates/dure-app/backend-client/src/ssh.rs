//! The fixed SSH argv that reaches a profile's backend.
use std::path::{Path, PathBuf};

use crate::{
    BackendProfile, DureBackendTransportError, FileState, ProfileAuth, ProfileEndpoint,
    ProfileTransport, RuntimeConfig, SelectedProfile, SshReferences, effective_connect_timeout_ms,
    selected_profile, ssh_references,
};

pub const DURE_CONTROL_PLANE_GATEWAY: &str = "~/.local/bin/dure-control-plane";
pub const SSH_GATEWAY_CAPABILITY: &str = "backend.transport.ssh_gateway";

/// The fixed `ssh -o` options every profile connection runs with, in the
/// order passed. The CLI's `PROFILE_SSH_OPTIONS` passes the same ones
/// (`testdata/profile-ssh-options.json`). Under `-F /dev/null` they are the
/// whole configuration apart from the profile's own port, user, timeout,
/// known hosts file and key.
pub(crate) const PROFILE_SSH_OPTIONS: &[&str] = &[
    "BatchMode=yes",
    "StrictHostKeyChecking=yes",
    "GlobalKnownHostsFile=/dev/null",
    // Only the profile's own file vouches for the host key, and nothing is
    // written to it: no DNS record, no address check, no keys the server
    // offers later.
    "VerifyHostKeyDNS=no",
    "CheckHostIP=no",
    "UpdateHostKeys=no",
    "PasswordAuthentication=no",
    "KbdInteractiveAuthentication=no",
    "GSSAPIAuthentication=no",
    "HostbasedAuthentication=no",
    "PreferredAuthentications=publickey",
    "PubkeyAuthentication=yes",
    "NumberOfPasswordPrompts=0",
    "ConnectionAttempts=1",
    "ClearAllForwardings=yes",
    "PermitLocalCommand=no",
    "LogLevel=ERROR",
    // A link that went quiet (a laptop's sleep, a NAT that forgot it) ends
    // about a minute after the server last answered, once three keepalives
    // 15 s apart went unanswered. Otherwise it would hold a request until its
    // deadline, and a subscription, which has none, for good. The next
    // request then connects again.
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
];

/// The `ssh` a profile connects with. On Windows it is the system's own, by its
/// full path, whatever PATH names first: it is the one that knows Windows' key
/// agent, and it refuses a private key that other accounts can open. The CLI
/// takes the same one (`profileSshProgram`).
pub(crate) fn profile_ssh_program() -> PathBuf {
    if !cfg!(windows) {
        return "ssh".into();
    }
    let system = std::env::var_os("SystemRoot").filter(|root| !root.is_empty());
    PathBuf::from(system.unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32")
        .join("OpenSSH")
        .join("ssh.exe")
}

/// `path` as the value of an option that names a file ([`windows_option_path`]).
fn option_path(path: &Path) -> Result<String, DureBackendTransportError> {
    let path = path.display().to_string();
    if cfg!(windows) {
        windows_option_path(&path).ok_or_else(ssh_references::unavailable)
    } else {
        Ok(path)
    }
}

/// `ssh` splits such a value at spaces and expands `%` and `${…}` in it. Unix
/// paths reach it under plain names of Dure's own; a Windows path is quoted,
/// with `/` and each `%` doubled. None for one that `ssh` would read as
/// another, since nothing escapes `${`, or that only Windows' long form can
/// name. The CLI's `sshOptionPath` writes the same.
pub(crate) fn windows_option_path(path: &str) -> Option<String> {
    let plain = !path.contains("${") && !path.contains('"') && !path.starts_with(r"\\?\");
    plain.then(|| format!("\"{}\"", path.replace('\\', "/").replace('%', "%%")))
}

/// How many seconds longer `ssh` waits for a server it reaches through a route
/// than the route does itself. A route nothing comes through then ends first,
/// and says at which jump host it stopped. The CLI waits as much longer.
const ROUTE_REPORT_SECONDS: u64 = 1;

/// The argv that reaches `selected`'s backend at the address, port and
/// account it was saved with, through `proxy_command` where its profile
/// follows an SSH config alias ([`crate::ssh_route::RouteCommand`]). The
/// saved name is what its pinned keys are filed under, wherever the route
/// goes.
pub fn ssh_arguments(
    selected: &SelectedProfile,
    known_hosts_file: &Path,
    identity_file: Option<&Path>,
    proxy_command: Option<&str>,
) -> Result<Vec<String>, DureBackendTransportError> {
    gateway_arguments(
        selected,
        known_hosts_file,
        identity_file,
        proxy_command,
        "gateway",
    )
}

pub(super) fn gateway_arguments(
    selected: &SelectedProfile,
    known_hosts_file: &Path,
    identity_file: Option<&Path>,
    proxy_command: Option<&str>,
    command: &'static str,
) -> Result<Vec<String>, DureBackendTransportError> {
    let ProfileTransport::Ssh { host, endpoint, .. } = &selected.profile.transport else {
        return Err(endpoint_unsupported());
    };
    let mut arguments =
        connection_arguments(selected, known_hosts_file, identity_file, proxy_command)?;
    match endpoint {
        ProfileEndpoint::Tcp {
            host: endpoint_host,
            port: endpoint_port,
        } => arguments.extend([
            "-W".into(),
            if endpoint_host.contains(':') {
                format!("[{endpoint_host}]:{endpoint_port}")
            } else {
                format!("{endpoint_host}:{endpoint_port}")
            },
            "--".into(),
            host.clone(),
        ]),
        ProfileEndpoint::UnixSocket { path } => {
            let path = path.to_str().ok_or_else(|| {
                DureBackendTransportError::new(
                    "backend_transport_endpoint_unsupported",
                    "the selected backend endpoint is unsupported",
                )
            })?;
            let socket_hex = path.as_bytes().iter().fold(
                String::with_capacity(path.len() * 2),
                |mut output, byte| {
                    use std::fmt::Write as _;
                    let _ = write!(output, "{byte:02x}");
                    output
                },
            );
            arguments.extend([
                "--".into(),
                host.clone(),
                DURE_CONTROL_PLANE_GATEWAY.into(),
                command.into(),
                "--socket-hex".into(),
                socket_hex,
                "--expected-generation".into(),
                selected.profile.expected.generation.clone(),
            ]);
        }
        ProfileEndpoint::WindowsNamedPipe { .. } => {
            return Err(DureBackendTransportError::new(
                "backend_transport_endpoint_unsupported",
                "the selected backend endpoint is unsupported",
            ));
        }
    }
    Ok(arguments)
}

/// The argv that runs a script, given on its input, in the POSIX shell of the
/// account `selected` logs in as. Reached as [`ssh_arguments`] reaches its backend.
pub(crate) fn ssh_script_arguments(
    selected: &SelectedProfile,
    known_hosts_file: &Path,
    identity_file: Option<&Path>,
    proxy_command: Option<&str>,
) -> Result<Vec<String>, DureBackendTransportError> {
    let ProfileTransport::Ssh { host, .. } = &selected.profile.transport else {
        return Err(endpoint_unsupported());
    };
    let mut arguments =
        connection_arguments(selected, known_hosts_file, identity_file, proxy_command)?;
    // Any login shell can read this much.
    arguments.extend(["--".into(), host.clone(), "exec sh -s".into()]);
    Ok(arguments)
}

fn endpoint_unsupported() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_endpoint_unsupported",
        "the selected backend endpoint is unsupported",
    )
}

/// The options and the account, up to what runs there.
fn connection_arguments(
    selected: &SelectedProfile,
    known_hosts_file: &Path,
    identity_file: Option<&Path>,
    proxy_command: Option<&str>,
) -> Result<Vec<String>, DureBackendTransportError> {
    let ProfileTransport::Ssh { port, user, .. } = &selected.profile.transport else {
        return Err(endpoint_unsupported());
    };
    let mut arguments: Vec<String> = vec!["-F".into(), "/dev/null".into(), "-T".into()];
    for option in PROFILE_SSH_OPTIONS {
        arguments.extend(["-o".into(), (*option).into()]);
    }
    let connect_timeout = effective_connect_timeout_ms(&selected.profile)
        .div_ceil(1_000)
        .max(1)
        + proxy_command.map_or(0, |_| ROUTE_REPORT_SECONDS);
    arguments.extend([
        "-o".into(),
        format!("ConnectTimeout={connect_timeout}"),
        "-o".into(),
        format!("UserKnownHostsFile={}", option_path(known_hosts_file)?),
    ]);
    if let Some(proxy_command) = proxy_command {
        arguments.extend(["-o".into(), format!("ProxyCommand={proxy_command}")]);
    }
    match (&selected.profile.auth, identity_file) {
        // With -F /dev/null, omitting IdentityFile lets ssh try its defaults after the agent.
        (ProfileAuth::SshAgent, None) => {
            arguments.extend(["-o".into(), "IdentitiesOnly=no".into()])
        }
        (ProfileAuth::IdentityFile { .. }, Some(identity_file)) => arguments.extend([
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-o".into(),
            format!("IdentityFile={}", option_path(identity_file)?),
        ]),
        _ => return Err(ssh_references::unavailable()),
    }
    arguments.extend(["-p".into(), port.to_string(), "-l".into(), user.clone()]);
    Ok(arguments)
}

/// Before an unattended dial, check for either source of Auto credentials.
/// OpenSSH expands ~ from the login account, which may differ from $HOME.
/// Only ssh can tell whether a readable key needs a passphrase or is accepted.
pub fn require_ssh_login_at(
    selected: &SelectedProfile,
    socket: Option<&std::ffi::OsStr>,
    account_home: Option<&Path>,
) -> Result<(), DureBackendTransportError> {
    if !matches!(selected.profile.auth, ProfileAuth::SshAgent) {
        return Ok(());
    }
    if agent_runs(socket) || account_home.is_some_and(has_default_key) {
        return Ok(());
    }
    Err(DureBackendTransportError::new(
        SSH_AGENT_UNAVAILABLE_CODE,
        "No ssh-agent is running here and no default key in ~/.ssh is readable.",
    ))
}

fn has_default_key(home: &Path) -> bool {
    default_ssh_key_paths(home).any(|path| path.is_file() && std::fs::File::open(path).is_ok())
}

/// The default names from `ssh -G -F /dev/null`, including older clients.
fn default_ssh_key_paths(home: &Path) -> impl Iterator<Item = PathBuf> {
    let ssh = home.join(".ssh");
    [
        "id_rsa",
        "id_ecdsa",
        "id_ecdsa_sk",
        "id_ed25519",
        "id_ed25519_sk",
        "id_xmss",
        "id_dsa",
    ]
    .into_iter()
    .map(move |name| ssh.join(name))
}

/// Only what could change a refused login. Changes to another profile in the
/// same catalog must not make this one dial again.
#[derive(PartialEq, Eq)]
pub struct SshLoginInputs {
    profile: BackendProfile,
    references: Option<SshReferences>,
    files: Vec<(PathBuf, FileState)>,
    /// Windows' agent has a pipe, which is no file.
    #[cfg(windows)]
    agent: bool,
}

impl SshLoginInputs {
    pub fn read(root: &Path, profile_id: &str, account_home: Option<&Path>) -> Option<Self> {
        let selected = selected_profile(root, &RuntimeConfig::default(), Some(profile_id)).ok()?;
        let files = if matches!(selected.profile.auth, ProfileAuth::SshAgent) {
            ssh_login_files_at(std::env::var_os("SSH_AUTH_SOCK").as_deref(), account_home)
        } else {
            Vec::new()
        };
        Some(Self {
            profile: selected.profile,
            references: selected.ssh_references,
            files,
            #[cfg(windows)]
            agent: agent_runs(std::env::var_os("SSH_AUTH_SOCK").as_deref()),
        })
    }
}

// Follow links as ssh does. A replacement at the same socket name counts.
// Never read the contents of a default key or query an agent here.
pub(crate) fn ssh_login_files_at(
    socket: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Vec<(PathBuf, FileState)> {
    let agent = socket.filter(|path| is_socket(path)).map(PathBuf::from);
    let keys = home
        .into_iter()
        .flat_map(default_ssh_key_paths)
        .filter(|path| path.is_file());
    agent
        .into_iter()
        .chain(keys)
        .filter_map(|path| {
            let entry = dure_private_files::Entry::behind(&path).ok()?;
            Some((path, FileState::of(&entry)))
        })
        .collect()
}

/// Why Windows' `ssh` passed over one of this account's default keys, if it
/// did. It goes on without such a key, so the server's refusal says nothing of
/// it. A key file is judged before `ssh` starts.
#[cfg(windows)]
pub(crate) fn passed_over_default_key(home: &Path) -> Option<DureBackendTransportError> {
    default_ssh_key_paths(home).find_map(|path| ssh_references::passed_over_key(&path))
}

pub(crate) fn login_failure(key_file: bool, profile_id: &str, host_id: Option<&str>) -> String {
    let named = std::env::var_os("SSH_AUTH_SOCK");
    let advice = if key_file {
        "The server rejected the selected key. Check Key file for this Host and the server's authorized keys."
    } else if agent_runs(named.as_deref()) {
        "The server accepted no key. Dure tried the ssh-agent and the default keys in ~/.ssh. \
         Choose Key file for this Host, or use ssh-add to load a key with a passphrase."
    } else if cfg!(windows) && named.is_some() {
        "SSH_AUTH_SOCK names a key agent that Windows' ssh can't reach, and the server accepted none of the default keys in ~/.ssh. \
         Choose Key file for this Host, or unset SSH_AUTH_SOCK, so that ssh asks Windows' OpenSSH Authentication Agent service."
    } else if cfg!(windows) {
        "No ssh-agent is running here, and the server accepted none of the default keys in ~/.ssh. \
         Choose Key file for this Host, or start Windows' OpenSSH Authentication Agent service and load a key using ssh-add."
    } else {
        "No ssh-agent is running here, and the server accepted none of the default keys in ~/.ssh. \
         Choose Key file for this Host, or start an ssh-agent and load a key with a passphrase using ssh-add."
    };
    format!(
        "{advice} After changing the Host, refresh this profile with {}.",
        adds_profile(profile_id, host_id)
    )
}

/// A server that shows another key than the pinned ones shows it again at the
/// next try, so this says what to look at instead. The CLI says the same.
pub(crate) fn server_key_refused(profile_id: &str, host_id: Option<&str>) -> String {
    format!(
        "The server's key isn't the one Dure trusts for it, so Dure didn't connect. \
         The server may have been set up again, or something else answers at its address. \
         Check the server's key in Dure. If you trust the new key there, refresh this profile with {}.",
        adds_profile(profile_id, host_id)
    )
}

fn adds_profile(profile_id: &str, host_id: Option<&str>) -> String {
    let host_id = host_id.unwrap_or("<SSH host ID>");
    format!("`dure profiles add {profile_id} --host {host_id}`")
}

/// Whether an agent answers at `socket`, which on Windows is a pipe, and
/// without one that of its own agent.
pub(crate) fn agent_runs(socket: Option<&std::ffi::OsStr>) -> bool {
    #[cfg(unix)]
    return socket.is_some_and(is_socket);
    #[cfg(windows)]
    {
        const PIPES: &str = r"\\.\pipe\";
        let name = match socket {
            None => "openssh-ssh-agent".to_owned(),
            // Another address, as Git Bash's agent has, is nothing `ssh` can open.
            Some(address) => {
                let address = address.to_string_lossy().replace('/', r"\");
                match address.split_at_checked(PIPES.len()) {
                    Some((pipes, name)) if pipes.eq_ignore_ascii_case(PIPES) => name.to_owned(),
                    _ => return false,
                }
            }
        };
        // Looked up in the list of pipes: opening it would take one of its places.
        std::fs::read_dir(PIPES).is_ok_and(|pipes| {
            pipes
                .flatten()
                .any(|pipe| pipe.file_name().eq_ignore_ascii_case(&name))
        })
    }
}

#[cfg(unix)]
fn is_socket(path: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    std::fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
}

/// The agent of Windows has a pipe instead ([`agent_runs`]).
#[cfg(windows)]
fn is_socket(_path: &std::ffi::OsStr) -> bool {
    false
}

/// The code of [`require_ssh_login_at`]'s refusal.
pub const SSH_AGENT_UNAVAILABLE_CODE: &str = "backend_transport_ssh_agent_unavailable";
