//! Shared IPC normalization for local standalone creation on every platform.

use dure_app::OperationIdV1;
use hmux_client::{StandaloneCreateRequest, TerminalDefaultColors, TerminalEnvironment};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AppStandaloneCreateRequest {
    pub operation_id: Option<OperationIdV1>,
    pub cwd: String,
    pub rows: u16,
    pub columns: u16,
    /// `TerminalEnvironment`'s `Debug` shows the variables by name alone.
    pub terminal_env: Option<TerminalEnvironment>,
    pub command_line: Option<String>,
    pub terminal_default_colors: TerminalDefaultColors,
}

impl AppStandaloneCreateRequest {
    pub fn prepare(
        self,
        command: Vec<String>,
    ) -> Result<(OperationIdV1, StandaloneCreateRequest), String> {
        // Older clients have no retry identity and submit a fresh intent.
        // Correlated callers retain their existing identity across retries.
        let operation = match self.operation_id {
            Some(operation) => operation,
            None => {
                let mut bytes = [0_u8; 32];
                getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
                let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                OperationIdV1::new(id).expect("hex entropy is a valid operation identity")
            }
        };
        let cwd = std::fs::canonicalize(&self.cwd)
            .map_err(|error| format!("resolve standalone Hmux cwd failed: {error}"))?;
        if !cwd.is_dir() {
            return Err("standalone Hmux cwd must be a directory".into());
        }
        let name = format!(
            "terminal-{}",
            hmux_client::recovery_journal::request_fingerprint(&[operation.as_str()])
        );
        let environment = self.terminal_env.unwrap_or_default();
        environment.validate().map_err(|error| error.to_string())?;
        let request =
            StandaloneCreateRequest::new(cwd, Some(name), command, self.rows, self.columns)
                .and_then(|request| request.with_terminal_environment(environment))
                .and_then(|request| {
                    request.with_terminal_default_colors(self.terminal_default_colors)
                })
                .map_err(|error| error.to_string())?;
        Ok((operation, request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(terminal_env: serde_json::Value) -> AppStandaloneCreateRequest {
        serde_json::from_value(serde_json::json!({
            "operationId": null,
            "cwd": "/",
            "rows": 24,
            "columns": 80,
            "terminalEnv": terminal_env,
            "commandLine": null,
            "terminalDefaultColors": { "foregroundRgb": 16777215, "backgroundRgb": 0 }
        }))
        .unwrap()
    }

    /// The terminal environment is shown by name alone. A variable the
    /// policy refuses still reads from the JSON, and the request is refused
    /// with exactly what the old conversion, `TerminalEnvironment::new`, said.
    #[test]
    fn a_requests_terminal_environment_shows_its_names_alone_and_is_checked() {
        let named = request(serde_json::json!({ "COLORTERM": "fixture-secret-colorterm" }));
        for shown in [format!("{named:?}"), format!("{named:#?}")] {
            assert!(shown.contains("COLORTERM"), "{shown}");
            assert!(!shown.contains("fixture-secret-colorterm"), "{shown}");
        }
        let refused = request(serde_json::json!({ "PATH": "/opt/bin" }))
            .prepare(vec!["/bin/sh".to_owned()])
            .unwrap_err();
        let before = TerminalEnvironment::new(std::collections::BTreeMap::from([(
            "PATH".to_owned(),
            Some("/opt/bin".to_owned()),
        )]))
        .unwrap_err()
        .to_string();
        assert_eq!(refused, before);
        assert_eq!(refused, "unsupported terminal environment override: PATH");
    }
}
