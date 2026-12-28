use std::collections::BTreeMap;
use std::process::Stdio;

use agent_orchestration::domain::graph::ActionValues;
use hebbian_bounded_process::command_shell::{self, Shell};
use hebbian_bounded_process::person_launch;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::owned_process_group::OwnedProcessGroup;

const MAX_STREAM_BYTES: u64 = 16 * 1024;

pub(super) struct ActionFailure {
    pub code: &'static str,
    pub uncertain: bool,
    pub outputs: Option<ActionValues>,
}

fn shell_command(
    shell: Option<Shell>,
    script: &str,
) -> Result<tokio::process::Command, ActionFailure> {
    let shell = shell.ok_or(failure("command_git_for_windows_missing", false))?;
    let mut command = tokio::process::Command::new(&shell.program);
    command.args(shell.args(script));
    if let Some(path) = shell.search_path {
        command
            .env_remove("BASH_ENV")
            .env_remove("ENV")
            .env("PATH", path);
    }
    Ok(command)
}

pub(super) async fn execute(
    inputs: &ActionValues,
    directory: &std::path::Path,
) -> Result<ActionValues, ActionFailure> {
    let text = |field: &str| inputs.get(field).and_then(serde_json::Value::as_str);
    let script = text("script").ok_or(failure("command_script_invalid", false))?;
    let input = text("stdin").unwrap_or_default();
    let seconds = inputs
        .get("timeoutSeconds")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(60);
    let mut command = shell_command(command_shell::resolve(directory, "/bin/sh"), script)?;
    command
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    OwnedProcessGroup::lead(&mut command);
    person_launch::restore(command.as_std_mut());
    let mut child = command
        .spawn()
        .map_err(|_| failure("command_spawn_failed", false))?;
    // Retained only for the lifetime of the Child: it kills outstanding
    // descendants when the command finishes or is canceled.
    let group =
        OwnedProcessGroup::of(&child).ok_or(failure("command_identity_unavailable", true))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or(failure("command_pipe_unavailable", true))?;
    let stdout = child
        .stdout
        .take()
        .ok_or(failure("command_pipe_unavailable", true))?;
    let stderr = child
        .stderr
        .take()
        .ok_or(failure("command_pipe_unavailable", true))?;
    let observed = tokio::time::timeout(std::time::Duration::from_secs(seconds), async {
        let input = async move {
            // Field mappings are data on stdin. They are never interpolated into
            // shell source, arguments, environment, or a working directory.
            stdin
                .write_all(input.as_bytes())
                .await
                .map_err(|_| failure("command_input_failed", true))?;
            stdin
                .shutdown()
                .await
                .map_err(|_| failure("command_input_failed", true))?;
            drop(stdin);
            Ok::<(), ActionFailure>(())
        };
        let status = async {
            child
                .wait()
                .await
                .map_err(|_| failure("command_result_unavailable", true))
        };
        tokio::try_join!(
            input,
            bounded_output(stdout),
            bounded_output(stderr),
            status
        )
    })
    .await;
    drop(group);
    let _ = child.start_kill();
    let _ = child.wait().await;
    let (_, stdout, stderr, status) =
        observed.map_err(|_| failure("command_timed_out", true))??;
    let code = status.code().ok_or(failure("command_interrupted", true))?;
    let outputs = BTreeMap::from([
        ("stdout".into(), json!(stdout)),
        ("stderr".into(), json!(stderr)),
        ("exitCode".into(), json!(code)),
        ("directory".into(), json!(directory)),
    ]);
    if code != 0 {
        return Err(ActionFailure {
            code: "command_exit_failed",
            uncertain: false,
            outputs: Some(outputs),
        });
    }
    Ok(outputs)
}

async fn bounded_output(stream: impl AsyncRead + Unpin) -> Result<String, ActionFailure> {
    let mut bytes = Vec::new();
    stream
        .take(MAX_STREAM_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| failure("command_output_unavailable", true))?;
    if bytes.len() > MAX_STREAM_BYTES as usize {
        return Err(failure("command_output_too_large", true));
    }
    String::from_utf8(bytes).map_err(|_| failure("command_output_not_utf8", false))
}

fn failure(code: &'static str, uncertain: bool) -> ActionFailure {
    ActionFailure {
        code,
        uncertain,
        outputs: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_git_refuses_the_command_before_spawn() {
        let error = shell_command(None, "exit 1").err().unwrap();
        assert_eq!(error.code, "command_git_for_windows_missing");
        assert!(!error.uncertain && error.outputs.is_none());
    }

    #[test]
    fn git_bash_does_not_read_startup_files() {
        let shell = Shell {
            program: "bash.exe".into(),
            search_path: Some("tools".into()),
        };
        let command =
            shell_command(Some(shell), "true").unwrap_or_else(|failure| panic!("{}", failure.code));
        for key in ["BASH_ENV", "ENV"] {
            assert!(
                command
                    .as_std()
                    .get_envs()
                    .any(|(name, value)| name.eq_ignore_ascii_case(key) && value.is_none())
            );
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn git_bash_keeps_script_input_and_exit_status_separate() {
        let root = tempfile::Builder::new()
            .prefix("two words")
            .tempdir()
            .unwrap();
        let script = "printf '%s' '\"$HOME\" %PATH%'\ncat\nexit 23";
        let inputs = BTreeMap::from([
            ("script".into(), json!(script)),
            ("stdin".into(), json!("$(touch injected)\n")),
        ]);
        let failure = execute(&inputs, root.path()).await.err().unwrap();
        assert_eq!(failure.code, "command_exit_failed");
        let output = failure.outputs.unwrap();
        assert_eq!(output["exitCode"], 23);
        assert_eq!(output["stdout"], "\"$HOME\" %PATH%$(touch injected)\n");
        assert!(!root.path().join("injected").exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timeout_stops_the_grandchild_too() {
        let root = tempfile::tempdir().unwrap();
        let inputs = BTreeMap::from([
            (
                "script".into(),
                json!("(touch ready; sleep 3; touch escaped) & wait"),
            ),
            ("timeoutSeconds".into(), json!(2)),
        ]);
        let failure = execute(&inputs, root.path()).await.err().unwrap();
        assert_eq!(failure.code, "command_timed_out");
        assert!(root.path().join("ready").exists());
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        assert!(!root.path().join("escaped").exists());
    }

    #[tokio::test]
    async fn workflow_graph_command_receives_mapping_as_data_and_observes_real_output() {
        let root = tempfile::tempdir().unwrap();
        let inputs = BTreeMap::from([
            ("script".into(), json!("cat; printf 'diagnostic' >&2")),
            ("directory".into(), json!(root.path())),
            ("stdin".into(), json!("$(touch injected)\n; exit 99")),
        ]);
        let output = execute(&inputs, root.path())
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.code));
        assert_eq!(output["stdout"], inputs["stdin"]);
        assert_eq!(output["stderr"], "diagnostic");
        assert_eq!(output["exitCode"], 0);
        assert!(!root.path().join("injected").exists());
    }

    #[tokio::test]
    async fn workflow_graph_command_bounds_output_and_stops_on_timeout() {
        let root = tempfile::tempdir().unwrap();
        let mut inputs = BTreeMap::from([
            ("script".into(), json!("yes output")),
            ("directory".into(), json!(root.path())),
            ("timeoutSeconds".into(), json!(1)),
        ]);
        assert_eq!(
            execute(&inputs, root.path()).await.err().unwrap().code,
            "command_output_too_large"
        );
        inputs.insert("script".into(), json!("sleep 30"));
        assert_eq!(
            execute(&inputs, root.path()).await.err().unwrap().code,
            "command_timed_out"
        );
    }
}
