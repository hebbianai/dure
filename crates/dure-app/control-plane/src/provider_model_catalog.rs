//! Provider-owned discovery for launch menus, independent of conversation lifetime.
//! Initialization only: no thread, prompt, tools, MCP servers, or workspace hooks.
//!
//! The installed CLI answers. When the backend's Chat runtime runs a provider
//! program pinned apart from that CLI, the response also names its version
//! (`chatRuntimeVersion`), and rows with a recorded minimum carry it
//! (`minimumRuntimeVersion`), so a Chat picker can tell what it can run.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use hebbian_bounded_process::person_launch;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::structured_provider_runtime::StructuredProviderRuntimeRegistry;
use crate::{BackendDispatchError, resolve_provider_executable};

mod antigravity;
mod claude;
mod opencode;

const MAX_OUTPUT: u64 = 1024 * 1024;

/// How a provider's installed CLI answers a catalog read. Every source starts
/// no conversation, prompt, tool or workspace hook.
#[derive(Clone, Copy)]
enum CatalogSource {
    /// Claude's stream-json control protocol answers `initialize` with its models.
    ClaudeControl,
    /// Codex's app server answers `model/list` after `initialize`, in pages.
    CodexAppServer,
    /// A command that prints the whole catalog and exits successfully.
    Listing {
        arguments: &'static [&'static str],
        parse: fn(&[u8]) -> Result<Vec<Value>, &'static str>,
    },
}

impl CatalogSource {
    fn of(provider: &str) -> Option<Self> {
        Some(match provider {
            "claude" => Self::ClaudeControl,
            "codex" => Self::CodexAppServer,
            "opencode" => Self::Listing {
                arguments: &["models", "--verbose"],
                parse: opencode::parse,
            },
            "antigravity" => Self::Listing {
                arguments: &["models"],
                parse: antigravity::parse,
            },
            _ => return None,
        })
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            // A catalog read is short-lived; plugins would start a marketplace
            // upgrade that the read's exit interrupts and leaves staged in
            // CODEX_HOME. Codex ignores the override if it lacks the feature.
            Self::CodexAppServer => &["app-server", "-c", "features.plugins=false"],
            Self::ClaudeControl => &[
                "--print",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--tools",
                "",
                "--strict-mcp-config",
                "--mcp-config",
                "{\"mcpServers\":{}}",
                "--settings",
                "{\"disableAllHooks\":true}",
            ],
            Self::Listing { arguments, .. } => arguments,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogRequest {
    schema_version: u16,
    provider_id: String,
    credential_profile: Option<CredentialProfile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CredentialProfile {
    reference_id: String,
    profile_directory_name: String,
}

struct CatalogProcess(Child);

impl Drop for CatalogProcess {
    fn drop(&mut self) {
        if let Some(id) = self.0.id() {
            // This group was created by this request, never looked up by name.
            unsafe { libc::kill(-(id as i32), libc::SIGKILL) };
        }
    }
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static CATALOG_FAILURE: &'static str;
}

pub(crate) async fn read(
    body: Value,
    chat_runtimes: &StructuredProviderRuntimeRegistry,
) -> Result<Value, BackendDispatchError> {
    #[cfg(test)]
    if let Ok(code) = CATALOG_FAILURE.try_with(|code| *code) {
        return Err(code.into());
    }
    let request: CatalogRequest = serde_json::from_value(body)
        .map_err(|_| BackendDispatchError::from("provider_catalog_request_invalid"))?;
    if request.schema_version != 1 {
        return Err("provider_catalog_request_invalid".into());
    }
    let Some(source) = CatalogSource::of(&request.provider_id) else {
        return Ok(json!({"schemaVersion": 1, "models": []}));
    };
    let provider = dure_app::ProviderIdV1::new(&request.provider_id)
        .map_err(|_| "provider_catalog_request_invalid")?;
    let home = std::env::var("HOME").map_err(|_| "provider_catalog_home_unavailable")?;
    let directory = request
        .credential_profile
        .as_ref()
        .map(|profile| {
            dure_app::ProviderCredentialProfileDirectoryNameV1::new(
                &provider,
                profile.profile_directory_name.clone(),
            )
            .map_err(|_| "provider_catalog_credential_invalid")?;
            Ok::<_, &str>(
                Path::new(&home)
                    .join(".dure/accounts")
                    .join(&profile.profile_directory_name),
            )
        })
        .transpose()?;
    // Read-only resolution: never register, prepare, or copy credential state to probe it.
    let environment = dure_provider_profile::managed_provider_state_environment(
        &request.provider_id,
        &home,
        request
            .credential_profile
            .as_ref()
            .map(|profile| profile.reference_id.as_str()),
        directory.as_ref().and_then(|path| path.to_str()),
    )
    .map_err(|_| "provider_catalog_credential_invalid")?;
    // The adapter table names each provider's program; Antigravity's is `agy`.
    let program = dure_provider_adapter::native_provider_preflight_plan(&provider)
        .ok_or("provider_catalog_request_invalid")?
        .executable;
    let executable = resolve_provider_executable(&program)?;
    let workspace = tempfile::tempdir().map_err(|_| "provider_catalog_workspace_unavailable")?;
    let mut command = Command::new(executable);
    command
        .current_dir(workspace.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);
    crate::provider_executable::apply_provider_environment(&mut command, &environment);
    // A listing for a Dure account reads that account's models.
    crate::provider_account_process::apply_account_invocation(
        &mut command,
        provider.as_str(),
        &environment,
    );
    command.args(source.arguments());
    person_launch::restore(command.as_std_mut());
    let mut process = CatalogProcess(
        command
            .spawn()
            .map_err(|_| "provider_catalog_spawn_failed")?,
    );
    let stdin = process
        .0
        .stdin
        .take()
        .ok_or("provider_catalog_pipe_unavailable")?;
    let stdout = process
        .0
        .stdout
        .take()
        .ok_or("provider_catalog_pipe_unavailable")?;
    let result = tokio::time::timeout(Duration::from_secs(15), async {
        let models = discover(source, stdin, stdout).await?;
        if matches!(source, CatalogSource::Listing { .. })
            && !process
                .0
                .wait()
                .await
                .map_err(|_| "provider_catalog_process_failed")?
                .success()
        {
            return Err("provider_catalog_process_failed");
        }
        Ok(models)
    })
    .await
    .map_err(|_| "provider_catalog_timeout")
    .and_then(|result| result);
    // Close the exact owned process group on success, failure, and cancellation.
    if let Some(id) = process.0.id() {
        unsafe { libc::kill(-(id as i32), libc::SIGKILL) };
    }
    let _ = process.0.wait().await;
    Ok(catalog_response(
        result?,
        chat_runtimes.runtime_version(&provider),
    ))
}

pub(crate) fn catalog_response(models: Vec<Value>, chat_runtime_version: Option<String>) -> Value {
    let mut response = json!({"schemaVersion": 1, "models": models});
    if let Some(version) = chat_runtime_version.filter(|version| exact_version(version)) {
        response["chatRuntimeVersion"] = version.into();
    }
    response
}

/// An exact `x.y.z` version: the only form a runtime version or a recorded
/// minimum takes on the wire.
fn exact_version(version: &str) -> bool {
    let parts: Vec<_> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

async fn send(stdin: &mut ChildStdin, value: Value) -> Result<(), &'static str> {
    let mut bytes = serde_json::to_vec(&value).map_err(|_| "provider_catalog_protocol_invalid")?;
    bytes.push(b'\n');
    stdin
        .write_all(&bytes)
        .await
        .map_err(|_| "provider_catalog_write_failed")
}

async fn discover(
    source: CatalogSource,
    mut stdin: ChildStdin,
    stdout: ChildStdout,
) -> Result<Vec<Value>, &'static str> {
    if let CatalogSource::Listing { parse, .. } = source {
        drop(stdin);
        let mut bytes = Vec::new();
        stdout
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| "provider_catalog_read_failed")?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err("provider_catalog_output_limit");
        }
        return parse(&bytes);
    }
    let mut reader = BufReader::new(stdout.take(MAX_OUTPUT + 1));
    let mut remaining = MAX_OUTPUT;
    if matches!(source, CatalogSource::CodexAppServer) {
        send(
            &mut stdin,
            json!({"id": 1, "method": "initialize", "params": {
                "clientInfo": {"name": "dure-model-discovery", "version": "1"},
                "capabilities": {"experimentalApi": true}
            }}),
        )
        .await?;
    } else {
        send(&mut stdin, json!({"type": "control_request", "request_id": "catalog", "request": {"subtype": "initialize"}})).await?;
    }
    loop {
        let mut line = Vec::new();
        let size = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| "provider_catalog_read_failed")?;
        if size == 0 {
            return Err("provider_catalog_closed");
        }
        remaining = remaining
            .checked_sub(size as u64)
            .ok_or("provider_catalog_output_limit")?;
        let response: Value =
            serde_json::from_slice(&line).map_err(|_| "provider_catalog_protocol_invalid")?;
        if matches!(source, CatalogSource::ClaudeControl) {
            if response["type"] != "control_response"
                || response["response"]["request_id"] != "catalog"
            {
                continue;
            }
            return response["response"]["response"]["models"]
                .as_array()
                .map(|models| models.iter().cloned().map(claude::catalog_model).collect())
                .ok_or("provider_catalog_unavailable");
        }
        if response["id"] == 1 {
            if response.get("error").is_some() {
                return Err("provider_catalog_initialize_failed");
            }
            send(&mut stdin, json!({"method": "initialized"})).await?;
            return codex_models(&mut stdin, &mut reader, remaining, 2).await;
        }
    }
}

/// A listing on an initialized server. A launch can ask the same process
/// that just confirmed the login and its home.
pub(crate) async fn codex_models(
    stdin: &mut ChildStdin,
    reader: &mut (impl AsyncBufReadExt + Unpin),
    mut remaining: u64,
    id: u8,
) -> Result<Vec<Value>, &'static str> {
    let mut models = Vec::new();
    let mut cursors = std::collections::BTreeSet::new();
    send(
        stdin,
        json!({"id":id, "method":"model/list", "params":{"includeHidden":false,"limit":100}}),
    )
    .await?;
    loop {
        let mut line = Vec::new();
        let size = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| "provider_catalog_read_failed")?;
        if size == 0 {
            return Err("provider_catalog_closed");
        }
        remaining = remaining
            .checked_sub(size as u64)
            .ok_or("provider_catalog_output_limit")?;
        let response: Value =
            serde_json::from_slice(&line).map_err(|_| "provider_catalog_protocol_invalid")?;
        if response["id"] == id {
            if response.get("error").is_some() {
                return Err("provider_catalog_unavailable");
            }
            let result = &response["result"];
            if !result["data"].is_array() {
                return Err("provider_catalog_protocol_invalid");
            }
            if let Some(catalog) =
                crate::codex_app_server_protocol::provider_catalog_from_model_list(result)
            {
                models.extend(catalog["models"].as_array().cloned().unwrap_or_default());
            }
            match result["nextCursor"]
                .as_str()
                .filter(|cursor| !cursor.is_empty())
            {
                Some(cursor) if cursors.insert(cursor.to_owned()) => {
                    send(stdin, json!({"id": id, "method": "model/list", "params": {"includeHidden": false, "limit": 100, "cursor": cursor}})).await?;
                }
                Some(_) => return Err("provider_catalog_cursor_repeated"),
                None => return Ok(models),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture(provider: &str, program: &str) -> Result<Vec<Value>, &'static str> {
        let mut child = Command::new("/bin/sh")
            .args(["-c", program])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            discover(
                CatalogSource::of(provider).unwrap(),
                child.stdin.take().unwrap(),
                child.stdout.take().unwrap(),
            ),
        )
        .await
        .unwrap();
        let _ = child.kill().await;
        result
    }

    #[tokio::test]
    async fn discovers_future_models_and_follows_provider_pagination() {
        let result = fixture("codex", r#"
            read -r init
            case "$init" in *initialize*) ;; *) exit 1;; esac
            printf '%s\n' '{"id":1,"result":{}}'
            read -r notification
            read -r request
            case "$request" in *model/list*) ;; *) exit 2;; esac
            printf '%s\n' '{"id":2,"result":{"data":[{"model":"future-model","displayName":"Future","supportedReasoningEfforts":[{"reasoningEffort":"deeper"}]}],"nextCursor":"page-2"}}'
            read -r request
            case "$request" in *page-2*) ;; *) exit 3;; esac
            printf '%s\n' '{"id":2,"result":{"data":[{"model":"later-model"}],"nextCursor":null}}'
        "#).await.unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0]["value"], "future-model");
        assert_eq!(result[0]["supportedEffortLevels"], json!(["deeper"]));
        assert_eq!(result[1]["value"], "later-model");
    }

    #[tokio::test]
    async fn claude_initialization_is_sufficient_without_a_prompt() {
        let result = fixture("claude", r#"
            read -r request
            case "$request" in *initialize*) ;; *) exit 1;; esac
            printf '%s\n' '{"type":"control_response","response":{"request_id":"catalog","response":{"models":[{"value":"default","displayName":"Default","supportsEffort":true,"supportedEffortLevels":["deep"]},{"value":"next[1m]","displayName":"Next","supportsEffort":true,"supportedEffortLevels":["deep"]}]}}}'
        "#).await.unwrap();
        assert_eq!(result[0]["isDefault"], true);
        assert_eq!(result[1]["value"], "next[1m]");
        assert!(result[1].get("isDefault").is_none());
    }

    #[tokio::test]
    async fn opencode_catalog_preserves_namespaced_ids_without_starting_a_session() {
        let models = fixture("opencode", r#"
            printf '%s\n' 'fixture/model' '{' '  "id": "model",' '  "providerID": "fixture",' '  "name": "Fixture model",' '  "variants": {"high": {}}' '}'
        "#).await.unwrap();
        assert_eq!(
            models,
            vec![json!({
                "value": "fixture/model", "displayName": "Fixture model",
                "supportsEffort": false, "supportedEffortLevels": [],
            })]
        );
    }

    #[test]
    fn a_pinned_chat_runtime_names_its_exact_version() {
        let models = vec![json!({"value": "fable", "minimumRuntimeVersion": "2.1.290"})];
        assert_eq!(
            catalog_response(models.clone(), Some("2.1.337".into())),
            json!({"schemaVersion": 1, "models": models, "chatRuntimeVersion": "2.1.337"})
        );
        for version in [None, Some("2.1"), Some("2.1.337-beta"), Some("v2.1.337")] {
            assert_eq!(
                catalog_response(models.clone(), version.map(Into::into)),
                json!({"schemaVersion": 1, "models": models}),
                "{version:?}"
            );
        }
    }

    #[tokio::test]
    async fn provider_failure_never_returns_a_fallback_catalog() {
        let error = fixture(
            "codex",
            r#"
            read -r request
            printf '%s\n' '{"id":1,"error":{"message":"unavailable"}}'
        "#,
        )
        .await
        .unwrap_err();
        assert_eq!(error, "provider_catalog_initialize_failed");
    }

    #[tokio::test]
    #[ignore = "requires an isolated HOME and OpenCode on PATH with a configured fixture provider"]
    async fn live_opencode_catalog() {
        let catalog = read(
            json!({"schemaVersion": 1, "providerId": "opencode"}),
            &StructuredProviderRuntimeRegistry::default(),
        )
        .await
        .unwrap();
        let models = catalog["models"].as_array().unwrap();
        assert!(!models.is_empty());
        for model in models {
            assert!(model["value"].as_str().unwrap().contains('/'));
            assert_eq!(model["supportsEffort"], false);
        }
        eprintln!("OpenCode native catalog: {catalog}");
    }

    #[tokio::test]
    #[ignore = "requires installed authenticated provider CLIs; initialization only, no prompts"]
    async fn live_provider_catalogs() {
        for provider in ["codex", "claude"] {
            let catalog = read(
                json!({"schemaVersion": 1, "providerId": provider}),
                &StructuredProviderRuntimeRegistry::default(),
            )
            .await
            .unwrap();
            let models = catalog["models"].as_array().unwrap();
            assert!(!models.is_empty(), "{provider}");
            eprintln!(
                "{provider} catalog: {}",
                serde_json::to_string(
                    &models
                        .iter()
                        .map(|model| model["value"].as_str().unwrap_or_default())
                        .collect::<Vec<_>>()
                )
                .unwrap()
            );
        }
    }
}
