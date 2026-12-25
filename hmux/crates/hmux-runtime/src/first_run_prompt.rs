//! Whether a launch's first-run prompt still waits on the person, read where
//! the provider runs: from the provider's own config, which the environment
//! it starts with selects (see `dure_provider_hooks::first_run_prompt`). The
//! Host then raises that wait while the provider is silent behind it.
//!
//! A start that goes on with an agent does not ask: Dure moves, restores and
//! restarts agents with nobody there to answer, and what the agent was doing
//! would wait for the person. It starts with the feature off instead
//! ([`declined`]), read as the provider starts, so an answer given since the
//! launch was composed counts. A Chat's Claude never sees that: its relay
//! gives it an environment of its own, and it asks nothing.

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

/// The environment that keeps the unanswered one-time questions of
/// `provider_id` from being asked, for a start that `goes_on` with an agent:
/// with its conversation, or in place of its earlier session. Empty for a new
/// agent, whose questions are the person's to answer.
pub(crate) fn declined(
    provider_id: &str,
    goes_on: bool,
    provider_state: &ProviderStateEnvironment,
) -> Vec<(&'static str, &'static str)> {
    if !goes_on {
        return Vec::new();
    }
    dure_provider_hooks::first_run_prompt::first_run_prompts_off(
        provider_id,
        &|name| provider_environment(provider_state, name),
        owner(),
    )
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

        assert!(!declined("claude", true, &launch(&unanswered_folder)).is_empty());
        assert!(declined("claude", false, &launch(&unanswered_folder)).is_empty());
        assert!(declined("claude", true, &launch(&answered)).is_empty());

        let removed = ProviderStateEnvironment::from_mutations(
            BTreeMap::new(),
            BTreeSet::from(["CLAUDE_CONFIG_DIR".to_owned()]),
        )
        .unwrap();
        assert_eq!(provider_environment(&removed, "CLAUDE_CONFIG_DIR"), None);
    }
}
