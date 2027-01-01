use super::super::{reads::RpcReply, session::Session, Error, Instant};
use super::{
    transport::{endpoint, pinned_until},
    Saved,
};
use dure_app::app_sign_in::relay::{
    tool_result_fit, tools_fit, valid_tool_arguments, valid_tool_name, ActionV1 as Action,
    AnswerV1 as Answer, CustomToolResultV1 as Output, CustomToolV1 as Tool, MAX_CUSTOM_TOOLS,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(in crate::mail) type Observe<'a> = &'a dyn Fn(&Tool, &Value) -> Result<(), Error>;

pub(in crate::mail) fn fingerprint(tool: &Tool, marks: &Value) -> [u8; 32] {
    let mut definition = json!([tool.name, tool.description, tool.input_schema, marks]);
    definition.sort_all_objects();
    Sha256::digest(serde_json::to_vec(&definition).expect("JSON value")).into()
}

const MAX_INSPECTED_TOOLS: usize = 2048;

pub(super) enum Operation<'a> {
    Probe,
    Read(&'a Action),
    Inspect(&'a str, &'a mut Option<Value>),
    Approved(&'a Tool, &'a Value, &'a Value),
}

pub(super) fn session(
    saved: &Saved,
    operation: Operation<'_>,
    observe: Observe<'_>,
    deadline: Instant,
    current: impl Fn() -> Result<(), Error>,
) -> Result<(Answer, Option<String>), Error> {
    let url = endpoint(&saved.resource)?;
    exchange(operation, observe, deadline, current, || {
        let http = pinned_until(&url, deadline)?;
        Ok(http.post(url.clone()).bearer_auth(&saved.access_token.0))
    })
}

pub(super) fn exchange(
    operation: Operation<'_>,
    observe: Observe<'_>,
    deadline: Instant,
    current: impl Fn() -> Result<(), Error>,
    request: impl Fn() -> Result<reqwest::blocking::RequestBuilder, Error>,
) -> Result<(Answer, Option<String>), Error> {
    let mut session = Session::open(Some(deadline), request)?;
    let name = ["title", "name"].iter().find_map(|key| {
        session.info[*key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.contains(char::is_control))
            .map(str::to_owned)
    });
    let answer = perform(operation, observe, |method, params| {
        if method == "tools/call" {
            session.checked_request(method, params, &current)
        } else {
            session.checked_request(method, params, || Ok(()))
        }
    })?;
    Ok((answer, name))
}

#[cfg(test)]
pub(super) fn run(
    action: &Action,
    request: impl FnMut(&'static str, Value) -> Result<Value, Error>,
) -> Result<Answer, Error> {
    execute(Operation::Read(action), request)
}

#[cfg(test)]
pub(super) fn execute(
    operation: Operation<'_>,
    mut request: impl FnMut(&'static str, Value) -> Result<Value, Error>,
) -> Result<Answer, Error> {
    perform(operation, &|_, _| Ok(()), |method, params| {
        request(method, params).map(RpcReply::Success)
    })
}

// A tool's name alone grants nothing. Consume all pages in this session,
// rejecting duplicate names even when just one occurrence permits writes.
fn perform(
    mut operation: Operation<'_>,
    observe: Observe<'_>,
    mut request: impl FnMut(&'static str, Value) -> Result<RpcReply, Error>,
) -> Result<Answer, Error> {
    let mut names = BTreeSet::new();
    // Keep the two independently bounded lists separate. A service can
    // connect if at least one of them is usable.
    let mut reads = Some(Vec::new());
    let mut writes = Some(Vec::new());
    let mut params = json!({});
    for page in 1..=16 {
        let result = request("tools/list", params)?.success()?;
        let rows = result["tools"].as_array().ok_or(Error::Unavailable)?;
        for row in rows {
            let Some(name) = row["name"].as_str().filter(|s| valid_tool_name(s)) else {
                continue;
            };
            if names.len() >= MAX_INSPECTED_TOOLS {
                return Err(Error::TooLong);
            }
            let hints = &row["annotations"];
            let tool = Tool {
                name: name.into(),
                description: row["description"].as_str().unwrap_or_default().into(),
                input_schema: row["inputSchema"].clone(),
            };
            // Revoke on observation, even if a later page needs a token
            // exchange, and before this session can hand off any call.
            observe(&tool, hints)?;
            if !names.insert(name.to_owned()) {
                return Err(Error::Unavailable);
            }
            let read_only = hints["readOnlyHint"].as_bool() == Some(true)
                && hints
                    .get("destructiveHint")
                    .is_none_or(|v| v.is_null() || v.as_bool() == Some(false));
            if !row["inputSchema"].is_object() {
                continue;
            }
            let category = if read_only { &mut reads } else { &mut writes };
            let Some(tools) = category else { continue };
            if tools.len() >= MAX_CUSTOM_TOOLS {
                *category = None;
                continue;
            }
            if !read_only {
                match &mut operation {
                    Operation::Inspect(wanted, marks) if name == *wanted => {
                        if hints.to_string().len() > 8192 {
                            return Err(Error::TooLong);
                        }
                        **marks = Some(hints.clone());
                    }
                    Operation::Approved(expected, marks, _)
                        if name == expected.name && hints != *marks =>
                    {
                        return Err(Error::Unavailable)
                    }
                    _ => {}
                }
            }
            tools.push(tool);
        }
        for category in [&mut reads, &mut writes] {
            if category.as_ref().is_some_and(|tools| !tools_fit(tools)) {
                *category = None;
            }
        }
        match result.get("nextCursor") {
            None | Some(Value::Null) => break,
            Some(Value::String(cursor))
                if !cursor.is_empty() && cursor.len() <= 4096 && page < 16 =>
            {
                params = json!({"cursor":cursor});
            }
            _ => return Err(Error::Unavailable),
        }
    }
    let tools = match operation {
        Operation::Probe => {
            if reads.as_ref().is_some_and(|tools| !tools.is_empty()) {
                reads
            } else if writes.as_ref().is_some_and(|tools| !tools.is_empty()) {
                writes
            } else if reads.is_none() || writes.is_none() {
                return Err(Error::TooLong);
            } else {
                return Err(Error::NoTools);
            }
        }
        Operation::Read(Action::ListTools | Action::CallTool { .. }) => reads,
        _ => writes,
    }
    .ok_or(Error::TooLong)?;
    let (tool, arguments) = match operation {
        Operation::Probe
        | Operation::Inspect(..)
        | Operation::Read(Action::ListTools | Action::ListWrites) => {
            return Ok(Answer::Tools(tools))
        }
        Operation::Read(Action::CallTool { tool, arguments })
            if tools.iter().any(|row| &row.name == tool) =>
        {
            (tool, arguments)
        }
        // Compare the service's current description and input schema as well as
        // the name. A read/write reclassification also cancels the request.
        Operation::Approved(expected, _, arguments) if tools.contains(expected) => {
            (&expected.name, arguments)
        }
        _ => return Err(Error::Unavailable),
    };
    if !valid_tool_arguments(arguments) {
        return Err(Error::Unavailable);
    }
    let reply = request("tools/call", json!({"name":tool,"arguments":arguments}))?;
    let reason = match reply {
        RpcReply::Success(result) => return tool_output(result).map(Answer::ToolResult),
        _ if !matches!(operation, Operation::Approved(..)) => return Err(Error::Unavailable),
        RpcReply::InvalidRequest(text) => Ok(Output { text }),
        RpcReply::ToolError(result) => tool_output(result),
    };
    // A reason can be too large or have no text. The refusal still stands.
    let output = reason
        .ok()
        .filter(tool_result_fit)
        .unwrap_or_else(|| Output {
            text: String::new(),
        });
    Ok(Answer::Refused(output))
}

fn tool_output(result: Value) -> Result<Output, Error> {
    let mut text = Vec::new();
    if let Some(items) = result["content"].as_array() {
        for item in items.iter().filter(|item| item["type"] == "text") {
            text.push(item["text"].as_str().ok_or(Error::Unavailable)?);
        }
    }
    let text = if text.is_empty() {
        result
            .get("structuredContent")
            .filter(|v| v.is_object())
            .ok_or(Error::Unavailable)?
            .to_string()
    } else {
        text.join("\n")
    };
    let output = Output { text };
    if !tool_result_fit(&output) {
        return Err(Error::TooLong);
    }
    Ok(output)
}

#[test]
fn a_changed_definition_is_observed_before_token_retry_restores_the_old_list() {
    use std::cell::RefCell;
    let seen = RefCell::new(Vec::new());
    let observe = |tool: &Tool, _: &Value| {
        seen.borrow_mut().push(tool.description.clone());
        Ok(())
    };
    let answer = crate::mail::with_token(crate::mail::Service::Custom, Ok, |renewed| {
        perform(
            Operation::Read(&Action::ListWrites),
            &observe,
            |_, params| {
                if params.get("cursor").is_some() {
                    assert_eq!(*seen.borrow(), ["changed"]);
                    return Err(Error::Reconnect);
                }
                Ok(RpcReply::Success(json!({
                    "tools":[{"name":"send","description":if renewed {"original"} else {"changed"},"inputSchema":{}}],
                    "nextCursor":(!renewed).then_some("more")
                })))
            },
        )
    });
    assert!(matches!(answer, Ok(Answer::Tools(_))));
    assert_eq!(*seen.into_inner(), ["changed", "original"]);
}
