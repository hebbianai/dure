//! Grok Build 2.x model and reasoning-effort discovery (#4615).
//!
//! Grok Build 2.x (`grok` or `cursor-agent` reporting `grok 2+`) exposes each
//! account model together with its display name, default marker, and supported
//! reasoning-effort levels through `agent --no-leader stdio` (`initialize`
//! followed by `_x.ai/models/list`). The plain `grok models` subcommand drops
//! both display names and effort levels, so Dure speaks the bounded ACP
//! handshake instead without starting a session, prompt, tool, sign-in, or
//! auto-update.
//!
//! Program selection, login-file checks, and login-environment hygiene are
//! owned by [`dure_provider_profile::usage_check::grok_reader`] (#4494) so
//! `grok` and `cursor-agent` remain one program with one login.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use dure_provider_profile::usage_check::grok_reader::{
    self, GrokLoginFile, GrokProgramProbe, GrokUnsupportedPrograms,
};
use hebbian_bounded_process::person_launch;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::Instant;

use super::CatalogProcess;
use crate::BackendDispatchError;
use crate::provider_executable::{
    apply_provider_environment, provider_executable_missing, resolve_on_path,
};

/// Command arguments for the bounded ACP catalog handshake. `--no-leader`
/// avoids connecting to or mutating any running shared leader process.
pub(super) const ARGUMENTS: &[&str] = &["agent", "--no-leader", "stdio"];

/// Canonical Grok Build reasoning-effort ladder, lowest first (Grok Build
/// 2.0.25 documentation). Unknown future levels remain accepted and sort after
/// these in the order the program reported them.
const EFFORT_LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_VERSION_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_DISPLAY_NAME_BYTES: usize = 1024;

pub(super) fn initialize_request() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
        }
    })
}

pub(super) fn list_models_request() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "_x.ai/models/list",
        "params": {},
    })
}

/// Picks the first executable in [`grok_reader::PROGRAMS`] (`grok`, then
/// `cursor-agent`) whose `--version` answers Grok Build 2.x, sharing the
/// request's `deadline`. Never invokes the catalog handshake on an older 1.x
/// or legacy `cursor-agent` binary, and never masks a lookup or probe failure
/// as an unsupported version.
pub(super) async fn select_program(
    home: &Path,
    workspace: &Path,
    path: Option<&OsStr>,
    environment: &hmux_client::ProviderStateEnvironment,
    deadline: Instant,
) -> Result<PathBuf, BackendDispatchError> {
    let mut first_missing_error = None;
    let mut first_lookup_error = None;
    let mut found_any = false;
    let mut probe = GrokProgramProbe::default();

    for program in grok_reader::PROGRAMS {
        let executable = match resolve_on_path(program, path) {
            Ok(executable) => executable,
            Err(error) => {
                if provider_executable_missing(&error) {
                    first_missing_error.get_or_insert(error);
                } else {
                    probe.record_failure();
                    first_lookup_error.get_or_insert(error);
                }
                continue;
            }
        };
        found_any = true;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("provider_catalog_timeout".into());
        }
        let budget = VERSION_PROBE_TIMEOUT.min(remaining);
        match probe_version(&executable, home, workspace, path, environment, budget).await {
            Ok(stdout) => {
                if grok_reader::supported_version(&String::from_utf8_lossy(&stdout)) {
                    return Ok(executable);
                }
                probe.record_unsupported();
            }
            Err(VersionProbeFailure::Timeout) if Instant::now() >= deadline => {
                return Err("provider_catalog_timeout".into());
            }
            Err(_) => probe.record_failure(),
        }
    }

    if !found_any {
        return Err(first_lookup_error
            .or(first_missing_error)
            .unwrap_or_else(|| BackendDispatchError::from("provider_catalog_unavailable")));
    }
    match probe.finish() {
        GrokUnsupportedPrograms::OlderOrMissing if probe.saw_unsupported() => Err(
            BackendDispatchError::terminal("provider_catalog_version_unsupported").with_message(
                "Installed Grok Build does not support listing models; update to Grok Build 2.x or enter a model name directly.",
            ),
        ),
        _ => Err("provider_catalog_unavailable".into()),
    }
}

enum VersionProbeFailure {
    Timeout,
    Failed,
}

/// Runs `<executable> --version` with the same environment hygiene, AppImage
/// person-launch restoration, and process-group teardown as the catalog read.
async fn probe_version(
    executable: &Path,
    home: &Path,
    workspace: &Path,
    path: Option<&OsStr>,
    environment: &hmux_client::ProviderStateEnvironment,
    timeout: Duration,
) -> Result<Vec<u8>, VersionProbeFailure> {
    let mut command = Command::new(executable);
    command
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    apply_provider_environment(&mut command, environment);
    apply_environment(&mut command, home, path);
    command.arg("--version");
    person_launch::restore(command.as_std_mut());

    let mut process =
        CatalogProcess::spawn(&mut command).map_err(|_| VersionProbeFailure::Failed)?;
    let stdout = process
        .child
        .stdout
        .take()
        .ok_or(VersionProbeFailure::Failed)?;
    let outcome = tokio::time::timeout(timeout, async {
        let mut bytes = Vec::new();
        stdout
            .take(MAX_VERSION_OUTPUT_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| VersionProbeFailure::Failed)?;
        if bytes.len() as u64 > MAX_VERSION_OUTPUT_BYTES {
            return Err(VersionProbeFailure::Failed);
        }
        let status = process
            .child
            .wait()
            .await
            .map_err(|_| VersionProbeFailure::Failed)?;
        if !status.success() {
            return Err(VersionProbeFailure::Failed);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| VersionProbeFailure::Timeout)
    .and_then(|result| result);

    process.terminate_group().await;
    outcome
}

/// Never launch the agent-host daemon to look for a default login that is not
/// stored under `~/.grok`, reusing [`grok_reader::check_login_file`].
pub(super) fn require_login_file(home: &Path) -> Result<(), BackendDispatchError> {
    match grok_reader::check_login_file(&grok_reader::default_login_directory(home)) {
        GrokLoginFile::Present => Ok(()),
        GrokLoginFile::Missing => Err(
            BackendDispatchError::terminal("provider_catalog_not_signed_in").with_message(
                "Grok Build is not signed in. Sign in with `grok login` to list models, or enter a model name directly.",
            ),
        ),
        GrokLoginFile::Unreadable => Err("provider_catalog_unavailable".into()),
    }
}

/// Keeps the catalog read on the person's stored `~/.grok` login and disables
/// self-updates.
pub(super) fn apply_environment(
    command: &mut tokio::process::Command,
    home: &Path,
    path: Option<&OsStr>,
) {
    for (name, _) in std::env::vars_os() {
        if let Ok(name) = name.into_string()
            && grok_reader::names_login_environment(&name, cfg!(windows))
        {
            command.env_remove(name);
        }
    }
    let (disable_key, disable_value) = grok_reader::DISABLE_AUTOUPDATER_ENV;
    command
        .env(crate::person_home::VARIABLE, home)
        .env(disable_key, disable_value);
    if let Some(path) = path {
        command.env("PATH", path);
    }
}

/// Parses the `_x.ai/models/list` JSON-RPC result into Dure's shared catalog
/// rows. Every row is validated strictly: any unreadable or malformed entry
/// refuses the whole catalog instead of guessing.
pub(super) fn parse_models_list(result: &Value) -> Result<Vec<Value>, &'static str> {
    let state = result
        .as_object()
        .and_then(|object| {
            object
                .get("result")
                .and_then(Value::as_object)
                .or_else(|| object.contains_key("availableModels").then_some(object))
        })
        .ok_or("provider_catalog_protocol_invalid")?;

    let current_model_id = match state.get("currentModelId") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_str().ok_or("provider_catalog_protocol_invalid")?),
    };

    let available = state
        .get("availableModels")
        .and_then(Value::as_array)
        .ok_or("provider_catalog_protocol_invalid")?;

    let mut listed = BTreeSet::new();
    let mut models = Vec::new();

    for entry in available {
        let entry = entry
            .as_object()
            .ok_or("provider_catalog_protocol_invalid")?;
        let id = entry
            .get("modelId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or("provider_catalog_protocol_invalid")?;
        if !listed.insert(id) {
            return Err("provider_catalog_protocol_invalid");
        }
        dure_app::AgentSpawnModelSelectionV1::parse(id)
            .map_err(|_| "provider_catalog_model_unsupported")?;

        let display_name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty() && name.len() <= MAX_DISPLAY_NAME_BYTES)
            .ok_or("provider_catalog_protocol_invalid")?;

        let meta = match entry.get("_meta") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_object()
                    .ok_or("provider_catalog_protocol_invalid")?,
            ),
        };

        let supports_reasoning_effort = match meta.and_then(|m| m.get("supportsReasoningEffort")) {
            None | Some(Value::Null) => false,
            Some(value) => value.as_bool().ok_or("provider_catalog_protocol_invalid")?,
        };

        let mut efforts = parse_efforts(meta.and_then(|m| m.get("reasoningEfforts")))?;
        if supports_reasoning_effort {
            efforts.sort_by_key(|effort| {
                EFFORT_LEVELS
                    .iter()
                    .position(|level| *level == effort)
                    .unwrap_or(EFFORT_LEVELS.len())
            });
        } else {
            efforts.clear();
        }

        // Grok Build's synthetic `"default"` ("Auto") row duplicates Dure's own
        // Auto entry and is also the sole row emitted when signed out.
        if id == "default" {
            continue;
        }

        let mut row = json!({
            "value": id,
            "displayName": display_name,
            "supportsEffort": !efforts.is_empty(),
            "supportedEffortLevels": efforts,
        });
        if current_model_id == Some(id) {
            row["isDefault"] = Value::Bool(true);
        }
        models.push(row);
    }

    if models.is_empty() {
        return Err("provider_catalog_unavailable");
    }
    Ok(models)
}

fn parse_efforts(value: Option<&Value>) -> Result<Vec<String>, &'static str> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let array = value
        .as_array()
        .ok_or("provider_catalog_protocol_invalid")?;
    let mut seen = BTreeSet::new();
    let mut efforts = Vec::with_capacity(array.len());
    for item in array {
        let level = match item {
            Value::String(level) => level.as_str(),
            Value::Object(object) => object
                .get("value")
                .filter(|value| !value.is_null())
                .or_else(|| object.get("id"))
                .and_then(Value::as_str)
                .ok_or("provider_catalog_protocol_invalid")?,
            _ => return Err("provider_catalog_protocol_invalid"),
        };
        dure_app::AgentSpawnEffortSelectionV1::parse(level)
            .map_err(|_| "provider_catalog_protocol_invalid")?;
        if !seen.insert(level) {
            return Err("provider_catalog_protocol_invalid");
        }
        efforts.push(level.to_owned());
    }
    Ok(efforts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded `_x.ai/models/list` result from Grok Build 2.0.25 with made-up
    /// account data.
    #[test]
    fn parses_recorded_grok_2_models_list_with_sorted_efforts_and_default() {
        let recorded = json!({
            "result": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    {
                        "modelId": "grok-4.6",
                        "name": "Grok 4.6",
                        "description": "Frontier coding model",
                        "_meta": {
                            "agentType": "grok-build-plan",
                            "totalContextTokens": 500_000,
                            "supportsReasoningEffort": true,
                            "reasoningEfforts": [
                                {"id": "xhigh", "value": "xhigh", "label": "Extra High Effort", "description": "Highest effort", "default": false},
                                {"id": "high", "value": "high", "label": "High Effort", "description": "Higher quality", "default": true},
                                {"id": "medium", "value": "medium", "label": "Medium Effort", "description": "Balanced", "default": false},
                                {"id": "low", "value": "low", "label": "Low Effort", "description": "Quick", "default": false}
                            ],
                            "reasoningEffort": "high"
                        }
                    },
                    {
                        "modelId": "grok-4.5",
                        "name": "Grok 4.5",
                        "_meta": {
                            "agentType": "grok-build-plan",
                            "totalContextTokens": 500_000,
                            "supportsReasoningEffort": true,
                            "reasoningEfforts": [
                                {"id": "high", "value": "high", "label": "High Effort", "default": true},
                                {"id": "medium", "value": "medium", "label": "Medium Effort", "default": false},
                                {"id": "low", "value": "low", "label": "Low Effort", "default": false}
                            ],
                            "reasoningEffort": "high"
                        }
                    }
                ],
                "_meta": {
                    "acceptsUnlistedModelIds": true
                }
            }
        });

        assert_eq!(
            parse_models_list(&recorded).unwrap(),
            vec![
                json!({
                    "value": "grok-4.6",
                    "displayName": "Grok 4.6",
                    "isDefault": true,
                    "supportsEffort": true,
                    "supportedEffortLevels": ["low", "medium", "high", "xhigh"],
                }),
                json!({
                    "value": "grok-4.5",
                    "displayName": "Grok 4.5",
                    "supportsEffort": true,
                    "supportedEffortLevels": ["low", "medium", "high"],
                }),
            ]
        );
    }

    #[test]
    fn omits_synthetic_default_row_and_preserves_future_efforts_and_non_reasoning_models() {
        let response = json!({
            "currentModelId": "default",
            "availableModels": [
                {
                    "modelId": "default",
                    "name": "Auto",
                    "_meta": {"agentType": "grok-build-plan"}
                },
                {
                    "modelId": "composer-2.5",
                    "name": "Composer 2.5",
                    "_meta": {"agentType": "grok-build-plan", "supportsReasoningEffort": false}
                },
                {
                    "modelId": "grok-next",
                    "name": "Grok Next",
                    "_meta": {
                        "supportsReasoningEffort": true,
                        "reasoningEfforts": [
                            {"id": "deep", "value": "deep", "label": "Deep"},
                            {"id": "high", "value": "high", "label": "High"},
                            {"id": "minimal", "value": "minimal", "label": "Minimal"}
                        ]
                    }
                }
            ]
        });

        assert_eq!(
            parse_models_list(&response).unwrap(),
            vec![
                json!({
                    "value": "composer-2.5",
                    "displayName": "Composer 2.5",
                    "supportsEffort": false,
                    "supportedEffortLevels": [],
                }),
                json!({
                    "value": "grok-next",
                    "displayName": "Grok Next",
                    "supportsEffort": true,
                    "supportedEffortLevels": ["minimal", "high", "deep"],
                }),
            ]
        );
    }

    #[test]
    fn refuses_signed_out_auto_only_list_and_malformed_entries_without_guessing() {
        // Real Grok Build 2.0.25 output when not authenticated.
        let signed_out = json!({
            "result": {
                "currentModelId": "default",
                "availableModels": [
                    {"modelId": "default", "name": "Auto", "_meta": {"agentType": "grok-build-plan"}}
                ],
                "_meta": {"acceptsUnlistedModelIds": true}
            }
        });
        assert_eq!(
            parse_models_list(&signed_out),
            Err("provider_catalog_unavailable")
        );

        for bad in [
            json!({}),
            json!({"result": {"availableModels": "not-an-array"}}),
            json!({"result": {"currentModelId": 42, "availableModels": []}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6"}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "   "}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "Grok"}, {"modelId": "grok-4.6", "name": "Grok"}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "Grok", "_meta": "bad"}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "Grok", "_meta": {"supportsReasoningEffort": "yes"}}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "Grok", "_meta": {"supportsReasoningEffort": true, "reasoningEfforts": [123]}}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "Grok", "_meta": {"supportsReasoningEffort": true, "reasoningEfforts": [{"value": "high"}, {"value": "high"}]}}]}}),
            json!({"result": {"availableModels": [{"modelId": "grok-4.6", "name": "Grok", "_meta": {"supportsReasoningEffort": true, "reasoningEfforts": [{"value": "--bad"}]}}]}}),
        ] {
            assert_eq!(
                parse_models_list(&bad),
                Err("provider_catalog_protocol_invalid"),
                "{bad}"
            );
        }

        let bad_model = json!({
            "result": {
                "availableModels": [{"modelId": "--bad model", "name": "Bad"}]
            }
        });
        assert_eq!(
            parse_models_list(&bad_model),
            Err("provider_catalog_model_unsupported")
        );
    }
}
