//! What this host keeps a planned Run from doing, read before the Run starts.
//! Each finding is a warning for whoever starts the Run: the Run can still
//! start, and a check that can't tell reports nothing.

use std::path::Path;
use std::time::Duration;

use dure_app::{
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1, OperationIdV1,
    ProviderPermissionModeV1,
};
use hebbian_bounded_process::{CommandSpec, OutputLimitAction, run_async};
use hmux_client::ProviderStateEnvironment;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_spawn_support::store_error;
use crate::provider_credential_profile::{
    native_provider_state_environment, provider_state_directory,
};
use crate::provider_executable::{provider_environment, resolve_provider_executable};
use crate::{BackendDispatchError, ServiceState};

pub(crate) const OPERATION: &str = "agent_spawn.host_check";
// Not a refusal: codex_sandbox_unavailable
const CODEX_SANDBOX_UNAVAILABLE: &str = "codex_sandbox_unavailable";
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PROBE_OUTPUT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    schema_version: u16,
    operation_id: OperationIdV1,
}

pub(crate) async fn read(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("agent_spawn_request_invalid");
    let body: Body = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if body.schema_version != 1 {
        return Err(invalid());
    }
    let receipt = state
        .store
        .agent_spawn_receipt(&body.operation_id)
        .await
        .map_err(store_error)?
        .ok_or_else(invalid)?;
    let mut warnings = Vec::new();
    if codex_sandbox_unavailable(state, &receipt).await == Some(true) {
        warnings.push(CODEX_SANDBOX_UNAVAILABLE);
    }
    Ok(json!({
        "schemaVersion": 1,
        "operationId": receipt.operation_id,
        "warnings": warnings,
    }))
}

/// Whether the Run in `receipt` has Codex use a sandbox this host can't start.
/// `None` when that can't be told.
async fn codex_sandbox_unavailable(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<bool> {
    let request = &receipt.plan.request;
    // Codex uses a program of the host, bubblewrap, for its sandbox on Linux only.
    if !cfg!(target_os = "linux")
        || request.provider_id.as_str() != "codex"
        || matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
    {
        return Some(false);
    }
    let profile = state
        .credential_profiles
        .resolve(&request.provider_id, &request.execution_profile)
        .await
        .ok()?;
    let sandboxed = match request.permission_mode {
        ProviderPermissionModeV1::SkipPermissions => false,
        ProviderPermissionModeV1::AutoEdit | ProviderPermissionModeV1::Plan => true,
        ProviderPermissionModeV1::Default => {
            let catalog = crate::projects_catalog(state).await.ok()?;
            let project = crate::agent_start::execution_project(state, &catalog, receipt).ok()?;
            dure_provider_profile::codex_sandboxed_by_settings(
                &provider_state_directory(&request.provider_id, profile.as_ref())?,
                &provider_state_directory(&request.provider_id, None)?,
                project.root(),
            )?
        }
    };
    if !sandboxed {
        return Some(false);
    }
    let environment =
        native_provider_state_environment(&request.provider_id, profile.as_ref()).ok()?;
    let program =
        dure_provider_adapter::native_provider_preflight_plan(&request.provider_id)?.executable;
    let executable = resolve_provider_executable(&program).ok()?;
    probe(&executable, &environment).await
}

/// Has Codex run `true` in its sandbox, as a launch on the same login would.
async fn probe(executable: &Path, environment: &ProviderStateEnvironment) -> Option<bool> {
    let workspace = tempfile::tempdir().ok()?;
    let mut variables = provider_environment();
    for name in environment.removals() {
        variables.remove(name);
    }
    variables.extend(environment.values().clone());
    // Codex 0.128 names the platform and refuses the first form.
    for arguments in [
        &["sandbox", "--", "true"][..],
        &["sandbox", "linux", "--", "true"],
    ] {
        let mut command = CommandSpec::new(executable);
        command
            .args(arguments)
            .current_dir(workspace.path())
            .clear_env()
            .capture_stderr(true)
            .on_output_limit(OutputLimitAction::TerminateProcessTree);
        for (name, value) in &variables {
            command.env(name, value);
        }
        let output = run_async(
            &command,
            PROBE_TIMEOUT,
            MAX_PROBE_OUTPUT,
            tokio::time::sleep,
        )
        .await
        .ok()?;
        match Answer::of(
            output.status.code(),
            &String::from_utf8_lossy(&output.stderr),
        ) {
            Answer::Sandboxed => return Some(false),
            Answer::NoSandbox => return Some(true),
            Answer::OtherSyntax => {}
            Answer::Unknown => return None,
        }
    }
    None
}

#[derive(Debug, Eq, PartialEq)]
enum Answer {
    Sandboxed,
    NoSandbox,
    /// The arguments are another version's.
    OtherSyntax,
    /// Codex failed for another reason, such as settings it can't read.
    Unknown,
}

impl Answer {
    fn of(code: Option<i32>, stderr: &str) -> Self {
        match code {
            Some(0) => Self::Sandboxed,
            Some(2) => Self::OtherSyntax,
            _ if stderr.lines().any(|line| {
                line.starts_with("bwrap: ") || line.starts_with("bubblewrap is unavailable")
            }) =>
            {
                Self::NoSandbox
            }
            _ => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Codex 0.128, 0.178 and 0.179 print.
    #[test]
    fn only_codexs_own_sandbox_failure_is_a_missing_sandbox() {
        for (code, stderr, answer) in [
            (0, "WARNING: proceeding, even though", Answer::Sandboxed),
            (
                2,
                "error: unrecognized subcommand 'true'",
                Answer::OtherSyntax,
            ),
            (
                1,
                "WARNING: proceeding\nbwrap: No permissions to create a new namespace",
                Answer::NoSandbox,
            ),
            (
                1,
                "bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted",
                Answer::NoSandbox,
            ),
            (
                101,
                "thread 'main' panicked at linux-sandbox/src/launcher.rs:70:13:\n\
                 bubblewrap is unavailable: no system bwrap was found on PATH",
                Answer::NoSandbox,
            ),
            (
                1,
                "Error: unknown variant `bogus`\nin `sandbox_mode`",
                Answer::Unknown,
            ),
        ] {
            assert_eq!(Answer::of(Some(code), stderr), answer, "{stderr}");
        }
        assert_eq!(Answer::of(None, ""), Answer::Unknown);
    }

    /// The stub is Codex 0.128 on a host without a sandbox: it takes only the
    /// second form, and only on the login in `/login`.
    #[tokio::test]
    async fn the_probe_runs_on_the_login_and_finds_the_older_syntax() {
        let stub = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex-0.128-without-sandbox.sh");
        let login = |home: &str| {
            ProviderStateEnvironment::from_mutations(
                [("CODEX_HOME".to_owned(), home.to_owned())].into(),
                Default::default(),
            )
            .unwrap()
        };
        assert_eq!(probe(&stub, &login("/login")).await, Some(true));
        assert_eq!(probe(&stub, &login("/other")).await, None);
    }
}
