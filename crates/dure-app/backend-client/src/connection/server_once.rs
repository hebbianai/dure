//! One Work card over one SSH login. No shared connection, retry or TCP
//! forwarding. A gateway that predates this command exits without a greeting.
use super::*;
use crate::{WipedBytes, serialize_request_alone};

pub const SERVER_ONCE: &str = "agent_secret.server_once.v1";
pub const SERVER_KEPT: &str = "agent_secret.server_kept.v1";
pub const SERVER_READY: &[u8] = b"dure.server_once.v1 ready\n";
/// Includes the envelope and JSON escaping of the command, folder and value.
pub const SERVER_FRAME: usize = 32 * 1024;

fn arguments(
    selected: &SelectedProfile,
    known_hosts: &Path,
    identity: Option<&Path>,
    proxy: Option<&str>,
) -> Result<Vec<String>, DureBackendTransportError> {
    ssh::gateway_arguments(selected, known_hosts, identity, proxy, "server-once")
}

fn frame(
    selected: &SelectedProfile,
    id: &str,
    body: &serde_json::Value,
    required: &[&str],
) -> Result<WipedBytes, DureBackendTransportError> {
    let mut frame = serialize_request_alone(selected, id, "team.personal_secret", body, required)?;
    if frame.0.len() > SERVER_FRAME {
        return Err(DureBackendTransportError::new(
            "backend_transport_input_limit",
            "Work request too large",
        ));
    }
    frame.0.pop();
    frame.0.resize(SERVER_FRAME - 1, b' ');
    frame.0.push(b'\n');
    Ok(frame)
}

/// The caller checks that the proof and profile are still current at the
/// write boundary. The request and reply both have a single wire length.
pub async fn server_once(
    selected: &SelectedProfile,
    config: &RuntimeConfig,
    key: &PinnedKey,
    body: &serde_json::Value,
    current: impl Fn() -> bool,
) -> Result<serde_json::Value, DureBackendTransportError> {
    let supports = |name: &str| {
        selected
            .profile
            .expected
            .capabilities
            .iter()
            .any(|c| c == name)
    };
    // A typed answer can still use the original gateway. A saved answer,
    // offer or revocation must never be downgraded to a typed answer.
    let required: &[&str] = if body.get("kept").is_some()
        || body.get("action").is_none()
        || (body.pointer("/action/inspect").is_some() && supports(SERVER_KEPT))
    {
        &[SERVER_ONCE, SERVER_KEPT]
    } else {
        &[SERVER_ONCE]
    };
    if !required.iter().all(|cap| supports(cap))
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
        let (mut child, materials) =
            spawn_ssh(selected, config, deadline, Some(key), |_| {}, arguments).await?;
        let mut input = child.process.stdin.take().ok_or_else(unreadable_answer)?;
        let mut output = child.process.stdout.take().ok_or_else(unreadable_answer)?;
        let mut hello = [0; SERVER_READY.len()];
        if output.read_exact(&mut hello).await.is_err() {
            // A key refusal is final here, even when the profile pins more.
            child.may_try_another_key = false;
            let error = ssh_ended(
                &mut child,
                true,
                Some(&materials),
                "The server gateway did not answer",
            )
            .await;
            // Older gateways exit through usage() for an unknown command.
            if child
                .process
                .try_wait()
                .ok()
                .flatten()
                .and_then(|s| s.code())
                == Some(2)
            {
                return Err(DureBackendTransportError::with_details(
                    "backend_transport_ssh_failed",
                    "Unknown Work gateway command",
                    Some(json!({"gateway":"unsupported"})),
                ));
            }
            return Err(error);
        }
        if hello != SERVER_READY {
            return Err(DureBackendTransportError::untrusted_peer());
        }
        let id = crate::request_id()?;
        let request = frame(selected, &id, body, required)?;
        if !current() {
            return Err(DureBackendTransportError::backend_replaced());
        }
        input
            .write_all(&request.0)
            .await
            .map_err(|_| unreadable_answer())?;
        drop(request);
        drop(input);
        let mut reply = WipedBytes(vec![0; SERVER_FRAME]);
        output
            .read_exact(&mut reply.0)
            .await
            .map_err(|_| unreadable_answer())?;
        if !current() {
            // The write completed. A replaced profile can't prove non-delivery.
            return Err(unreadable_answer());
        }
        crate::parse_response(&reply.0, &id, selected, required).map(|r| r.result)
    })
    .await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_support::{ssh_selected, write_owner_file};
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn the_wire_size_is_independent_of_the_value_and_action() {
        let profile = ssh_selected(ProfileEndpoint::UnixSocket {
            path: "/example".into(),
        });
        for action in [
            json!({"inspect":{}}),
            json!({"give":{"value":"short"}}),
            json!({"give":{"value":"\\".repeat(4096)}}),
            json!({"takeBack":{}}),
        ] {
            let frame = frame(&profile, "request", &action, &[SERVER_ONCE]).unwrap();
            assert_eq!(frame.0.len(), SERVER_FRAME);
            assert_eq!(
                frame.0.iter().position(|&b| b == b'\n'),
                Some(SERVER_FRAME - 1)
            );
            let sent: serde_json::Value = serde_json::from_slice(&frame.0).unwrap();
            assert_eq!(sent["body"], action);
            assert!(sent.get("connection").is_none());
        }
    }

    #[tokio::test]
    async fn one_proved_key_and_no_write_before_ready_or_after_a_change() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let root = temp.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let keys = root.join("keys");
        write_owner_file(&keys, b"build.example.test ssh-ed25519 AAAAfirst\nbuild.example.test ssh-ed25519 AAAAsecond\n", false);
        let mut selected = ssh_selected(ProfileEndpoint::UnixSocket {
            path: "/example".into(),
        });
        selected
            .profile
            .expected
            .capabilities
            .push(SERVER_ONCE.into());
        selected.ssh_references.as_mut().unwrap().known_hosts_file =
            ssh_references::material_identity_with_hook(keys, || {}).unwrap();
        let pins = crate::pinned_keys_of(&selected).unwrap();
        let tried = root.join("tried");
        for (index, (greeting, current)) in [
            ("exit 2", true),
            ("exit 255", true),
            ("printf 'old gateway without proof\\n'", true),
            ("printf 'dure.server_once.v1 ready\\n'", false),
            ("printf 'dure.server_once.v1 ready\\n'", true),
        ]
        .into_iter()
        .enumerate()
        {
            let ssh_command = root.join(format!("ssh-{index}"));
            // Dropping the ssh child ends only the script's shell, so a `wc`
            // from an earlier try can still write after this one starts.
            let sent = root.join(format!("sent-{index}"));
            let script = format!(
                r#"#!/bin/sh
for option; do
  case "$option" in UserKnownHostsFile=*) cat "${{option#*=}}" >> '{}';; esac
done
case "$*" in *server-once*) ;; *) exit 1;; esac
{greeting}
wc -c > '{}'
"#,
                tried.display(),
                sent.display()
            );
            write_owner_file(&ssh_command, script.as_bytes(), true);
            let config = RuntimeConfig {
                ssh_command,
                ..RuntimeConfig::default()
            };
            let body = json!({"action":{"give":{"value":"test-marker"}}});
            let error = server_once(&selected, &config, &pins[0], &body, || current)
                .await
                .unwrap_err();
            assert_eq!(
                error
                    .details
                    .as_ref()
                    .is_some_and(|d| d["gateway"] == "unsupported"),
                index == 0
            );
            let log = std::fs::read_to_string(&tried).unwrap();
            assert_eq!(log.lines().count(), index + 1);
            assert!(!log.contains("second"));
            if index < 4 {
                assert!(
                    std::fs::read_to_string(&sent)
                        .unwrap_or_default()
                        .trim()
                        .parse::<usize>()
                        .unwrap_or(0)
                        == 0
                );
            } else {
                assert_eq!(
                    std::fs::read_to_string(&sent).unwrap().trim(),
                    SERVER_FRAME.to_string()
                );
            }
        }
    }
}
