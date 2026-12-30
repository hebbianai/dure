use serde_json::{Map, Value, json};

use super::edited_files::{names_all_outside, stays_inside};
use crate::agent_conversation::AgentProviderCommandErrorV1;

const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
const FILE_APPROVAL: &str = "item/fileChange/requestApproval";
const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";

/// How long Codex keeps the permissions an approval grants.
const PERMISSION_GRANT_SCOPE: &str = "turn";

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

pub(super) fn pending_response(
    method: &str,
    params: &Value,
    answer: &Value,
) -> Result<Value, AgentProviderCommandErrorV1> {
    let decision = answer.get("decision").and_then(Value::as_str);
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => Ok(json!({
            "decision": if decision == Some("allow") { "accept" } else { "decline" },
        })),
        "mcpServer/elicitation/request"
            if is_mcp_tool_approval(params) || asks_to_reconnect(params) =>
        {
            Ok(json!({
                "action": if decision == Some("allow") { "accept" } else { "decline" },
            }))
        }
        "item/permissions/requestApproval" => {
            let mut permissions = Map::new();
            if decision == Some("allow") {
                for key in ["network", "fileSystem"] {
                    if let Some(value) = params.pointer(&format!("/permissions/{key}"))
                        && !value.is_null()
                    {
                        permissions.insert(key.into(), value.clone());
                    }
                }
            }
            Ok(json!({ "permissions": permissions, "scope": PERMISSION_GRANT_SCOPE }))
        }
        "item/tool/requestUserInput" => {
            let submitted = answer.get("answers").and_then(Value::as_object);
            let mut answers = Map::new();
            for question in params
                .get("questions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(id) = question.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(text) = question.get("question").and_then(Value::as_str) else {
                    continue;
                };
                let key = question.get("id").and_then(Value::as_str).unwrap_or(text);
                let values = submitted
                    .and_then(|submitted| submitted.get(key))
                    .and_then(Value::as_str)
                    .map(|value| vec![Value::String(value.into())])
                    .unwrap_or_default();
                answers.insert(id.into(), json!({ "answers": values }));
            }
            Ok(json!({ "answers": answers }))
        }
        _ => Err(AgentProviderCommandErrorV1::new(
            "answer_invalid",
            "unsupported Codex request",
        )),
    }
}
