//! The fixed SSH argv that reaches a profile's backend.
use std::path::Path;

use crate::{
    DureBackendTransportError, ProfileAuth, ProfileEndpoint, ProfileTransport, SelectedProfile,
    effective_connect_timeout_ms, ssh_references,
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
                "gateway".into(),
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
        format!("UserKnownHostsFile={}", known_hosts_file.display()),
    ]);
    if let Some(proxy_command) = proxy_command {
        arguments.extend(["-o".into(), format!("ProxyCommand={proxy_command}")]);
    }
    match (&selected.profile.auth, identity_file) {
        (ProfileAuth::SshAgent, None) => arguments.extend([
            "-o".into(),
            "IdentitiesOnly=no".into(),
            "-o".into(),
            "IdentityFile=none".into(),
        ]),
        (ProfileAuth::IdentityFile { .. }, Some(identity_file)) => arguments.extend([
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-o".into(),
            format!("IdentityFile={}", identity_file.display()),
        ]),
        _ => return Err(ssh_references::unavailable()),
    }
    arguments.extend(["-p".into(), port.to_string(), "-l".into(), user.clone()]);
    Ok(arguments)
}

/// A profile that logs in with the SSH agent needs one to ask: `socket`, the
/// `SSH_AUTH_SOCK` it would use, naming a socket. A caller that dials with no person present, such as this
/// computer's backend while the app is closed, checks it first: without an
/// agent nothing is dialled, and the refusal says why. `BatchMode` would only
/// fail the login after connecting, which reads as a server that can't be
/// reached and is tried again.
/// [`require_ssh_agent`], with `socket` as `SSH_AUTH_SOCK`.
pub fn require_ssh_agent_at(
    selected: &SelectedProfile,
    socket: Option<&std::ffi::OsStr>,
) -> Result<(), DureBackendTransportError> {
    if !matches!(selected.profile.auth, ProfileAuth::SshAgent) {
        return Ok(());
    }
    servers_supported()?;
    if socket.is_some_and(is_socket) {
        return Ok(());
    }
    Err(DureBackendTransportError::new(
        SSH_AGENT_UNAVAILABLE_CODE,
        "this backend profile logs in with the SSH agent, and no SSH agent is running here",
    ))
}

#[cfg(unix)]
fn is_socket(path: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    std::fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
}

/// The agent of Windows has a pipe instead: nothing asks before
/// [`servers_supported`] says yes there.
#[cfg(windows)]
fn is_socket(_path: &std::ffi::OsStr) -> bool {
    false
}

/// Refuses every server on Windows, before anything is started for it.
pub(crate) fn servers_supported() -> Result<(), DureBackendTransportError> {
    if cfg!(windows) {
        return Err(DureBackendTransportError::new(
            "backend_transport_ssh_unsupported",
            "Dure can't connect to servers from Windows yet",
        ));
    }
    Ok(())
}

/// The code of [`require_ssh_agent_at`]'s refusal.
pub const SSH_AGENT_UNAVAILABLE_CODE: &str = "backend_transport_ssh_agent_unavailable";
