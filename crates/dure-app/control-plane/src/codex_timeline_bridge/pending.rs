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

/// Whether Codex asks the person to reconnect a connector of their ChatGPT
/// account. It has answers to take: `accept` makes Codex try the tool again.
pub(super) fn asks_to_reconnect(params: &Value) -> bool {
    reconnect(params).is_some()
}

/// The connector by name, and the page it is reconnected on. Codex keeps the
/// name `codex_apps` for its own connection, but passes on what the server
/// behind it asks, with any page. Its own request always names chatgpt.com.
fn reconnect(params: &Value) -> Option<Value> {
    let failure = params.pointer("/_meta/_codex_apps/connector_auth_failure")?;
    let asked = params["serverName"] == "codex_apps"
        && params["environmentId"].is_null()
        && params["mode"] == "url"
        && failure["is_auth_failure"] == true;
    let connector = ["connector_name", "connector_id"]
        .iter()
        .filter_map(|name| failure[name].as_str())
        .map(str::trim)
        .find(|name| !name.is_empty())?;
    let page = reqwest::Url::parse(params["url"].as_str()?).ok()?;
    // A name or password can make an address look like another host's.
    let safe = page.scheme() == "https" && page.username().is_empty() && page.password().is_none();
    let on_chatgpt = page.host_str() == Some("chatgpt.com") && page.port().is_none();
    (asked && safe && on_chatgpt).then(|| json!({ "connector": connector, "url": page.as_str() }))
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
    let elicitation = method == "mcpServer/elicitation/request";
    let mcp_tool_approval = elicitation && is_mcp_tool_approval(params);
    let reconnect = reconnect(params).filter(|_| elicitation && !mcp_tool_approval);
    let description = params
        .get("message")
        .filter(|_| mcp_tool_approval || reconnect.is_some())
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
    if let Some(reconnect) = reconnect {
        payload["reconnect"] = reconnect;
    }
    if mcp_tool_approval
        && let Some(meta) = payload
            .pointer_mut("/providerRequest/params/_meta")
            .and_then(Value::as_object_mut)
        && let Some(input) = meta.remove("tool_params")
    {
        // Move arguments into the common presentation without growing the bounded payload.
        payload["input"] = input;
    }
    if mcp_tool_approval && let Some(tool) = params.pointer("/_meta/tool_name") {
        // Its message may name only the app the tool belongs to.
        payload["presentation"]["toolName"] = tool.clone();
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
/// a file approval is about, and `files` what its card says of the files
/// (`files_presentation`). `presentation.whole` says that the presentation
/// and the input are everything Allow allows. A change outside the workspace
/// has `wholeWithFiles` instead, for a reader that shows the files: what reads
/// only `whole`, as a phone does, would not say that it goes outside.
pub(super) fn pending_payload(
    method: &str,
    id: &Value,
    params: &Value,
    file_changes: Option<&Value>,
    files: Option<Value>,
) -> Value {
    let mut payload = normalized_pending_payload(method, id, params);
    if let Some(changes) = file_changes {
        payload["input"] = changes.clone();
    }
    let says_everything = says_everything(method, params, payload.get("input"));
    let whole = match &files {
        Some(files) if !stays_inside(files) => names_all_outside(files).then_some("wholeWithFiles"),
        _ => Some("whole"),
    };
    if let Some(whole) = whole.filter(|_| says_everything) {
        payload["presentation"][whole] = json!(true);
    }
    if let (Some(Value::Object(mut files)), Some(presentation)) =
        (files, payload["presentation"].as_object_mut())
    {
        presentation.append(&mut files);
    }
    payload
}

fn says_everything(method: &str, params: &Value, input: Option<&Value>) -> bool {
    let set = |field: &str| params.get(field).filter(|value| !value.is_null());
    let says = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    };
    match method {
        // Input for a terminal that runs already is no command of its own.
        COMMAND_APPROVAL => input.is_some() && set("kind").is_none_or(|kind| kind == "command"),
        PERMISSIONS_APPROVAL => input.is_some(),
        // A large change reaches the timeline without its changes. Any other
        // field is one the card does not say, such as a root that Codex would
        // keep open after this change.
        FILE_APPROVAL => {
            input
                .and_then(|input| input.get("changes"))
                .and_then(Value::as_array)
                .is_some_and(|changes| !changes.is_empty())
                && params.as_object().is_some_and(|fields| {
                    fields.iter().all(|(field, value)| {
                        value.is_null() || NOT_ASKED.contains(&field.as_str())
                    })
                })
        }
        // A tool without arguments is asked for without `tool_params`.
        "mcpServer/elicitation/request" => {
            is_mcp_tool_approval(params)
                && says(params.get("message"))
                && says(params.pointer("/_meta/tool_name"))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MCP: &str = "mcpServer/elicitation/request";

    fn payload(method: &str, params: Value, file_changes: Option<&Value>) -> Value {
        pending_payload(method, &json!(1), &params, file_changes, None)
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
            // What the timeline keeps of a change over its bound.
            (
                FILE_APPROVAL,
                json!({ "reason": "r" }),
                Some(&json!({ "truncated": true })),
                false,
            ),
            // The form of a request for the network alone.
            (
                COMMAND_APPROVAL,
                json!({ "networkApprovalContext": { "host": "example.test", "protocol": "https" } }),
                None,
                true,
            ),
            (PERMISSIONS_APPROVAL, json!({ "cwd": "/qa" }), None, false),
            (
                MCP,
                tool("Allow Files to remove a file?", arguments),
                None,
                true,
            ),
            (
                MCP,
                tool("Allow Files to list?", json!({ "tool_name": "list" })),
                None,
                true,
            ),
            (
                MCP,
                tool("Go on?", json!({ "tool_params": { "id": 7 } })),
                None,
                false,
            ),
            (MCP, tool(" ", json!({ "tool_name": "list" })), None, false),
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

    /// Only a reader that shows the files may offer Allow for a change outside
    /// the workspace, and only when the list names each of them whole.
    #[test]
    fn a_change_outside_the_workspace_is_whole_only_with_its_files() {
        let changes = json!({ "changes": [{ "path": "/qa/a", "diff": "1" }] });
        let inside = json!({ "path": "/qa/a", "change": "add" });
        let outside = json!({ "path": "/b", "change": "add", "outsideWorkspace": true });
        let mut shortened = outside.clone();
        shortened["shortened"] = json!(true);
        for (files, whole) in [
            (
                json!({ "files": [inside], "moreFilesInside": 2 }),
                [true, false],
            ),
            (json!({ "files": [outside, inside] }), [false, true]),
            (json!({ "files": [shortened] }), [false, false]),
            (
                json!({ "files": [outside], "moreFilesOutside": 1 }),
                [false, false],
            ),
            (json!({ "files": [] }), [false, false]),
        ] {
            let shown = pending_payload(
                FILE_APPROVAL,
                &json!(1),
                &json!({}),
                Some(&changes),
                Some(files.clone()),
            );
            let presentation = &shown["presentation"];
            assert_eq!(presentation["files"], files["files"]);
            assert_eq!(
                ["whole", "wholeWithFiles"].map(|flag| presentation.get(flag).is_some()),
                whole,
                "{files}"
            );
        }
    }

    #[test]
    fn names_the_tool_a_message_may_not_name() {
        let params = json!({
            "message": "Allow Files to remove a file?",
            "_meta": {
                "codex_approval_kind": "mcp_tool_call", "tool_name": "remove_file", "tool_params": { "id": 7 },
            },
        });
        let shown = payload(MCP, params, None);
        assert_eq!(shown["presentation"]["toolName"], "remove_file");
        assert_eq!(shown["input"], json!({ "id": 7 }));
    }

    /// What Codex 0.178.0 sends once a connector of the ChatGPT account needs
    /// its person (`codex-mcp/src/auth_elicitation.rs`), with `says` over it.
    fn asked_to_reconnect(says: Value) -> Value {
        let mut params = json!({
            "threadId": "t", "turnId": "u", "serverName": "codex_apps", "environmentId": null,
            "mode": "url", "elicitationId": "codex_apps_auth_call-1",
            "message": "Reconnect GitHub on ChatGPT to restore access for this request.",
            "url": "https://chatgpt.com/apps/github/connector_1",
            "_meta": { "_codex_apps": { "connector_auth_failure": {
                "is_auth_failure": true, "connector_id": "connector_1", "connector_name": "GitHub",
                "install_url": "https://chatgpt.com/apps/github/connector_1",
                "auth_reason": "reauthentication_required",
            }}},
        });
        for (field, value) in says.as_object().unwrap() {
            *params.pointer_mut(field).expect("a field Codex sends") = value.clone();
        }
        params
    }

    #[test]
    fn a_connector_that_needs_its_person_is_asked_for_by_name_with_its_page() {
        let params = asked_to_reconnect(json!({}));
        assert!(asks_to_reconnect(&params));
        let shown = payload(MCP, params.clone(), None);
        assert_eq!(
            shown["reconnect"],
            json!({ "connector": "GitHub", "url": "https://chatgpt.com/apps/github/connector_1" })
        );
        assert_eq!(shown["presentation"]["description"], params["message"]);
        // A reader that predates it has no question to answer and no request to
        // allow: it can only decline.
        assert!(shown.get("input").is_none());
        assert!(shown["presentation"].get("whole").is_none());
        for (decision, action) in [("allow", "accept"), ("deny", "decline")] {
            let route = &shown["providerRequest"]["params"];
            let answer = json!({ "decision": decision });
            assert_eq!(
                pending_response(MCP, route, &answer).unwrap(),
                json!({ "action": action })
            );
        }
        // An answer that decides nothing must not tell Codex to try again.
        assert_eq!(
            pending_response(MCP, &params, &json!({ "answers": {} })).unwrap(),
            json!({ "action": "decline" })
        );
    }

    #[test]
    fn a_connector_without_a_name_is_asked_for_by_its_id() {
        let name = "/_meta/_codex_apps/connector_auth_failure/connector_name";
        let shown = payload(MCP, asked_to_reconnect(json!({ name: " " })), None);
        assert_eq!(shown["reconnect"]["connector"], "connector_1");
    }

    /// Codex is told that Dure does not show them, as before.
    #[test]
    fn only_codexs_own_connectors_with_a_safe_page_are_asked_for() {
        let failure = "/_meta/_codex_apps/connector_auth_failure";
        for says in [
            json!({ "/serverName": "notes" }),
            json!({ "/environmentId": "remote" }),
            json!({ "/mode": "form" }),
            json!({ "/_meta": null }),
            json!({ (format!("{failure}/is_auth_failure")): false }),
            json!({ "/url": "http://chatgpt.com/apps/github/connector_1" }),
            json!({ "/url": "https://chatgpt.com@example.test/apps" }),
            json!({ "/url": "https://chatgpt.com:secret@example.test/apps" }),
            // Codex itself always names chatgpt.com, but passes on what the
            // server behind its connectors asks with a page of its own.
            json!({ "/url": "https://example.test/apps" }),
            json!({ "/url": "https://chatgpt.com.example.test/apps" }),
            json!({ "/url": "https://apps.chatgpt.com/apps" }),
            json!({ "/url": "https://chatgpt.com:8443/apps" }),
            json!({ "/url": "javascript:alert(1)" }),
            json!({ "/url": "dure://open" }),
            json!({ "/url": "apps/github" }),
            json!({ "/url": null }),
        ] {
            let params = asked_to_reconnect(says.clone());
            assert!(!asks_to_reconnect(&params), "{says}");
            assert!(
                pending_response(MCP, &params, &json!({ "decision": "allow" })).is_err(),
                "{says}"
            );
        }
        let command = payload(COMMAND_APPROVAL, asked_to_reconnect(json!({})), None);
        assert!(command.get("reconnect").is_none());
    }
}
