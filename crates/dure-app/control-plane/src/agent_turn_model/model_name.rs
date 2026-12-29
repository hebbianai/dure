/// The names Claude Code takes for the newest model of a family. It takes
/// others too, such as `opusplan`, that no single model answers to.
pub(crate) const CLAUDE_MODEL_FAMILIES: [&str; 4] = ["fable", "haiku", "opus", "sonnet"];

/// Splits a trailing context-window qualifier (`[1m]`) from a model identifier.
pub(crate) fn split_model_window_suffix(model: &str) -> (&str, &str) {
    match model.find('[') {
        Some(index) => (&model[..index], &model[index..]),
        None => (model, ""),
    }
}

/// Whether `candidate` is an 8-digit dated release of `canonical`
/// (`claude-haiku-5-5-20261001` for `claude-haiku-5-5`).
pub(crate) fn is_claude_dated_release(canonical: &str, candidate: &str) -> bool {
    canonical.starts_with("claude-")
        && candidate.strip_prefix(canonical).is_some_and(|rest| {
            rest.strip_prefix('-')
                .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        })
}
