//! The model and effort in a resume command recorded with a session.
//!
//! Hmux replays that command when it restarts the session, so it names the
//! model and effort of the launch, or none, whatever the person chose since.

use dure_app::{
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1, shell_words,
};
use hmux_runtime_contract::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER;

use crate::{EffortArgument, NativeProviderAdapter, ResumeArgument, adapter, selection_options};

/// Add the missing switch to an older exact restart recipe. Only accept
/// the executable and fixed startup words immediately before the selection.
/// In particular, never replace a choice already in the recorded command.
pub fn resume_with_recorded_approvals(
    provider: &str,
    mode: hmux_runtime_contract::PermissionMode,
    command: &[String],
) -> Option<Vec<String>> {
    let entry = adapter(&ProviderIdV1::new(provider).ok()?)?;
    let (default, skip) = crate::approval_switches(entry)?;
    let ResumeArgument::Adjacent([resume]) = entry.resume else {
        return None;
    };
    let flag = match mode {
        hmux_runtime_contract::PermissionMode::Default => default,
        hmux_runtime_contract::PermissionMode::BypassApprovals => skip,
    };
    let insert = |words: &[String], shell: bool| {
        let at = words.windows(2).position(|pair| {
            pair[0] == *resume && pair[1] == MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER
        })?;
        let mut end = at;
        while end >= 2 && selects(entry, &words[end - 2], &words[end - 1]) {
            end -= 2;
        }
        let program = end.checked_sub(entry.startup_arguments.len() + 1)?;
        if words[program + 1..end] != *entry.startup_arguments
            || std::path::Path::new(&words[program]).file_stem()? != entry.executable
        {
            return None;
        }
        let mut updated = words.to_vec();
        updated.insert(end, flag.to_owned());
        if shell || cfg!(unix) {
            updated.splice(
                program..program,
                crate::managed_environment::unix_approval_prefix(provider),
            );
        }
        Some(updated)
    };
    if let Some(updated) = insert(command, false) {
        return Some(updated);
    }
    // Keep the shell setup intact. The desktop uses bare words where it can,
    // while SSH quotes every word. Decode only the argv following exec.
    let (script, shell) = command.split_last()?;
    let (setup, line) = script.split_once("exec ")?;
    let words = insert(&shell_words::split(line)?, true)?;
    let line = words
        .iter()
        .map(|word| shell_words::word(word))
        .collect::<Vec<_>>()
        .join(" ");
    let mut updated = shell.to_vec();
    updated.push(format!("{setup}exec {line}"));
    Some(updated)
}

/// The recorded resume `command` on `model` and `effort`, otherwise as
/// recorded; one that is not given keeps what `command` says. A backend
/// records the provider's arguments one by one, the app as one shell line.
/// `None` when `command` already runs on them, or is not a resume of
/// `provider_id` that can take them.
pub fn native_provider_resume_command_with_selection(
    provider_id: &ProviderIdV1,
    command: &[String],
    model: Option<&AgentSpawnModelSelectionV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
) -> Option<Vec<String>> {
    let adapter = adapter(provider_id)?;
    let ResumeArgument::Adjacent([resume]) = adapter.resume else {
        return None;
    };
    let placeholder = MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER;
    let selection =
        selection_options(provider_id, adapter, Some(placeholder), model, effort).ok()?;
    let selected = match resume_at(command, resume)? {
        ResumeAt::Argument(at) => {
            let mut arguments = command[..at].to_vec();
            select(&mut arguments, selection);
            arguments.extend_from_slice(&command[at..]);
            arguments
        }
        ResumeAt::Line { shell, script, at } => {
            let (launch, mut arguments) = split_trailing_selection(adapter, &script[..at]);
            select(&mut arguments, selection);
            let words = arguments.iter().map(|argument| shell_words::word(argument));
            let line = std::iter::once(launch.into())
                .chain(words)
                .collect::<Vec<_>>()
                .join(" ");
            let mut selected = shell.to_vec();
            selected.push(line + &script[at..]);
            selected
        }
    };
    (selected != command).then_some(selected)
}

/// The model and effort the recorded resume `command` names, where
/// [`native_provider_resume_command_with_selection`] puts them. The session
/// runs a model it names from its start (#2662).
pub fn native_provider_resume_command_selection(
    provider_id: &ProviderIdV1,
    command: &[String],
) -> (
    Option<AgentSpawnModelSelectionV1>,
    Option<AgentSpawnEffortSelectionV1>,
) {
    let Some(adapter) = adapter(provider_id) else {
        return (None, None);
    };
    let options = recorded_options(adapter, command).unwrap_or_default();
    let named = |name: &str| {
        options
            .windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| pair[1].as_str())
    };
    let model = model_flag(adapter)
        .and_then(named)
        .and_then(|model| AgentSpawnModelSelectionV1::parse(model).ok());
    let effort = match adapter.effort_argument {
        Some(EffortArgument::Flag(flag, _)) => named(flag),
        Some(EffortArgument::CodexConfig) => options.windows(2).find_map(|pair| {
            (config_key(&pair[0], &pair[1]) == Some("model_reasoning_effort"))
                .then(|| pair[1].split_once('=').map(|(_, effort)| effort))
                .flatten()
        }),
        None => None,
    }
    .and_then(|effort| AgentSpawnEffortSelectionV1::parse(effort).ok());
    (model, effort)
}

/// The options of a recorded resume `command` that can hold a selection.
fn recorded_options(adapter: &NativeProviderAdapter, command: &[String]) -> Option<Vec<String>> {
    let ResumeArgument::Adjacent([resume]) = adapter.resume else {
        return None;
    };
    Some(match resume_at(command, resume)? {
        ResumeAt::Argument(at) => command[..at].to_vec(),
        ResumeAt::Line { script, at, .. } => split_trailing_selection(adapter, &script[..at]).1,
    })
}

/// The option that selects the model of a resumed conversation.
fn model_flag(adapter: &NativeProviderAdapter) -> Option<&'static str> {
    adapter
        .model_argument
        .and_then(|model| model.resolve(Some(MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER)))
}

/// Where a recorded resume command resumes the conversation.
enum ResumeAt<'a> {
    /// At this one of the separate arguments a backend records.
    Argument(usize),
    /// At `at` in `script`, the shell line the app records after `shell`.
    Line {
        shell: &'a [String],
        script: &'a str,
        at: usize,
    },
}

fn resume_at<'a>(command: &'a [String], resume: &str) -> Option<ResumeAt<'a>> {
    let placeholder = MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER;
    if let Some(at) = command
        .windows(2)
        .position(|pair| pair[0] == resume && pair[1] == placeholder)
    {
        return Some(ResumeAt::Argument(at));
    }
    let (script, shell) = command.split_last()?;
    // The app quotes every word of the line it records on an SSH server.
    let at = script
        .find(&format!(" {resume} {placeholder}"))
        .or_else(|| script.find(&format!(" {}", shell_words::join([resume, placeholder]))))?;
    Some(ResumeAt::Line { shell, script, at })
}

/// Gives each option its new value where `arguments` has it, or adds it.
fn select(arguments: &mut Vec<String>, selection: Vec<[String; 2]>) {
    for [flag, value] in selection {
        let recorded = arguments.windows(2).position(|pair| {
            pair[0] == flag && config_key(&flag, &pair[1]) == config_key(&flag, &value)
        });
        match recorded {
            Some(at) => arguments[at + 1] = value,
            None => arguments.extend([flag, value]),
        }
    }
}

/// What tells one `-c key=value` from another. Any other flag is one option.
fn config_key<'a>(flag: &str, value: &'a str) -> Option<&'a str> {
    (flag == "-c").then(|| value.split_once('=').map_or(value, |(key, _)| key))
}

/// The shell text before the model and effort options that end `launch`,
/// where an earlier selection put them, and those options. No selection has
/// a space or a `'` in it.
fn split_trailing_selection<'a>(
    adapter: &NativeProviderAdapter,
    mut launch: &'a str,
) -> (&'a str, Vec<String>) {
    let mut arguments = Vec::new();
    while let Some((rest, value)) = launch.rsplit_once(' ')
        && let Some((rest, flag)) = rest.rsplit_once(' ')
    {
        let (flag, value) = (unquoted(flag), unquoted(value));
        if !selects(adapter, flag, value) {
            break;
        }
        arguments.splice(0..0, [flag.to_owned(), value.to_owned()]);
        launch = rest;
    }
    (launch, arguments)
}

fn unquoted(word: &str) -> &str {
    word.strip_prefix('\'')
        .and_then(|word| word.strip_suffix('\''))
        .unwrap_or(word)
}

fn selects(adapter: &NativeProviderAdapter, flag: &str, value: &str) -> bool {
    let model = model_flag(adapter);
    let effort = match adapter.effort_argument {
        Some(EffortArgument::Flag(effort, _)) => Some(effort),
        Some(EffortArgument::CodexConfig) | None => None,
    };
    let config = matches!(
        config_key(flag, value),
        Some("model_reasoning_effort" | "notice.model_migrations")
    );
    Some(flag) == model || Some(flag) == effort || config
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACEHOLDER: &str = MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER;

    fn on(
        provider: &str,
        command: &[&str],
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Option<Vec<String>> {
        native_provider_resume_command_with_selection(
            &ProviderIdV1::new(provider).unwrap(),
            &command.iter().map(ToString::to_string).collect::<Vec<_>>(),
            model
                .map(|model| AgentSpawnModelSelectionV1::parse(model).unwrap())
                .as_ref(),
            effort
                .map(|effort| AgentSpawnEffortSelectionV1::parse(effort).unwrap())
                .as_ref(),
        )
    }

    #[test]
    fn ssh_launch_command_restores_each_recorded_mode_once() {
        use hmux_runtime_contract::PermissionMode::{BypassApprovals, Default};
        for (provider, exe, startup, resume, ask, skip) in [
            (
                "cline",
                "cline",
                " '--tui'",
                "--id",
                "--auto-approve=false",
                "--auto-approve=true",
            ),
            (
                "oh-my-pi",
                "omp",
                "",
                "--resume",
                "--approval-mode=always-ask",
                "--approval-mode=yolo",
            ),
        ] {
            let executable = shell_words::quote(exe);
            let command =
                format!("{executable}{startup} '--model' 'a b' '{resume}' '{PLACEHOLDER}'");
            let github_path = "";
            let launch = format!(
                "export PATH=\"${{PATH:+$PATH:}}$HOME/.local/bin\"; if ! command -v {executable} >/dev/null 2>&1 && [ -s \"$HOME/.nvm/nvm.sh\" ]; then NVM_DIR=\"$HOME/.nvm\"; export NVM_DIR; . \"$NVM_DIR/nvm.sh\"; nvm use --silent node >/dev/null; fi; {github_path}command -v {executable} >/dev/null 2>&1 || exit 127; exec {command}"
            );
            let old = ["/bin/sh".into(), "-lc".into(), launch];
            for (mode, flag) in [(Default, ask), (BypassApprovals, skip)] {
                let updated = resume_with_recorded_approvals(provider, mode, &old).unwrap();
                let (prefix, line) = updated[2].split_once("; exec ").unwrap();
                assert_eq!(prefix, old[2].split_once("; exec ").unwrap().0);
                let args = shell_words::split(line).unwrap();
                let mut expected = shell_words::split(&command).unwrap();
                expected.insert(expected.len() - 4, flag.into());
                assert!(args.ends_with(&expected));
                assert_eq!(
                    resume_with_recorded_approvals(provider, mode, &updated),
                    None
                );
            }
        }
    }

    #[test]
    fn a_desktop_restart_gains_the_missing_switch_once_and_keeps_its_selection() {
        use hmux_runtime_contract::PermissionMode;
        for (provider, prefix, resume, flag) in [
            ("cline", "cline --tui", "--id", "--auto-approve=false"),
            ("oh-my-pi", "omp", "--resume", "--approval-mode=always-ask"),
        ] {
            let old = vec![
                "sh".into(),
                "-lc".into(),
                format!("exec {prefix} --model m {resume} {PLACEHOLDER}"),
            ];
            let update = |args: &[String]| {
                resume_with_recorded_approvals(provider, PermissionMode::Default, args)
            };
            let current = update(&old).unwrap();
            assert!(
                current[2].ends_with(&format!("{prefix} {flag} --model m {resume} {PLACEHOLDER}"))
            );
            assert_eq!(update(&current), None);
        }
    }

    #[test]
    fn separate_arguments_take_the_selection_in_place_or_before_the_resume() {
        let recorded = [
            "/bin/claude",
            "--model",
            "opus",
            "--settings",
            "{}",
            "--resume",
            PLACEHOLDER,
        ];
        assert_eq!(
            on(
                "claude",
                &recorded,
                Some("claude-fable-5-2[1m]"),
                Some("low")
            )
            .unwrap(),
            [
                "/bin/claude",
                "--model",
                "claude-fable-5-2[1m]",
                "--settings",
                "{}",
                "--effort",
                "low",
                "--resume",
                PLACEHOLDER,
            ]
        );
        assert_eq!(on("claude", &recorded, Some("opus"), None), None);
        assert_eq!(on("claude", &recorded, None, None), None);
    }

    #[test]
    fn codex_settings_replace_only_their_own_configuration() {
        let recorded = [
            "/bin/codex",
            "-c",
            "check_for_update_on_startup=false",
            "-c",
            "model_reasoning_effort=high",
            "resume",
            PLACEHOLDER,
        ];
        assert_eq!(
            on("codex", &recorded, Some("gpt-5.5"), Some("low")).unwrap(),
            [
                "/bin/codex",
                "-c",
                "check_for_update_on_startup=false",
                "-c",
                "model_reasoning_effort=low",
                "--model",
                "gpt-5.5",
                "-c",
                "notice.model_migrations={\"gpt-5.5\"=\"gpt-6-sol\"}",
                "resume",
                PLACEHOLDER,
            ]
        );
    }

    /// The app records `$SHELL -lc "exec …"`, and each restart records the
    /// command it ran, which the next one selects over again.
    #[test]
    fn a_shell_line_keeps_one_selection_across_restarts() {
        let line = |selection: &str| {
            format!(
                "PATH='/a b':$PATH exec claude --settings '{{\"a\": 1}}' \
                 --dangerously-skip-permissions{selection} --resume {PLACEHOLDER}"
            )
        };
        let mut recorded = vec!["/bin/zsh".to_owned(), "-lc".to_owned(), line("")];
        for (model, effort, selection) in [
            (Some("claude-fable-5-2"), None, " --model claude-fable-5-2"),
            (
                Some("opus[1m]"),
                Some("low"),
                " --model 'opus[1m]' --effort low",
            ),
            (Some("sonnet"), None, " --model sonnet --effort low"),
        ] {
            let command = recorded.iter().map(String::as_str).collect::<Vec<_>>();
            let selected = on("claude", &command, model, effort).unwrap();
            assert_eq!(selected[..2], recorded[..2]);
            assert_eq!(selected[2], line(selection));
            recorded = selected;
            let command = recorded.iter().map(String::as_str).collect::<Vec<_>>();
            assert_eq!(on("claude", &command, model, effort), None);
        }
    }

    #[test]
    fn a_command_names_a_model_where_a_selection_puts_one() {
        let names = |provider: &str, command: &[&str]| {
            native_provider_resume_command_selection(
                &ProviderIdV1::new(provider).unwrap(),
                &command.iter().map(ToString::to_string).collect::<Vec<_>>(),
            )
            .0
            .is_some()
        };
        let claude = ["/bin/claude", "--model", "opus", "--resume", PLACEHOLDER];
        assert!(names("claude", &claude));
        assert!(!names("claude", &["/bin/claude", "--resume", PLACEHOLDER]));
        let codex = ["/bin/codex", "--model", "gpt-5.5", "resume", PLACEHOLDER];
        assert!(names("codex", &codex));
        let effort = [
            "/bin/codex",
            "-c",
            "model_reasoning_effort=high",
            "resume",
            PLACEHOLDER,
        ];
        assert!(!names("codex", &effort), "an effort alone");
        // The app's shell line, as recorded and after a restart selected one.
        let line = |selection: &str| {
            format!("exec claude --dangerously-skip-permissions{selection} --resume {PLACEHOLDER}")
        };
        assert!(!names("claude", &["/bin/zsh", "-lc", &line("")]));
        let selected = line(" --model 'opus[1m]' --effort low");
        assert!(names("claude", &["/bin/zsh", "-lc", &selected]));
        assert!(!names(
            "claude",
            &["/bin/zsh", "-lc", &line(" --effort low")]
        ));
        // Nor does a command that resumes no conversation.
        assert!(!names("claude", &["claude", "--model", "opus"]));
    }

    /// On an SSH server the app records a line with every word quoted.
    #[test]
    fn a_line_of_quoted_words_gives_and_takes_a_selection() {
        for (provider, resume, model, effort) in [
            ("claude", "--resume", "claude-fable-5-2[1m]", "low"),
            ("codex", "resume", "gpt-5.5", "high"),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let line = |options: &[&str]| {
                let words = [provider, "--settings", "/home/a b/s.json"]
                    .into_iter()
                    .chain(options.iter().copied())
                    .chain([resume, PLACEHOLDER]);
                format!(
                    "command -v x || exit 127; exec {}",
                    shell_words::join(words)
                )
            };
            let read = |command: &[String]| {
                let (model, effort) =
                    native_provider_resume_command_selection(&provider_id, command);
                (
                    model.map(|model| model.as_str().to_owned()),
                    effort.map(|effort| effort.as_str().to_owned()),
                )
            };
            let plain = line(&[]);
            let command = ["/bin/sh", "-lc", &plain];
            assert_eq!(read(&command.map(String::from)), (None, None));

            let selected = on(provider, &command, Some(model), Some(effort)).unwrap();
            let chosen = (Some(model.to_owned()), Some(effort.to_owned()));
            assert_eq!(read(&selected), chosen, "{selected:?}");
            assert!(selected[2].ends_with(&format!(" '{resume}' '{PLACEHOLDER}'")));

            // As a launch that named them records it.
            let options: &[&str] = if provider == "claude" {
                &["--model", model, "--effort", effort]
            } else {
                &["--model", model, "-c", "model_reasoning_effort=high"]
            };
            let named = ["/bin/sh".into(), "-lc".into(), line(options)];
            assert_eq!(read(&named), chosen);
        }
    }

    #[test]
    fn a_command_that_cannot_take_the_selection_is_left_as_recorded() {
        for (provider, command) in [
            ("claude", vec!["claude", "--session-id", PLACEHOLDER]),
            ("claude", vec!["claude"]),
            ("opencode", vec!["opencode", "--session", PLACEHOLDER]),
            ("unknown", vec!["unknown", "--resume", PLACEHOLDER]),
        ] {
            assert_eq!(
                on(provider, &command, Some("model"), None),
                None,
                "{provider}"
            );
        }
    }
}
