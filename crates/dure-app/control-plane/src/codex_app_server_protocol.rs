use std::path::Path;

use dure_app::{
    AgentHookSourceV1, AgentSkippedHookReasonV1, AgentSkippedHookV1, AgentSkippedHooksV1,
    AgentStartTurnIntentV1, ProviderPermissionModeV1,
};
use serde_json::{Map, Value, json};

/// The hooks a `hooks/list` response for one folder says Codex skips: those
/// nobody has approved, or that changed since. One the person switched off
/// runs either way not, so it is left out. `None` when the response says
/// nothing about approvals, as that of a Codex that knows none, or when Codex
/// could not read its settings.
pub(super) fn skipped_hooks(response: &Value) -> Option<AgentSkippedHooksV1> {
    let folder = response.get("data")?.as_array()?.first()?;
    let hooks = folder.get("hooks")?.as_array()?;
    let failed = folder
        .get("errors")
        .and_then(Value::as_array)
        .is_some_and(|errors| !errors.is_empty());
    let text = |hook: &Value, field: &str| hook.get(field)?.as_str().map(str::to_owned);
    if (hooks.is_empty() && failed)
        || (!hooks.is_empty() && hooks.iter().all(|hook| text(hook, "trustStatus").is_none()))
    {
        return None;
    }
    let skipped = hooks.iter().filter_map(|hook| {
        let reason = match text(hook, "trustStatus")?.as_str() {
            "untrusted" => AgentSkippedHookReasonV1::New,
            "modified" => AgentSkippedHookReasonV1::Changed,
            _ => return None,
        };
        if hook.get("enabled").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        // Codex names the event `sessionStart` here and `SessionStart` in the
        // settings a person writes.
        let event = text(hook, "eventName").unwrap_or_default();
        let mut letters = event.chars();
        Some(AgentSkippedHookV1 {
            event: letters
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + letters.as_str())
                .unwrap_or_default(),
            source: match text(hook, "source").as_deref() {
                Some("project") => AgentHookSourceV1::Project,
                Some("user") => AgentHookSourceV1::User,
                Some("plugin") => AgentHookSourceV1::Plugin,
                _ => AgentHookSourceV1::Other,
            },
            reason,
        })
    });
    Some(AgentSkippedHooksV1::new(skipped))
}

/// Projects the provider-owned `model/list` response onto the small catalog
/// shape shared by Chat surfaces. Unknown fields stay provider-local, while
/// malformed entries simply do not become picker options.
pub(super) fn provider_catalog_from_model_list(response: &Value) -> Option<Value> {
    let models = response
        .get("data")?
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_object()?;
            let value = entry
                .get("model")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    entry
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                })?;
            let display_name = entry
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or(value);
            let supported_effort_levels = entry
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|effort| {
                    effort
                        .get("reasoningEffort")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                })
                .collect::<Vec<_>>();
            let mut model = json!({
                "value": value,
                "displayName": display_name,
                "supportsEffort": !supported_effort_levels.is_empty(),
                "supportedEffortLevels": supported_effort_levels,
            });
            if entry.get("isDefault").and_then(Value::as_bool) == Some(true) {
                model["isDefault"] = Value::Bool(true);
            }
            Some(model)
        })
        .collect::<Vec<_>>();
    (!models.is_empty()).then(|| json!({ "models": models }))
}

/// Turns one page of a resumed thread's history holds. The page leaves their
/// items out, and [`thread_items_page_params`] reads them in pieces: eight
/// whole turns of a long thread came to 165 MB in one message, past the
/// 64 MiB a connection reads. Past the connection driver's, it ended the
/// driver, and the turn running in it (#3099).
const HISTORY_PAGE_TURNS: u64 = 8;
/// Items of one turn that one `thread/items/list` reply holds.
const HISTORY_PAGE_ITEMS: u64 = 64;

mod developer_instructions;
mod thread_history;
pub(crate) use developer_instructions::{
    ATTACHED_FILES, config_read_params, configured_developer_instructions,
    join_developer_instructions,
};
pub(crate) use thread_history::{thread_turns_paged, whole_thread_params};

/// Whether an app-server refused a `thread/resume` for leaving its turns to
/// pages. Codex 0.129.0 to 0.150 take `excludeTurns`, and `thread/turns/list`,
/// only from a client that declares the experimental API, which a Chat's
/// connection doesn't (`initialize_codex`, and the connection driver's own
/// `initialize_upstream`). Asked without it, they answer the whole thread
/// (#2653).
pub(crate) fn refuses_turn_pages(
    error: &crate::json_rpc_socket_client::JsonRpcSocketClientError,
) -> bool {
    error.code == "request_failed_-32600" && error.detail.contains("excludeTurns")
}

/// Whether an app-server refused a `thread/resume` for finding nothing saved
/// of the thread: one started without a turn yet has no rollout to resume
/// (Codex 0.178.0: `no rollout found for thread id <id>`).
pub(crate) fn has_nothing_to_resume(
    error: &crate::json_rpc_socket_client::JsonRpcSocketClientError,
) -> bool {
    error.code == "request_failed_-32600" && error.detail.contains("no rollout found")
}

/// The page of a thread's turns that continues at `cursor`, newest first, or
/// its newest page without one, `with_items` or without them. A history
/// always pages from the newest turn, so a reply refreshed after its thread
/// went on never anchors a page on a turn that is no longer the newest.
pub(super) fn thread_turns_page_params(
    thread_id: &str,
    cursor: Option<&str>,
    with_items: bool,
) -> Value {
    json!({
        "threadId": thread_id,
        "cursor": cursor,
        "limit": HISTORY_PAGE_TURNS,
        "sortDirection": "desc",
        "itemsView": if with_items { "full" } else { "notLoaded" },
    })
}

/// Whether a page's `turn` came without its items, which
/// [`thread_items_page_params`] then reads. A server that answers every turn
/// whole, as one that doesn't know `itemsView` does, leaves none out.
pub(super) fn turn_items_left_out(turn: &Value) -> bool {
    turn.get("itemsView").and_then(Value::as_str) == Some("notLoaded")
}

/// The page of turn `turn_id`'s items that continues at `cursor`, oldest
/// first, or its first page without one. Codex 0.178 lists each item as
/// `{"item": …}` beside its turn and times: the item a whole turn holds.
pub(super) fn thread_items_page_params(
    thread_id: &str,
    turn_id: &str,
    cursor: Option<&str>,
) -> Value {
    json!({
        "threadId": thread_id,
        "turnId": turn_id,
        "cursor": cursor,
        "limit": HISTORY_PAGE_ITEMS,
        "sortDirection": "asc",
    })
}

use crate::provider_turn_settings::ProviderTurnSettings;

/// Whom auto-edit asks: edits in the workspace run inside Codex's write
/// sandbox without a question, and what has to leave it waits for the
/// person's yes. The terminal launch passes the same
/// (`dure_provider_adapter`), and `testdata/codex-permission-settings-v1.json`
/// holds both to one list, which `scripts/qa/codex-permission-settings.mjs`
/// asks a real Codex to accept.
const AUTO_EDIT_APPROVAL_POLICY: &str = "on-request";

impl ProviderTurnSettings {
    pub(super) fn thread_start_params(&self, cwd: &Path) -> Value {
        let mut params = Map::from_iter([(
            "cwd".into(),
            Value::String(cwd.to_string_lossy().into_owned()),
        )]);
        self.apply_thread_overrides(&mut params);
        Value::Object(params)
    }

    pub(super) fn thread_resume_params(&self, thread_id: &str, cwd: &Path) -> Value {
        let mut params = Map::from_iter([
            ("threadId".into(), Value::String(thread_id.into())),
            (
                "cwd".into(),
                Value::String(cwd.to_string_lossy().into_owned()),
            ),
            // The history pages back from the newest turn instead of riding
            // in this reply, which one long thread would carry past a socket
            // message (see `thread_turns_paged`). A Codex that refuses it is
            // asked again without it (`refuses_turn_pages`).
            ("excludeTurns".into(), Value::Bool(true)),
        ]);
        self.apply_thread_overrides(&mut params);
        Value::Object(params)
    }

    fn apply_thread_overrides(&self, params: &mut Map<String, Value>) {
        if let Some(model) = &self.model {
            params.insert("model".into(), Value::String(model.as_str().into()));
        }
        match self.permission_mode {
            // Structured admission refuses plan mode for Codex (its adapter
            // declares no plan launch), so it never reaches a thread here.
            ProviderPermissionModeV1::Default | ProviderPermissionModeV1::Plan => {}
            ProviderPermissionModeV1::AutoEdit => {
                params.insert("approvalPolicy".into(), AUTO_EDIT_APPROVAL_POLICY.into());
                params.insert("sandbox".into(), Value::String("workspace-write".into()));
            }
            ProviderPermissionModeV1::SkipPermissions => {
                params.insert("approvalPolicy".into(), Value::String("never".into()));
                params.insert("sandbox".into(), Value::String("danger-full-access".into()));
            }
        }
    }

    pub(super) fn turn_start_params(
        &self,
        thread_id: &str,
        intent: &AgentStartTurnIntentV1,
    ) -> Value {
        let mut params = Map::from_iter([
            ("threadId".into(), Value::String(thread_id.into())),
            (
                "clientUserMessageId".into(),
                Value::String(intent.client_message_id.to_string()),
            ),
            (
                "input".into(),
                json!([{
                    "type": "text",
                    "text": intent.input,
                    "text_elements": [],
                }]),
            ),
        ]);
        if let Some(model) = &self.model {
            params.insert("model".into(), Value::String(model.as_str().into()));
        }
        if let Some(effort) = &self.effort {
            params.insert("effort".into(), Value::String(effort.as_str().into()));
        }
        match self.permission_mode {
            ProviderPermissionModeV1::Default | ProviderPermissionModeV1::Plan => {}
            ProviderPermissionModeV1::AutoEdit => {
                params.insert("approvalPolicy".into(), AUTO_EDIT_APPROVAL_POLICY.into());
                params.insert("sandboxPolicy".into(), json!({ "type": "workspaceWrite" }));
            }
            ProviderPermissionModeV1::SkipPermissions => {
                params.insert("approvalPolicy".into(), Value::String("never".into()));
                params.insert(
                    "sandboxPolicy".into(),
                    json!({ "type": "dangerFullAccess" }),
                );
            }
        }
        Value::Object(params)
    }
}

impl crate::json_rpc_socket_client::JsonRpcSocketClient {
    pub(crate) async fn initialize_codex(
        &self,
    ) -> Result<Value, crate::json_rpc_socket_client::JsonRpcSocketClientError> {
        let result = self
            .request(
                "initialize",
                json!({
                    "clientInfo": {
                        "name": "dure",
                        "title": "Dure",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "capabilities": {
                        "experimentalApi": false,
                        "requestAttestation": false,
                    },
                }),
            )
            .await?;
        self.notify("initialized", json!({})).await?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_read_requests_only_the_effective_config_for_the_given_cwd() {
        assert_eq!(
            config_read_params(Some("/work")),
            json!({"cwd": "/work", "includeLayers": false})
        );
        assert_eq!(config_read_params(None), json!({"includeLayers": false}));
    }

    #[test]
    fn configured_instructions_distinguish_unset_from_unreadable() {
        for config in [
            json!({}),
            json!({"developer_instructions": null}),
            json!({"developer_instructions": ""}),
        ] {
            assert_eq!(
                configured_developer_instructions(&json!({"config": config})),
                Some(None)
            );
        }
        let result = json!({"config": {"developer_instructions": "  personal rules\n"}});
        assert_eq!(
            configured_developer_instructions(&result),
            Some(Some("  personal rules\n"))
        );
        for result in [
            json!({}),
            json!({"config": null}),
            json!({"config": []}),
            json!({"config": {"developer_instructions": false}}),
        ] {
            assert_eq!(configured_developer_instructions(&result), None);
        }
    }

    #[test]
    fn guidance_composes_in_order_with_separators_only_between_nonempty_parts() {
        let goals = "Use the goal tools.\nKeep the original objective.";
        assert_eq!(join_developer_instructions(None, goals), goals);
        assert_eq!(join_developer_instructions(Some(""), goals), goals);
        assert_eq!(join_developer_instructions(Some(goals), ""), goals);
        assert_eq!(join_developer_instructions(None, ""), "");
        let checkout = join_developer_instructions(Some("personal rules"), "keep main");
        let combined = join_developer_instructions(Some(&checkout), goals);
        assert_eq!(
            join_developer_instructions(Some(&combined), "Use PowerShell."),
            format!("personal rules\n\nkeep main\n\n{goals}\n\nUse PowerShell.")
        );
    }

    #[test]
    fn only_a_list_that_knows_approvals_says_which_hooks_codex_skips() {
        let list =
            |hooks: Value| json!({ "data": [{ "cwd": "/work", "hooks": hooks, "errors": [] }] });
        let skipped = skipped_hooks(&list(json!([
            { "eventName": "stop", "source": "plugin", "trustStatus": "untrusted", "enabled": true },
            { "eventName": "preToolUse", "source": "sessionFlags", "trustStatus": "modified" },
            // Switched off by the person, approved, or the company's own.
            { "eventName": "stop", "source": "user", "trustStatus": "untrusted", "enabled": false },
            { "eventName": "stop", "source": "user", "trustStatus": "trusted", "enabled": true },
            { "eventName": "stop", "source": "system", "trustStatus": "managed", "enabled": true },
        ])))
        .unwrap();
        assert_eq!(
            json!(skipped),
            json!({ "count": 2, "hooks": [
                { "event": "Stop", "source": "plugin", "reason": "new" },
                { "event": "PreToolUse", "source": "other", "reason": "changed" },
            ]})
        );

        // `features.hooks = false`, or no hook at all.
        assert_eq!(
            skipped_hooks(&list(json!([]))),
            Some(AgentSkippedHooksV1::default())
        );
        for unknown in [
            json!({}),
            json!({ "data": [] }),
            list(json!([{ "eventName": "stop", "source": "user", "enabled": true }])),
            json!({ "data": [{ "hooks": [], "errors": [{ "message": "unreadable" }] }] }),
        ] {
            assert_eq!(skipped_hooks(&unknown), None, "{unknown}");
        }
    }

    #[test]
    fn projects_model_list_without_reinterpreting_provider_values() {
        assert_eq!(
            provider_catalog_from_model_list(&json!({
                "data": [
                    {
                        "id": "catalog-entry",
                        "model": "gpt-next",
                        "displayName": "GPT Next",
                        "supportedReasoningEfforts": [
                            { "reasoningEffort": "low", "description": "Fast" },
                            { "reasoningEffort": "ultra", "description": "Deep" },
                        ],
                        "defaultReasoningEffort": "low",
                        "isDefault": true,
                    },
                    { "id": "legacy-model", "displayName": "Legacy" },
                    { "displayName": "missing identity" },
                ],
            })),
            Some(json!({
                "models": [
                    {
                        "value": "gpt-next",
                        "displayName": "GPT Next",
                        "supportsEffort": true,
                        "supportedEffortLevels": ["low", "ultra"],
                        "isDefault": true,
                    },
                    {
                        "value": "legacy-model",
                        "displayName": "Legacy",
                        "supportsEffort": false,
                        "supportedEffortLevels": [],
                    },
                ],
            })),
        );
        assert_eq!(
            provider_catalog_from_model_list(&json!({ "data": [] })),
            None
        );
    }
    use dure_app::{
        AgentClientMessageIdV1, AgentProviderRuntimeFenceV1, AgentSpawnEffortSelectionV1,
        AgentSpawnModelSelectionV1, AgentTurnIdV1,
    };

    fn start_intent() -> AgentStartTurnIntentV1 {
        AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: dure_app::AgentInteractionSessionIdV1::new("interaction-1")
                .unwrap(),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-1".into(),
                provider_epoch: "provider-1".into(),
            },
            client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
            turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
            input: "Inspect the workspace".into(),
            requested_at_ms: 1,
        }
    }

    #[test]
    fn applies_saved_settings_with_exact_thread_and_turn_wire_shapes() {
        let settings = ProviderTurnSettings::new(
            ProviderPermissionModeV1::SkipPermissions,
            Some(AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap()),
            Some(AgentSpawnEffortSelectionV1::parse("ultra").unwrap()),
        );
        assert_eq!(
            settings.thread_resume_params("thread-1", Path::new("/workspace")),
            json!({
                "threadId": "thread-1",
                "cwd": "/workspace",
                "excludeTurns": true,
                "model": "gpt-5.6-sol",
                "approvalPolicy": "never",
                "sandbox": "danger-full-access",
            })
        );
        assert_eq!(
            settings.turn_start_params("thread-1", &start_intent()),
            json!({
                "threadId": "thread-1",
                "clientUserMessageId": "message-1",
                "input": [{
                    "type": "text",
                    "text": "Inspect the workspace",
                    "text_elements": [],
                }],
                "model": "gpt-5.6-sol",
                "effort": "ultra",
                "approvalPolicy": "never",
                "sandboxPolicy": { "type": "dangerFullAccess" },
            })
        );
    }

    #[test]
    fn a_reply_leaves_its_turns_to_pages_only_when_the_server_pages_and_answered_none() {
        let thread = |turns: Value| json!({ "id": "thread-1", "turns": turns });
        assert!(thread_turns_paged(
            &json!({ "thread": thread(json!([])), "turnsBackwardsCursor": "turn-9" })
        ));
        // An empty thread on a server that pages turns has no cursor.
        assert!(thread_turns_paged(
            &json!({ "thread": thread(json!([])), "turnsBackwardsCursor": null })
        ));
        // A server without turn pages answers the whole thread, an empty one
        // included.
        assert!(!thread_turns_paged(
            &json!({ "thread": thread(json!([{ "id": "turn-1" }])) })
        ));
        assert!(!thread_turns_paged(&json!({ "thread": thread(json!([])) })));
        // A reply that reads the whole thread again carries it whole.
        assert!(!thread_turns_paged(&json!({
            "thread": thread(json!([{ "id": "turn-1" }])),
            "turnsBackwardsCursor": "turn-1",
        })));
    }

    #[test]
    fn only_a_refusal_of_turn_pages_asks_for_the_whole_thread() {
        let refusal = |detail: &str| crate::json_rpc_socket_client::JsonRpcSocketClientError {
            code: "request_failed_-32600".into(),
            detail: detail.into(),
        };
        // What Codex 0.129.0 to 0.150 answer a client without the
        // experimental API.
        assert!(refuses_turn_pages(&refusal(
            "thread/resume.excludeTurns requires experimentalApi capability"
        )));
        // Any other refusal is the resume's own failure.
        assert!(!refuses_turn_pages(&refusal("thread not found: thread-1")));
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
        assert_eq!(
            whole_thread_params(settings.thread_resume_params("thread-1", Path::new("/workspace"))),
            json!({ "threadId": "thread-1", "cwd": "/workspace" })
        );
    }

    #[test]
    fn auto_edit_stays_inside_the_workspace_write_sandbox() {
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::AutoEdit, None, None);
        assert_eq!(
            settings.thread_start_params(Path::new("/workspace")),
            json!({
                "cwd": "/workspace",
                "approvalPolicy": "on-request",
                "sandbox": "workspace-write",
            })
        );
        assert_eq!(
            settings.turn_start_params("thread-1", &start_intent()),
            json!({
                "threadId": "thread-1",
                "clientUserMessageId": "message-1",
                "input": [{
                    "type": "text",
                    "text": "Inspect the workspace",
                    "text_elements": [],
                }],
                "approvalPolicy": "on-request",
                "sandboxPolicy": { "type": "workspaceWrite" },
            })
        );
    }

    /// A Chat and a terminal agent get the same from one permission mode, and
    /// a real Codex is asked to accept exactly this list.
    #[test]
    fn every_permission_mode_sends_what_a_real_codex_is_checked_for() {
        let listed: Value = serde_json::from_str(include_str!(
            "../../testdata/codex-permission-settings-v1.json"
        ))
        .unwrap();
        assert_eq!(listed["schemaVersion"], 1);
        assert_eq!(listed["modes"].as_object().unwrap().len(), 3);
        let registry = crate::provider_extension::test_local_agent_provider_registry();
        let codex = dure_app::ProviderIdV1::new("codex").unwrap();
        let terminal = |mode: &ProviderPermissionModeV1| {
            registry
                .launch_plan(&codex, mode, None, None, None)
                .unwrap()
                .unwrap()
                .arguments
        };
        let default = terminal(&ProviderPermissionModeV1::Default);
        for (name, mode) in [
            ("default", ProviderPermissionModeV1::Default),
            ("auto_edit", ProviderPermissionModeV1::AutoEdit),
            (
                "skip_permissions",
                ProviderPermissionModeV1::SkipPermissions,
            ),
        ] {
            let settings = ProviderTurnSettings::new(mode.clone(), None, None);
            let sent = |params: Value| {
                let mut params = params.as_object().unwrap().clone();
                for own in ["cwd", "threadId", "clientUserMessageId", "input"] {
                    params.remove(own);
                }
                Value::Object(params)
            };
            let arguments: Vec<String> = terminal(&mode)
                .into_iter()
                .filter(|argument| !default.contains(argument))
                .collect();
            assert_eq!(
                json!({
                    "terminal": arguments,
                    "thread": sent(settings.thread_start_params(Path::new("/workspace"))),
                    "turn": sent(settings.turn_start_params("thread-1", &start_intent())),
                }),
                listed["modes"][name],
                "{name}"
            );
        }
    }

    #[test]
    fn provider_default_preserves_codex_configuration() {
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
        assert_eq!(
            settings.thread_start_params(Path::new("/workspace")),
            json!({ "cwd": "/workspace" })
        );
        assert_eq!(
            settings.turn_start_params("thread-1", &start_intent()),
            json!({
                "threadId": "thread-1",
                "clientUserMessageId": "message-1",
                "input": [{
                    "type": "text",
                    "text": "Inspect the workspace",
                    "text_elements": [],
                }],
            })
        );
    }
}
