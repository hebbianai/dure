//! Whether a launch's first-run prompt still waits on the person, read where
//! the provider runs: from the provider's own config, which the environment
//! it starts with selects (see `dure_provider_hooks::first_run_prompt`). The
//! Host then raises that wait while the provider is silent behind it.

use hmux_runtime_contract::ProviderStateEnvironment;
use std::ffi::OsString;

/// Whether the provider `provider_id`, started with this runtime's
/// environment changed by `provider_state`, still asks one of `prompts`.
pub(crate) fn unanswered(
    provider_id: &str,
    prompts: &[String],
    provider_state: &ProviderStateEnvironment,
) -> bool {
    if prompts.is_empty() {
        return false;
    }
    let environment = |name: &str| provider_environment(provider_state, name);
    prompts.iter().any(|feature| {
        dure_provider_hooks::first_run_prompt::first_run_prompt_unanswered(
            provider_id,
            feature,
            &environment,
            owner(),
        ) == Some(true)
    })
}

/// What the provider reads for `name`: the launch's own value, nothing where
/// the launch removes it, or what it inherits from this runtime.
fn provider_environment(provider_state: &ProviderStateEnvironment, name: &str) -> Option<OsString> {
    if let Some(value) = provider_state.values().get(name) {
        return Some(value.into());
    }
    if provider_state.removals().contains(name) {
        return None;
    }
    std::env::var_os(name)
}

/// The user the provider runs as, who owns the config it records answers in.
#[cfg(unix)]
fn owner() -> Option<u32> {
    // SAFETY: geteuid has no pointer arguments and does not dereference memory.
    Some(unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
fn owner() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A remote Host's account folder, set by the launch, decides; a launch
    /// that removes the selector falls back to nothing it would not read.
    #[test]
    fn the_launchs_account_folder_decides_where_the_answer_is_read() {
        let root = tempfile::tempdir().unwrap();
        let answered = root.path().join("answered");
        let unanswered_folder = root.path().join("unanswered");
        std::fs::create_dir_all(&answered).unwrap();
        std::fs::create_dir_all(&unanswered_folder).unwrap();
        std::fs::write(
            answered.join(".claude.json"),
            r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#,
        )
        .unwrap();
        let prompts = ["experimental_code_mode".to_owned()];
        let launch = |folder: &std::path::Path| {
            ProviderStateEnvironment::new(BTreeMap::from([(
                "CLAUDE_CONFIG_DIR".to_owned(),
                folder.to_string_lossy().into_owned(),
            )]))
            .unwrap()
        };
        assert!(!unanswered("claude", &prompts, &launch(&answered)));
        assert!(unanswered("claude", &prompts, &launch(&unanswered_folder)));
        assert!(!unanswered("claude", &[], &launch(&unanswered_folder)));
        assert!(!unanswered("codex", &prompts, &launch(&unanswered_folder)));

        let removed = ProviderStateEnvironment::from_mutations(
            BTreeMap::new(),
            BTreeSet::from(["CLAUDE_CONFIG_DIR".to_owned()]),
        )
        .unwrap();
        assert_eq!(provider_environment(&removed, "CLAUDE_CONFIG_DIR"), None);
    }
}
