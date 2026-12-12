//! Whether one command line of an agent CLI opens its conversation.
//!
//! `claude` or `codex "fix the tests"` opens the interactive conversation;
//! `claude auth login`, `claude --version` or `codex exec …` runs one of the
//! CLI's own commands and exits. Whatever wraps a typed command in a
//! conversation host (the Hmux remote shell's command bridge) asks here first.
//!
//! A command line is read the way these CLIs read their own: an option listed
//! below anywhere before `--`, or a subcommand as the first word that is not an
//! option. The lists are reviewed per CLI from its `--help`. A CLI, or a word,
//! nobody reviewed stays a conversation, so a newer subcommand is bridged as
//! every command line was before rather than run outside its host.

use crate::AgentProvider;

/// One CLI's own commands.
struct CliCommands {
    provider: AgentProvider,
    /// Subcommands that are not a conversation, named by the first word that
    /// is not an option.
    subcommands: &'static [&'static str],
    /// Options that make any command line a one-shot command.
    options: &'static [&'static str],
}

const CLI_COMMANDS: &[CliCommands] = &[
    // `claude --help`, Claude Code 2.1.337. `--bg` returns once the session
    // runs in the background.
    CliCommands {
        provider: AgentProvider::Claude,
        subcommands: &[
            "accept-program",
            "agents",
            "attach",
            "auth",
            "auto-mode",
            "doctor",
            "gateway",
            "help",
            "import",
            "install",
            "kill",
            "logs",
            "mcp",
            "plugin",
            "plugins",
            "purge",
            "respawn",
            "rm",
            "setup-token",
            "stop",
            "ultrareview",
            "update",
            "upgrade",
        ],
        options: &[
            "-p",
            "--print",
            "-v",
            "--version",
            "-h",
            "--help",
            "--bg",
            "--background",
        ],
    },
    // `codex --help`, codex-cli 0.174.0. `resume` and `fork` open a
    // conversation, so they are not listed.
    CliCommands {
        provider: AgentProvider::Codex,
        subcommands: &[
            "a",
            "agents",
            "app",
            "app-server",
            "apply",
            "archive",
            "cloud",
            "completion",
            "debug",
            "delete",
            "doctor",
            "e",
            "exec",
            "exec-server",
            "features",
            "help",
            "login",
            "logout",
            "mcp",
            "migrate-nfs-db",
            "migrate-rollouts",
            "plugin",
            "queue",
            "remote-control",
            "review",
            "sandbox",
            "unarchive",
            "update",
        ],
        options: &["-V", "--version", "-h", "--help"],
    },
];

impl AgentProvider {
    /// Whether `arguments` (the command line after the executable) open this
    /// CLI's interactive conversation rather than one of its own commands.
    #[must_use]
    pub fn opens_conversation<S: AsRef<str>>(self, arguments: &[S]) -> bool {
        let Some(commands) = CLI_COMMANDS.iter().find(|cli| cli.provider == self) else {
            return true;
        };
        let parsed = || {
            arguments
                .iter()
                .map(AsRef::as_ref)
                .take_while(|argument| *argument != "--")
        };
        let one_shot_option = parsed().any(|argument| commands.options.contains(&argument));
        let subcommand = parsed()
            .find(|argument| !argument.starts_with('-'))
            .is_some_and(|word| commands.subcommands.contains(&word));
        !(one_shot_option || subcommand)
    }
}

#[cfg(test)]
mod tests {
    use crate::AgentProvider;

    #[test]
    fn a_bare_launch_a_prompt_or_a_resume_opens_a_conversation() {
        let conversations: &[(AgentProvider, &[&str])] = &[
            (AgentProvider::Claude, &[]),
            (AgentProvider::Claude, &["fix the login form"]),
            (AgentProvider::Claude, &["--model", "opus"]),
            (AgentProvider::Claude, &["--resume", "conversation-1"]),
            (AgentProvider::Claude, &["--", "--help"]),
            (AgentProvider::Codex, &[]),
            (AgentProvider::Codex, &["resume", "--last"]),
            (AgentProvider::Codex, &["fork", "conversation-1"]),
            (AgentProvider::Codex, &["explain the exec path"]),
        ];
        for (provider, arguments) in conversations {
            assert!(
                provider.opens_conversation(arguments),
                "{provider:?} {arguments:?}"
            );
        }
    }

    #[test]
    fn a_subcommand_or_a_one_shot_option_is_the_cli_s_own_command() {
        let commands: &[(AgentProvider, &[&str])] = &[
            (AgentProvider::Claude, &["auth", "login"]),
            (AgentProvider::Claude, &["mcp", "list"]),
            (AgentProvider::Claude, &["update"]),
            (AgentProvider::Claude, &["--version"]),
            (AgentProvider::Claude, &["-p", "summarize this"]),
            (AgentProvider::Claude, &["--verbose", "doctor"]),
            (AgentProvider::Claude, &["explain this", "--help"]),
            (AgentProvider::Codex, &["login"]),
            (AgentProvider::Codex, &["exec", "run the tests"]),
            (AgentProvider::Codex, &["e", "run the tests"]),
            (AgentProvider::Codex, &["-V"]),
        ];
        for (provider, arguments) in commands {
            assert!(
                !provider.opens_conversation(arguments),
                "{provider:?} {arguments:?}"
            );
        }
    }

    #[test]
    fn only_the_first_word_names_a_subcommand() {
        assert!(AgentProvider::Claude.opens_conversation(&["fix", "the", "auth", "flow"]));
        assert!(AgentProvider::Codex.opens_conversation(&["why", "does", "login", "fail"]));
    }

    #[test]
    fn a_cli_whose_commands_nobody_reviewed_always_opens_a_conversation() {
        assert!(AgentProvider::Gemini.opens_conversation(&["--version"]));
        assert!(AgentProvider::Pi.opens_conversation(&["auth", "login"]));
    }
}
