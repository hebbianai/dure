use super::super::{session::Session, Error, Instant};
use super::{
    transport::{endpoint, pinned_until},
    Saved,
};
use dure_app::app_sign_in::relay::{
    tool_result_fit, tools_fit, valid_tool_arguments, valid_tool_name, ActionV1 as Action,
    AnswerV1 as Answer, CustomToolResultV1 as Output, CustomToolV1 as Tool, MAX_CUSTOM_TOOLS,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const MAX_INSPECTED_TOOLS: usize = 2048;

pub(super) fn session(
    saved: &Saved,
    action: &Action,
    deadline: Instant,
) -> Result<(Answer, Option<String>), Error> {
    let url = endpoint(&saved.resource)?;
    let mut session = Session::open(Some(deadline), || {
        Ok(pinned_until(&url, deadline)?
            .post(url.clone())
            .bearer_auth(&saved.access_token.0))
    })?;
    let name = ["title", "name"].iter().find_map(|key| {
        session.info[*key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.contains(char::is_control))
            .map(str::to_owned)
    });
    let answer = run(action, |method, params| session.request(method, params))?;
    Ok((answer, name))
}

// A tool's name alone grants nothing. Consume all pages in this session,
// rejecting duplicate names even when just one occurrence permits writes.
pub(super) fn run(
    action: &Action,
    mut request: impl FnMut(&'static str, Value) -> Result<Value, Error>,
) -> Result<Answer, Error> {
    let mut names = BTreeSet::new();
    let mut tools = Vec::new();
    let mut params = json!({});
    for page in 1..=16 {
        let result = request("tools/list", params)?;
        let rows = result["tools"].as_array().ok_or(Error::Unavailable)?;
        for row in rows {
            let Some(name) = row["name"].as_str().filter(|s| valid_tool_name(s)) else {
                continue;
            };
            if names.len() >= MAX_INSPECTED_TOOLS {
                return Err(Error::TooLong);
            }
            if !names.insert(name.to_owned()) {
                return Err(Error::Unavailable);
            }
            let hints = &row["annotations"];
            if hints["readOnlyHint"].as_bool() != Some(true)
                || hints
                    .get("destructiveHint")
                    .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false))
                || !row["inputSchema"].is_object()
            {
                continue;
            }
            if tools.len() >= MAX_CUSTOM_TOOLS {
                return Err(Error::TooLong);
            }
            tools.push(Tool {
                name: name.into(),
                description: row["description"].as_str().unwrap_or_default().into(),
                input_schema: row["inputSchema"].clone(),
            });
        }
        if !tools_fit(&tools) {
            return Err(Error::TooLong);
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
    match action {
        Action::ListTools => Ok(Answer::Tools(tools)),
        Action::CallTool { tool, arguments }
            if valid_tool_arguments(arguments) && tools.iter().any(|row| &row.name == tool) =>
        {
            let result = request("tools/call", json!({"name":tool,"arguments":arguments}))?;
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
            Ok(Answer::ToolResult(output))
        }
        _ => Err(Error::Unavailable),
    }
}
