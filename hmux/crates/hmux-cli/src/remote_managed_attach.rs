use crate::managed_attach::{ManagedAttachError, attach_remote_controller};
use crate::terminal_attach_ui::refuse_nested_attach;
use clap::Args;
use hmux_client::SessionFence;
use hmux_ssh_transport::{
    GatewayLogin, HostKeyPolicy, OpenSsh, SshAuthentication, SshEndpoint, SshExecConfig, SshRoute,
    SshTransportError, attach_controller_over_ssh,
};
use std::error::Error;
#[cfg(unix)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Args, Debug)]
pub(crate) struct RemoteManagedAttachArgs {
    /// Exact managed session id.
    pub(crate) session: String,

    /// Exact workspace id.
    #[arg(long)]
    pub(crate) workspace: String,

    #[arg(long)]
    pub(crate) host: String,

    #[arg(long)]
    pub(crate) port: u16,

    #[arg(long)]
    pub(crate) user: String,

    /// Bound only SSH establishment; the attached terminal remains long-lived.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=45_000))]
    pub(crate) connect_timeout_ms: u64,

    #[arg(
        long,
        conflicts_with = "ssh_agent",
        required_unless_present = "ssh_agent"
    )]
    pub(crate) identity_file: Option<PathBuf>,

    /// Try the SSH agent first, then the usual key files in ~/.ssh on Unix.
    #[arg(
        long,
        conflicts_with = "identity_file",
        required_unless_present = "identity_file"
    )]
    pub(crate) ssh_agent: bool,

    #[arg(long)]
    pub(crate) known_hosts_file: PathBuf,

    /// The SSH config alias whose way to the host the connection takes:
    /// another address, a `ProxyJump` or a `ProxyCommand`. It still logs in as
    /// `--user`, and accepts only the keys pinned under `--host` and `--port`.
    /// Without it `--host` and `--port` are dialled.
    #[arg(long)]
    pub(crate) ssh_config_alias: Option<String>,

    /// Complete fence returned by the selected backend's exact session query.
    #[arg(long)]
    pub(crate) expected_fence_json: String,
}

/// Remote attachment owns no local discovery: the exact fence the selected
/// backend returned is the whole selector.
pub(crate) fn execute(request: RemoteManagedAttachArgs) -> Result<(), Box<dyn Error>> {
    refuse_nested_attach(true)?;
    let fence = parse_fence(&request)?;
    validate_request(&request, &fence)?;
    let authentication = authentication(
        request.identity_file.as_deref(),
        dirs::home_dir().as_deref(),
    )?;
    let transport =
        |error: SshTransportError| ManagedAttachError::terminal(error.code(), error.to_string());
    let trust = HostKeyPolicy::from_known_hosts_file(
        &request.host,
        request.port,
        &request.known_hosts_file,
    )
    .map_err(transport)?;
    let route = match request.ssh_config_alias.as_deref() {
        Some(alias) => SshRoute::pinned_alias(alias, OpenSsh::of_user()).map_err(transport)?,
        None => SshRoute::Direct,
    };
    // A connection through a proxy ends it when this command goes.
    #[cfg(unix)]
    let _route_end = route
        .alias()
        .map(|_| {
            crate::left_routes::remove_in_background();
            crate::route_end::RouteEnd::with_command()
        })
        .transpose()?;
    let endpoint = SshEndpoint {
        host: request.host,
        port: request.port,
    };
    // `dure attach` opens this for the person, never for a phone.
    let mut ssh = SshExecConfig::new(endpoint, request.user, authentication, trust)
        .opened_for(GatewayLogin::Person);
    ssh.route = route;
    ssh.connect_timeout = Duration::from_millis(request.connect_timeout_ms);
    let display_name = fence.session_id.clone();
    let controller = attach_controller_over_ssh(ssh, fence, None)
        .map_err(|error| ManagedAttachError::terminal(error.code(), error.to_string()))?;
    attach_remote_controller(controller, &display_name)
}

fn authentication(
    identity_file: Option<&Path>,
    home: Option<&Path>,
) -> Result<SshAuthentication, ManagedAttachError> {
    Ok(match identity_file {
        Some(path) => SshAuthentication::PrivateKey {
            openssh_pem: read_owner_only_utf8(path, 1024 * 1024)?,
            passphrase: None,
        },
        None => SshAuthentication::Automatic {
            agent: true,
            // The same files as a terminal's Auto login. The transport offers
            // them after the agent and skips keys the agent already offered.
            keys: home
                .into_iter()
                .flat_map(|home| {
                    ["id_ed25519", "id_rsa", "id_ecdsa"].map(|name| home.join(".ssh").join(name))
                })
                // A dotfile manager may link a default name. Check the resolved
                // target with the same owner-only reader as a regular key.
                .filter_map(|path| path.canonicalize().ok())
                .filter_map(|path| read_owner_only_utf8(&path, 1024 * 1024).ok())
                .collect(),
        },
    })
}

fn parse_fence(request: &RemoteManagedAttachArgs) -> Result<SessionFence, ManagedAttachError> {
    let fence: SessionFence = serde_json::from_str(&request.expected_fence_json).map_err(|_| {
        ManagedAttachError::terminal(
            "hmux_remote_attach_request_invalid",
            "remote managed attach fence is malformed",
        )
    })?;
    if fence.session_id != request.session || fence.workspace_id != request.workspace {
        return Err(ManagedAttachError::terminal(
            "hmux_remote_attach_request_invalid",
            "remote managed attach fence does not match its exact target",
        ));
    }
    Ok(fence)
}

fn validate_request(
    request: &RemoteManagedAttachArgs,
    fence: &SessionFence,
) -> Result<(), ManagedAttachError> {
    let valid_identifier = |value: &str| {
        !value.is_empty()
            && value.len() <= 256
            && !value
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    };
    if request.port == 0
        || !valid_identifier(&request.host)
        || !valid_identifier(&request.user)
        || !valid_identifier(&request.session)
        || !valid_identifier(&request.workspace)
        || !valid_identifier(&fence.session_id)
        || !valid_identifier(&fence.workspace_id)
        || !valid_identifier(&fence.runner_principal)
        || !valid_identifier(&fence.runner_instance)
        || !valid_identifier(&fence.host_instance_id)
        || !valid_identifier(&fence.terminal_epoch)
        || request
            .identity_file
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        || request.identity_file.is_some() == request.ssh_agent
        || !request.known_hosts_file.is_absolute()
    {
        return Err(ManagedAttachError::terminal(
            "hmux_remote_attach_request_invalid",
            "remote managed attach requires exact identity and absolute credential references",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn read_owner_only_utf8(path: &Path, maximum_bytes: u64) -> Result<String, ManagedAttachError> {
    let path_metadata = std::fs::symlink_metadata(path).map_err(|error| {
        ManagedAttachError::terminal(
            "hmux_remote_attach_reference_unavailable",
            error.to_string(),
        )
    })?;
    validate_owner_file(&path_metadata, maximum_bytes)?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| {
            ManagedAttachError::terminal(
                "hmux_remote_attach_reference_unavailable",
                error.to_string(),
            )
        })?;
    let before = file.metadata().map_err(|error| {
        ManagedAttachError::terminal(
            "hmux_remote_attach_reference_unavailable",
            error.to_string(),
        )
    })?;
    validate_owner_file(&before, maximum_bytes)?;
    if !same_file(&path_metadata, &before) {
        return Err(ManagedAttachError::terminal(
            "hmux_remote_attach_reference_changed",
            "credential reference changed before it was opened",
        ));
    }
    let mut bytes = Vec::with_capacity(before.size() as usize);
    (&mut file)
        .take(maximum_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            ManagedAttachError::terminal(
                "hmux_remote_attach_reference_unavailable",
                error.to_string(),
            )
        })?;
    let after = file.metadata().map_err(|error| {
        ManagedAttachError::terminal(
            "hmux_remote_attach_reference_unavailable",
            error.to_string(),
        )
    })?;
    let final_path = std::fs::symlink_metadata(path).map_err(|error| {
        ManagedAttachError::terminal("hmux_remote_attach_reference_changed", error.to_string())
    })?;
    if bytes.is_empty()
        || bytes.len() as u64 > maximum_bytes
        || !same_file(&before, &after)
        || !same_file(&after, &final_path)
    {
        return Err(ManagedAttachError::terminal(
            "hmux_remote_attach_reference_changed",
            "credential reference changed while it was read",
        ));
    }
    String::from_utf8(bytes).map_err(|error| {
        ManagedAttachError::terminal("hmux_remote_attach_reference_invalid", error.to_string())
    })
}

#[cfg(unix)]
fn validate_owner_file(
    metadata: &std::fs::Metadata,
    maximum_bytes: u64,
) -> Result<(), ManagedAttachError> {
    // SAFETY: `geteuid` reads process identity and has no preconditions.
    let effective_user = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.size() == 0
        || metadata.size() > maximum_bytes
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != effective_user
    {
        return Err(ManagedAttachError::terminal(
            "hmux_remote_attach_reference_unsafe",
            "credential references must be owner-only regular files",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn same_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.size() == right.size()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

#[cfg(not(unix))]
fn read_owner_only_utf8(_path: &Path, _maximum_bytes: u64) -> Result<String, ManagedAttachError> {
    Err(ManagedAttachError::terminal(
        "hmux_remote_attach_platform_unsupported",
        "owner-verified credential references are not available on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::fs::{Permissions, write};
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn request() -> RemoteManagedAttachArgs {
        RemoteManagedAttachArgs {
            session: "session-1".into(),
            workspace: "workspace-1".into(),
            host: "server.example".into(),
            port: 2222,
            user: "developer".into(),
            connect_timeout_ms: 1_000,
            identity_file: Some(PathBuf::from("/private/key")),
            ssh_agent: false,
            known_hosts_file: PathBuf::from("/private/known_hosts"),
            ssh_config_alias: None,
            expected_fence_json: serde_json::json!({
                "workspace_id": "workspace-1",
                "session_id": "session-1",
                "runner_principal": "runner",
                "runner_instance": "runner-1",
                "channel_epoch": "7",
                "host_instance_id": "host-1",
                "terminal_epoch": "terminal-1",
            })
            .to_string(),
        }
    }

    #[test]
    fn fence_must_match_the_exact_requested_identity() {
        let mut request = request();
        let fence = parse_fence(&request).unwrap();
        assert_eq!(fence.session_id, request.session);
        assert_eq!(fence.workspace_id, request.workspace);

        request.session = "replacement".into();
        let error = parse_fence(&request).unwrap_err();
        assert_eq!(error.code(), "hmux_remote_attach_request_invalid");
    }

    #[test]
    fn authentication_requires_exactly_one_supported_source() {
        let mut request = request();
        let fence = parse_fence(&request).unwrap();
        validate_request(&request, &fence).unwrap();

        request.identity_file = None;
        request.ssh_agent = true;
        validate_request(&request, &fence).unwrap();

        request.identity_file = Some(PathBuf::from("/private/key"));
        assert_eq!(
            validate_request(&request, &fence).unwrap_err().code(),
            "hmux_remote_attach_request_invalid"
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_auto_offers_default_keys_after_the_agent_but_key_file_stays_exclusive() {
        let root = tempfile::tempdir().unwrap();
        let ssh = root.path().join(".ssh");
        std::fs::create_dir(&ssh).unwrap();
        for name in ["id_ed25519", "other"] {
            let path = ssh.join(name);
            write(&path, name).unwrap();
            std::fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        }
        let home = Some(root.path());
        let SshAuthentication::Automatic { agent, keys } = authentication(None, home).unwrap()
        else {
            panic!("expected Auto");
        };
        assert!(agent);
        assert_eq!(keys, ["id_ed25519"]);
        let chosen = authentication(Some(&ssh.join("other")), home).unwrap();
        assert!(
            matches!(chosen, SshAuthentication::PrivateKey { openssh_pem, .. } if openssh_pem == "other")
        );
    }

    #[cfg(unix)]
    #[test]
    fn credential_material_must_be_an_owner_only_stable_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("identity");
        write(&path, "private material").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_owner_only_utf8(&path, 1024).unwrap(),
            "private material"
        );

        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        let error = read_owner_only_utf8(&path, 1024).unwrap_err();
        assert_eq!(error.code(), "hmux_remote_attach_reference_unsafe");
    }
}
