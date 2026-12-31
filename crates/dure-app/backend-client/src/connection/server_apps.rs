//! A dedicated server gateway. As with server-once the proved key is
//! mandatory and the backend has to be checked before the first byte.
use super::*;
use crate::{WipedBytes, parse_response, request_id, serialize_request_alone_in_scope};
use serde_json::Value;

pub const SERVER_APPS: &str = "apps.server.v1";
pub const APPS_READY: &[u8] = b"dure.apps.server.v1 ready\n";

pub struct AppsStream {
    _child: Box<SshChild>,
    input: tokio::process::ChildStdin,
    output: BufReader<ChildStdout>,
}

// Keep the SSH child and its pipes together, including when a task captures
// only the fields it reads. Dropping the child terminates the connection.
impl AppsStream {
    pub fn input(&mut self) -> &mut tokio::process::ChildStdin {
        &mut self.input
    }

    pub fn output(&mut self) -> &mut BufReader<ChildStdout> {
        &mut self.output
    }
}

pub async fn server_apps(
    selected: &SelectedProfile,
    config: &RuntimeConfig,
    key: &PinnedKey,
    scope: Option<&str>,
    body: &Value,
    current: impl Fn() -> bool,
) -> Result<(AppsStream, Value), DureBackendTransportError> {
    if !selected
        .profile
        .expected
        .capabilities
        .iter()
        .any(|c| c == SERVER_APPS)
        || !matches!(
            selected.profile.transport,
            ProfileTransport::Ssh {
                endpoint: ProfileEndpoint::UnixSocket { .. },
                ..
            }
        )
        || !crate::pinned_keys_of(selected)?.contains(key)
    {
        return Err(DureBackendTransportError::untrusted_peer());
    }
    let deadline = Instant::now() + selected.profile.deadline();
    before(deadline, async {
        let (mut child, _materials) = spawn_ssh(
            selected,
            config,
            deadline,
            Some(key),
            |_| {},
            |profile, known, identity, proxy| {
                ssh::gateway_arguments(profile, known, identity, proxy, "server-apps")
            },
        )
        .await?;
        let mut input = child.process.stdin.take().ok_or_else(unreadable_answer)?;
        let mut output = BufReader::new(child.process.stdout.take().ok_or_else(unreadable_answer)?);
        let mut hello = [0; APPS_READY.len()];
        output
            .read_exact(&mut hello)
            .await
            .map_err(|_| unreadable_answer())?;
        if hello != APPS_READY || !current() {
            return Err(DureBackendTransportError::untrusted_peer());
        }
        let id = request_id()?;
        let request = serialize_request_alone_in_scope(
            selected,
            &id,
            "apps.server",
            body,
            &[SERVER_APPS],
            scope,
        )?;
        input
            .write_all(&request.0)
            .await
            .map_err(|_| unreadable_answer())?;
        drop(request);
        let line = WipedBytes(read_bounded_line(&mut output).await?);
        let response = parse_response(&line.0, &id, selected, &[SERVER_APPS])?;
        if !current() || response.result["schemaVersion"] != 1 {
            return Err(DureBackendTransportError::backend_replaced());
        }
        Ok((
            AppsStream {
                _child: child,
                input,
                output,
            },
            response.result,
        ))
    })
    .await
}
