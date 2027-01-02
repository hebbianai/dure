//! Backend owner for per-project redaction profiles and text redaction (#5696).
//!
//! Serves three operations under the single capability `project_redaction.v1`:
//! - `project_redaction.get`: safe metadata summary for one project (never
//!   returns stored secret values).
//! - `project_redaction.update`: add/update a pattern or named secret, remove
//!   one rule, or clear the project's profile. Invalidates cached clean cloud
//!   task checks immediately.
//! - `project_redaction.apply`: redact text using Dure's built-in private-detail
//!   and secret matchers plus the optional project redaction profile.

use std::fmt;

use dure_app::{
    MAX_PROJECT_REDACTION_INPUT_BYTES_V1, PROJECT_REDACTION_SCHEMA_VERSION_V1,
    PROJECT_REDACTION_UNREADABLE_CODE_V1, ProjectIdV1, ProjectRedactionPatternKindV1,
    ProjectRedactionPatternV1, ProjectRedactionProfileV1, ProjectRedactionSecretV1,
};
use dure_provider_profile::{
    ProjectRedactionStorageErrorV1, clear_project_redaction, read_project_redaction,
    write_project_redaction,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_process;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::private_details::{Facts, redact_text};
use crate::{BackendDispatchError, ServiceState, now_ms, projects_catalog_before_effects};

pub(crate) const GET: &str = "project_redaction.get";
pub(crate) const UPDATE: &str = "project_redaction.update";
pub(crate) const APPLY: &str = "project_redaction.apply";

const INVALID: &str = "project_redaction_request_invalid";
const NOT_WRITTEN: &str = "project_redaction_not_written";
const PERSON_ONLY: &str = "project_redaction_person_only";
const BUILTIN_KINDS: &[&str] = &["home_path", "email", "login", "private_host", "secret"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetBody {
    schema_version: u16,
    project_id: ProjectIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateBody {
    schema_version: u16,
    project_id: ProjectIdV1,
    action: UpdateAction,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum UpdateAction {
    #[serde(rename_all = "camelCase")]
    AddPattern {
        name: String,
        pattern_kind: ProjectRedactionPatternKindV1,
        pattern: String,
        #[serde(default)]
        case_sensitive: Option<bool>,
        #[serde(default)]
        replacement: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    AddSecret {
        name: String,
        value: String,
        #[serde(default)]
        replacement: Option<String>,
    },
    Remove {
        name: String,
    },
    Clear,
}

// Never expose secret values if an update request is formatted in diagnostics.
impl fmt::Debug for UpdateBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateBody")
            .field("schema_version", &self.schema_version)
            .field("project_id", &self.project_id)
            .field("action", &"[redacted]")
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyBody {
    schema_version: u16,
    #[serde(default)]
    project_id: Option<ProjectIdV1>,
    text: String,
}

impl fmt::Debug for ApplyBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApplyBody")
            .field("schema_version", &self.schema_version)
            .field("project_id", &self.project_id)
            .field("text_len", &self.text.len())
            .finish()
    }
}

fn parse<T: for<'de> Deserialize<'de>>(
    body: &Value,
    version: impl FnOnce(&T) -> u16,
) -> Result<T, BackendDispatchError> {
    let parsed: T = serde_json::from_value(body.clone())
        .map_err(|_| BackendDispatchError::terminal(INVALID))?;
    if version(&parsed) != PROJECT_REDACTION_SCHEMA_VERSION_V1 {
        return Err(BackendDispatchError::terminal(INVALID));
    }
    Ok(parsed)
}

pub(crate) fn unreadable_error(
    project_id: &ProjectIdV1,
    _error: &ProjectRedactionStorageErrorV1,
) -> BackendDispatchError {
    BackendDispatchError::retry_same(
        PROJECT_REDACTION_UNREADABLE_CODE_V1,
        &format!(
            "Could not read the redaction profile for project '{}'. Fix or clear the profile before sharing or sending tasks to the cloud.",
            project_id.as_str()
        ),
    )
}

fn person_only_error() -> BackendDispatchError {
    BackendDispatchError::terminal(PERSON_ONLY).with_message(
        "Only a person outside an agent session can change a project's redaction profile.",
    )
}

async fn authorize_person_mutation(
    state: &ServiceState,
    peer: Option<&agent_process::Peer>,
    caller: Option<&CallerAgentClaimV1>,
) -> Result<(), BackendDispatchError> {
    if caller.is_some() {
        return Err(person_only_error());
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let Some(peer) = peer else {
            return Err(person_only_error());
        };
        match agent_process::checked_caller(state, peer).await {
            Ok(None) => Ok(()),
            Ok(Some(_)) | Err(_) => Err(person_only_error()),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        if let Some(peer) = peer {
            match agent_process::checked_caller(state, peer).await {
                Ok(None) => Ok(()),
                Ok(Some(_)) | Err(_) => Err(person_only_error()),
            }
        } else {
            Ok(())
        }
    }
}

pub(crate) fn read_profile(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectRedactionProfileV1>, BackendDispatchError> {
    read_project_redaction(&state.home, project_id)
        .map_err(|error| unreadable_error(project_id, &error))
}

fn validation_error(code: &str) -> BackendDispatchError {
    let message = match code {
        "invalid_rule_name" => {
            "Rule name must be 1 to 64 ASCII letters, digits, '.', '_' or '-', starting with a letter or digit."
        }
        "invalid_pattern" => {
            "Pattern must be 1 to 256 bytes on one line without control characters or redaction markers."
        }
        "pattern_too_short" => {
            "Pattern must contain at least 3 literal characters so it does not mask ordinary text."
        }
        "wildcard_contains_whitespace" => {
            "Wildcard patterns cannot contain whitespace; use a literal pattern for phrases with spaces."
        }
        "wildcard_missing_operator" => {
            "Wildcard patterns must contain '*' or '?'; use a literal pattern for exact text."
        }
        "invalid_replacement" => {
            "Replacement must be 1 to 64 non-empty bytes on one line without control characters or leading/trailing spaces."
        }
        "replacement_matches_pattern" => "Replacement text cannot match its own pattern.",
        "replacement_contains_secret" => {
            "Replacement text cannot contain the secret value or look like a credential."
        }
        "secret_too_short" => "Named secret value must be at least 4 bytes.",
        "invalid_secret_value" => {
            "Named secret value must be 4 to 4096 non-whitespace bytes without NUL or redaction markers."
        }
        "rule_name_used_by_secret" => {
            "A named secret already uses this rule name. Remove it first or choose another name."
        }
        "rule_name_used_by_pattern" => {
            "A pattern already uses this rule name. Remove it first or choose another name."
        }
        "too_many_patterns" => "A project redaction profile holds at most 128 patterns.",
        "too_many_secrets" => "A project redaction profile holds at most 128 named secrets.",
        _ => "Invalid project redaction rule.",
    };
    BackendDispatchError::terminal(INVALID).with_message(message)
}

async fn validate_custom_replacement(
    state: &ServiceState,
    replacement: Option<&str>,
) -> Result<(), BackendDispatchError> {
    if let Some(custom) = replacement {
        let facts = Facts::read(state).await;
        if redact_text(custom, &facts, None).counts.total() > 0 {
            return Err(validation_error("replacement_contains_secret"));
        }
    }
    Ok(())
}

pub(crate) async fn get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let body: GetBody = parse(body, |b: &GetBody| b.schema_version)?;
    let profile = read_profile(state, &body.project_id)?;
    Ok(json!({
        "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
        "projectId": body.project_id,
        "configured": profile.is_some(),
        "profile": profile.as_ref().map(ProjectRedactionProfileV1::summary),
        "builtins": BUILTIN_KINDS,
    }))
}

pub(crate) async fn update(
    state: &ServiceState,
    body: &Value,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    let body: UpdateBody = parse(body, |b: &UpdateBody| b.schema_version)?;
    authorize_person_mutation(state, peer, body.caller.as_ref()).await?;
    let _guard = state.project_redaction_lock.lock().await;

    match body.action {
        UpdateAction::Clear => {
            let cleared =
                clear_project_redaction(&state.home, &body.project_id).map_err(|error| {
                    BackendDispatchError::from(NOT_WRITTEN).with_message(&error.to_string())
                })?;
            state.cloud_tasks.forget();
            Ok(json!({
                "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
                "projectId": body.project_id,
                "configured": false,
                "cleared": cleared,
                "profile": Value::Null,
                "builtins": BUILTIN_KINDS,
            }))
        }
        UpdateAction::Remove { name } => {
            dure_app::validate_rule_name(&name).map_err(validation_error)?;
            let now = now_ms().map_err(|_| "project_redaction_clock_unavailable")?;
            let Some(mut profile) = read_profile(state, &body.project_id)? else {
                return Ok(json!({
                    "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
                    "projectId": body.project_id,
                    "configured": false,
                    "removed": false,
                    "profile": Value::Null,
                    "builtins": BUILTIN_KINDS,
                }));
            };
            let removed = profile.remove_rule(&name, now);
            if removed {
                if profile.is_empty() {
                    clear_project_redaction(&state.home, &body.project_id).map_err(|error| {
                        BackendDispatchError::from(NOT_WRITTEN).with_message(&error.to_string())
                    })?;
                    state.cloud_tasks.forget();
                    return Ok(json!({
                        "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
                        "projectId": body.project_id,
                        "configured": false,
                        "removed": true,
                        "profile": Value::Null,
                        "builtins": BUILTIN_KINDS,
                    }));
                }
                write_project_redaction(&state.home, &profile).map_err(|error| {
                    BackendDispatchError::from(NOT_WRITTEN).with_message(&error.to_string())
                })?;
                state.cloud_tasks.forget();
            }
            Ok(json!({
                "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
                "projectId": body.project_id,
                "configured": true,
                "removed": removed,
                "profile": profile.summary(),
                "builtins": BUILTIN_KINDS,
            }))
        }
        UpdateAction::AddPattern {
            name,
            pattern_kind,
            pattern,
            case_sensitive,
            replacement,
        } => {
            ensure_registered_project(state, &body.project_id).await?;
            validate_custom_replacement(state, replacement.as_deref()).await?;
            let now = now_ms().map_err(|_| "project_redaction_clock_unavailable")?;
            let mut profile = read_profile(state, &body.project_id)?
                .unwrap_or_else(|| ProjectRedactionProfileV1::empty(body.project_id.clone(), now));
            let case_sensitive = case_sensitive.unwrap_or(matches!(
                pattern_kind,
                ProjectRedactionPatternKindV1::Literal
            ));
            profile
                .upsert_pattern(
                    ProjectRedactionPatternV1 {
                        name,
                        kind: pattern_kind,
                        pattern,
                        case_sensitive,
                        replacement,
                    },
                    now,
                )
                .map_err(validation_error)?;
            write_project_redaction(&state.home, &profile).map_err(|error| {
                BackendDispatchError::from(NOT_WRITTEN).with_message(&error.to_string())
            })?;
            state.cloud_tasks.forget();
            Ok(json!({
                "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
                "projectId": body.project_id,
                "configured": true,
                "profile": profile.summary(),
                "builtins": BUILTIN_KINDS,
            }))
        }
        UpdateAction::AddSecret {
            name,
            value,
            replacement,
        } => {
            ensure_registered_project(state, &body.project_id).await?;
            validate_custom_replacement(state, replacement.as_deref()).await?;
            let now = now_ms().map_err(|_| "project_redaction_clock_unavailable")?;
            let mut profile = read_profile(state, &body.project_id)?
                .unwrap_or_else(|| ProjectRedactionProfileV1::empty(body.project_id.clone(), now));
            profile
                .upsert_secret(
                    ProjectRedactionSecretV1 {
                        name,
                        value,
                        replacement,
                        updated_at_ms: now,
                    },
                    now,
                )
                .map_err(validation_error)?;
            write_project_redaction(&state.home, &profile).map_err(|error| {
                BackendDispatchError::from(NOT_WRITTEN).with_message(&error.to_string())
            })?;
            state.cloud_tasks.forget();
            Ok(json!({
                "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
                "projectId": body.project_id,
                "configured": true,
                "profile": profile.summary(),
                "builtins": BUILTIN_KINDS,
            }))
        }
    }
}

async fn ensure_registered_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<(), BackendDispatchError> {
    let catalog = projects_catalog_before_effects(state).await?;
    if catalog.project(project_id.as_str()).is_none() {
        return Err(BackendDispatchError::terminal("backend_project_unknown")
            .with_message(&format!(
                "Project '{}' is not registered on this backend. Register it with `dure projects register` first.",
                project_id.as_str()
            )));
    }
    Ok(())
}

pub(crate) async fn apply(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: ApplyBody = parse(body, |b: &ApplyBody| b.schema_version)?;
    if body.text.len() > MAX_PROJECT_REDACTION_INPUT_BYTES_V1 {
        return Err(BackendDispatchError::terminal(INVALID)
            .with_message("Input text exceeds the 192 KiB per-request redaction limit."));
    }
    let profile = match &body.project_id {
        Some(project_id) => {
            let loaded = read_profile(state, project_id)?;
            if loaded.is_none() {
                ensure_registered_project(state, project_id).await?;
            }
            loaded
        }
        None => None,
    };
    let facts = Facts::read(state).await;
    let redacted = redact_text(&body.text, &facts, profile.as_ref());
    let mut answer = json!({
        "schemaVersion": PROJECT_REDACTION_SCHEMA_VERSION_V1,
        "text": redacted.text,
        "redactedCount": redacted.counts.total(),
        "counts": redacted.counts,
        "rules": redacted.rules,
    });
    if let Some(project_id) = body.project_id {
        answer["projectId"] = json!(project_id);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use dure_app::{PROJECT_REDACTION_CAPABILITY_V1, PROJECT_REDACTION_UNREADABLE_CODE_V1};
    use dure_provider_profile::project_redaction_path;
    use serde_json::json;

    use super::*;
    use crate::service_fixture::{
        fixture, make_fixture_mutation_authority, request_over_test_connection,
    };

    async fn setup() -> (tempfile::TempDir, Arc<ServiceState>) {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        state.home = dunce::canonicalize(root.path()).unwrap();
        let state = Arc::new(state);
        register_project(&state, root.path(), "proj-alpha").await;
        (root, state)
    }

    async fn register_project(state: &Arc<ServiceState>, root: &Path, id: &str) {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        let res = request_over_test_connection(
            Arc::clone(state),
            "projects.register",
            "projects.register",
            json!({
                "schemaVersion": 1,
                "projectId": id,
                "displayName": id,
                "root": dir.to_str().unwrap(),
            }),
        )
        .await;
        assert_eq!(res["kind"], "dure.backend.response", "{res}");
    }

    async fn rpc(state: &Arc<ServiceState>, op: &str, body: Value) -> Value {
        request_over_test_connection(Arc::clone(state), op, PROJECT_REDACTION_CAPABILITY_V1, body)
            .await
    }

    #[tokio::test]
    async fn profile_lifecycle_apply_never_exposes_secrets_and_is_idempotent() {
        let (_root, state) = setup().await;

        // Unconfigured initially.
        let got = rpc(
            &state,
            GET,
            json!({ "schemaVersion": 1, "projectId": "proj-alpha" }),
        )
        .await;
        assert_eq!(got["kind"], "dure.backend.response", "{got}");
        assert_eq!(got["result"]["configured"], false);
        assert!(got["result"]["profile"].is_null());

        // Refuses adding a rule to an unregistered project.
        let missing = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "no-such-proj",
                "action": {
                    "kind": "add_pattern",
                    "name": "corp",
                    "patternKind": "wildcard",
                    "pattern": "*.corp.example"
                }
            }),
        )
        .await;
        assert_eq!(missing["kind"], "dure.backend.error", "{missing}");
        assert_eq!(missing["error"]["code"], "backend_project_unknown");

        // Add wildcard pattern and named secret.
        let added_pat = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": "corp-host",
                    "patternKind": "wildcard",
                    "pattern": "*.corp.example"
                }
            }),
        )
        .await;
        assert_eq!(added_pat["kind"], "dure.backend.response", "{added_pat}");
        assert_eq!(added_pat["result"]["configured"], true);

        let secret_val = "live-secret-token-987654321";
        let added_sec = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_secret",
                    "name": "deploy-key",
                    "value": secret_val
                }
            }),
        )
        .await;
        assert_eq!(added_sec["kind"], "dure.backend.response", "{added_sec}");
        let serialized_update = serde_json::to_string(&added_sec).unwrap();
        assert!(
            !serialized_update.contains(secret_val),
            "{serialized_update}"
        );
        assert_eq!(
            added_sec["result"]["profile"]["secrets"][0]["valueLength"],
            secret_val.len()
        );

        // `get` returns metadata only.
        let shown = rpc(
            &state,
            GET,
            json!({ "schemaVersion": 1, "projectId": "proj-alpha" }),
        )
        .await;
        let serialized_get = serde_json::to_string(&shown).unwrap();
        assert!(!serialized_get.contains(secret_val), "{serialized_get}");
        assert_eq!(
            shown["result"]["profile"]["patterns"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            shown["result"]["profile"]["secrets"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // `apply` masks project rules + built-ins (home, email, private IP, key).
        let input = format!(
            "ssh db-1.corp.example from /Users/lunarbird/repo\n\
             mail alice@bird.dev IP 10.42.1.5 secret {secret_val} key ghp_12345678901234567890"
        );
        let applied = rpc(
            &state,
            APPLY,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "text": input
            }),
        )
        .await;
        assert_eq!(applied["kind"], "dure.backend.response", "{applied}");
        let out = applied["result"]["text"].as_str().unwrap();
        for leaked in [
            "db-1.corp.example",
            "/Users/lunarbird/repo",
            "alice@bird.dev",
            "10.42.1.5",
            secret_val,
            "ghp_12345678901234567890",
        ] {
            assert!(!out.contains(leaked), "leaked {leaked:?} in {out}");
        }
        assert!(out.contains("[redacted:corp-host]"), "{out}");
        assert!(out.contains("[redacted:deploy-key]"), "{out}");
        assert!(out.contains("[redacted:home-path]"), "{out}");
        assert!(out.contains("[redacted:email]"), "{out}");
        assert!(out.contains("[redacted:host]"), "{out}");
        assert_eq!(
            applied["result"]["rules"],
            json!(["corp-host", "deploy-key"])
        );

        // Re-applying is idempotent.
        let again = rpc(
            &state,
            APPLY,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "text": out
            }),
        )
        .await;
        assert_eq!(again["result"]["text"], out);
        assert_eq!(again["result"]["redactedCount"], 0);

        // Removing both rules removes the profile file cleanly.
        let rm1 = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "remove", "name": "corp-host" }
            }),
        )
        .await;
        assert_eq!(rm1["result"]["removed"], true);
        assert_eq!(rm1["result"]["configured"], true);

        let rm2 = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "remove", "name": "deploy-key" }
            }),
        )
        .await;
        assert_eq!(rm2["result"]["removed"], true);
        assert_eq!(rm2["result"]["configured"], false);
        assert!(rm2["result"]["profile"].is_null());
    }

    #[tokio::test]
    async fn cloud_check_enforces_profile_invalidates_clean_cache_and_fails_closed_when_corrupt() {
        let (_root, state) = setup().await;
        let catalog = crate::projects_catalog_before_effects(&state)
            .await
            .unwrap();
        let project = catalog.project("proj-alpha").unwrap();
        let prompt = "Please inspect db-01.corp.example";

        // Initially clean -> cached in `state.cloud_tasks`.
        let initial = crate::cloud_task::first_check(&state, Some(&project), "codex", prompt)
            .await
            .unwrap();
        assert!(initial.is_empty());

        // Adding a matching project rule invalidates the clean cache immediately.
        let added = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": "corp",
                    "patternKind": "wildcard",
                    "pattern": "*.corp.example"
                }
            }),
        )
        .await;
        assert_eq!(added["kind"], "dure.backend.response", "{added}");

        let blocked =
            crate::cloud_task::before_note(&state, &project, false, "codex", prompt, None).await;
        let err = blocked.err().expect("project rule must refuse cloud start");
        assert_eq!(err.code, crate::cloud_task::CODE);
        assert!(
            err.message.contains("project redaction match"),
            "{}",
            err.message
        );

        // Corrupting the profile on disk fails closed for apply, get, and cloud checks.
        let pid = ProjectIdV1::new("proj-alpha").unwrap();
        let path = project_redaction_path(&state.home, &pid);
        fs::write(&path, b"{corrupt").unwrap();

        let apply_err = rpc(
            &state,
            APPLY,
            json!({ "schemaVersion": 1, "projectId": "proj-alpha", "text": "hello" }),
        )
        .await;
        assert_eq!(apply_err["kind"], "dure.backend.error", "{apply_err}");
        assert_eq!(
            apply_err["error"]["code"],
            PROJECT_REDACTION_UNREADABLE_CODE_V1
        );

        let cloud_err =
            crate::cloud_task::before_note(&state, &project, false, "codex", "clean text", None)
                .await
                .err()
                .expect("corrupt profile must fail closed");
        assert_eq!(cloud_err.code, PROJECT_REDACTION_UNREADABLE_CODE_V1);

        // `clear` recovers even from a corrupt file without decoding it.
        let cleared = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "clear" }
            }),
        )
        .await;
        assert_eq!(cleared["kind"], "dure.backend.response", "{cleared}");
        assert_eq!(cleared["result"]["cleared"], true);
        assert!(
            crate::cloud_task::first_check(&state, Some(&project), "codex", prompt)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn update_refuses_agent_descendant_and_apply_refuses_unknown_project() {
        let (_root, state) = setup().await;

        // `apply` with an unregistered project ID fails closed instead of
        // silently falling back to built-in rules only.
        let unknown = rpc(
            &state,
            APPLY,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-typo-missing",
                "text": "hello"
            }),
        )
        .await;
        assert_eq!(unknown["kind"], "dure.backend.error", "{unknown}");
        assert_eq!(unknown["error"]["code"], "backend_project_unknown");

        // Custom replacement that matches a built-in email/private host is rejected.
        let bad_rep = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": "corp",
                    "patternKind": "literal",
                    "pattern": "acme",
                    "replacement": "leak@bird.dev"
                }
            }),
        )
        .await;
        assert_eq!(bad_rep["kind"], "dure.backend.error", "{bad_rep}");
        assert_eq!(bad_rep["error"]["code"], INVALID);

        // Backend enforces person-only mutation even when the caller omits all
        // Dure env vars: a peer descending from a live agent host is refused.
        let me = std::process::id();
        let host_pid = me.saturating_add(90_000);
        {
            let mut secrets_test = state.phone_hub.secrets.test();
            secrets_test.roots.insert(
                "agent-0123456789abcdef0123456789abcdef".into(),
                hmux_client::ProcessDescriptor {
                    process_id: host_pid,
                    start_marker: "start".into(),
                },
            );
            secrets_test.parents = Some(std::collections::HashMap::from([(me, host_pid)]));
        }
        let refused = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "clear" }
            }),
        )
        .await;
        assert_eq!(refused["kind"], "dure.backend.error", "{refused}");
        assert_eq!(refused["error"]["code"], PERSON_ONLY);
    }
}
