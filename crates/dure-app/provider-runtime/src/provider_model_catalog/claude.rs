use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::exact_version;

/// The Claude Code version each model needs, keyed by canonical model id. The
/// Chat driver's contract test keeps its pinned SDK at or above every entry.
static MINIMUM_CLAUDE_CODE_VERSIONS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    parse_requirements(include_str!(
        "../../../control-plane/provider-drivers/claude/claude-model-requirements.json"
    ))
    .unwrap_or_default()
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Requirements {
    schema_version: u16,
    models: BTreeMap<String, Requirement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Requirement {
    minimum_claude_code_version: String,
}

fn parse_requirements(document: &str) -> Option<BTreeMap<String, String>> {
    let requirements: Requirements = serde_json::from_str(document).ok()?;
    if requirements.schema_version != 1 {
        return None;
    }
    requirements
        .models
        .into_iter()
        .map(|(model, requirement)| {
            exact_version(&requirement.minimum_claude_code_version)
                .then_some((model, requirement.minimum_claude_code_version))
        })
        .collect()
}

/// One row of Claude's `initialize` catalog. `default` is the model a launch
/// without `--model` gets. A row whose model has a recorded minimum carries
/// it, so a picker can compare it with the Claude Code that will run it.
pub(super) fn catalog_model(mut model: Value) -> Value {
    if let Some(entry) = model.as_object_mut() {
        if entry.get("value").and_then(Value::as_str) == Some("default") {
            entry.insert("isDefault".into(), Value::Bool(true));
        }
        if let Some(minimum) =
            canonical_model_id(entry).and_then(|id| MINIMUM_CLAUDE_CODE_VERSIONS.get(id))
        {
            entry.insert("minimumRuntimeVersion".into(), minimum.clone().into());
        }
    }
    model
}

/// The model a row runs: the id its alias resolves to (else its own value),
/// without a context suffix such as `[1m]`.
fn canonical_model_id(model: &Map<String, Value>) -> Option<&str> {
    let id = model
        .get("resolvedModel")
        .or_else(|| model.get("value"))?
        .as_str()?;
    Some(id.split_once('[').map_or(id, |(base, _)| base))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn recorded_requirements_parse() {
        let requirements = parse_requirements(include_str!(
            "../../../control-plane/provider-drivers/claude/claude-model-requirements.json"
        ))
        .expect("recorded requirements parse");
        assert_eq!(
            requirements.get("claude-fable-5-2").map(String::as_str),
            Some("2.1.290")
        );
        assert_eq!(*MINIMUM_CLAUDE_CODE_VERSIONS, requirements);
    }

    #[test]
    fn requirements_refuse_inexact_versions_and_unknown_shapes() {
        for document in [
            r#"{"schemaVersion":1,"models":{"claude-next-1":{"minimumClaudeCodeVersion":"2.1"}}}"#,
            r#"{"schemaVersion":1,"models":{"claude-next-1":{"minimumClaudeCodeVersion":"2.1.x"}}}"#,
            r#"{"schemaVersion":2,"models":{}}"#,
            r#"{"schemaVersion":1,"models":{},"extra":true}"#,
        ] {
            assert_eq!(parse_requirements(document), None, "{document}");
        }
    }

    #[test]
    fn rows_carry_the_minimum_of_the_model_they_resolve_to() {
        let fable = catalog_model(json!({
            "value": "fable", "resolvedModel": "claude-fable-5-2", "displayName": "Fable"
        }));
        assert_eq!(fable["minimumRuntimeVersion"], "2.1.290");
        assert!(fable.get("isDefault").is_none());

        let explicit = catalog_model(json!({"value": "claude-fable-5-2[1m]"}));
        assert_eq!(explicit["minimumRuntimeVersion"], "2.1.290");

        let default = catalog_model(json!({
            "value": "default", "resolvedModel": "claude-fable-5-2[1m]"
        }));
        assert_eq!(default["isDefault"], true);
        assert_eq!(default["minimumRuntimeVersion"], "2.1.290");

        let unrecorded = catalog_model(json!({
            "value": "haiku", "resolvedModel": "claude-haiku-5-5"
        }));
        assert!(unrecorded.get("minimumRuntimeVersion").is_none());
    }
}
