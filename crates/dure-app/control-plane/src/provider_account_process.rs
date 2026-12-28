//! The provider processes this backend starts on a Dure account outside a
//! terminal launch, for a provider whose accounts need an invocation
//! (`dure_app::provider_account_invocation_v1`): its model listing, whether
//! the account's folder holds a login, and signing it out before the
//! account is removed. Each runs with the environment a launch on the
//! account gets plus the invocation's flag and variables, and nothing the
//! provider prints is kept.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use dure_app::{
    ProviderIdV1, provider_account_invocation_v1, provider_credential_environment_policy_v1,
};
use dure_provider_adapter::program_files::starting;
use hmux_client::ProviderStateEnvironment;

use crate::owned_process_group::OwnedProcessGroup;
use hebbian_bounded_process::person_launch;

// Within the CLI's request deadline, which an account listing waits on.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(30);

/// Moves `command`, a process of `provider` with `environment` applied, onto
/// the account `environment` selects, if any: the invocation's arguments,
/// which come first, and its variables. A process on the person's own login
/// is left as it is.
pub(crate) fn apply_account_invocation(
    command: &mut tokio::process::Command,
    provider: &str,
    environment: &ProviderStateEnvironment,
) {
    let Some(invocation) = provider_account_invocation_v1(provider) else {
        return;
    };
    if let Some(account) = invocation.selected_account(environment.values()) {
        command
            .args(invocation.arguments(account))
            .envs(invocation.environment().iter().copied());
    }
}

/// The environment a launch on the account in `directory` gets.
pub(crate) fn account_environment(
    provider_id: &ProviderIdV1,
    directory: &Path,
) -> Option<ProviderStateEnvironment> {
    let policy = provider_credential_environment_policy_v1(provider_id.as_str())?;
    let invocation = provider_account_invocation_v1(provider_id.as_str())?;
    let values = BTreeMap::from([(
        invocation.state_variable().to_string(),
        directory.to_str()?.to_string(),
    )]);
    let removals = policy
        .selected_environment_removals()
        .iter()
        .map(ToString::to_string)
        .collect();
    ProviderStateEnvironment::from_mutations(values, removals).ok()
}

/// Whether the account `environment` selects holds a login, as the provider
/// answers. `None` for the person's own login, a provider without an
/// invocation, or no answer.
pub(crate) async fn account_signed_in(
    provider_id: &ProviderIdV1,
    environment: &ProviderStateEnvironment,
) -> Option<bool> {
    let invocation = provider_account_invocation_v1(provider_id.as_str())?;
    invocation.selected_account(environment.values())?;
    let status = run(
        provider_id,
        environment,
        invocation.status_arguments(),
        STATUS_TIMEOUT,
    )
    .await?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Signs the account in `directory` out. `Some(true)` when the provider did,
/// `None` when it could not be asked.
pub(crate) async fn sign_out_account(provider_id: &ProviderIdV1, directory: &Path) -> Option<bool> {
    let invocation = provider_account_invocation_v1(provider_id.as_str())?;
    let environment = account_environment(provider_id, directory)?;
    let status = run(
        provider_id,
        &environment,
        invocation.sign_out_arguments(),
        SIGN_OUT_TIMEOUT,
    )
    .await?;
    Some(status.success())
}

async fn run(
    provider_id: &ProviderIdV1,
    environment: &ProviderStateEnvironment,
    arguments: &[&str],
    timeout: Duration,
) -> Option<ExitStatus> {
    let program = dure_provider_adapter::native_provider_preflight_plan(provider_id)?.executable;
    let executable = crate::resolve_provider_executable(&program).ok()?;
    // The provider starts in a folder of its own, so nothing it writes beside
    // the account's state lands in a person's folder.
    let workspace = tempfile::tempdir().ok()?;
    let (program, script) = starting(&executable, person_launch::search_path().as_deref()).ok()?;
    let mut command = tokio::process::Command::new(program);
    command
        .args(script)
        .current_dir(workspace.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    OwnedProcessGroup::lead(&mut command);
    crate::provider_executable::apply_provider_environment(&mut command, environment);
    apply_account_invocation(&mut command, provider_id.as_str(), environment);
    command.args(arguments);
    person_launch::restore(command.as_std_mut());
    let mut child = command.spawn().ok()?;
    // Dropping the group stops anything the provider left behind.
    let _group = OwnedProcessGroup::of(&child);
    tokio::time::timeout(timeout, child.wait()).await.ok()?.ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn antigravity() -> ProviderIdV1 {
        ProviderIdV1::new("antigravity").unwrap()
    }

    fn arguments_of(command: &tokio::process::Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    fn variable(command: &tokio::process::Command, name: &str) -> Option<String> {
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
    }

    #[test]
    fn an_account_process_runs_on_the_account_s_folder() {
        let environment =
            account_environment(&antigravity(), Path::new("/a b/antigravity-work")).unwrap();
        assert_eq!(
            environment
                .values()
                .get("DURE_ANTIGRAVITY_CONFIG_DIR")
                .map(String::as_str),
            Some("/a b/antigravity-work")
        );
        assert!(environment.removals().contains("GEMINI_API_KEY"));
        let mut command = tokio::process::Command::new("agy");
        apply_account_invocation(&mut command, "antigravity", &environment);
        command.arg("models");
        assert_eq!(
            arguments_of(&command),
            ["--gemini_dir", "/a b/antigravity-work/.gemini", "models"]
        );
        assert_eq!(
            variable(&command, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE").as_deref(),
            Some("1")
        );
    }

    #[tokio::test]
    async fn the_person_s_own_login_runs_as_it_is_and_is_never_asked_or_signed_out() {
        let person = ProviderStateEnvironment::from_mutations(
            BTreeMap::new(),
            BTreeSet::from(["DURE_ANTIGRAVITY_CONFIG_DIR".to_string()]),
        )
        .unwrap();
        let mut command = tokio::process::Command::new("agy");
        apply_account_invocation(&mut command, "antigravity", &person);
        apply_account_invocation(&mut command, "codex", &person);
        command.arg("models");
        assert_eq!(arguments_of(&command), ["models"]);
        assert_eq!(variable(&command, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"), None);
        assert_eq!(account_signed_in(&antigravity(), &person).await, None);
        let codex = ProviderIdV1::new("codex").unwrap();
        assert!(account_environment(&codex, Path::new("/a")).is_none());
        assert_eq!(sign_out_account(&codex, Path::new("/a")).await, None);
    }
}
