//! Provider-owned discovery for launch menus, independent of conversation lifetime.
//! Initialization only: no thread, prompt, tools, MCP servers, or workspace hooks.
//!
//! The installed CLI answers. When the backend's Chat runtime runs a provider
//! program pinned apart from that CLI, the response also names its version
//! (`chatRuntimeVersion`), and rows with a recorded minimum carry it
//! (`minimumRuntimeVersion`), so a Chat picker can tell what it can run.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use dure_provider_adapter::program_files::starting;
use hebbian_bounded_process::person_launch;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::BackendDispatchError;
use crate::owned_process_group::OwnedProcessGroup;
use crate::provider_executable::resolve_on_path;
use crate::structured_provider_runtime::StructuredProviderRuntimeRegistry;

mod antigravity;
mod claude;
mod grok;
mod opencode;

const MAX_OUTPUT: u64 = 1024 * 1024;
/// Total wall-clock budget for a single `provider_catalog.read` request,
/// shared across any version probe and catalog handshake so it stays inside
/// the backend's 20 s `REQUEST_DEADLINE`.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(15);

/// How a provider's installed CLI answers a catalog read. Every source starts
/// no conversation, prompt, tool or workspace hook.
#[derive(Clone, Copy)]
enum CatalogSource {
    /// Claude's stream-json control protocol answers `initialize` with its models.
    ClaudeControl,
    /// Codex's app server answers `model/list` after `initialize`, in pages.
    CodexAppServer,
    /// Grok Build 2.x answers `_x.ai/models/list` after ACP `initialize`.
    GrokAcp,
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
            "grok" => Self::GrokAcp,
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
            Self::GrokAcp => grok::ARGUMENTS,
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

/// A program a listing starts, in a process group of its own that ends with it.
struct CatalogProcess {
    child: Child,
    group: Option<OwnedProcessGroup>,
}

impl CatalogProcess {
    fn spawn(command: &mut Command) -> std::io::Result<Self> {
        let child = OwnedProcessGroup::lead(command).spawn()?;
        let group = OwnedProcessGroup::of(&child);
        Ok(Self { child, group })
    }

    async fn terminate_group(&mut self) {
        self.end_group();
        let _ = self.child.wait().await;
    }

    fn end_group(&mut self) {
        let Some(group) = self.group.take() else {
            return;
        };
        // On Unix, the number of a program that was waited for may be another's now.
        if cfg!(windows) || self.child.id().is_some() {
            drop(group);
        } else {
            std::mem::forget(group);
        }
    }
}

impl Drop for CatalogProcess {
    fn drop(&mut self) {
        self.end_group();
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
    read_in(
        body,
        chat_runtimes,
        std::env::var(crate::person_home::VARIABLE).ok().as_deref(),
        person_launch::search_path().as_deref(),
    )
    .await
}

async fn read_in(
    body: Value,
    chat_runtimes: &StructuredProviderRuntimeRegistry,
    home: Option<&str>,
    path: Option<&OsStr>,
) -> Result<Value, BackendDispatchError> {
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
    let home = home.ok_or("provider_catalog_home_unavailable")?;
    let home_path = Path::new(home);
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
                home_path
                    .join(".dure/accounts")
                    .join(&profile.profile_directory_name),
            )
        })
        .transpose()?;
    // Read-only resolution: never register, prepare, or copy credential state to probe it.
    let environment = dure_provider_profile::managed_provider_state_environment(
        &request.provider_id,
        home,
        request
            .credential_profile
            .as_ref()
            .map(|profile| profile.reference_id.as_str()),
        directory.as_ref().and_then(|path| path.to_str()),
    )
    .map_err(|_| "provider_catalog_credential_invalid")?;
    let deadline = tokio::time::Instant::now() + CATALOG_TIMEOUT;
    let workspace = tempfile::tempdir().map_err(|_| "provider_catalog_workspace_unavailable")?;
    let executable = if matches!(source, CatalogSource::GrokAcp) {
        let executable =
            grok::select_program(home_path, workspace.path(), path, &environment, deadline).await?;
        grok::require_login_file(home_path)?;
        executable
    } else {
        // The adapter table names each provider's program; Antigravity's is `agy`.
        let program = dure_provider_adapter::native_provider_preflight_plan(&provider)
            .ok_or("provider_catalog_request_invalid")?
            .executable;
        resolve_on_path(&program, path)?
    };
    let (program, script) =
        starting(&executable, path).map_err(|_| "provider_catalog_unavailable")?;
    let mut command = Command::new(program);
    command
        .args(script)
        .current_dir(workspace.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    crate::provider_executable::apply_provider_environment(&mut command, &environment);
    if matches!(source, CatalogSource::GrokAcp) {
        grok::apply_environment(&mut command, home_path, path);
    }
    // A listing for a Dure account reads that account's models.
    crate::provider_account_process::apply_account_invocation(
        &mut command,
        provider.as_str(),
        &environment,
    );
    command.args(source.arguments());
    person_launch::restore(command.as_std_mut());
    let mut process =
        CatalogProcess::spawn(&mut command).map_err(|_| "provider_catalog_spawn_failed")?;
    let stdin = process
        .child
        .stdin
        .take()
        .ok_or("provider_catalog_pipe_unavailable")?;
    let stdout = process
        .child
        .stdout
        .take()
        .ok_or("provider_catalog_pipe_unavailable")?;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    let result = tokio::time::timeout(remaining, async {
        let models = discover(source, stdin, stdout).await?;
        if matches!(source, CatalogSource::Listing { .. })
            && !process
                .child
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
    process.terminate_group().await;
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
    let mut initialized = false;
    if matches!(source, CatalogSource::CodexAppServer) {
        send(
            &mut stdin,
            json!({"id": 1, "method": "initialize", "params": {
                "clientInfo": {"name": "dure-model-discovery", "version": "1"},
                "capabilities": {"experimentalApi": true}
            }}),
        )
        .await?;
    } else if matches!(source, CatalogSource::GrokAcp) {
        send(&mut stdin, grok::initialize_request()).await?;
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
        if matches!(source, CatalogSource::GrokAcp) {
            if !response.is_object() {
                return Err("provider_catalog_protocol_invalid");
            }
            // Ignore JSON-RPC notifications and server-to-client requests so
            // their `id` can never collide with our handshake responses.
            if response.get("method").is_some() {
                continue;
            }
            let has_error = response.get("error").is_some_and(|error| !error.is_null());
            if response["id"] == 1 {
                if initialized {
                    return Err("provider_catalog_protocol_invalid");
                }
                if has_error {
                    return Err("provider_catalog_initialize_failed");
                }
                initialized = true;
                send(&mut stdin, grok::list_models_request()).await?;
            } else if response["id"] == 2 {
                if !initialized {
                    return Err("provider_catalog_protocol_invalid");
                }
                if has_error {
                    return Err("provider_catalog_unavailable");
                }
                return grok::parse_models_list(&response["result"]);
            }
            continue;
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
        let mut child = Command::new(crate::fixture_programs::shell())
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

    #[tokio::test]
    async fn grok_acp_reads_models_and_efforts_and_refuses_unreadable_lines() {
        let models = fixture("grok", r#"
            read -r init
            case "$init" in *'"method":"initialize"'*) ;; *) exit 1;; esac
            printf '%s\n' '{"jsonrpc":"2.0","method":"_x.ai/models/update","params":{}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
            read -r list
            case "$list" in *'"method":"_x.ai/models/list"'*) ;; *) exit 2;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"result":{"currentModelId":"grok-4.6","availableModels":[{"modelId":"grok-4.6","name":"Grok 4.6","_meta":{"supportsReasoningEffort":true,"reasoningEfforts":[{"id":"xhigh","value":"xhigh"},{"id":"high","value":"high"},{"id":"medium","value":"medium"},{"id":"low","value":"low"}]}},{"modelId":"composer-2.5","name":"Composer 2.5","_meta":{"supportsReasoningEffort":false}}]}}}'
        "#).await.unwrap();
        assert_eq!(
            models,
            vec![
                json!({
                    "value": "grok-4.6",
                    "displayName": "Grok 4.6",
                    "isDefault": true,
                    "supportsEffort": true,
                    "supportedEffortLevels": ["low", "medium", "high", "xhigh"],
                }),
                json!({
                    "value": "composer-2.5",
                    "displayName": "Composer 2.5",
                    "supportsEffort": false,
                    "supportedEffortLevels": [],
                }),
            ]
        );

        let error = fixture(
            "grok",
            r#"
            read -r init
            printf '%s\n' 'not-json-at-all'
        "#,
        )
        .await
        .unwrap_err();
        assert_eq!(error, "provider_catalog_protocol_invalid");

        let init_error = fixture(
            "grok",
            r#"
            read -r init
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"failed"}}'
        "#,
        )
        .await
        .unwrap_err();
        assert_eq!(init_error, "provider_catalog_initialize_failed");

        let list_error = fixture(
            "grok",
            r#"
            read -r init
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
            read -r list
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"failed"}}'
        "#,
        )
        .await
        .unwrap_err();
        assert_eq!(list_error, "provider_catalog_unavailable");

        // Non-object JSON lines are refused rather than silently skipped.
        for bad_line in ["null", "123", "[]", "\"banner\""] {
            let error = fixture(
                "grok",
                &format!("read -r init\nprintf '%s\\n' '{bad_line}'\n"),
            )
            .await
            .unwrap_err();
            assert_eq!(error, "provider_catalog_protocol_invalid", "{bad_line}");
        }

        // Server-to-client requests sharing id 1/2 are ignored; error:null is not an error.
        let with_server_request = fixture("grok", r#"
            read -r init
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"client/ping","params":{}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"error":null,"result":{"protocolVersion":1}}'
            read -r list
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"method":"client/ping","params":{}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":null,"result":{"result":{"currentModelId":"grok-4.6","availableModels":[{"modelId":"grok-4.6","name":"Grok 4.6","_meta":{"supportsReasoningEffort":false}}]}}}'
        "#).await.unwrap();
        assert_eq!(with_server_request.len(), 1);
        assert_eq!(with_server_request[0]["value"], "grok-4.6");

        // Out-of-order id:2 before initialize response is refused.
        let out_of_order = fixture(
            "grok",
            r#"
            read -r init
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"result":{"availableModels":[{"modelId":"grok-4.6","name":"Grok 4.6"}]}}}'
        "#,
        )
        .await
        .unwrap_err();
        assert_eq!(out_of_order, "provider_catalog_protocol_invalid");
    }

    #[tokio::test]
    async fn grok_lookup_failure_is_not_masked_as_unsupported_version() {
        let runtimes = StructuredProviderRuntimeRegistry::default();
        let home = tempfile::tempdir().unwrap();
        let error = read_in(
            json!({"schemaVersion": 1, "providerId": "grok"}),
            &runtimes,
            home.path().to_str(),
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "workflow_provider_unavailable");
        assert_eq!(
            error.details.unwrap()["reasonCode"],
            "provider_executable_path_missing"
        );
    }

    #[tokio::test]
    async fn grok_read_reuses_program_choice_bounds_and_single_entry() {
        use std::ffi::OsStr;

        const UNIFIED: &str = "grok 2.0.25 (d45bc0d81417, public 1.0.116) [unified]";
        const LEGACY_GROK: &str = "grok 1.0.116 (d45bc0d81417)";
        const LEGACY_CURSOR: &str = "2026.12.23-045d656";

        fn install(bin: &Path, name: &str, version: &str, log: &Path) {
            let script = format!(
                r#"#!/bin/sh
printf '%s %s auto=%s\n' "{name}" "$*" "${{GROK_DISABLE_AUTOUPDATER:-}}" >> "{log}"
if [ "$1" = "--version" ]; then
    printf '%s\n' "{version}"
    exit 0
fi
if [ "$1" = "agent" ] && [ "$2" = "--no-leader" ] && [ "$3" = "stdio" ]; then
    read -r init
    printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'
    read -r list
    printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"result":{{"currentModelId":"grok-4.6","availableModels":[{{"modelId":"grok-4.6","name":"Grok 4.6","_meta":{{"supportsReasoningEffort":true,"reasoningEfforts":[{{"value":"high"}},{{"value":"low"}}]}}}},{{"modelId":"grok-4.5","name":"Grok 4.5","_meta":{{"supportsReasoningEffort":false}}}}]}}}}}}'
    exit 0
fi
exit 9
"#,
                log = log.display(),
            );
            crate::fixture_executable::write_fixture_executable(
                bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
                &script,
            );
        }

        let runtimes = StructuredProviderRuntimeRegistry::default();
        let request = |provider_id: &str| json!({"schemaVersion": 1, "providerId": provider_id});

        // 1. Neither executable installed: unavailable, no change for people without it.
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let path = std::env::join_paths([&bin, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
        let missing = read_in(
            request("grok"),
            &runtimes,
            home.path().to_str(),
            Some(OsStr::new(&path)),
        )
        .await
        .unwrap_err();
        assert_eq!(missing.code, "workflow_provider_unavailable");

        // 2. Legacy grok + legacy cursor-agent: version unsupported, never invokes agent stdio.
        let log = home.path().join("calls.log");
        install(&bin, "grok", LEGACY_GROK, &log);
        install(&bin, "cursor-agent", LEGACY_CURSOR, &log);
        let older = read_in(
            request("grok"),
            &runtimes,
            home.path().to_str(),
            Some(OsStr::new(&path)),
        )
        .await
        .unwrap_err();
        assert_eq!(older.code, "provider_catalog_version_unsupported");
        let recorded = std::fs::read_to_string(&log).unwrap();
        assert!(
            !recorded.contains("agent --no-leader stdio"),
            "older programs must never be asked to list models: {recorded}"
        );

        // 3. Legacy grok + unified cursor-agent, signed out: refuses without starting agent stdio.
        std::fs::remove_file(&log).unwrap();
        install(&bin, "cursor-agent", UNIFIED, &log);
        let signed_out = read_in(
            request("grok"),
            &runtimes,
            home.path().to_str(),
            Some(OsStr::new(&path)),
        )
        .await
        .unwrap_err();
        assert_eq!(signed_out.code, "provider_catalog_not_signed_in");
        let recorded = std::fs::read_to_string(&log).unwrap();
        assert!(!recorded.contains("agent --no-leader stdio"), "{recorded}");

        // 4. Legacy grok + unified cursor-agent, signed in: falls back to cursor-agent 2.x.
        std::fs::create_dir(home.path().join(".grok")).unwrap();
        std::fs::write(home.path().join(".grok/auth.json"), b"{}").unwrap();
        std::fs::remove_file(&log).unwrap();
        let fallback = read_in(
            request("grok"),
            &runtimes,
            home.path().to_str(),
            Some(OsStr::new(&path)),
        )
        .await
        .unwrap();
        assert_eq!(
            fallback["models"],
            json!([
                {
                    "value": "grok-4.6",
                    "displayName": "Grok 4.6",
                    "isDefault": true,
                    "supportsEffort": true,
                    "supportedEffortLevels": ["low", "high"],
                },
                {
                    "value": "grok-4.5",
                    "displayName": "Grok 4.5",
                    "supportsEffort": false,
                    "supportedEffortLevels": [],
                },
            ])
        );
        let recorded = std::fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("cursor-agent agent --no-leader stdio auto=1"));

        // 5. Both grok and cursor-agent unified: uses grok alone, never asks cursor-agent.
        std::fs::remove_file(&log).unwrap();
        install(&bin, "grok", UNIFIED, &log);
        let unified = read_in(
            request("grok"),
            &runtimes,
            home.path().to_str(),
            Some(OsStr::new(&path)),
        )
        .await
        .unwrap();
        assert_eq!(unified["models"].as_array().unwrap().len(), 2);
        let recorded = std::fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("grok agent --no-leader stdio auto=1"));
        assert!(!recorded.contains("cursor-agent"), "{recorded}");

        // 6. `cursor` is not a second catalog entry.
        let cursor = read_in(
            request("cursor"),
            &runtimes,
            home.path().to_str(),
            Some(OsStr::new(&path)),
        )
        .await
        .unwrap();
        assert_eq!(cursor, json!({"schemaVersion": 1, "models": []}));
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
