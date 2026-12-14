//! The fixed SSH argv that reaches a profile's backend.
use std::path::Path;

use crate::{
    DureBackendTransportError, ProfileAuth, ProfileEndpoint, ProfileTransport, SelectedProfile,
    effective_connect_timeout_ms, ssh_references, ssh_route::SshDestination,
};

pub const DURE_CONTROL_PLANE_GATEWAY: &str = "~/.local/bin/dure-control-plane";
pub const SSH_GATEWAY_CAPABILITY: &str = "backend.transport.ssh_gateway";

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
    let mut arguments = vec![
        "-F".into(),
        "/dev/null".into(),
        "-T".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
        "-o".into(),
        "GlobalKnownHostsFile=/dev/null".into(),
        // Only the profile's own file vouches for the host key, and nothing
        // is written to it: no DNS record, no address check, no keys the
        // server offers later.
        "-o".into(),
        "VerifyHostKeyDNS=no".into(),
        "-o".into(),
        "CheckHostIP=no".into(),
        "-o".into(),
        "UpdateHostKeys=no".into(),
        "-o".into(),
        "PasswordAuthentication=no".into(),
        "-o".into(),
        "KbdInteractiveAuthentication=no".into(),
        "-o".into(),
        "GSSAPIAuthentication=no".into(),
        "-o".into(),
        "HostbasedAuthentication=no".into(),
        "-o".into(),
        "PreferredAuthentications=publickey".into(),
        "-o".into(),
        "PubkeyAuthentication=yes".into(),
        "-o".into(),
        "NumberOfPasswordPrompts=0".into(),
        "-o".into(),
        "ConnectionAttempts=1".into(),
        "-o".into(),
        "ClearAllForwardings=yes".into(),
        "-o".into(),
        "PermitLocalCommand=no".into(),
        "-o".into(),
        "LogLevel=ERROR".into(),
        "-o".into(),
        format!(
            "ConnectTimeout={}",
            effective_connect_timeout_ms(&selected.profile)
                .div_ceil(1_000)
                .max(1)
        ),
        "-o".into(),
        format!("UserKnownHostsFile={}", known_hosts_file.display()),
    ];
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
