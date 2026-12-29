use serde_json::{Value, json};

pub(crate) fn config_read_params(cwd: Option<&str>) -> Value {
    match cwd {
        Some(cwd) => json!({"cwd": cwd, "includeLayers": false}),
        None => json!({"includeLayers": false}),
    }
}

/// Only a readable config can tell us that there are no instructions to keep.
/// An outer `None` means we cannot safely override what Codex would use.
pub(crate) fn configured_developer_instructions(result: &Value) -> Option<Option<&str>> {
    let config = result.get("config")?.as_object()?;
    match config.get("developer_instructions") {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some((!text.is_empty()).then_some(text.as_str())),
        Some(_) => None,
    }
}

pub(crate) fn join_developer_instructions(existing: Option<&str>, guidance: &str) -> String {
    match existing.filter(|text| !text.is_empty()) {
        Some(existing) if guidance.is_empty() => existing.to_owned(),
        Some(existing) => format!("{existing}\n\n{guidance}"),
        None => guidance.to_owned(),
    }
}
