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
    // Hmux has no dependency on Dure's provider-adapter. The sampler is
    // a Unix-only dependency here and its classifier is crate-private.
    // Direct launch also has to distinguish Windows shell names.
    let entrypoint = match provider {
        AgentProvider::Continue => stem.eq_ignore_ascii_case("cn"),
        // Windows' cmd.exe is a shell. Only an explicit npm shim names
        // Command Code there, even when the request names the provider.
        AgentProvider::CommandCode if stem.eq_ignore_ascii_case("cmd") => {
            match provider_program.extension().and_then(|ext| ext.to_str()) {
                Some(ext) => ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("ps1"),
                None => !cfg!(windows),
            }
        }
        _ => false,
    };
    (entrypoint || stem.eq_ignore_ascii_case(provider.as_str())).then_some(provider)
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

#[cfg(test)]
mod tests {
    use super::*;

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
