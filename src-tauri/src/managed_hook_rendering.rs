//! Render hook payloads after the caller has resolved execution-side paths.
//! Local and remote adapters own path semantics; rendering only serializes text.

pub(crate) const MANAGED_PROVIDER_HOOK_SCRIPT: &[u8] =
    include_bytes!("../resources/managed-claude-hook.py");
const SHORT_SUMMARY_PLACEHOLDER: &str = "\"__DURE_CLAUDE_COMPACT_INSTRUCTION__\"";
const SEARCH_MS_PLACEHOLDER: &str = "\"__DURE_CLAUDE_COMPACT_SEARCH_MS__\"";
const HMUX_RUNTIME_PLACEHOLDER: &str = "\"__DURE_HMUX_RUNTIME_EXECUTABLE__\"";

pub(crate) fn render_managed_provider_hook_script(
    runtime_executable: &str,
) -> std::io::Result<Vec<u8>> {
    let source =
        std::str::from_utf8(MANAGED_PROVIDER_HOOK_SCRIPT).map_err(std::io::Error::other)?;
    if source.matches(HMUX_RUNTIME_PLACEHOLDER).count() != 1 {
        return Err(std::io::Error::other(
            "managed provider hook runtime placeholder is invalid",
        ));
    }
    let runtime = serde_json::to_string(runtime_executable).map_err(std::io::Error::other)?;
    let instruction = serde_json::to_string(
        include_str!("../../crates/dure-app/resources/claude-compact-instruction.txt").trim(),
    )
    .map_err(std::io::Error::other)?;
    Ok(source
        .replacen(
            SEARCH_MS_PLACEHOLDER,
            &dure_app::CLAUDE_PRE_COMPACT_SEARCH_MS_V1.to_string(),
            1,
        )
        .replacen(SHORT_SUMMARY_PLACEHOLDER, &instruction, 1)
        .replacen(HMUX_RUNTIME_PLACEHOLDER, &runtime, 1)
        .into_bytes())
}
