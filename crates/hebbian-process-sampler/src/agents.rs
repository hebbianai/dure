//! Which census rows are agent CLIs: the executable table and the
//! command-line rules that classify one row.

use crate::AgentProvider;

/// Executable name → provider. These are the real executable names, not
/// package names. `testdata/agent-executables-v1.json` holds this table and the
/// app's provider catalog (each launch command's first word plus
/// `detectNames`) to the same list.
struct AgentBinary {
    provider: AgentProvider,
    name: &'static str,
    /// 에이전트 말고 다른 용도로도 쓰는 실행 파일은 이 토큰이 같이 있어야 에이전트로 본다.
    /// (`acli jira …`는 Rovo Dev가 아니다)
    requires: Option<&'static str>,
}

const fn binary(provider: AgentProvider, name: &'static str) -> AgentBinary {
    AgentBinary {
        provider,
        name,
        requires: None,
    }
}

const fn binary_with(
    provider: AgentProvider,
    name: &'static str,
    requires: &'static str,
) -> AgentBinary {
    AgentBinary {
        provider,
        name,
        requires: Some(requires),
    }
}

const AGENT_BINARIES: &[AgentBinary] = &[
    binary(AgentProvider::Claude, "claude"),
    binary(AgentProvider::Codex, "codex"),
    binary(AgentProvider::Kimi, "kimi"),
    binary(AgentProvider::Kimi, "kimi-code"),
    binary(AgentProvider::Gemini, "gemini"),
    binary(AgentProvider::Cursor, "cursor-agent"),
    binary(AgentProvider::Copilot, "copilot"),
    binary(AgentProvider::Opencode, "opencode"),
    binary(AgentProvider::Amp, "amp"),
    binary(AgentProvider::Goose, "goose"),
    binary(AgentProvider::Droid, "droid"),
    binary(AgentProvider::Auggie, "auggie"),
    binary(AgentProvider::Grok, "grok"),
    binary(AgentProvider::Hermes, "hermes"),
    binary(AgentProvider::QwenCode, "qwen"),
    binary(AgentProvider::Cline, "cline"),
    binary(AgentProvider::Continue, "cn"),
    binary(AgentProvider::Charm, "crush"),
    binary(AgentProvider::Codebuff, "codebuff"),
    binary(AgentProvider::Kilocode, "kilo"),
    binary(AgentProvider::Kiro, "kiro"),
    binary(AgentProvider::Kiro, "kiro-cli"),
    binary_with(AgentProvider::RovoDev, "acli", "rovodev"),
    binary(AgentProvider::MistralVibe, "vibe"),
    binary(AgentProvider::MistralVibe, "vibe-acp"),
    binary(AgentProvider::Antigravity, "agy"),
    binary(AgentProvider::Openclaude, "openclaude"),
    binary(AgentProvider::Pi, "pi"),
    binary(AgentProvider::OhMyPi, "omp"),
    binary(AgentProvider::CommandCode, "cmd"),
    binary(AgentProvider::CommandCode, "command-code"),
];

pub(crate) fn classify_agent(command: &str) -> Option<AgentProvider> {
    let mut tokens = command.split_whitespace();
    let executable = tokens.next()?;
    if let Some(provider) = lookup_executable(executable, Some(command)) {
        return Some(provider);
    }
    let runtime = executable.rsplit('/').next().unwrap_or(executable);
    if matches!(runtime, "node" | "nodejs" | "bun" | "deno") {
        return tokens
            .take(3)
            .find(|entrypoint| !entrypoint.starts_with('-'))
            .and_then(|entrypoint| lookup_executable(entrypoint, Some(command)));
    }
    // macOS framework builds run Python.app/Contents/MacOS/Python.
    if matches!(runtime, "python" | "Python" | "python3")
        || runtime.strip_prefix("python3.").is_some_and(|minor| {
            !minor.is_empty() && minor.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        // pipx 1.22 adds -E to the plain shebang written by pip and uv.
        // Only the script position identifies an agent, never a later argument.
        let script = match tokens.next()? {
            "-E" => tokens.next()?,
            script => script,
        };
        if script.starts_with('-') {
            return None;
        }
        return lookup_executable(script, Some(command)).filter(|provider| {
            matches!(provider, AgentProvider::Hermes | AgentProvider::MistralVibe)
        });
    }
    if matches!(runtime, "sh" | "bash" | "zsh" | "dash") {
        let entrypoint = tokens.next()?;
        if !entrypoint.starts_with('-') {
            return lookup_executable(entrypoint, Some(command));
        }
    }
    None
}

/// `command`를 주면 부속 토큰 조건(rovodev 등)까지 확인한다.
fn lookup_executable(executable: &str, command: Option<&str>) -> Option<AgentProvider> {
    let basename = executable.rsplit('/').next().unwrap_or(executable);
    // codex는 플랫폼별 보조 실행 파일(codex-linux-sandbox 등)로도 뜬다.
    if basename == "codex" || basename.starts_with("codex-") {
        return Some(AgentProvider::Codex);
    }
    // Windows' own shell, which every terminal there runs.
    if cfg!(windows) && basename == "cmd" {
        return None;
    }
    let entry = AGENT_BINARIES.iter().find(|spec| spec.name == basename)?;
    match entry.requires {
        None => Some(entry.provider),
        Some(token) => command
            .is_some_and(|line| line.split_whitespace().any(|part| part == token))
            .then_some(entry.provider),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn hermes_python_entrypoint_is_an_agent_but_a_python_argument_is_not() {
        // Linux exposes both the shebang interpreter and the console script.
        for python in ["python", "python3", "python3.14"] {
            let command = format!("/opt/env/bin/{python} /opt/env/bin/hermes chat --tui");
            assert_eq!(classify_agent(&command), Some(AgentProvider::Hermes));
        }
        for command in [
            "python3 /tmp/native-provider-input-bridge.py /opt/env/bin/hermes chat --tui",
            "python -c hermes",
            "python -m hermes",
            "python3 /tmp/other.py hermes",
            "python3 /tmp/claude",
            "python3.other /opt/env/bin/hermes",
        ] {
            assert_eq!(classify_agent(command), None, "{command}");
        }
    }

    #[test]
    fn framework_python_can_run_hermes_on_macos() {
        let command = "/Library/Frameworks/Python.framework/Versions/3.14/Resources/Python.app/Contents/MacOS/Python /opt/bin/hermes chat --tui";
        assert_eq!(classify_agent(command), Some(AgentProvider::Hermes));
    }

    #[test]
    fn python_runs_both_mistral_vibe_entrypoints() {
        // Vibe 3.2.9 execs its TUI with argv[0] set to vibe. ACP stays in Python.
        for command in [
            "/opt/env/bin/python /opt/bin/vibe",
            "vibe",
            "/opt/env/bin/python3.12 /opt/bin/vibe-acp",
        ] {
            assert_eq!(
                classify_agent(command),
                Some(AgentProvider::MistralVibe),
                "{command}"
            );
        }
    }

    #[test]
    fn pipx_adds_one_ignore_environment_flag_before_the_script() {
        for (script, provider) in [
            ("hermes", AgentProvider::Hermes),
            ("vibe", AgentProvider::MistralVibe),
            ("vibe-acp", AgentProvider::MistralVibe),
        ] {
            for python in ["python", "Python", "python3", "python3.14"] {
                let command = format!("/opt/env/bin/{python} -E /opt/bin/{script}");
                assert_eq!(classify_agent(&command), Some(provider), "{command}");
            }
        }
    }

    #[test]
    fn python_does_not_search_options_arguments_or_unrelated_scripts() {
        for command in [
            "python -I /opt/bin/hermes",
            "python -u /opt/bin/vibe",
            "python -X utf8 /opt/bin/vibe-acp",
            "python -E",
            "python -E -E /opt/bin/hermes",
            "Python -E -m vibe",
            "python3 -E -c hermes",
            "python3 -E /tmp/bridge.py /opt/bin/vibe",
            "python3 /opt/bin/vibe-app-server",
        ] {
            assert_eq!(classify_agent(command), None, "{command}");
        }
        for spec in AGENT_BINARIES {
            if matches!(
                spec.provider,
                AgentProvider::Hermes | AgentProvider::MistralVibe
            ) {
                continue;
            }
            for prefix in ["python", "Python -E"] {
                let command = format!("{prefix} /tmp/{} rovodev", spec.name);
                assert_eq!(classify_agent(&command), None, "{command}");
            }
        }
    }

    #[test]
    fn shell_script_entrypoints_are_agents_but_shell_commands_are_not() {
        assert_eq!(
            classify_agent("/bin/bash /opt/agents/claude"),
            Some(AgentProvider::Claude),
        );
        assert_eq!(
            classify_agent("/bin/sh /opt/agents/codex --resume session"),
            Some(AgentProvider::Codex),
        );
        assert_eq!(classify_agent("/bin/zsh -lc claude"), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_shell_of_windows_is_no_agent() {
        assert_eq!(classify_agent("cmd /d /s /c npm run dev"), None);
    }

    #[test]
    fn every_agent_binary_is_classified_and_every_provider_has_one() {
        for spec in AGENT_BINARIES {
            if cfg!(windows) && spec.name == "cmd" {
                continue;
            }
            let command = format!(
                "/opt/agents/{}{}",
                spec.name,
                spec.requires
                    .map_or(String::new(), |token| format!(" {token}")),
            );
            assert_eq!(classify_agent(&command), Some(spec.provider), "{command}");
        }
        for provider in AgentProvider::ALL {
            assert!(
                AGENT_BINARIES.iter().any(|spec| spec.provider == *provider),
                "{provider:?} has no executable"
            );
        }
    }

    /// The app checks its provider catalog against the same vector in
    /// `src/lib/agents/agentDetection.test.ts`.
    #[test]
    fn agent_binaries_match_the_shared_executable_vector() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Vector {
            schema_version: u32,
            providers: BTreeMap<String, BTreeSet<String>>,
        }
        let vector: Vector =
            serde_json::from_str(include_str!("../testdata/agent-executables-v1.json")).unwrap();
        assert_eq!(vector.schema_version, 1);

        let mut actual = BTreeMap::<String, BTreeSet<String>>::new();
        for spec in AGENT_BINARIES {
            actual
                .entry(spec.provider.as_str().to_string())
                .or_default()
                .insert(spec.name.to_string());
        }
        assert_eq!(actual, vector.providers);
    }
}
