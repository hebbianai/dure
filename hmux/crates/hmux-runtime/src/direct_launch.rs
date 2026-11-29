//! An agent that a session launches directly as its provider.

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
    provider_program
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| stem.eq_ignore_ascii_case(provider.as_str()))
        .map(|_| provider)
}

#[cfg(test)]
mod tests {
    use super::*;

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
