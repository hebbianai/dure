use crate::failures::*;
use dure_app::{
    AgentClientMessageIdV1, AgentExecutionProfileV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1, AgentTimelineEpochV1, ProviderIdV1,
};

fn binding(generation: &str) -> AgentInteractionBindingV1 {
    AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        agent_id: AgentIdV1::new("agent-1").unwrap(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-1".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: generation.into(),
            provider_epoch: format!("{generation}-epoch"),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

fn failure(code: &str) -> Option<ReattachFailure> {
    Some(ReattachFailure {
        reason_code: code.into(),
        check: None,
        waits_for: WaitsFor::Login,
    })
}

#[test]
fn a_failure_is_kept_for_its_exact_binding_until_a_runtime_registers() {
    let failures = ReattachFailures::default();
    let failed = binding("runtime-1");
    assert_eq!(failures.of(&failed), None);

    assert!(failures.keep(
        &failed,
        "managed_provider_credential_stale",
        None,
        WaitsFor::Login,
        || false
    ));
    assert_eq!(
        failures.of(&failed),
        failure("managed_provider_credential_stale")
    );
    // The same failure again tells readers nothing new; another code does.
    assert!(!failures.keep(
        &failed,
        "managed_provider_credential_stale",
        None,
        WaitsFor::Login,
        || false
    ));
    assert!(failures.keep(
        &failed,
        "managed_provider_credential_unavailable",
        None,
        WaitsFor::Login,
        || false
    ));

    // A later revision of the same runtime is the same binding.
    let mut revised = failed.clone();
    revised.binding_revision = 2;
    revised.updated_at_ms = 5;
    assert_eq!(
        failures.of(&revised),
        failure("managed_provider_credential_unavailable")
    );

    // A binding that changed is another runtime.
    assert_eq!(failures.of(&binding("runtime-2")), None);

    // A registration clears it, and says whose it was once.
    failures.registered(&failed.interaction_session_id);
    assert_eq!(failures.of(&failed), None);
    assert_eq!(
        failures.take_cleared(),
        std::slice::from_ref(&failed.agent_id)
    );
    assert!(failures.take_cleared().is_empty());
    failures.registered(&failed.interaction_session_id);
    assert!(failures.take_cleared().is_empty());

    // A stop clears it without a word.
    assert!(failures.keep(
        &failed,
        "managed_provider_credential_stale",
        None,
        WaitsFor::Login,
        || false
    ));
    failures.forget(&failed.interaction_session_id);
    assert_eq!(failures.of(&failed), None);
    assert!(failures.take_cleared().is_empty());
}

/// A reader of a newer binding drops the failure of the older one; one
/// that read the conversation before it changed leaves the newer one's.
#[test]
fn a_newer_binding_drops_the_failure_of_the_one_it_replaced() {
    let failures = ReattachFailures::default();
    let failed = binding("runtime-1");
    let mut newer = binding("runtime-2");
    newer.binding_revision = 2;
    assert!(failures.keep(
        &newer,
        "managed_provider_credential_stale",
        None,
        WaitsFor::Login,
        || false
    ));
    assert_eq!(failures.of(&failed), None);
    assert!(failures.of(&newer).is_some());

    let failures = ReattachFailures::default();
    assert!(failures.keep(
        &failed,
        "managed_provider_credential_stale",
        None,
        WaitsFor::Login,
        || false
    ));
    assert_eq!(failures.of(&newer), None);
    assert_eq!(failures.of(&failed), None, "the newer binding dropped it");
}

/// One name for the code and the input queued first, whichever runtime
/// the failure was kept for: a retry that writes a new binding and fails
/// the same way is the same wait.
#[test]
fn each_wait_is_named_by_its_code_and_first_queued_input() {
    let first = AgentClientMessageIdV1::new("message-1").unwrap();
    let wait = failure("managed_provider_credential_stale")
        .unwrap()
        .waiting(&first);
    assert_eq!(
        wait,
        PersonWait {
            reason_code: "managed_provider_credential_stale".into(),
            check: None,
            waits_for: WaitsFor::Login,
            attention_id: "login:managed_provider_credential_stale:message-1".into(),
        }
    );
    // A park is another wait than a login's, whatever the code, and a
    // wait on a person is another again.
    let parked = ReattachFailure {
        reason_code: "managed_provider_stop_failed".into(),
        check: None,
        waits_for: WaitsFor::Resume,
    }
    .waiting(&first);
    assert_eq!(
        parked.attention_id,
        "resume:managed_provider_stop_failed:message-1"
    );
    let explicit = ReattachFailure {
        reason_code: "managed_provider_request_invalid".into(),
        check: None,
        waits_for: WaitsFor::Person,
    }
    .waiting(&first);
    assert_eq!(
        explicit.attention_id,
        "person:managed_provider_request_invalid:message-1"
    );
}

/// A park is kept and cleared as a login is, and the same runtime
/// parked after its login failed, or the other way, tells readers
/// something new: one wait a conversation at most, the newest.
#[test]
fn a_park_replaces_a_login_failure_and_is_cleared_the_same_way() {
    let failures = ReattachFailures::default();
    let failed = binding("runtime-1");
    let code = "managed_provider_recovery_required";
    assert!(failures.keep(&failed, code, None, WaitsFor::Login, || false));
    assert!(failures.keep(&failed, code, None, WaitsFor::Resume, || false));
    assert!(!failures.keep(&failed, code, None, WaitsFor::Resume, || false));
    assert_eq!(
        failures.of(&failed).map(|kept| kept.waits_for),
        Some(WaitsFor::Resume)
    );

    failures.registered(&failed.interaction_session_id);
    assert_eq!(failures.of(&failed), None);
    assert_eq!(
        failures.take_cleared(),
        std::slice::from_ref(&failed.agent_id)
    );

    assert!(failures.keep(&failed, code, None, WaitsFor::Resume, || false));
    failures.forget(&failed.interaction_session_id);
    assert_eq!(failures.of(&failed), None);
    assert!(!failures.keep(&failed, code, None, WaitsFor::Resume, || true));
    assert_eq!(failures.of(&failed), None);
}

/// A login refused by a check of its account's folder keeps that check,
/// and the same login with another check, or none, tells readers
/// something new.
#[test]
fn a_failed_check_of_the_folder_is_kept_with_the_login() {
    let failures = ReattachFailures::default();
    let failed = binding("runtime-1");
    let unavailable = "managed_provider_credential_unavailable";
    let linked = Some("provider_account_login_untrusted");
    assert!(failures.keep(&failed, unavailable, linked, WaitsFor::Login, || false));
    assert!(!failures.keep(&failed, unavailable, linked, WaitsFor::Login, || false));
    assert_eq!(
        failures.of(&failed).unwrap().check,
        Some("provider_account_login_untrusted")
    );
    assert!(failures.keep(&failed, unavailable, None, WaitsFor::Login, || false));
    assert_eq!(failures.of(&failed).unwrap().check, None);
}

/// A refusal names a check only from the closed list, read from the
/// detail as a launch preparation reports it, with the account in front
/// of it or not; nothing else of the detail is kept.
#[test]
fn only_a_listed_check_is_read_from_the_detail() {
    for (detail, check) in [
        (
            Some(
                "codex account acc-1 could not be prepared for launch: provider_account_login_untrusted: This account's sign-in is not a private file of this user",
            ),
            Some("provider_account_login_untrusted"),
        ),
        (
            Some("credential_overlay_io: inspect shared folder: Permission denied"),
            Some("credential_overlay_io"),
        ),
        // The sign-in file of a provider that keeps it in the folder.
        (
            Some(
                "codex account acc-1 could not be prepared for launch: credential_file_untrusted: Codex credential must be a real file owned by the current user",
            ),
            Some("credential_file_untrusted"),
        ),
        (Some("credential_file_untrusted_v2: later"), None),
        (
            Some("remote_credential_file_untrusted: Codex credential must be a real file"),
            None,
        ),
        // The account's folder, or one Dure keeps it in, is a link.
        (
            Some(
                "claude account acc-2 could not be prepared for launch: credential_directory_untrusted: profile directory must be a real directory",
            ),
            Some("credential_directory_untrusted"),
        ),
        (
            Some("credential_directory_untrusted: account root must be owned by the current user"),
            Some("credential_directory_untrusted"),
        ),
        (
            Some(PRIVATE_FOLDER_REFUSAL),
            Some("credential_directory_untrusted"),
        ),
        // The folder's code for what isn't a link or someone else's
        // folder: a race, a folder that couldn't be inspected, a home
        // that couldn't be found.
        (
            Some(
                "codex account acc-1 could not be prepared for launch: credential_directory_untrusted: profile changed while it was prepared",
            ),
            None,
        ),
        (
            Some(
                "credential_directory_untrusted: profile directory: Permission denied (os error 13)",
            ),
            None,
        ),
        (
            Some(
                "credential_directory_untrusted: inspect profile directory: Input/output error (os error 5)",
            ),
            None,
        ),
        (
            Some("credential_directory_untrusted: provider home is unavailable"),
            None,
        ),
        (
            Some(
                "remote_credential_directory_untrusted: profile directory must be a real directory",
            ),
            None,
        ),
        (
            Some(
                "claude account acc-2 could not be prepared for launch: credential_overlay_unwritable: write the new file: No space left on device",
            ),
            Some("credential_overlay_unwritable"),
        ),
        // Only a folder that couldn't be inspected names that check.
        (
            Some(
                "codex account acc-1 could not be prepared for launch: credential_overlay_io: create shared link: No space left on device",
            ),
            None,
        ),
        (
            Some(
                "codex account acc-1 could not be prepared for launch: provider_account_login_v9: later",
            ),
            None,
        ),
        (
            Some(
                "codex account acc-1 could not be prepared for launch: provider_profile_prepare_failed",
            ),
            None,
        ),
        (Some("credential_overlay_io_v2: later"), None),
        (None, None),
    ] {
        assert_eq!(preparation_check(detail), check, "{detail:?}");
    }
    assert_eq!(
        PREPARATION_CHECKS.len(),
        map("PREPARATION_CHECK_WORDS").len()
    );
}

/// The words for each check are the clients' own, and only a login that
/// can't be used is worded by its check.
#[test]
fn each_check_is_worded_as_the_clients_word_it() {
    let expected: Vec<(String, String)> = PREPARATION_CHECKS
        .iter()
        .map(|check| {
            (
                (*check).to_owned(),
                preparation_check_words(check).unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(map("PREPARATION_CHECK_WORDS"), expected);
    for words in PREPARATION_CHECKS
        .iter()
        .map(|check| preparation_check_words(check))
    {
        let words = words.unwrap();
        assert!(!words.contains('/') && !words.contains('~'), "{words}");
    }
    let linked = Some("provider_account_login_untrusted");
    for code in [
        "managed_provider_credential_unavailable",
        "claude_conversation_credential_unavailable",
    ] {
        assert_eq!(
            login_words(code, linked).as_deref(),
            Some(
                "The session's account can't be used on this backend: its sign-in is not a private file of this user, a link for example, so remove the account and add it again."
            )
        );
    }
    for code in [
        "managed_provider_credential_stale",
        "codex_app_server_credential_unavailable",
    ] {
        assert_eq!(login_words(code, linked).as_deref(), own_login_words(code));
    }
    assert_eq!(
        login_words(
            "managed_provider_credential_unavailable",
            Some("credential_overlay_v9")
        )
        .as_deref(),
        own_login_words("managed_provider_credential_unavailable")
    );
    assert_eq!(login_words("provider_login_v9", linked), None);
}

#[test]
fn a_runtime_that_took_the_conversation_meanwhile_keeps_none() {
    let failures = ReattachFailures::default();
    let failed = binding("runtime-1");
    assert!(!failures.keep(
        &failed,
        "managed_provider_credential_stale",
        None,
        WaitsFor::Login,
        || true
    ));
    assert_eq!(failures.of(&failed), None);
}

const CONTRACT: &str = include_str!("../../../../../cli/lib/contracts/agent-login-failures.mjs");

/// The part of the clients' contract between `start` and `end`.
fn part(start: &str, end: &str) -> &'static str {
    CONTRACT
        .split_once(start)
        .and_then(|(_, rest)| rest.split_once(end))
        .unwrap_or_else(|| panic!("{start} in the clients' contract"))
        .0
}

/// The strings of the list `name` in the clients' contract.
fn list(name: &str) -> Vec<String> {
    part(&format!("{name} = Object.freeze(["), "]);")
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The entries of the map `name` in the clients' contract, one a line:
/// `key: "text",`.
fn map(name: &str) -> Vec<(String, String)> {
    part(&format!("{name} = Object.freeze({{"), "});")
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let text = value.trim().trim_end_matches(',');
            let text = text.strip_prefix('"')?.strip_suffix('"')?;
            Some((key.trim().to_owned(), text.to_owned()))
        })
        .collect()
}

/// Only a code the clients word goes on the wire: the clients' list,
/// then Claude's codes for its first two, as the contract maps them.
#[test]
fn only_a_code_the_clients_word_goes_on_the_wire() {
    let mut codes = list("AGENT_LOGIN_FAILURES");
    let claude = map("RESUME_LOGIN_REFUSALS");
    for (code, failure) in &claude {
        assert_eq!(own_login_failure(code), Some(failure.as_str()), "{code}");
    }
    codes.extend(claude.into_iter().map(|(code, _)| code));
    assert_eq!(codes, OWN_LOGIN_CODES);
    for code in OWN_LOGIN_CODES {
        assert!(wire_reason_code(code), "{code}");
    }
    for code in [
        "",
        "Signed out",
        "relaunching_runtime_credential_unavailable",
    ] {
        assert!(!wire_reason_code(code), "{code:?}");
    }
}

/// The words for each failure are the clients' own, so a parent reads
/// what a person does.
#[test]
fn each_failure_is_worded_as_the_clients_word_it() {
    let expected: Vec<(String, String)> = OWN_LOGIN_CODES[..4]
        .iter()
        .map(|code| {
            (
                (*code).to_owned(),
                own_login_words(code).unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(map("OWN_LOGIN_WORDS"), expected);
    assert_eq!(
        own_login_words("claude_conversation_credential_stale"),
        own_login_words("managed_provider_credential_stale")
    );
    assert_eq!(
        own_login_words("relaunching_runtime_credential_unavailable"),
        None
    );
    assert!(clears_by_switching_again(
        "claude_conversation_credential_stale"
    ));
    assert!(!clears_by_switching_again(
        "codex_app_server_credential_stale"
    ));
    assert!(comes_back_by_itself(
        "claude_conversation_credential_unavailable"
    ));
    assert!(!comes_back_by_itself("codex_app_server_credential_stale"));
}
