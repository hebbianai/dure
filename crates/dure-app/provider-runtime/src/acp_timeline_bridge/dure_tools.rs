//! Dure's own tools in the conversation: the `dure-orchestration` MCP server
//! a Claude or Codex conversation has from its installed integration. An
//! agent without one gets it with its launch, from the installed CLI, which
//! names it for the agent's terminal launches too.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use dure_app::AgentIdV1;
use dure_provider_adapter::cli_channel::agent_command_directory;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::{Duration, timeout};

use crate::provider_executable::resolve_on_path;
use crate::resolve_provider_executable;

/// How long the CLI may take to name the server.
const PATIENCE: Duration = Duration::from_secs(5);

/// What `dure integration launch` answers, of which a Chat takes the server.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Launch {
    schema_version: u32,
    mcp: DureTools,
}

/// The command that starts the server.
#[derive(Debug, Deserialize, PartialEq)]
pub(super) struct DureTools {
    pub(super) command: String,
    pub(super) args: Vec<String>,
}

impl DureTools {
    /// The server the installed CLI names for `provider`. `None` without a
    /// CLI that does: the conversation then runs without the tools, as the
    /// agent's terminal would.
    pub(super) async fn installed(provider: &str) -> Option<Self> {
        let tools = match dure_command() {
            Some(program) => Self::named_by(&program, provider).await,
            None => None,
        };
        if tools.is_none() {
            tracing::warn!(
                provider,
                "the dure command names no server for this Chat's Dure tools"
            );
        }
        tools
    }

    async fn named_by(program: &Path, provider: &str) -> Option<Self> {
        let answer = Command::new(program)
            .args(["integration", "launch", "--provider", provider])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let answer = timeout(PATIENCE, answer).await.ok()?.ok()?;
        if !answer.status.success() {
            return None;
        }
        let launch = serde_json::from_slice::<Launch>(&answer.stdout).ok()?;
        (launch.schema_version == 1 && Path::new(&launch.mcp.command).is_absolute())
            .then_some(launch.mcp)
    }

    /// Gives the session `opening` asks for the server, which acts for
    /// `agent_id` at the backend of `home`, and the words that tell the agent
    /// who it is to those tools.
    pub(super) fn give_to(&self, opening: &mut Value, agent_id: &AgentIdV1, home: Option<&Path>) {
        let mut env = vec![json!({
            "name": crate::structured_provider_runtime::AGENT_ID_ENVIRONMENT_KEY,
            "value": agent_id,
        })];
        if let Some(home) = home {
            env.push(json!({"name": "DURE_ORCHESTRATION_HOME", "value": home}));
        }
        opening["mcpServers"] = json!([{
            "name": "dure-orchestration",
            "command": self.command,
            "args": self.args,
            "env": env,
        }]);
        // agy's own extension; another agent ignores it.
        opening["_meta"] = json!({"antigravity": {"systemPrompt": {
            "append": crate::structured_provider_runtime::goal::tool_instructions(agent_id),
        }}});
    }
}

/// The `dure` the agent's terminal launches run: the backend's own channel
/// first, then the PATH's.
fn dure_command() -> Option<PathBuf> {
    let own = std::env::current_exe()
        .ok()
        .and_then(|executable| agent_command_directory(&executable))
        .and_then(|directory| resolve_on_path("dure", Some(directory.as_os_str())).ok());
    own.or_else(|| resolve_provider_executable("dure").ok())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;

    async fn named(script: &str) -> Option<DureTools> {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("dure");
        write_fixture_executable(&program, format!("#!/bin/sh\n{script}\n"));
        DureTools::named_by(&program, "antigravity").await
    }

    #[tokio::test]
    async fn the_installed_cli_names_the_server() {
        let answer = r#"{"schemaVersion":1,"receipt":{},"mcp":{"command":"/opt/dure","args":["relay"]},"lifecycle":{}}"#;
        let asked = format!(
            "[ \"$*\" = 'integration launch --provider antigravity' ] && printf '%s' '{answer}'"
        );
        let tools = named(&asked).await.unwrap();
        let agent = AgentIdV1::new("agent-1").unwrap();
        let mut opening = json!({"cwd": "/work", "mcpServers": []});
        tools.give_to(&mut opening, &agent, Some(Path::new("/home/dure")));
        assert_eq!(
            opening["mcpServers"],
            json!([{
                "name": "dure-orchestration",
                "command": "/opt/dure",
                "args": ["relay"],
                "env": [
                    {"name": "DURE_AGENT_ID", "value": "agent-1"},
                    {"name": "DURE_ORCHESTRATION_HOME", "value": "/home/dure"},
                ],
            }])
        );
    }

    #[tokio::test]
    async fn a_cli_that_names_no_server_leaves_the_tools_out() {
        for script in [
            "exit 1",
            "printf 'Usage: dure integration'",
            r#"printf '%s' '{"schemaVersion":2,"mcp":{"command":"/opt/dure","args":[]}}'"#,
            r#"printf '%s' '{"schemaVersion":1,"mcp":{"command":"dure","args":[]}}'"#,
        ] {
            assert_eq!(named(script).await, None, "{script}");
        }
    }
}
