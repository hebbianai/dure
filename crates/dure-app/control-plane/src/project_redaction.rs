//! Backend owner for per-project redaction profiles and text redaction (#5696).
//!
//! Serves three operations under the single capability `project_redaction.v1`:
//! - `project_redaction.get`: read a project's pattern profile.
//! - `project_redaction.update`: add/replace a pattern, remove one rule, or
//!   clear the project's profile. Agents may add a pattern under a new name;
//!   replacing, removing, or clearing requires a person. Invalidates cached
//!   clean cloud task checks immediately.
//! - `project_redaction.apply`: redact text using Dure's built-in private-detail
//!   and secret matchers plus the optional project redaction profile.

use std::fmt;

use dure_app::{
    MAX_PROJECT_REDACTION_INPUT_BYTES_V1, PROJECT_REDACTION_SCHEMA_VERSION_V1,
    PROJECT_REDACTION_UNREADABLE_CODE_V1, ProjectIdV1, ProjectRedactionPatternKindV1,
    ProjectRedactionPatternV1, ProjectRedactionProfileV1, ProjectRedactionRuleAuthorV1,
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
    Remove {
        name: String,
    },
    Clear,
}

// Never echo pattern text (which could be a rejected key) in diagnostics.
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

fn person_only_error(detail: &str) -> BackendDispatchError {
    BackendDispatchError::terminal(PERSON_ONLY).with_message(&format!(
        "{detail} Run this from a plain terminal pane in Dure (not an agent session)."
    ))
}

/// How the transport observed the process calling `project_redaction.update`.
#[derive(Clone, Copy)]
pub(crate) enum CallerPeer<'a> {
    /// OS verified the exact process on a single-request local socket (macOS/Linux).
    Verified(&'a agent_process::Peer),
    /// OS can name local socket peers, but this request lacked a verified
    /// single-request peer (persistent connection or peer changed): fail closed
    /// as `Agent`.
    #[cfg(any(test, target_os = "macos", target_os = "linux"))]
    Unverified,
    /// Platform cannot name local socket peers (Windows): go by `caller` claim.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Unavailable,
}

impl<'a> CallerPeer<'a> {
    pub(crate) fn from_socket(peer: Option<&'a agent_process::Peer>) -> Self {
        match peer {
            Some(peer) => Self::Verified(peer),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            None => Self::Unverified,
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            None => Self::Unavailable,
        }
    }
}

/// Identifies whether the caller is a person or an agent.
///
/// - If the caller claims to be an agent (`caller` present), returns `Agent`.
/// - On macOS and Linux local sockets where kernel peer credentials exist,
///   a missing/unverified peer (`CallerPeer::Unverified`) fails closed as
///   `Agent`, and a verified peer walks the process tree against live agent
///   hosts and non-shell (or agent-bound) Hmux sessions so an agent cannot
///   bypass the check by clearing env vars while a person in a plain Dure
///   terminal pane is still recognized as `Person`.
/// - On Windows (`CallerPeer::Unavailable`), goes by what the caller claims
///   (`caller: None` -> `Person`).
async fn identify_caller_author(
    state: &ServiceState,
    peer: CallerPeer<'_>,
    caller: Option<&CallerAgentClaimV1>,
) -> ProjectRedactionRuleAuthorV1 {
    if caller.is_some() {
        return ProjectRedactionRuleAuthorV1::Agent;
    }
    match peer {
        CallerPeer::Verified(peer) => {
            match agent_process::is_live_agent_descendant_excluding_plain_shell(state, &peer.0)
                .await
            {
                Ok(false) => ProjectRedactionRuleAuthorV1::Person,
                Ok(true) | Err(_) => ProjectRedactionRuleAuthorV1::Agent,
            }
        }
        #[cfg(any(test, target_os = "macos", target_os = "linux"))]
        CallerPeer::Unverified => ProjectRedactionRuleAuthorV1::Agent,
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        CallerPeer::Unavailable => ProjectRedactionRuleAuthorV1::Person,
    }
}

pub(crate) fn read_profile(
    home: &std::path::Path,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectRedactionProfileV1>, BackendDispatchError> {
    read_project_redaction(home, project_id).map_err(|error| unreadable_error(project_id, &error))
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
        "pattern_looks_like_secret" => {
            "Pattern looks like a key, token, or password. Redaction patterns are stored readable and are not for secrets; Dure's built-in rules already mask known keys and tokens."
        }
        "rule_name_looks_like_secret" => {
            "Rule name looks like a key, token, or private detail. Choose a plain descriptive label."
        }
        "rule_name_matches_pattern" => "Rule name cannot match a pattern in this profile.",
        "invalid_replacement" => {
            "Replacement must be 1 to 64 non-empty bytes on one line without control characters or leading/trailing spaces."
        }
        "replacement_matches_pattern" => "Replacement text cannot match a pattern in this profile.",
        "replacement_contains_secret" => {
            "Replacement text cannot look like a private detail, key, or credential."
        }
        "too_many_patterns" => "A project redaction profile holds at most 128 patterns.",
        _ => "Invalid project redaction rule.",
    };
    BackendDispatchError::terminal(INVALID).with_message(message)
}

pub(crate) async fn get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let body: GetBody = parse(body, |b: &GetBody| b.schema_version)?;
    let profile = read_profile(&state.home, &body.project_id)?;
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
    peer: CallerPeer<'_>,
) -> Result<Value, BackendDispatchError> {
    let body: UpdateBody = parse(body, |b: &UpdateBody| b.schema_version)?;
    let author = identify_caller_author(state, peer, body.caller.as_ref()).await;
    let _guard = state.project_redaction_lock.lock().await;

    match body.action {
        UpdateAction::Clear => {
            if author != ProjectRedactionRuleAuthorV1::Person {
                return Err(person_only_error(
                    "Only a person can clear a project's redaction profile.",
                ));
            }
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
            if author != ProjectRedactionRuleAuthorV1::Person {
                return Err(person_only_error(
                    "Only a person can remove a rule from a project's redaction profile.",
                ));
            }
            dure_app::validate_rule_name(&name).map_err(validation_error)?;
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let Some(mut profile) = read_profile(&state.home, &body.project_id)? else {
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
            if author != ProjectRedactionRuleAuthorV1::Person && replacement.is_some() {
                return Err(person_only_error(
                    "Only a person can set a custom replacement for a redaction rule.",
                ));
            }
            // Neither rule names (printed in `[redacted:<name>]`) nor patterns
            // may hold known keys, tokens, or passwords; refuse without echoing.
            if !dure_team::redact::redact(&name).found.is_empty() {
                return Err(validation_error("rule_name_looks_like_secret"));
            }
            if !dure_team::redact::redact(&pattern).found.is_empty() {
                return Err(validation_error("pattern_looks_like_secret"));
            }
            let facts = Facts::read(&state.store, &state.agent_providers).await;
            if redact_text(&name, &facts, None).counts.total() > 0 {
                return Err(validation_error("rule_name_looks_like_secret"));
            }
            if let Some(custom) = replacement.as_deref()
                && redact_text(custom, &facts, None).counts.total() > 0
            {
                return Err(validation_error("replacement_contains_secret"));
            }
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let mut profile = read_profile(&state.home, &body.project_id)?
                .unwrap_or_else(|| ProjectRedactionProfileV1::empty(body.project_id.clone(), now));
            if profile.has_pattern(&name) && author != ProjectRedactionRuleAuthorV1::Person {
                return Err(person_only_error(
                    "An agent may add a pattern under a new name, but only a person can replace an existing rule.",
                ));
            }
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
                        added_by: Some(author),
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
        return Err(
            BackendDispatchError::terminal("backend_project_not_found").with_message(&format!(
                "Project '{}' is not registered on this backend. Register it with `dure projects register` first.",
                project_id.as_str()
            )),
        );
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
            let loaded = read_profile(&state.home, project_id)?;
            if loaded.is_none() {
                ensure_registered_project(state, project_id).await?;
            }
            loaded
        }
        None => None,
    };
    let facts = Facts::read(&state.store, &state.agent_providers).await;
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
    async fn profile_lifecycle_apply_records_author_and_is_idempotent() {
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
        assert_eq!(missing["error"]["code"], "backend_project_not_found");

        // Add wildcard pattern as a person -> addedBy = "person".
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
        assert_eq!(
            added_pat["result"]["profile"]["patterns"][0]["addedBy"],
            "person"
        );

        // `get` returns the stored pattern with its author.
        let shown = rpc(
            &state,
            GET,
            json!({ "schemaVersion": 1, "projectId": "proj-alpha" }),
        )
        .await;
        assert_eq!(
            shown["result"]["profile"]["patterns"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            shown["result"]["profile"]["patterns"][0]["addedBy"],
            "person"
        );

        // `apply` masks project rules + built-ins (home, email, private IP, key).
        let input = "ssh db-1.corp.example from /Users/lunarbird/repo\n\
             mail alice@bird.dev IP 10.42.1.5 key ghp_12345678901234567890";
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
            "ghp_12345678901234567890",
        ] {
            assert!(!out.contains(leaked), "leaked {leaked:?} in {out}");
        }
        assert!(out.contains("[redacted:corp-host]"), "{out}");
        assert!(out.contains("[redacted:home-path]"), "{out}");
        assert!(out.contains("[redacted:email]"), "{out}");
        assert!(out.contains("[redacted:host]"), "{out}");
        assert_eq!(applied["result"]["rules"], json!(["corp-host"]));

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

        // Removing the only rule removes the profile file cleanly.
        let rm = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "remove", "name": "corp-host" }
            }),
        )
        .await;
        assert_eq!(rm["result"]["removed"], true);
        assert_eq!(rm["result"]["configured"], false);
        assert!(rm["result"]["profile"].is_null());
    }

    #[tokio::test]
    async fn cloud_check_enforces_profile_invalidates_clean_cache_and_fails_closed_when_corrupt() {
        let (_root, state) = setup().await;
        let catalog = crate::projects_catalog_before_effects(&state)
            .await
            .unwrap();
        let project = catalog.project("proj-alpha").unwrap();
        let prompt = "Please inspect https://db-01.corp.example/login";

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
                    "name": "corp-url",
                    "patternKind": "wildcard",
                    "pattern": "https://*.corp.example"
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
    async fn agent_may_add_new_pattern_but_cannot_replace_remove_clear_and_keys_are_refused() {
        let (_root, state) = setup().await;

        // `apply` with an unregistered project ID fails closed.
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
        assert_eq!(unknown["error"]["code"], "backend_project_not_found");

        // `add_pattern` refuses a known key or token without printing it back.
        let secret_token = "ghp_123456789012345678901234567890123456";
        let secret_pat = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": "leaked-key",
                    "patternKind": "literal",
                    "pattern": secret_token
                }
            }),
        )
        .await;
        assert_eq!(secret_pat["kind"], "dure.backend.error", "{secret_pat}");
        assert_eq!(secret_pat["error"]["code"], INVALID);
        let serialized_err = serde_json::to_string(&secret_pat).unwrap();
        assert!(
            !serialized_err.contains(secret_token),
            "rejected token must never be echoed: {serialized_err}"
        );

        // Known token as rule name is also refused without echoing it back.
        let secret_name = "ghp_1234567890abcdef1234567890abcdef1234";
        let secret_name_res = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": secret_name,
                    "patternKind": "literal",
                    "pattern": "foo-value"
                }
            }),
        )
        .await;
        assert_eq!(
            secret_name_res["kind"], "dure.backend.error",
            "{secret_name_res}"
        );
        assert_eq!(secret_name_res["error"]["code"], INVALID);
        let serialized_name_err = serde_json::to_string(&secret_name_res).unwrap();
        assert!(
            !serialized_name_err.contains(secret_name),
            "rejected secret rule name must never be echoed: {serialized_name_err}"
        );

        // Person adds a baseline rule so we can test agent restrictions against it.
        let person_base = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": "customer",
                    "patternKind": "literal",
                    "pattern": "acme-corp",
                    "replacement": "[client]"
                }
            }),
        )
        .await;
        assert_eq!(
            person_base["kind"], "dure.backend.response",
            "{person_base}"
        );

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

        // Agent policy via explicit caller claim (applies on all platforms including Windows).
        let caller = json!({ "agentId": "agent-0123456789abcdef0123456789abcdef" });

        // Agent CANNOT set a custom replacement (prevents unmasking a rule).
        let agent_custom_rep = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "caller": caller,
                "action": {
                    "kind": "add_pattern",
                    "name": "aa",
                    "patternKind": "literal",
                    "pattern": "acme-corp",
                    "replacement": "acme corp"
                }
            }),
        )
        .await;
        assert_eq!(
            agent_custom_rep["kind"], "dure.backend.error",
            "{agent_custom_rep}"
        );
        assert_eq!(agent_custom_rep["error"]["code"], PERSON_ONLY);
        assert!(
            agent_custom_rep["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("plain terminal pane in Dure"),
            "{agent_custom_rep}"
        );

        // Agent CANNOT choose a rule name that matches an existing profile pattern.
        let agent_name_leak = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "caller": caller,
                "action": {
                    "kind": "add_pattern",
                    "name": "acme-corp-alias",
                    "patternKind": "literal",
                    "pattern": "unrelated-value"
                }
            }),
        )
        .await;
        assert_eq!(
            agent_name_leak["kind"], "dure.backend.error",
            "{agent_name_leak}"
        );
        assert_eq!(agent_name_leak["error"]["code"], INVALID);

        // Agent MAY add a pattern under a new name -> addedBy = "agent".
        let agent_added = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "caller": caller,
                "action": {
                    "kind": "add_pattern",
                    "name": "tenant-host",
                    "patternKind": "wildcard",
                    "pattern": "*.tenant.example"
                }
            }),
        )
        .await;
        assert_eq!(
            agent_added["kind"], "dure.backend.response",
            "{agent_added}"
        );
        let agent_pattern = agent_added["result"]["profile"]["patterns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "tenant-host")
            .unwrap();
        assert_eq!(agent_pattern["addedBy"], "agent");

        // Agent CANNOT replace an existing pattern (even differing only in case).
        let agent_replace = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "caller": caller,
                "action": {
                    "kind": "add_pattern",
                    "name": "TENANT-HOST",
                    "patternKind": "literal",
                    "pattern": "never-matches-xyz"
                }
            }),
        )
        .await;
        assert_eq!(
            agent_replace["kind"], "dure.backend.error",
            "{agent_replace}"
        );
        assert_eq!(agent_replace["error"]["code"], PERSON_ONLY);

        // Agent CANNOT remove or clear rules.
        let agent_rm = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "caller": caller,
                "action": { "kind": "remove", "name": "tenant-host" }
            }),
        )
        .await;
        assert_eq!(agent_rm["kind"], "dure.backend.error", "{agent_rm}");
        assert_eq!(agent_rm["error"]["code"], PERSON_ONLY);

        let agent_clear = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "caller": caller,
                "action": { "kind": "clear" }
            }),
        )
        .await;
        assert_eq!(agent_clear["kind"], "dure.backend.error", "{agent_clear}");
        assert_eq!(agent_clear["error"]["code"], PERSON_ONLY);

        // On macOS and Linux, kernel peer credentials still identify an agent
        // descending from a live agent host even when it strips its caller claim.
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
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
            let stripped_rm = rpc(
                &state,
                UPDATE,
                json!({
                    "schemaVersion": 1,
                    "projectId": "proj-alpha",
                    "action": { "kind": "remove", "name": "tenant-host" }
                }),
            )
            .await;
            assert_eq!(stripped_rm["kind"], "dure.backend.error", "{stripped_rm}");
            assert_eq!(stripped_rm["error"]["code"], PERSON_ONLY);

            let mut secrets_test = state.phone_hub.secrets.test();
            secrets_test.parents = Some(std::collections::HashMap::new());
        }

        // Person (or plain Dure terminal): replacing now succeeds and sets addedBy = "person".
        let person_replace = rpc(
            &state,
            UPDATE,
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": {
                    "kind": "add_pattern",
                    "name": "tenant-host",
                    "patternKind": "wildcard",
                    "pattern": "*.prod.tenant.example"
                }
            }),
        )
        .await;
        assert_eq!(
            person_replace["kind"], "dure.backend.response",
            "{person_replace}"
        );
        let person_pattern = person_replace["result"]["profile"]["patterns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "tenant-host")
            .unwrap();
        assert_eq!(person_pattern["addedBy"], "person");

        // Unverified peer (e.g. missing peer on macOS/Linux) fails closed as Agent:
        // cannot remove/clear/replace, and new rules are stamped `addedBy: "agent"`.
        let unverified_rm = update(
            &state,
            &json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "remove", "name": "tenant-host" }
            }),
            CallerPeer::Unverified,
        )
        .await;
        assert_eq!(unverified_rm.unwrap_err().code, PERSON_ONLY);

        // Persistent connection (`alone == false`) on a real socket must be refused
        // for `project_redaction.update`.
        let mut req = crate::service_fixture::test_request(
            &state,
            UPDATE,
            &[
                PROJECT_REDACTION_CAPABILITY_V1,
                crate::PERSISTENT_CONNECTION_CAPABILITY,
            ],
            json!({
                "schemaVersion": 1,
                "projectId": "proj-alpha",
                "action": { "kind": "clear" }
            }),
        );
        req["connection"] = json!({ "mode": crate::PERSISTENT_CONNECTION_MODE });
        let persistent_bytes =
            crate::service_fixture::exchange_over_test_connection(Arc::clone(&state), &req).await;
        let persistent_res: Value = serde_json::from_slice(&persistent_bytes).unwrap();
        assert_eq!(
            persistent_res["kind"], "dure.backend.error",
            "{persistent_res}"
        );
        assert_eq!(persistent_res["error"]["code"], PERSON_ONLY);
    }
}
