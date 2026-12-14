//! The fixed SSH argv that reaches a profile's backend.
use std::path::Path;

use crate::{
    DureBackendTransportError, ProfileAuth, ProfileEndpoint, ProfileTransport, SelectedProfile,
    effective_connect_timeout_ms, ssh_references, ssh_route::SshDestination,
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

/// The argv that reaches `selected`'s backend at `destination`
/// ([`crate::ssh_route::resolve_destination`]).
pub fn ssh_arguments(
    selected: &SelectedProfile,
    destination: &SshDestination,
    known_hosts_file: &Path,
    identity_file: Option<&Path>,
) -> Result<Vec<String>, DureBackendTransportError> {
    let ProfileTransport::Ssh { endpoint, .. } = &selected.profile.transport else {
        return Err(DureBackendTransportError::new(
            "backend_transport_endpoint_unsupported",
            "the selected backend endpoint is unsupported",
        ));
    };
    let mut arguments: Vec<String> = vec!["-F".into(), "/dev/null".into(), "-T".into()];
    for option in PROFILE_SSH_OPTIONS {
        arguments.extend(["-o".into(), (*option).into()]);
    }
    arguments.extend([
        "-o".into(),
        format!(
            "ConnectTimeout={}",
            effective_connect_timeout_ms(&selected.profile)
                .div_ceil(1_000)
                .max(1)
        ),
        "-o".into(),
        format!("UserKnownHostsFile={}", known_hosts_file.display()),
    ]);
    if let Some(name) = &destination.host_key_alias {
        arguments.extend(["-o".into(), format!("HostKeyAlias={name}")]);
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
    let SshDestination {
        host, port, user, ..
    } = destination;
    arguments.extend(["-p".into(), port.to_string(), "-l".into(), user.clone()]);
    match endpoint {
        ProfileEndpoint::Tcp {
            host: endpoint_host,
            port: endpoint_port,
        } => arguments.extend([
            "-W".into(),
            format!("{endpoint_host}:{endpoint_port}"),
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
