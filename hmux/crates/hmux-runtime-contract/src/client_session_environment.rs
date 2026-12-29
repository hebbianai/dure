/// Classify inherited client identity and messaging state at process launch.
/// Authentication and provider configuration are separate from session identity:
/// `CLAUDE_CODE_` also contains documented credentials and routing settings.
fn is_launching_client_session_env_key(key: &str) -> bool {
    const EXACT_KEYS: [&str; 8] = [
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_CHILD_SESSION",
        "CLAUDE_CODE_SESSION_ID",
        "CODEX_SESSION_ID",
        "CODEX_THREAD_ID",
        // Qwen marks commands inside its shell. A new terminal owns its own session.
        "QWEN_CODE",
        // A managed Host's normal-priority backend launch socket belongs only
        // to that managed session, never to processes or sessions started from it.
        crate::HMUX_SERVICE_LAUNCH_SOCKET_ENV,
    ];
    const MESSAGING_PREFIX: &str = "CLAUDE_CODE_MESSAGING_";
    EXACT_KEYS
        .into_iter()
        .any(|expected| names_equal(key, expected))
        || key.get(..MESSAGING_PREFIX.len()).is_some_and(|prefix| {
            if cfg!(windows) {
                prefix.eq_ignore_ascii_case(MESSAGING_PREFIX)
            } else {
                prefix == MESSAGING_PREFIX
            }
        })
}

/// Whether the launching client is a Claude Code session, which exports its own
/// Code Mode choice to every command it runs. That choice is the session's: a
/// session Dure starts from there has an account and an answer of its own.
/// Without a Claude Code session around it, the variable is the person's.
fn is_claude_session_choice(key: &str, in_claude_session: bool) -> bool {
    in_claude_session && names_equal(key, "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE")
}

fn names_equal(key: &str, expected: &str) -> bool {
    if cfg!(windows) {
        key.eq_ignore_ascii_case(expected)
    } else {
        key == expected
    }
}

/// The keys of one process environment that belong to the client session it was
/// launched from. Preserve each selected key's original spelling for the
/// platform adapter.
pub fn launching_client_session_env_keys<I, S>(present_keys: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let present: Vec<String> = present_keys
        .into_iter()
        .map(|key| key.as_ref().to_owned())
        .collect();
    let in_claude_session = present.iter().any(|key| names_equal(key, "CLAUDECODE"));
    present
        .into_iter()
        .filter(|key| {
            is_launching_client_session_env_key(key)
                || is_claude_session_choice(key, in_claude_session)
        })
        .collect()
}
