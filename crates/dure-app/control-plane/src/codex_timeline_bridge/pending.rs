//! A Codex approval as the common pending request: what it asks, and whether
//! that says everything.
use super::*;

const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
const FILE_APPROVAL: &str = "item/fileChange/requestApproval";
const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";

/// How long Codex keeps the permissions an approval grants.
pub(super) const PERMISSION_GRANT_SCOPE: &str = "turn";

/// The fields of an approval that Allow does not decide: Codex's identities
/// and times, its own reading of the command, what other answers would save,
/// and what the presentation says. Any other field is part of what is asked,
/// also one this build does not know.
const NOT_ASKED: &[&str] = &[
    "approvalId",
    "availableDecisions",
    "commandActions",
    "cwd",
    "itemId",
    "proposedExecpolicyAmendment",
    "proposedNetworkPolicyAmendments",
    "reason",
    "startedAtMs",
    "threadId",
    "turnId",
];

pub(super) fn is_mcp_tool_approval(params: &Value) -> bool {
    params
        .pointer("/_meta/codex_approval_kind")
        .and_then(Value::as_str)
        == Some("mcp_tool_call")
}

pub(super) fn normalized_pending_payload(method: &str, id: &Value, params: &Value) -> Value {
    let provider_request = json!({ "id": id, "method": method, "params": params });
    if method == "item/tool/requestUserInput" {
        let questions = params
            .get("questions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|question| {
                let options = question
                    .get("options")
                    .filter(|options| options.is_array())
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                json!({
                    "id": question.get("id"),
                    "header": question.get("header"),
                    "question": question.get("question"),
                    "multiSelect": false,
                    "allowOther": question.get("isOther").and_then(Value::as_bool).unwrap_or(false),
                    "isSecret": question.get("isSecret").and_then(Value::as_bool).unwrap_or(false),
                    "options": options,
                })
            })
            .collect::<Vec<_>>();
        return json!({ "input": { "questions": questions }, "providerRequest": provider_request });
    }
    let mcp_tool_approval =
        method == "mcpServer/elicitation/request" && is_mcp_tool_approval(params);
    let description = params
        .get("message")
        .filter(|_| mcp_tool_approval)
        .and_then(Value::as_str)
        .or_else(|| params.get("reason").and_then(Value::as_str));
    let description = description.or_else(|| params.get("command").and_then(Value::as_str));
    let blocked_path = params
        .get("cwd")
        .and_then(Value::as_str)
        .or_else(|| params.get("grantRoot").and_then(Value::as_str));
    let mut payload = json!({
        "presentation": {
            "description": description,
            "blockedPath": blocked_path,
        },
        "providerRequest": provider_request,
    });
    if mcp_tool_approval
        && let Some(meta) = payload
            .pointer_mut("/providerRequest/params/_meta")
            .and_then(Value::as_object_mut)
        && let Some(input) = meta.remove("tool_params")
    {
        // Move arguments into the common presentation without growing the bounded payload.
        payload["input"] = input;
    }
    if let Some(input) = asked(method, params) {
        if method == COMMAND_APPROVAL
            && let Some(route) = payload
                .pointer_mut("/providerRequest/params")
                .and_then(Value::as_object_mut)
        {
            route.retain(|field, _| !input.contains_key(field));
        }
        payload["input"] = Value::Object(input);
    }
    if method == PERMISSIONS_APPROVAL {
        payload["presentation"]["allowScope"] = json!(PERMISSION_GRANT_SCOPE);
    }
    payload
}

/// What a command or a request for permissions asks: its fields but those
/// Allow does not decide. The ordinary kind of a command goes without saying.
fn asked(method: &str, params: &Value) -> Option<Map<String, Value>> {
    let fields = params.as_object()?;
    let names_it = match method {
        COMMAND_APPROVAL => {
            fields.get("command").is_some_and(Value::is_string)
                || fields
                    .get("networkApprovalContext")
                    .is_some_and(Value::is_object)
        }
        PERMISSIONS_APPROVAL => fields.get("permissions").is_some_and(Value::is_object),
        _ => false,
    };
    names_it.then(|| {
        fields
            .iter()
            .filter(|(field, value)| {
                !value.is_null()
                    && !NOT_ASKED.contains(&field.as_str())
                    && !(*field == "kind" && *value == "command")
            })
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect()
    })
}

/// The pending request's payload. `file_changes` are those of the running tool
/// a file approval is about. `presentation.whole` says that the presentation
/// and the input are everything Allow allows.
pub(super) fn pending_payload(
    method: &str,
    id: &Value,
    params: &Value,
    file_changes: Option<&Value>,
) -> Value {
    let mut payload = normalized_pending_payload(method, id, params);
    if let Some(changes) = file_changes {
        payload["input"] = changes.clone();
    }
    if payload.get("input").is_some() && says_everything(method, params) {
        payload["presentation"]["whole"] = json!(true);
    }
    payload
}

fn says_everything(method: &str, params: &Value) -> bool {
    let set = |field: &str| params.get(field).filter(|value| !value.is_null());
    match method {
        // Input for a terminal that runs already is no command of its own.
        COMMAND_APPROVAL => set("kind").is_none_or(|kind| kind == "command"),
        PERMISSIONS_APPROVAL => true,
        // Such as a root, which Codex would keep open after this change.
        FILE_APPROVAL => params.as_object().is_some_and(|fields| {
            fields
                .iter()
                .all(|(field, value)| value.is_null() || NOT_ASKED.contains(&field.as_str()))
        }),
        "mcpServer/elicitation/request" => {
            let message = set("message").and_then(Value::as_str).unwrap_or_default();
            !message.is_empty()
                && params
                    .pointer("/_meta/tool_name")
                    .and_then(Value::as_str)
                    .is_none_or(|tool| message.contains(tool))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MCP: &str = "mcpServer/elicitation/request";

    fn payload(method: &str, params: Value, file_changes: Option<&Value>) -> Value {
        pending_payload(method, &json!(1), &params, file_changes)
    }

    #[test]
    fn shows_what_a_command_asks_beside_its_command() {
        let shown = payload(
            COMMAND_APPROVAL,
            json!({
                "threadId": "t", "turnId": "u", "itemId": "i", "approvalId": null, "startedAtMs": 1,
                "kind": "command", "command": "curl example.test", "cwd": "/qa", "reason": "Needs it",
                "commandActions": [{"type": "unknown"}], "proposedExecpolicyAmendment": ["curl"],
                "environmentId": "remote", "networkApprovalContext": {"host": "example.test", "protocol": "https"},
                "somethingNew": {"write": "/"},
            }),
            None,
        );
        assert_eq!(
            shown["input"],
            json!({
                "command": "curl example.test", "environmentId": "remote", "somethingNew": {"write": "/"},
                "networkApprovalContext": {"host": "example.test", "protocol": "https"},
            })
        );
        assert_eq!(shown["presentation"]["whole"], true);
        assert_eq!(shown["presentation"].get("allowScope"), None);
        // Each is there once.
        let route = &shown["providerRequest"]["params"];
        assert!(route.get("command").is_none() && route.get("somethingNew").is_none());
        assert_eq!(route["commandActions"], json!([{"type": "unknown"}]));
    }

    #[test]
    fn shows_the_permissions_it_grants_for_the_turn() {
        let params = json!({
            "threadId": "t", "cwd": "/qa", "reason": null,
            "permissions": {"network": {"enabled": true}, "fileSystem": {"write": ["/qa"]}},
        });
        let shown = payload(PERMISSIONS_APPROVAL, params.clone(), None);
        assert_eq!(
            shown["input"],
            json!({ "permissions": params["permissions"] })
        );
        assert_eq!(shown["presentation"]["whole"], true);
        assert_eq!(shown["presentation"]["allowScope"], "turn");
        assert_eq!(
            pending_response(
                PERMISSIONS_APPROVAL,
                &shown["providerRequest"]["params"],
                &json!({ "decision": "allow" })
            )
            .unwrap(),
            json!({ "permissions": params["permissions"], "scope": "turn" })
        );
    }

    #[test]
    fn says_a_request_is_whole_only_when_it_shows_all_of_it() {
        let changes = json!({ "changes": [{ "path": "/qa/a", "diff": "1" }] });
        let tool = |message: &str, meta: Value| {
            let mut meta = meta;
            meta["codex_approval_kind"] = json!("mcp_tool_call");
            json!({ "message": message, "_meta": meta })
        };
        let arguments = json!({ "tool_name": "remove", "tool_params": { "id": 7 } });
        for (method, params, file_changes, whole) in [
            (COMMAND_APPROVAL, json!({ "command": "ls" }), None, true),
            (COMMAND_APPROVAL, json!({ "command": null }), None, false),
            (
                COMMAND_APPROVAL,
                json!({ "command": "y", "kind": "writeStdin" }),
                None,
                false,
            ),
            (
                FILE_APPROVAL,
                json!({ "reason": "r" }),
                Some(&changes),
                true,
            ),
            (FILE_APPROVAL, json!({ "reason": "r" }), None, false),
            (
                FILE_APPROVAL,
                json!({ "grantRoot": "/qa" }),
                Some(&changes),
                false,
            ),
            (PERMISSIONS_APPROVAL, json!({ "cwd": "/qa" }), None, false),
            (
                MCP,
                tool("Run the tool \"remove\"?", arguments.clone()),
                None,
                true,
            ),
            (MCP, tool("Go on?", arguments), None, false),
            (
                MCP,
                tool("Run \"remove\"?", json!({ "tool_name": "remove" })),
                None,
                false,
            ),
        ] {
            assert_eq!(
                payload(method, params.clone(), file_changes)
                    .pointer("/presentation/whole")
                    .is_some(),
                whole,
                "{method} {params}"
            );
        }
    }
}
