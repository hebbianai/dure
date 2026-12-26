//! Sign-in for a local amp session with a first turn.

use hebbian_bounded_process::{CommandSpec, OutputLimitAction, run};
use hmux_runtime_contract::ProviderStateEnvironment;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub const REFUSAL: &str = "managed_provider_credential_unavailable";

pub fn required(provider_id: &str, prompt: Option<&str>) -> bool {
    provider_id == "amp" && prompt.is_some_and(|text| !text.is_empty())
}

pub fn sign_in(account: Option<&str>) -> String {
    format!(
        "Dure couldn't confirm that the {} amp account is signed in. Sign in with amp login, or retry.",
        account.unwrap_or("default")
    )
}

/// The CLI's account list includes saved logins. Its usage command needs
/// the current login and accepts no brief. Only its success matters.
pub fn confirmed(
    executable: &Path,
    cwd: &Path,
    mut environment: BTreeMap<String, String>,
    state: &ProviderStateEnvironment,
) -> bool {
    for name in state.removals() {
        environment.remove(name);
    }
    environment.extend(state.values().clone());
    let mut command = CommandSpec::new(executable);
    command
        .arg("usage")
        .current_dir(cwd)
        .clear_env()
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    for (name, value) in environment {
        command.env(name, value);
    }
    run(&command, Duration::from_secs(5), 64 * 1024).is_ok_and(|output| {
        output.status.success() && output.stdout.iter().any(|byte| !byte.is_ascii_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_a_confirmed_account_allows_the_first_turn() {
        assert!(required("amp", Some("task")));
        assert!(!required("amp", None));
        assert!(!required("amp", Some("")));
        assert!(!required("other", Some("task")));
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("amp");
        let check = || {
            confirmed(
                &cli,
                root.path(),
                BTreeMap::new(),
                &ProviderStateEnvironment::default(),
            )
        };
        assert!(!check());
        for (answer, expected) in [
            ("exit 0", false),
            ("echo unavailable; exit 1", false),
            ("echo usage", true),
        ] {
            std::fs::write(
                &cli,
                format!("#!/bin/sh\n[ \"$*\" = usage ] || exit 2\n{answer}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(check(), expected);
        }
        assert!(sign_in(Some("work")).contains("work"));
    }
}
