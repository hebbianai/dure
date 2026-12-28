use dure_app::{AgentProviderLaunchPlanV1, ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    native_provider_launch_plan_with_initial_prompt, NativeProviderConversationReference,
};
use hmux_client::{PermissionMode, MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER};

fn permission_mode(permission_mode: PermissionMode) -> ProviderPermissionModeV1 {
    match permission_mode {
        PermissionMode::Default => ProviderPermissionModeV1::Default,
        PermissionMode::BypassApprovals => ProviderPermissionModeV1::SkipPermissions,
    }
}

fn plan(
    provider_id: &str,
    hmux_permission_mode: PermissionMode,
    conversation: NativeProviderConversationReference<'_>,
) -> Option<AgentProviderLaunchPlanV1> {
    plan_with_initial_prompt(provider_id, hmux_permission_mode, conversation, None)
}

fn plan_with_initial_prompt(
    provider_id: &str,
    hmux_permission_mode: PermissionMode,
    conversation: NativeProviderConversationReference<'_>,
    initial_prompt: Option<&str>,
) -> Option<AgentProviderLaunchPlanV1> {
    let provider_id = ProviderIdV1::new(provider_id).ok()?;
    native_provider_launch_plan_with_initial_prompt(
        &provider_id,
        &permission_mode(hmux_permission_mode),
        None,
        None,
        conversation,
        initial_prompt,
    )
    .ok()?
}

/// The plan as the command line a shell runs (`$SHELL -lc "exec …"`) and the
/// app's own command is compared with: each argument one shell word.
fn command(plan: &AgentProviderLaunchPlanV1) -> String {
    std::iter::once(plan.executable.as_str())
        .chain(plan.arguments.iter().map(String::as_str))
        .map(crate::shell_words::word)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The executable every reviewed launch of this provider starts, for the
/// managed hooks.
pub(crate) fn executable(provider_id: &str) -> Option<String> {
    fresh_plan(provider_id, PermissionMode::Default).map(|plan| plan.executable)
}

pub(crate) fn fresh_plan(
    provider_id: &str,
    permission_mode: PermissionMode,
) -> Option<AgentProviderLaunchPlanV1> {
    plan(
        provider_id,
        permission_mode,
        NativeProviderConversationReference::Fresh,
    )
}

pub(crate) fn exact_plan(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: &str,
) -> Option<AgentProviderLaunchPlanV1> {
    let conversation = if conversation_id == MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER {
        NativeProviderConversationReference::TemplatePlaceholder(conversation_id)
    } else {
        NativeProviderConversationReference::Exact(conversation_id)
    };
    plan(provider_id, permission_mode, conversation)
}

/// A new conversation with the history of `source`. `conversation_id` is its
/// own ID, for a provider that takes one. Only the SSH fork calls it.
pub(crate) fn fork_plan(
    provider_id: &str,
    permission_mode: PermissionMode,
    source: &str,
    conversation_id: Option<&str>,
) -> Option<AgentProviderLaunchPlanV1> {
    plan(
        provider_id,
        permission_mode,
        NativeProviderConversationReference::Fork {
            source,
            conversation: conversation_id,
        },
    )
}

pub(crate) fn plan_with_launch_prompt(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: Option<&str>,
    initial_prompt: &str,
) -> Option<AgentProviderLaunchPlanV1> {
    let conversation = match conversation_id {
        Some(conversation_id)
            if conversation_id == MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER =>
        {
            NativeProviderConversationReference::TemplatePlaceholder(conversation_id)
        }
        Some(conversation_id) => NativeProviderConversationReference::Exact(conversation_id),
        None => NativeProviderConversationReference::Fresh,
    };
    plan_with_initial_prompt(
        provider_id,
        permission_mode,
        conversation,
        Some(initial_prompt),
    )
}

pub(crate) fn create_plan(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: Option<&str>,
    initial_prompt: Option<&str>,
) -> Option<(AgentProviderLaunchPlanV1, bool)> {
    if let Some(prompt) = initial_prompt {
        if let Some(plan) =
            plan_with_launch_prompt(provider_id, permission_mode, conversation_id, prompt)
        {
            return Some((plan, true));
        }
    }
    let plan = match conversation_id {
        Some(conversation_id) => exact_plan(provider_id, permission_mode, conversation_id),
        None => fresh_plan(provider_id, permission_mode),
    }?;
    Some((plan, false))
}

pub(crate) fn reviewed_create_plan(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: Option<&str>,
    requested_command: &str,
    initial_prompt: Option<&str>,
) -> Option<(AgentProviderLaunchPlanV1, bool)> {
    reviewed_plan_matching_command(
        provider_id,
        permission_mode,
        conversation_id,
        requested_command,
    )?;
    create_plan(
        provider_id,
        permission_mode,
        conversation_id,
        initial_prompt,
    )
}

pub(crate) fn reviewed_command_accepts_launch_prompt(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: Option<&str>,
    requested_command: &str,
    initial_prompt: &str,
) -> bool {
    let Ok(provider) = ProviderIdV1::new(provider_id) else {
        return false;
    };
    if dure_provider_adapter::NativeProviderLaunch::Managed
        .prompt_target(&provider, conversation_id)
        != Some(dure_app::AgentProviderPromptTargetV1::LaunchArgument)
    {
        return false;
    }
    reviewed_create_plan(
        provider_id,
        permission_mode,
        conversation_id,
        requested_command,
        Some(initial_prompt),
    )
    .is_some_and(|(_, accepted)| accepted)
}

/// Render the reviewed plan after negotiation. An older runtime needs
/// the adapter's complete argument form, including any input placeholder.
pub(crate) fn negotiated_command(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: Option<&str>,
    prompt: &str,
    private: Option<dure_provider_adapter::ManagedInput>,
) -> Result<(String, &'static [&'static str]), String> {
    let Some(input) = private else {
        let plan = plan_with_launch_prompt(provider_id, permission_mode, conversation_id, prompt)
            .ok_or("Missing reviewed provider launch argument")?;
        return Ok((command(&plan), &[]));
    };
    let (mut plan, _) = create_plan(provider_id, permission_mode, conversation_id, None)
        .ok_or("Missing reviewed provider command")?;
    let prefix = input
        .prepare(&mut plan.arguments)
        .map_err(|error| error.as_str().to_owned())?;
    Ok((command(&plan), prefix))
}

pub(crate) fn reviewed_plan_matching_command(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: Option<&str>,
    requested_command: &str,
) -> Option<AgentProviderLaunchPlanV1> {
    let plan = match conversation_id {
        Some(conversation_id) => exact_plan(provider_id, permission_mode, conversation_id),
        None => fresh_plan(provider_id, permission_mode),
    }?;
    if command(&plan) == requested_command {
        return Some(plan);
    }
    #[cfg(unix)]
    {
        let input = dure_provider_adapter::ManagedInput::for_provider(provider_id)?;
        let mut catalog = plan.clone();
        input.catalog_arguments(&mut catalog.arguments).ok()?;
        if command(&catalog) == requested_command {
            return Some(plan);
        }
    }
    None
}

pub(crate) fn fresh_command(provider_id: &str, permission_mode: PermissionMode) -> Option<String> {
    fresh_plan(provider_id, permission_mode).map(|plan| command(&plan))
}

pub(crate) fn exact_command(
    provider_id: &str,
    permission_mode: PermissionMode,
    conversation_id: &str,
) -> Option<String> {
    exact_plan(provider_id, permission_mode, conversation_id).map(|plan| command(&plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_adapter_builds_fresh_and_exact_commands() {
        let exact_cases = [
            ("claude", "claude --dangerously-skip-permissions --resume"),
            (
                "codex",
                "codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false resume",
            ),
            ("kimi", "kimi --yolo -S"),
            ("gemini", "gemini --approval-mode=yolo --resume"),
            ("cursor", "cursor-agent agent --force --resume="),
            ("copilot", "copilot --allow-all --resume="),
            ("opencode", "opencode --auto --session"),
            ("grok", "grok --always-approve --resume"),
        ];
        for (provider, expected) in exact_cases {
            let command = exact_command(
                provider,
                PermissionMode::BypassApprovals,
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            )
            .expect("reviewed provider must have an exact bypass adapter");
            assert!(command.starts_with(expected), "{provider}: {command}");
            assert_eq!(
                command
                    .matches(MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER)
                    .count(),
                1,
                "{provider}: {command}"
            );
        }

        assert_eq!(
            fresh_command("codex", PermissionMode::BypassApprovals).as_deref(),
            Some(
                "codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false"
            )
        );
        assert_eq!(
            fresh_command("pi", PermissionMode::Default).as_deref(),
            Some("pi")
        );
        assert_eq!(
            exact_command("pi", PermissionMode::Default, "pi-session-1").as_deref(),
            Some("pi --session pi-session-1")
        );
        assert!(fresh_command("pi", PermissionMode::BypassApprovals).is_none());
        assert!(fresh_command("unknown", PermissionMode::Default).is_none());

        let uuid_identity = "019c10d2-8d16-7cc0-a44e-55847c4eb786";
        assert!(exact_command("cursor", PermissionMode::Default, uuid_identity).is_some());
        assert!(exact_command("cursor", PermissionMode::Default, "not-a-full-uuid").is_none());
    }

    /// A shell runs the command line, so an argument it would change is one
    /// quoted word; the app's own command for the same launch is the same text.
    #[test]
    fn an_argument_a_shell_would_change_is_one_quoted_word() {
        assert_eq!(
            exact_command("antigravity", PermissionMode::Default, "conversation-1").as_deref(),
            Some(r#"agy --settings '{"agentMode":""}' --conversation conversation-1"#)
        );
        assert_eq!(
            fresh_command("qwen-code", PermissionMode::Default).as_deref(),
            Some("qwen --approval-mode=default")
        );
        let plan = reviewed_plan_matching_command(
            "antigravity",
            PermissionMode::Default,
            None,
            r#"agy --settings '{"agentMode":""}'"#,
        )
        .expect("the app's quoted command recovers the typed plan");
        assert_eq!(plan.arguments, ["--settings", r#"{"agentMode":""}"#]);
    }

    #[test]
    fn only_the_exact_reviewed_command_recovers_a_typed_plan() {
        let command =
            "codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false";
        let plan =
            reviewed_plan_matching_command("codex", PermissionMode::BypassApprovals, None, command)
                .expect("the adapter's own command should recover its typed plan");
        assert_eq!(plan.executable, "codex");
        assert_eq!(
            plan.arguments,
            [
                "--dangerously-bypass-approvals-and-sandbox",
                "-c",
                "check_for_update_on_startup=false",
            ]
            .map(str::to_string)
        );

        for changed in [
            " codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false",
            "codex  --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false",
            "codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false --custom",
        ] {
            assert!(
                reviewed_plan_matching_command(
                    "codex",
                    PermissionMode::BypassApprovals,
                    None,
                    changed,
                )
                .is_none(),
                "custom command must remain on the legacy shell path: {changed}"
            );
        }
    }

    #[test]
    fn only_direct_launches_use_the_interactive_argument_without_a_startup_hook() {
        let qwen_command = fresh_command("qwen-code", PermissionMode::Default).unwrap();
        assert!(
            reviewed_create_plan(
                "qwen-code",
                PermissionMode::Default,
                None,
                &qwen_command,
                Some("ship it"),
            )
            .unwrap()
            .1
        );
        // On Windows a managed launch has no startup hook either.
        assert_eq!(
            reviewed_command_accepts_launch_prompt(
                "qwen-code",
                PermissionMode::Default,
                None,
                &qwen_command,
                "ship it",
            ),
            cfg!(windows)
        );
    }

    #[cfg(unix)]
    #[test]
    fn desktop_session_accepts_a_brief_only_for_the_reviewed_command() {
        for (id, requested) in [
            (None, "goose session"),
            (
                Some("thread-42"),
                "goose session --resume --session-id thread-42",
            ),
        ] {
            // Declared before the closure, so it outlives the closure's borrow.
            let custom = format!("{requested} --custom");
            let accepts = |command| {
                reviewed_command_accepts_launch_prompt(
                    "goose",
                    PermissionMode::Default,
                    id,
                    command,
                    "task brief",
                )
            };
            assert!(accepts(requested));
            assert!(!accepts(&custom));
            assert!(!accepts("goose session --resume --session-id other"));
        }
    }

    /// Bare text can be an option, a file or a one-shot question. Every
    /// message here is one of those to at least one of these providers.
    #[test]
    fn an_accepted_message_stands_where_its_provider_reads_a_first_message() {
        for prompt in ["fix 'this' now", "-v", "@README.md explain", "install"] {
            let named = |flag: &str| {
                if prompt.starts_with('-') {
                    vec![format!("{flag}={prompt}")]
                } else {
                    vec![flag.to_owned(), prompt.to_owned()]
                }
            };
            let mut expected = vec![
                ("codex", vec!["--".to_owned(), prompt.to_owned()]),
                ("gemini", named("--prompt-interactive")),
            ];
            if cfg!(windows) {
                expected.push(("qwen-code", named("--prompt-interactive")));
                expected.push(("pi", vec![format!("\n{prompt}")]));
            }
            for (provider, last) in expected {
                let mode = PermissionMode::Default;
                let fresh = fresh_command(provider, mode).unwrap();
                assert!(reviewed_command_accepts_launch_prompt(
                    provider, mode, None, &fresh, prompt
                ));
                let (command, prefix) =
                    negotiated_command(provider, mode, None, prompt, None).unwrap();
                assert!(prefix.is_empty());
                let mut words = crate::shell_words::split(&fresh).unwrap();
                words.extend(last);
                assert_eq!(crate::shell_words::split(&command).unwrap(), words);
            }
        }
    }

    #[test]
    fn instructions_replace_the_empty_input_on_exact_resume() {
        let private = dure_provider_adapter::ManagedInput::for_provider("goose").unwrap();
        let render = |route| {
            negotiated_command(
                "goose",
                PermissionMode::Default,
                Some("thread-42"),
                "task brief",
                route,
            )
            .unwrap()
        };
        let (file, prefix) = render(Some(private));
        assert!(prefix.is_empty());
        assert_eq!(
            file,
            "goose run --interactive --instructions /dev/fd/3 --resume --session-id thread-42"
        );
        let (legacy, prefix) = render(None);
        assert!(prefix.is_empty());
        assert_eq!(
            legacy,
            "goose run --interactive '--text=task brief' --resume --session-id thread-42"
        );
    }

    #[test]
    fn launch_prompt_is_one_quoted_final_codex_argument() {
        let requested_command =
            exact_command("codex", PermissionMode::Default, "conversation-1").unwrap();
        let (plan, initial_prompt_accepted) = reviewed_create_plan(
            "codex",
            PermissionMode::Default,
            Some("conversation-1"),
            &requested_command,
            Some("ship 'this' safely\nnow"),
        )
        .unwrap();
        assert!(initial_prompt_accepted);
        assert_eq!(
            &plan.arguments[plan.arguments.len() - 4..],
            ["resume", "conversation-1", "--", "ship 'this' safely\nnow"]
        );
        // Claude's brief is typed once it is ready, never carried on its
        // command line (#865).
        let claude_command = fresh_command("claude", PermissionMode::Default).unwrap();
        let (claude_plan, claude_accepted) = reviewed_create_plan(
            "claude",
            PermissionMode::Default,
            None,
            &claude_command,
            Some("ship it"),
        )
        .unwrap();
        assert!(!claude_accepted);
        assert!(!claude_plan
            .arguments
            .iter()
            .any(|argument| argument == "ship it"));

        assert!(reviewed_command_accepts_launch_prompt(
            "codex",
            PermissionMode::Default,
            Some("conversation-1"),
            "codex -c check_for_update_on_startup=false resume conversation-1",
            "ship it",
        ));
        assert!(!reviewed_command_accepts_launch_prompt(
            "codex",
            PermissionMode::Default,
            None,
            "codex --custom-runtime",
            "ship it",
        ));
    }
}
