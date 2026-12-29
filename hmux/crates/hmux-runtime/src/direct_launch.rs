//! What a provider launch says about the first program in its terminal.

use hmux_host::local_protocol::AgentProvider;
use std::path::Path;

/// The agent that `provider_program` is when a session launches it as the
/// provider for `provider_id`. That agent is the terminal's first and only
/// program.
pub(crate) fn direct_launch_agent(
    provider_id: &str,
    provider_program: &Path,
) -> Option<AgentProvider> {
    let provider = AgentProvider::from_id(provider_id)?;
    let stem = provider_program.file_stem()?.to_str()?;
    let is_its_program = if stem.eq_ignore_ascii_case(WINDOWS_SHELL) {
        // Only an explicit npm shim names Command Code on Windows, even when
        // the request names the provider.
        provider == AgentProvider::CommandCode
            && match provider_program.extension().and_then(|ext| ext.to_str()) {
                Some(ext) => ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("ps1"),
                None => !cfg!(windows),
            }
    } else {
        // The name alone doesn't tell what `acli` was asked to do.
        provider.required_argument().is_none() && is_program_of(provider, stem)
    };
    is_its_program.then_some(provider)
}

/// Command Code's program has the name of Windows' own shell.
const WINDOWS_SHELL: &str = "cmd";

fn is_program_of(agent: AgentProvider, name: &str) -> bool {
    agent
        .programs()
        .iter()
        .any(|program| name.eq_ignore_ascii_case(program))
}

/// A managed shell starts the named provider. Unlike a direct launch,
/// only the first agent may claim reports following its own probe.
pub(crate) fn managed_shell_agent(provider_id: &str, program: &Path) -> Option<AgentProvider> {
    let shell = program.file_stem()?.to_str()?;
    if [
        "sh",
        "bash",
        "dash",
        "zsh",
        "fish",
        "ksh",
        "cmd",
        "powershell",
        "pwsh",
    ]
    .iter()
    .any(|name| shell.eq_ignore_ascii_case(name))
    {
        AgentProvider::from_id(provider_id)
    } else {
        None
    }
}

/// What runs in the console. Only the spawn itself uses the outer command.
#[cfg(any(windows, test))]
pub(crate) struct WindowsProgram<'a> {
    pub(crate) program: &'a Path,
    pub(crate) arguments: &'a [String],
    pub(crate) agent: Option<AgentProvider>,
    through_launcher: bool,
}

#[cfg(any(windows, test))]
pub(crate) fn windows_program<'a>(
    provider_id: &str,
    program: &'a Path,
    arguments: &'a [String],
) -> WindowsProgram<'a> {
    use hmux_runtime_contract::windows_launch::WindowsLaunch;

    let Some(launch) = program
        .to_str()
        .and_then(|name| WindowsLaunch::from_command(name, arguments))
    else {
        return WindowsProgram {
            program,
            arguments,
            agent: direct_launch_agent(provider_id, program),
            through_launcher: false,
        };
    };
    WindowsProgram {
        program: Path::new(launch.program),
        arguments: launch.arguments,
        agent: AgentProvider::from_id(provider_id)
            .filter(|&agent| launches_agent(agent, launch.program, launch.arguments)),
        through_launcher: true,
    }
}

#[cfg(any(windows, test))]
impl WindowsProgram<'_> {
    /// A launch can seed the Host before the first hook. Its lifecycle
    /// observation never supersedes a controller's input or a provider report.
    pub(crate) fn observe_agent(
        &self,
        host: &mut hmux_host::session_host::SessionHost,
        fence: &hmux_host::local_protocol::SessionFence,
    ) -> Result<(), hmux_host::session_host::SessionHostError> {
        use hmux_host::local_protocol::AgentRuntimeStateSource;
        use hmux_host::terminal_replay::{AgentIdentityObservation, AgentRuntimeObservation};

        if let Some(agent) = self.agent {
            let identity = if self.through_launcher {
                AgentIdentityObservation::managed_launch(agent)
            } else {
                AgentIdentityObservation::process_inspection(Some(agent))
            };
            host.observe_agent_identity(fence, identity)?;
            host.observe_agent_runtime_state(
                fence,
                AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
            )?;
        }
        Ok(())
    }

    /// ConPTY only forwards cursor positions while the cursor is visible.
    pub(crate) fn cursor_environment(&self) -> Option<(&'static str, &'static str)> {
        (self.through_launcher && self.agent == Some(AgentProvider::Pi))
            .then_some(("PI_HARDWARE_CURSOR", "1"))
    }
}

/// The desktop wraps custom commands too. The provider id tells us which
/// program to check for, never that an arbitrary program or script is it.
#[cfg(any(windows, test))]
fn launches_agent(agent: AgentProvider, program: &str, arguments: &[String]) -> bool {
    use hmux_runtime_contract::windows_launch;

    let name = windows_launch::windows_executable_name(program);
    if is_program_of(agent, name) && !name.eq_ignore_ascii_case(WINDOWS_SHELL) {
        let does_other_work = agent
            .required_argument()
            .is_some_and(|required| !arguments.iter().any(|argument| argument == required));
        return !does_other_work && agent.opens_conversation(arguments);
    }

    // The launcher can receive the package's script itself and select Node,
    // or receive Node with the entry as its first argument. Never search
    // further into argv: Node options and shell commands can contain paths.
    let (script, arguments) = if name.eq_ignore_ascii_case("node") {
        let Some((script, rest)) = arguments.split_first() else {
            return false;
        };
        (script.as_str(), rest)
    } else {
        (program, arguments)
    };
    if script.starts_with('-') {
        return false;
    }
    agent
        .programs()
        .iter()
        .any(|program| windows_launch::is_of_npm_package(program, script))
        && agent.opens_conversation(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_runtime_contract::windows_launch::{WindowsLaunch, windows_managed_launch_prefix};

    #[test]
    fn the_windows_launcher_names_one_provider_program() {
        use AgentProvider::*;
        for (agent, name, entry) in [
            (Claude, "claude", "@anthropic-ai/claude-code/cli.js"),
            (Codex, "codex", "@openai/codex/bin/codex.js"),
            (Gemini, "gemini", "@google/gemini-cli/bundle/gemini.js"),
            (QwenCode, "qwen", "@qwen-code/qwen-code/cli-entry.js"),
            (
                Pi,
                "pi",
                "@earendil-works/pi-coding-agent/dist/bundle/cli.js",
            ),
            (Opencode, "opencode", "opencode-ai/bin/opencode"),
        ] {
            let script = format!("C:/Program Files/npm/node_modules/{entry}").replace('/', "\\");
            let exe = format!(r"C:\tools\{name}.EXE");
            for launcher in [r"C:\Dure\dure-control-plane.exe", "DURE-CONTROL-PLANE"] {
                for dir in [None, Some(r"C:\Dure Tools\commands")] {
                    for command in [
                        vec![exe.as_str()],
                        vec![r"C:\Node\node.exe", &script],
                        vec![&script],
                    ] {
                        let mut argv = windows_managed_launch_prefix(launcher, "stable", dir);
                        let first_argument = argv.len() + 1;
                        argv.extend(command.iter().map(|s| s.to_string()));
                        argv.extend(["--".into(), "a & b".into()]);
                        let launch =
                            windows_program(agent.as_str(), Path::new(launcher), &argv[1..]);
                        // Dure starts no script of Codex's npm package.
                        let recognized = agent != Codex || command[0] == exe;
                        assert_eq!(launch.agent, recognized.then_some(agent), "{argv:?}");
                        assert_eq!(
                            launch.cursor_environment(),
                            (agent == Pi).then_some(("PI_HARDWARE_CURSOR", "1"))
                        );
                        assert_eq!(launch.program, Path::new(command[0]));
                        assert_eq!(launch.arguments, &argv[first_argument..]);

                        let after_setup = WindowsLaunch {
                            setup: Some("npm ci"),
                            ..WindowsLaunch::from_command(launcher, &argv[1..]).unwrap()
                        }
                        .to_command(launcher);
                        let after_setup =
                            windows_program(agent.as_str(), Path::new(launcher), &after_setup[1..]);
                        assert_eq!(after_setup.agent, launch.agent);
                        assert!(after_setup.through_launcher);
                        assert_eq!(after_setup.program, launch.program);
                        assert_eq!(after_setup.arguments, launch.arguments);
                    }
                }
            }
        }
    }

    #[test]
    fn the_windows_launcher_names_every_agent_by_its_program() {
        let launched = |agent: AgentProvider, command: &[&str]| {
            let launcher = "dure-control-plane.exe";
            let mut argv = windows_managed_launch_prefix(launcher, "stable", None);
            argv.extend(command.iter().map(|word| word.to_string()));
            windows_program(agent.as_str(), Path::new(launcher), &argv[1..]).agent
        };
        for &agent in AgentProvider::ALL {
            for name in agent.programs() {
                let program = format!(r"C:\tools\{name}.exe");
                let mut command = vec![program.as_str()];
                command.extend(agent.required_argument());
                let expected = (*name != "cmd").then_some(agent);
                assert_eq!(launched(agent, &command), expected, "{program}");
            }
        }
        for (agent, command) in [
            (AgentProvider::Cursor, &[r"C:\tools\Cursor.exe"][..]),
            (AgentProvider::RovoDev, &[r"C:\tools\acli.exe", "jira"]),
            (AgentProvider::MistralVibe, &[r"C:\tools\agy.exe"]),
        ] {
            assert_eq!(launched(agent, command), None, "{command:?}");
        }
    }

    #[test]
    fn neither_the_provider_id_nor_a_script_alone_proves_an_agent() {
        let launcher = "dure-control-plane.exe";
        let prefix = windows_managed_launch_prefix(launcher, "stable", None);
        for command in [
            &["tool.exe", "pi.exe"][..],
            &["gemini.exe"],
            &["pi.cmd"],
            &["node.exe"],
            &["node.exe", "mine.js"],
            &[
                "node.exe",
                "--require=C:/npm/node_modules/@earendil-works/pi-coding-agent/dist/cli.js",
            ],
            &["node.exe", "-e", "pi()"],
            &[
                "node.exe",
                "C:/npm/node_modules/@earendil-works/pi-coding-agent/node_modules/other/cli.js",
            ],
            &[
                "node.exe",
                "C:/npm/node_modules/@google/gemini-cli/bundle/gemini.js",
            ],
            &["C:/npm/node_modules/@earendil-works/pi-coding-agent/../mine.js"],
            &[
                "dure-control-plane.exe",
                &prefix[1],
                "stable",
                "--",
                "pi.exe",
            ],
        ] {
            let mut argv = prefix.clone();
            argv.extend(command.iter().map(|s| s.to_string()));
            assert_eq!(
                windows_program("pi", Path::new(launcher), &argv[1..]).agent,
                None,
                "{argv:?}"
            );
        }
        let mut argv = prefix.clone();
        argv.extend(["pwsh.exe".into(), "-c".into(), "pi".into()]);
        let shell = windows_program("pi", Path::new(launcher), &argv[1..]);
        assert_eq!(shell.agent, None);
        assert_eq!(
            managed_shell_agent("pi", shell.program),
            Some(AgentProvider::Pi)
        );

        let mut argv = prefix;
        argv.push("pi.exe".into());
        for (id, name) in [("local-shell", launcher), ("pi", "other.exe")] {
            assert_eq!(windows_program(id, Path::new(name), &argv[1..]).agent, None);
        }
        argv.remove(argv.len() - 2);
        assert_eq!(
            windows_program("pi", Path::new(launcher), &argv[1..]).agent,
            None
        );
    }

    #[test]
    fn only_a_known_provider_through_a_shell_gets_the_first_probe() {
        assert_eq!(
            managed_shell_agent("antigravity", Path::new("/bin/sh")),
            Some(AgentProvider::Antigravity)
        );
        assert_eq!(
            managed_shell_agent("local-shell", Path::new("/bin/sh")),
            None
        );
        assert_eq!(managed_shell_agent("antigravity", Path::new("tool")), None);
    }

    #[test]
    fn menu_entrypoints_identify_their_own_provider_but_never_the_windows_shell() {
        for (provider, binary) in [
            (AgentProvider::Cline, "cline.exe"),
            (AgentProvider::QwenCode, "qwen"),
            (AgentProvider::Cursor, "/opt/bin/cursor-agent"),
            (AgentProvider::Kilocode, "kilo.exe"),
            (AgentProvider::Antigravity, "agy"),
            (AgentProvider::Continue, "cn.cmd"),
            (AgentProvider::CommandCode, "cmd.cmd"),
        ] {
            assert_eq!(
                direct_launch_agent(provider.as_str(), Path::new(binary)),
                Some(provider)
            );
        }
        assert_eq!(
            direct_launch_agent("command-code", Path::new("cmd.exe")),
            None
        );
        assert_eq!(
            direct_launch_agent("command-code", Path::new("cmd")),
            if cfg!(windows) {
                None
            } else {
                Some(AgentProvider::CommandCode)
            }
        );
    }

    #[test]
    fn only_the_providers_own_program_is_a_direct_launch() {
        assert_eq!(
            direct_launch_agent("claude", Path::new("/opt/homebrew/bin/claude")),
            Some(AgentProvider::Claude)
        );
        assert_eq!(
            direct_launch_agent("claude", Path::new("Claude.exe")),
            Some(AgentProvider::Claude)
        );
        assert_eq!(
            direct_launch_agent("claude", Path::new("/bin/zsh")),
            None,
            "a shell may run other commands first"
        );
        assert_eq!(
            direct_launch_agent("local-shell", Path::new("/bin/zsh")),
            None
        );
    }
}
