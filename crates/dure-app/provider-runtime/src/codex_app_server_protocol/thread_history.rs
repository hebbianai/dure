use serde_json::Value;

/// Whether a thread's reply leaves its history to pages of turns: the server
/// pages turns (it names where they continue backwards) and answered none,
/// as Codex 0.151.0 and later answer `excludeTurns`. A reply that holds the
/// whole thread, as Codex 0.129.0 to 0.150 give once they are asked without
/// `excludeTurns` (`refuses_turn_pages`), carries every turn. Codex
/// 0.128.0 leaves the turns out without naming where they continue: its
/// reply seeds none, and the Chat keeps the turns its timeline holds.
pub(crate) fn thread_turns_paged(response: &Value) -> bool {
    response.get("turnsBackwardsCursor").is_some()
        && response
            .pointer("/thread/turns")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
}

/// `params` of a `thread/resume` that asks for the whole thread in its reply,
/// for a server that `refuses_turn_pages`.
pub(crate) fn whole_thread_params(mut params: Value) -> Value {
    if let Some(params) = params.as_object_mut() {
        params.remove("excludeTurns");
    }
    params
}
