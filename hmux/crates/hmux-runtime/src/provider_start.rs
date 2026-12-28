//! What the Host expects of a provider's start, read where the provider runs:
//! whether it reports one, and, from its own config, which the environment it
//! starts with selects, what stands in the way while it is silent: a missing
//! sign-in, or a first-run question the launch asked for (see
//! `dure_provider_hooks::{start, first_run_prompt}`). The Host then raises the
//! person's wait (`hmux_host::terminal_replay::ExpectedStart`).
//!
//! A start that nobody attends asks no first-run question: one that another
//! agent, a schedule or a workflow makes, and one that goes on with an agent
//! Dure moves, restores or restarts. What the agent is to do would wait for a
//! person who isn't there. It starts with the feature off instead
//! ([`declined`]), read as the provider starts, so an answer given since the
//! launch was composed counts. A Chat's Claude never sees that: its relay
//! gives it an environment of its own, and it asks nothing.

use hmux_host::terminal_replay::{ExpectedStart, StartEnd, StartObstacle};
use hmux_runtime_contract::ProviderStateEnvironment;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

/// One provider launch, as its start is read.
pub(crate) struct Launch<'a> {
    pub(crate) provider_id: &'a str,
    pub(crate) program: &'a Path,
    pub(crate) arguments: &'a [String],
    pub(crate) provider_state: &'a ProviderStateEnvironment,
    /// The first-run questions the launch asked for and did not decline.
    pub(crate) first_run_prompts: &'a [String],
}

/// The start the Host is to expect of `launch`, or none for a provider that
/// may stay silent with nothing in its way. `status_relayed` says whether the
/// terminal relays the program's own status: where it does, only that ends a
/// first-run question, which a report can come ahead of.
pub(crate) fn expected(launch: &Launch<'_>, status_relayed: bool) -> Option<ExpectedStart> {
    let asks = unanswered(
        launch.provider_id,
        launch.first_run_prompts,
        launch.provider_state,
    );
    // The managed Gemini extension reports SessionStart during startup.
    // Until then even a process inspection may have no agent to identify.
    let gemini_hook = launch.provider_id
        == hmux_host::local_protocol::AgentProvider::Gemini.as_str()
        && provider_environment(launch.provider_state, "DURE_GEMINI_HOOK_PATH")
            .is_some_and(|path| !path.is_empty());
    if !asks
        && !gemini_hook
        && !dure_provider_hooks::start::reports_start(
            launch.provider_id,
            launch.program,
            launch.arguments,
        )
    {
        return None;
    }
    let provider_id = launch.provider_id.to_owned();
    let known =
        dure_provider_hooks::start::account_is_known(&provider_id, launch.program, |name| {
            launch.provider_state.values().contains_key(name)
        });
    let prompts = launch.first_run_prompts.to_vec();
    let provider_state = launch.provider_state.clone();
    Some(ExpectedStart {
        ends: if asks && status_relayed {
            StartEnd::ProgramStatus
        } else {
            StartEnd::ProgramStatusOrReport
        },
        obstacle: Arc::new(move || obstacle(&provider_id, known, &prompts, &provider_state)),
    })
}

/// What stands in the way of the start now. The sign-in comes first, as in
/// Claude Code's onboarding. Unless the account is `known`, the shell that starts
/// the provider may choose another than the one read here.
fn obstacle(
    provider_id: &str,
    known: bool,
    prompts: &[String],
    provider_state: &ProviderStateEnvironment,
) -> StartObstacle {
    if dure_provider_hooks::start::sign_in_missing(
        provider_id,
        &|name| provider_environment(provider_state, name),
        owner(),
    ) {
        StartObstacle::SignIn { certain: known }
    } else if unanswered(provider_id, prompts, provider_state) {
        StartObstacle::FirstRunPrompt
    } else {
        StartObstacle::Unnamed
    }
}

/// Whether the provider `provider_id`, started with this runtime's
/// environment changed by `provider_state`, still asks one of `prompts`.
fn unanswered(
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
/// `provider_id` from being asked, for an `unattended` start: its launch says
/// so, or it goes on with an agent, with its conversation or in place of its
/// earlier session. Empty for a new agent that a person starts, whose questions
/// are theirs to answer.
pub(crate) fn declined(
    provider_id: &str,
    unattended: bool,
    provider_state: &ProviderStateEnvironment,
) -> Vec<(&'static str, &'static str)> {
    if !unattended {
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
