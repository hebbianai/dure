//! Bounded no-PTY SSH commands for read-only remote inspection.

use crate::error::SshTransportError;
use crate::session::{SshExecConfig, execute_bounded};
use std::time::Duration;

const MAX_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// A script handed to `sh -s`, never a payload: a few KiB at most.
const MAX_INPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SshExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_status: u32,
}

/// Executes one command without a PTY under fixed time and output bounds.
///
/// The caller chooses the command through [`SshExecConfig::command`]. Host-key
/// pinning and authentication are identical to an Hmux gateway attach. This
/// function grants no process or session authority; it only returns bytes and
/// the remote exit status.
pub fn execute_bounded_over_ssh(
    config: SshExecConfig,
    timeout: Duration,
) -> Result<SshExecOutput, SshTransportError> {
    execute_bounded_with_input_over_ssh(config, &[], timeout)
}

/// [`execute_bounded_over_ssh`] with `input` written to the command's stdin
/// before EOF. A script travels this way (`sh -s`) rather than inside the
/// command line, where the Host user's login shell would parse it first and
/// a shell that is not POSIX would read it differently.
pub fn execute_bounded_with_input_over_ssh(
    config: SshExecConfig,
    input: &[u8],
    timeout: Duration,
) -> Result<SshExecOutput, SshTransportError> {
    if timeout.is_zero() || timeout > MAX_COMMAND_TIMEOUT {
        return Err(SshTransportError::Exec {
            command: config.command.clone(),
            detail: "the bounded command timeout is outside 1ns..=60s".to_string(),
        });
    }
    if input.len() > MAX_INPUT_BYTES {
        return Err(SshTransportError::Exec {
            command: config.command.clone(),
            detail: format!("the bounded command input is over {MAX_INPUT_BYTES} bytes"),
        });
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(SshTransportError::runtime)?;
    let deadline = std::time::Instant::now() + timeout;
    let outcome = runtime.block_on(async {
        tokio::time::timeout_at(
            deadline.into(),
            execute_bounded(&config, input, MAX_OUTPUT_BYTES, deadline),
        )
        .await
    });
    // Reading known_hosts for a rejected key may still go on.
    runtime.shutdown_timeout(Duration::ZERO);
    match outcome {
        Err(_) => Err(SshTransportError::Timeout {
            phase: "the bounded remote command",
            after: timeout,
        }),
        Ok(Err(error)) => Err(error),
        Ok(Ok((stdout, stderr, exit_status))) => Ok(SshExecOutput {
            stdout,
            stderr,
            exit_status,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreachable_config() -> SshExecConfig {
        SshExecConfig::new(
            crate::SshEndpoint {
                host: "127.0.0.1".to_string(),
                port: 1,
            },
            "nobody",
            crate::SshAuthentication::Password("unused".to_string()),
            crate::HostKeyPolicy::pinned(["SHA256:unused".to_string()]),
        )
    }

    #[test]
    fn rejects_unbounded_timeout_before_network_io() {
        let error =
            execute_bounded_over_ssh(unreachable_config(), Duration::from_secs(61)).unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_exec_refused");
    }

    #[test]
    fn rejects_oversized_input_before_network_io() {
        let input = vec![b'#'; MAX_INPUT_BYTES + 1];
        let error = execute_bounded_with_input_over_ssh(
            unreachable_config(),
            &input,
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_exec_refused");
    }

    #[test]
    fn output_bound_is_fixed() {
        assert_eq!(MAX_OUTPUT_BYTES, 256 * 1024);
    }
}
