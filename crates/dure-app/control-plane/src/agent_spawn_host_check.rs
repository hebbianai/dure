//! What this host keeps a planned Run from doing, read before the Run starts.
//! Each finding is a warning for whoever starts the Run: the Run can still
//! start, and a check that can't tell reports nothing.

use std::path::Path;
use std::time::Duration;

use dure_app::{
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStore, AgentSpawnLaunchPlanV1,
    AgentSpawnWorktreePolicyV1, OperationIdV1, ProviderPermissionModeV1,
};
use hebbian_bounded_process::{CommandSpec, OutputLimitAction, run_async};
use hmux_client::ProviderStateEnvironment;
use serde::{Deserialize, Serialize};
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
/// The Host starts this agent without Code Mode, which its account has not
/// agreed to: nobody is at its start to answer Claude's question (#4452).
// Not a refusal: code_mode_not_agreed
const CODE_MODE_NOT_AGREED: &str = "code_mode_not_agreed";
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PROBE_OUTPUT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    schema_version: u16,
    operation_id: OperationIdV1,
    /// As the start this check is for says (`agent_spawn.unattended.v1`).
    #[serde(default)]
    unattended: bool,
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
    let mut warnings: Vec<_> = codex_without_sandbox(state, &receipt)
        .await
        .map(|cause| json!({ "code": CODEX_SANDBOX_UNAVAILABLE, "cause": cause }))
        .into_iter()
        .collect();
    if crate::gemini_extension::missing_for_run(state, &receipt).await {
        warnings.push(json!({ "code": "gemini_extension_missing" }));
    }
    if declines_code_mode(state, &receipt, body.unattended).await {
        warnings.push(json!({ "code": CODE_MODE_NOT_AGREED }));
    }
    // The plan records the chosen login for replay. Only the caller knows
    // whether this was an automatic change from the app's limited account.
    let request = &receipt.plan.request;
    if (request.parent_agent.is_some() || request.parent.is_some())
        && let Ok(Some(login)) = state
            .credential_profiles
            .resolve(&request.provider_id, &request.execution_profile)
            .await
        && state
            .store
            .shares_parent_account(&receipt.plan.agent_id, login.profile())
            .await
    {
        warnings.push(json!({"code": "parent_account"}));
    }
    Ok(json!({
        "schemaVersion": 1,
        "operationId": receipt.operation_id,
        "warnings": warnings,
    }))
}

/// Whether the terminal agent of a Run that nobody attends goes without
/// Code Mode, which its plan turns on, as its Host decides when it starts.
/// `false` when that can't be told.
async fn declines_code_mode(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    unattended: bool,
) -> bool {
    use dure_provider_hooks::first_run_prompt;
    let request = &receipt.plan.request;
    let provider = request.provider_id.as_str();
    if !matches!(
        receipt.plan.launch,
        AgentSpawnLaunchPlanV1::NativeCli { .. }
    ) || matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
    {
        return false;
    }
    if !unattended && crate::start_attendance::unattended(state, request).await != Ok(true) {
        return false;
    }
    let Ok(features) = state
        .store
        .agent_spawn_launch_features(&receipt.plan.operation_id)
        .await
    else {
        return false;
    };
    if !features
        .iter()
        .any(|feature| first_run_prompt::asks_first_run_prompt(provider, feature.as_str()))
    {
        return false;
    }
    let Ok(profile) = state
        .credential_profiles
        .resolve(&request.provider_id, &request.execution_profile)
        .await
    else {
        return false;
    };
    let Ok(changes) = native_provider_state_environment(&request.provider_id, profile.as_ref())
    else {
        return false;
    };
    let environment = |name: &str| match changes.values().get(name) {
        Some(value) => Some(value.into()),
        None if changes.removals().contains(name) => None,
        None => std::env::var_os(name),
    };
    // SAFETY: geteuid has no pointer arguments and does not dereference memory.
    #[cfg(unix)]
    let owner = Some(unsafe { libc::geteuid() });
    // Windows files carry no user number to compare.
    #[cfg(windows)]
    let owner = None;
    !first_run_prompt::first_run_prompts_off(provider, &environment, owner).is_empty()
}

/// Why this host can't start the sandbox the Run in `receipt` has Codex use.
/// `None` when it can, when the Run uses none, and when that can't be told.
async fn codex_without_sandbox(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<Cause> {
    let request = &receipt.plan.request;
    // Codex uses a program of the host, bubblewrap, for its sandbox on Linux only.
    if !cfg!(target_os = "linux")
        || request.provider_id.as_str() != "codex"
        || matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
    {
        return None;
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
        return None;
    }
    let environment =
        native_provider_state_environment(&request.provider_id, profile.as_ref()).ok()?;
    let program =
        dure_provider_adapter::native_provider_preflight_plan(&request.provider_id)?.executable;
    let executable = resolve_provider_executable(&program).ok()?;
    probe(&executable, &environment).await
}

/// Has Codex run `true` in its sandbox, as a launch on the same login would.
async fn probe(executable: &Path, environment: &ProviderStateEnvironment) -> Option<Cause> {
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
            Answer::NoSandbox(cause) => return Some(cause),
            Answer::OtherSyntax => {}
            Answer::NothingFound => return None,
        }
    }
    None
}

/// Why Codex's sandbox can't start, as clients read it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Cause {
    /// Neither the host nor Codex's own files have bubblewrap.
    BubblewrapMissing,
    /// Bubblewrap ran, and the host didn't let it make a sandbox.
    BubblewrapRefused,
}

#[derive(Debug, Eq, PartialEq)]
enum Answer {
    NoSandbox(Cause),
    /// The arguments are another version's.
    OtherSyntax,
    /// The sandbox works, or Codex failed for another reason, such as
    /// settings it can't read.
    NothingFound,
}

impl Answer {
    fn of(code: Option<i32>, stderr: &str) -> Self {
        let says = |start: &str| stderr.lines().any(|line| line.starts_with(start));
        match code {
            Some(0) => Self::NothingFound,
            Some(2) => Self::OtherSyntax,
            _ if says("bubblewrap is unavailable") => Self::NoSandbox(Cause::BubblewrapMissing),
            _ if says("bwrap: ") => Self::NoSandbox(Cause::BubblewrapRefused),
            _ => Self::NothingFound,
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    /// What Codex 0.128, 0.178 and 0.179 print.
    #[test]
    fn only_codexs_own_sandbox_failure_is_a_finding() {
        for (code, stderr, answer) in [
            (0, "WARNING: proceeding, even though", Answer::NothingFound),
            (
                2,
                "error: unrecognized subcommand 'true'",
                Answer::OtherSyntax,
            ),
            (
                1,
                "WARNING: proceeding\nbwrap: No permissions to create a new namespace",
                Answer::NoSandbox(Cause::BubblewrapRefused),
            ),
            (
                1,
                "bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted",
                Answer::NoSandbox(Cause::BubblewrapRefused),
            ),
            (
                101,
                "thread 'main' panicked at linux-sandbox/src/launcher.rs:70:13:\n\
                 bubblewrap is unavailable: no system bwrap was found on PATH",
                Answer::NoSandbox(Cause::BubblewrapMissing),
            ),
            (
                1,
                "Error: unknown variant `bogus`\nin `sandbox_mode`",
                Answer::NothingFound,
            ),
        ] {
            assert_eq!(Answer::of(Some(code), stderr), answer, "{stderr}");
        }
        assert_eq!(Answer::of(None, ""), Answer::NothingFound);
    }

    /// The stub is Codex 0.128 on a host without a sandbox: it takes only the
    /// second form, and only on the login in `/login`.
    #[cfg(unix)]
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
        assert_eq!(
            probe(&stub, &login("/login")).await,
            Some(Cause::BubblewrapRefused)
        );
        assert_eq!(probe(&stub, &login("/other")).await, None);
    }
}
