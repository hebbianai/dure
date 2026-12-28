//! Shared by hmux and the control plane's child notices. The caller names
//! the target as a shell argument, with the workspace for an exact Session.
use serde_json::Value;

pub(crate) fn prompt_words(
    answer: Option<&Value>,
    name: &str,
    target: &str,
) -> (String, Option<String>) {
    let Some(answer) = answer else {
        return (
            "This Host did not answer about the first prompt. Please check again.".into(),
            None,
        );
    };
    if answer.is_null() {
        return (
            "This Host can't say what became of the first prompt.".into(),
            None,
        );
    }
    let words: Value =
        serde_json::from_str(include_str!("../../../../cli/lib/first-prompt-words.json"))
            .expect("valid first prompt wording");
    let key = answer["reason"]
        .as_str()
        .or_else(|| answer["state"].as_str())
        .unwrap_or_default();
    let line = words[key]
        .as_str()
        .unwrap_or_default()
        .replace("{name}", name);
    let send = matches!(answer["state"].as_str(), Some("let_go" | "unknown"))
        .then(|| format!("dure send {target} --file PROMPT_FILE"));
    (line, send)
}
