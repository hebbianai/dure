use super::managed_create::advance_managed_create as execute_managed_create_advance;
use super::managed_create_timing::ManagedCreateTiming;
use super::{validate_identifier, HmuxManager, ManagedCreateSummary};
use crate::managed_create_resolution::ManagedCreateAdvanceCommandResolution;
use dure_provider_adapter::ManagedInput;
use hmux_client::{
    ManagedCreateRequest, ProviderConversationIdentitySeed, ProviderStateEnvironment,
    MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
};
use std::path::PathBuf;
use tauri::{AppHandle, Runtime};

pub(super) struct PreparedManagedCreateRequest {
    pub(super) request: ManagedCreateRequest,
    pub(super) replace_current: bool,
    pub(super) credential_id: Option<String>,
    pub(super) credential_generation: Option<u64>,
    pub(super) conversation_id: Option<String>,
    pub(super) initial_prompt_accepted: bool,
}

pub(super) fn prepare_managed_create_request(
    launch: super::ManagedCreateLaunch,
) -> Result<PreparedManagedCreateRequest, String> {
    prepare_for_runtime(launch, None)
}

fn prepare_for_runtime(
    launch: super::ManagedCreateLaunch,
    runtime: Option<&super::runtime::InstalledBuild>,
) -> Result<PreparedManagedCreateRequest, String> {
    let super::ManagedCreateLaunch {
        replace_current,
        idempotency_key,
        session_id,
        workspace_id,
        provider_id,
        conversation_id,
        account_moved,
        launch_features,
        initial_prompt,
        permission_mode,
        credential_id,
        credential_generation,
        provider_state_environment,
        cwd,
        command,
        rows,
        columns,
        terminal_environment,
        terminal_default_colors,
    } = launch;
    validate_identifier("idempotency key", &idempotency_key)?;
    validate_identifier("session id", &session_id)?;
    validate_identifier("workspace id", &workspace_id)?;
    validate_identifier("provider id", &provider_id)?;
    if let Some(conversation_id) = conversation_id.as_deref() {
        validate_identifier("conversation id", conversation_id)?;
    }
    validate_managed_provider_launch(
        credential_id.as_deref(),
        credential_generation,
        &provider_state_environment,
        &command,
    )?;
    let cwd = if replace_current && conversation_id.is_some() {
        crate::working_directory::resolve_exact_resume_cwd(&cwd)
    } else {
        std::fs::canonicalize(&cwd)
    }
    .map_err(|error| format!("resolve managed Hmux cwd failed: {error}"))?;
    if !cwd.is_dir() {
        return Err("managed Hmux cwd must be a directory".to_string());
    }
    if dure_provider_profile::amp_login::required(&provider_id, initial_prompt.as_deref()) {
        use dure_provider_profile::amp_login;
        let confirmed = crate::provider_preflight::resolve_login_command_environment(
            "amp",
            &cwd,
            terminal_environment.clone(),
        )
        .is_ok_and(|resolved| {
            amp_login::confirmed(
                &resolved.executable,
                &cwd,
                resolved.environment,
                &provider_state_environment,
            )
        });
        if !confirmed {
            return Err(format!(
                "{}: {}",
                amp_login::REFUSAL,
                amp_login::sign_in(credential_id.as_deref())
            ));
        }
    }
    let path_supplement = crate::managed_hooks::managed_launch_path_supplement(&provider_id, &cwd);
    let exec_context = crate::managed_hooks::ManagedExecContext {
        provider_state_environment: &provider_state_environment,
        cwd: &cwd,
        path_supplement: path_supplement.as_deref(),
        account_moved,
        launch_features: &launch_features,
    };
    let launch_prompt = initial_prompt.as_deref().filter(|prompt| {
        crate::managed_provider_launch::reviewed_command_accepts_launch_prompt(
            &provider_id,
            permission_mode,
            conversation_id.as_deref(),
            &command,
            prompt,
        )
    });
    let route = launch_prompt.and_then(|_| ManagedInput::for_provider(&provider_id));
    let private = match route {
        Some(input) => {
            let caps = runtime
                .ok_or("Missing managed launch runtime")?
                .capabilities()?;
            input.negotiate(|name| caps.iter().any(|cap| cap == name))?
        }
        None => None,
    };
    if replace_current && private.is_some() {
        return Err("Private launch input cannot be used for managed replacement".into());
    }
    let (command, prefix) = match (route, launch_prompt) {
        (Some(_), Some(prompt)) => crate::managed_provider_launch::negotiated_command(
            &provider_id,
            permission_mode,
            conversation_id.as_deref(),
            prompt,
            private,
        )?,
        _ => (command, &[][..]),
    };
    let launch_command = crate::managed_hooks::prepare_managed_exec_with_prefix(
        &provider_id,
        &command,
        &exec_context,
        prefix,
    )?;
    let shell = std::env::var_os("SHELL")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    let rehost_recipe = super::managed_rehost_recipe::local_create_time_recipe(
        &provider_id,
        permission_mode,
        credential_id.clone(),
        &shell,
        &exec_context,
    )?;
    let create_request = |command| {
        ManagedCreateRequest::new(
            &idempotency_key,
            &session_id,
            &workspace_id,
            &provider_id,
            permission_mode,
            cwd.clone(),
            command,
            rows,
            columns,
        )
    };
    let base_command = launch_command.into_command_template(&shell);
    let (request, initial_prompt_accepted) = match launch_prompt {
        Some(prompt) if private.is_some() => (
            create_request(base_command)
                .and_then(|request| request.with_private_input(prompt.to_owned()))
                .map_err(|error| error.to_string())?,
            true,
        ),
        Some(_) if route.is_some() => (
            create_request(base_command).map_err(|error| error.to_string())?,
            true,
        ),
        // The adapter words the whole command: each provider reads a first
        // message in its own place, and bare text can be an option or a one-shot
        // question. A message that doesn't fit is typed after the start.
        other => match other.map(|prompt| {
            let (command, _) = crate::managed_provider_launch::negotiated_command(
                &provider_id,
                permission_mode,
                conversation_id.as_deref(),
                prompt,
                None,
            )?;
            crate::managed_hooks::prepare_managed_exec(&provider_id, &command, &exec_context)
                .and_then(|launch| {
                    create_request(launch.into_command_template(&shell))
                        .map_err(|error| error.to_string())
                })
        }) {
            Some(Ok(request)) => (request, true),
            Some(Err(_)) | None => (
                create_request(base_command).map_err(|error| error.to_string())?,
                false,
            ),
        },
    };
    let request = request
        .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
        .and_then(|request| request.with_terminal_environment(terminal_environment))
        .and_then(|request| request.with_terminal_default_colors(terminal_default_colors))
        .and_then(|request| {
            request.with_first_run_prompts(crate::launch_features::local_first_run_prompts(
                &provider_id,
                &launch_features,
            ))
        })
        .map_err(|error| error.to_string())?;
    let request = match rehost_recipe {
        Some(recipe) => request
            .with_managed_rehost_recipe(recipe)
            .map_err(|error| error.to_string())?,
        None => request,
    };
    let request = if let Some(conversation_id) = conversation_id.as_deref() {
        let identity =
            ProviderConversationIdentitySeed::new(request.provider_id(), conversation_id)
                .map_err(|error| error.to_string())?;
        request
            .with_conversation_identity(identity)
            .map_err(|error| error.to_string())?
    } else {
        request
    };
    let request = if provider_state_environment.is_empty() {
        request
    } else {
        request
            .with_provider_state_environment(provider_state_environment)
            .map_err(|error| error.to_string())?
    };
    Ok(PreparedManagedCreateRequest {
        request,
        replace_current,
        credential_id,
        credential_generation,
        conversation_id,
        initial_prompt_accepted,
    })
}

impl HmuxManager {
    /// Test entry for a live managed identity. A fresh or replayed identity
    /// has no successor, so the advance path can only resolve it as Current.
    #[cfg(test)]
    pub fn create_current_managed<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        launch: super::ManagedCreateLaunch,
    ) -> Result<ManagedCreateSummary, String> {
        match self.advance_managed_create(app, launch)? {
            ManagedCreateAdvanceCommandResolution::Current { receipt } => Ok(receipt),
            other => Err(format!(
                "a live managed identity must resolve as current: {other:?}"
            )),
        }
    }

    #[cfg(test)]
    pub fn advance_managed_create<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        launch: super::ManagedCreateLaunch,
    ) -> Result<ManagedCreateAdvanceCommandResolution<ManagedCreateSummary>, String> {
        self.advance_managed_create_with_broker_timing(app, launch, false)
    }

    #[cfg(test)]
    pub fn advance_managed_create_with_broker_timing<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        launch: super::ManagedCreateLaunch,
        broker_timing: bool,
    ) -> Result<ManagedCreateAdvanceCommandResolution<ManagedCreateSummary>, String> {
        let mut timing = ManagedCreateTiming::new(broker_timing, &launch.idempotency_key);
        self.advance_managed_create_with_timing(app, launch, &mut timing)
    }

    pub(crate) fn advance_managed_create_with_timing<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        launch: super::ManagedCreateLaunch,
        timing: &mut ManagedCreateTiming,
    ) -> Result<ManagedCreateAdvanceCommandResolution<ManagedCreateSummary>, String> {
        timing.mark("launch.prepare");
        // Only a launch that negotiates prompt delivery needs a build
        // before composition. Refresh prepares its settings first.
        let build = launch
            .initial_prompt
            .as_ref()
            .and_then(|_| ManagedInput::for_provider(&launch.provider_id))
            .map(|_| super::runtime::ensure_current_build(app))
            .transpose()?;
        let prepared = prepare_for_runtime(launch, build.as_ref())?;
        timing.mark("launch.prepared");
        timing.mark("operations.wait");
        let _operation = self.operations.lock().expect("Hmux operations poisoned");
        timing.mark("operations.acquired");
        let runtime = match build {
            Some(build) => build.runtime,
            None => super::runtime::resolve_runtime(app)?,
        };
        timing.mark("runtime.resolved");
        let result = execute_managed_create_advance(runtime, prepared, timing);
        timing.mark("adapter.returned");
        result
    }
}

pub(super) fn validate_managed_provider_launch(
    credential_id: Option<&str>,
    credential_generation: Option<u64>,
    provider_state_environment: &ProviderStateEnvironment,
    command: &str,
) -> Result<(), String> {
    if credential_id.is_some_and(str::is_empty) {
        return Err("credential id must not be empty".to_string());
    }
    if let Some(credential_id) = credential_id {
        validate_identifier("credential id", credential_id)?;
    }
    if credential_generation.is_some() && credential_id.is_none() {
        return Err(
            "credential_generation_without_reference: credential generation requires a non-secret credential id"
                .to_string(),
        );
    }
    provider_state_environment
        .validate()
        .map_err(|error| error.to_string())?;
    if credential_id.is_some() == provider_state_environment.values().is_empty() {
        return Err(
            "credential_environment_mismatch: credential reference and provider state-root assignments must be supplied together"
                .to_string(),
        );
    }
    if provider_state_environment
        .values()
        .keys()
        .map(String::as_str)
        .chain(
            provider_state_environment
                .removals()
                .iter()
                .map(String::as_str),
        )
        .any(|name| command.contains(name))
    {
        return Err(
            "provider_state_environment_must_be_structured: managed provider commands cannot mutate provider state roots"
                .to_string(),
        );
    }
    if command.trim().is_empty() {
        return Err("managed provider command must not be empty".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_managed_provider_launch;
    use crate::test_environment::absolute;
    use hmux_client::ProviderStateEnvironment;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn managed_launch_accepts_structured_codex_state_and_rejects_command_mutation() {
        let codex_environment = ProviderStateEnvironment::from_mutations(
            BTreeMap::from([
                (
                    "CODEX_HOME".to_string(),
                    absolute("/tmp/hebbian/accounts/codex-crispy"),
                ),
                (
                    "CODEX_SQLITE_HOME".to_string(),
                    absolute("/tmp/canonical-codex"),
                ),
            ]),
            BTreeSet::from([
                "CODEX_ACCESS_TOKEN".into(),
                "CODEX_API_KEY".into(),
                "OPENAI_API_KEY".into(),
            ]),
        )
        .unwrap();
        let codex_default = crate::accounts::provider_default_state_environment("codex").unwrap();
        validate_managed_provider_launch(Some("crispy"), None, &codex_environment, "codex")
            .unwrap();
        let kimi_default = crate::accounts::provider_default_state_environment("kimi").unwrap();
        validate_managed_provider_launch(None, None, &kimi_default, "kimi").unwrap();
        let error = validate_managed_provider_launch(
            Some("crispy"),
            None,
            &ProviderStateEnvironment::default(),
            "codex",
        )
        .unwrap_err();
        assert!(error.starts_with("credential_environment_mismatch:"));
        for command in [
            "CODEX_HOME=/tmp/crispy codex",
            "unset CODEX_HOME; codex",
            "env -u CODEX_HOME codex",
        ] {
            let error =
                validate_managed_provider_launch(None, None, &codex_default, command).unwrap_err();
            assert!(error.starts_with("provider_state_environment_must_be_structured:"));
        }
        validate_managed_provider_launch(None, None, &codex_default, "codex resume conversation-1")
            .unwrap();
        let error = validate_managed_provider_launch(
            None,
            Some(7),
            &ProviderStateEnvironment::default(),
            "claude",
        )
        .unwrap_err();
        assert!(error.starts_with("credential_generation_without_reference:"));
    }

    #[cfg(unix)]
    #[test]
    fn a_first_message_reaches_the_start_as_its_provider_reads_one() {
        crate::disposable_launch_home::run("hmux::managed_launch::tests::first_message_child");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "child entry point for the isolated first message fixture"]
    fn first_message_child() {
        use super::prepare_managed_create_request;
        use crate::hmux::ManagedCreateLaunch;
        use hmux_client::{PermissionMode, TerminalDefaultColors, TerminalEnvironment};

        let home = crate::disposable_launch_home::home();
        for (prompt, last) in [
            ("-v", vec!["--prompt-interactive=-v"]),
            (
                "fix 'this' now",
                vec!["--prompt-interactive", "fix 'this' now"],
            ),
        ] {
            let mode = PermissionMode::Default;
            let prepared =
                prepare_managed_create_request(ManagedCreateLaunch {
                    replace_current: false,
                    account_moved: false,
                    launch_features: Default::default(),
                    idempotency_key: "message-create".to_string(),
                    session_id: "message-session".to_string(),
                    workspace_id: "message-workspace".to_string(),
                    provider_id: "antigravity".to_string(),
                    conversation_id: None,
                    permission_mode: mode,
                    credential_id: None,
                    credential_generation: None,
                    provider_state_environment:
                        crate::accounts::provider_default_state_environment("antigravity").unwrap(),
                    cwd: home.to_string_lossy().into_owned(),
                    command: crate::managed_provider_launch::fresh_command("antigravity", mode)
                        .unwrap(),
                    initial_prompt: Some(prompt.to_string()),
                    rows: 24,
                    columns: 80,
                    terminal_environment: TerminalEnvironment::default(),
                    terminal_default_colors: TerminalDefaultColors::default(),
                })
                .unwrap();
            assert!(prepared.initial_prompt_accepted);
            let line = prepared.request.command().last().unwrap();
            // The start of the line sets the PATH, which only a shell can split.
            let message = line.rfind("--prompt-interactive").unwrap();
            assert_eq!(crate::shell_words::split(&line[message..]).unwrap(), last);
        }
    }

    #[cfg(unix)]
    #[test]
    fn exact_resume_uses_the_repository_when_its_recorded_worktree_was_removed() {
        crate::disposable_launch_home::run("hmux::managed_launch::tests::exact_resume_child");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "child entry point for the isolated managed resume fixture"]
    fn exact_resume_child() {
        use super::prepare_managed_create_request;
        use crate::hmux::ManagedCreateLaunch;
        use hmux_client::{PermissionMode, TerminalDefaultColors, TerminalEnvironment};
        use std::process::Command;

        let home = crate::disposable_launch_home::home();
        let repository = home.join("repo");
        assert!(Command::new("git")
            .args(["init", "--quiet"])
            .arg(&repository)
            .status()
            .unwrap()
            .success());
        std::fs::create_dir_all(repository.join(".worktrees")).unwrap();
        let removed_worktree = repository.join(".worktrees/removed");

        let prepared = prepare_managed_create_request(ManagedCreateLaunch {
            replace_current: true,
            account_moved: false,
            launch_features: Default::default(),
            idempotency_key: "resume-create".to_string(),
            session_id: "resume-session".to_string(),
            workspace_id: "resume-workspace".to_string(),
            provider_id: "fixture".to_string(),
            conversation_id: Some("resume-conversation".to_string()),
            permission_mode: PermissionMode::Default,
            credential_id: None,
            credential_generation: None,
            provider_state_environment: ProviderStateEnvironment::default(),
            cwd: removed_worktree.to_string_lossy().into_owned(),
            command: "/bin/sh".to_string(),
            initial_prompt: None,
            rows: 24,
            columns: 80,
            terminal_environment: TerminalEnvironment::default(),
            terminal_default_colors: TerminalDefaultColors::default(),
        })
        .expect("exact Resume must outlive a removed historical worktree");

        assert_eq!(
            prepared.request.provider_cwd(),
            std::fs::canonicalize(repository).unwrap()
        );
    }
}
