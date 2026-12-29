//! A Codex Chat's switch checks the login it switches to before it stops
//! anything (#2816), and says what that check found is that login's
//! (#2662): the Chat's own login fails with the same `codex_app_server_*`
//! codes when the stop needs it. A Dure account's own login, signed out,
//! doesn't keep a switch: the stop goes on without it. Codex's own login,
//! which has no folder of Dure's, keeps one that has to attach to it.

use super::left_login_tests::{FailedLogin, Fixture, fixture};
use super::*;

/// What Codex says of the login a switch goes to.
#[derive(Clone, Copy, Debug)]
enum Target {
    SignedOut,
    /// Codex runs on a home other than the login's folder.
    OtherHome,
    SignedIn,
}

/// The Chat of `fixture`, on `codex-a` whose own login fails as `own` says,
/// admitted to switch to a second account `codex-b`, which Codex says is as
/// `target` says. Each probe notes the `CODEX_HOME` it ran on in
/// `codex.homes`.
async fn switch_to(
    own: impl Into<Option<FailedLogin>>,
    target: Target,
) -> (Fixture, AgentRuntimeTransitionRecordV1) {
    let fixture = fixture(own, "completed").await;
    let base = fixture.base();
    let (home, account) = match target {
        Target::SignedOut => (
            "$CODEX_HOME",
            "{\"account\":null,\"requiresOpenaiAuth\":true}",
        ),
        Target::OtherHome => (
            "/other/home",
            "{\"account\":{\"type\":\"chatgpt\"},\"requiresOpenaiAuth\":true}",
        ),
        Target::SignedIn => (
            "$CODEX_HOME",
            "{\"account\":{\"type\":\"chatgpt\"},\"requiresOpenaiAuth\":true}",
        ),
    };
    write_fixture_executable(
        base.join("codex"),
        format!(
            "#!/bin/sh\n[ \"$1\" = app-server ] || exit 97\n\
             printf '%s\\n' \"$CODEX_HOME\" >> \"$0.homes\"\n\
             IFS= read -r _init\n\
             printf '{{\"id\":1,\"result\":{{\"codexHome\":\"%s\"}}}}\\n' \"{home}\"\n\
             IFS= read -r _initialized\nIFS= read -r _account\n\
             printf '%s\\n' '{{\"id\":2,\"result\":{account}}}'\n"
        ),
    );
    let credential_home = base.join("home");
    owner_directory(&credential_home.join("accounts").join("codex-b"));
    let codex = ProviderIdV1::new(CODEX_PROVIDER_ID).unwrap();
    let next = execution_profile(
        &fixture.manager.store,
        &credential_home,
        Some(&CredentialFixture {
            directory_name: ProviderCredentialProfileDirectoryNameV1::new(&codex, "codex-b")
                .unwrap(),
            generation: format!("credential-v2-{}", "3".repeat(64)),
            reference_id: "codex-b".into(),
        }),
    )
    .await;
    let binding = &fixture.binding;
    let transition = fixture
        .manager
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("codex-switch-to-b").unwrap(),
            idempotency_key: "codex-switch-to-b-key".into(),
            source: fixture.selection.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: AgentProviderConversationPlanV1::resume("thread-left")
                .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: next,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: now_ms().unwrap(),
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    (fixture, transition)
}

/// The `CODEX_HOME` of each probe, in order.
fn probed(fixture: &Fixture) -> Vec<PathBuf> {
    fs::read_to_string(fixture.base().join("codex.homes"))
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .collect()
}

/// A switch to a login Codex says is signed out, or runs on another home,
/// keeps the Chat with Codex's code, and says it is that login's: the probe
/// ran on the target's folder, and nothing reached the Chat's own driver or
/// its Codex.
#[tokio::test]
async fn a_switch_kept_for_its_target_login_says_the_code_is_the_targets() {
    for (target, kind, code) in [
        (
            Target::SignedOut,
            ErrorKind::CredentialUnavailable,
            "codex_app_server_credential_unavailable",
        ),
        (
            Target::OtherHome,
            ErrorKind::CredentialStale,
            "codex_app_server_credential_stale",
        ),
    ] {
        let (fixture, transition) = switch_to(None, target).await;

        let error = fixture
            .manager
            .stop_replacement(&transition)
            .await
            .unwrap_err();

        assert_eq!(
            (error.kind, error.code.as_str()),
            (kind, code),
            "{target:?}"
        );
        assert!(error.retains_source(), "{target:?}: {error:?}");
        assert_eq!(
            error.login,
            Some(dure_app::AgentRuntimeRetainedLoginV1::Target),
            "{target:?}"
        );
        let target_home = fixture.base().join("home/accounts/codex-b");
        assert_eq!(probed(&fixture), vec![target_home], "{target:?}");
        assert!(fixture.asked_methods().is_empty(), "{target:?}");
        assert!(!fixture.stopped(), "{target:?}: {}", fixture.hmux_calls());
    }
}

/// A switch whose target can't be prepared, such as one whose folder went
/// after the switch was admitted, keeps the Chat with that refusal's own
/// code and says nothing of a login: nothing asked Codex about one.
#[tokio::test]
async fn a_switch_whose_target_can_t_be_prepared_names_no_login() {
    let (fixture, transition) = switch_to(None, Target::SignedIn).await;
    let accounts = fixture.base().join("home/accounts");
    fs::rename(accounts.join("codex-b"), accounts.join("codex-b-gone")).unwrap();

    let error = fixture
        .manager
        .stop_replacement(&transition)
        .await
        .unwrap_err();

    assert!(error.retains_source(), "{error:?}");
    assert!(
        error.code.starts_with("managed_provider_credential_"),
        "{error:?}"
    );
    assert_eq!(error.login, None);
    assert!(probed(&fixture).is_empty());
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// A Dure account's own login, signed out, doesn't keep a switch to a login
/// Codex confirms: the stop goes on without it.
#[tokio::test]
async fn a_switch_from_a_signed_out_login_to_a_good_one_stops_the_source() {
    let (fixture, transition) = switch_to(FailedLogin::SignedOut, Target::SignedIn).await;

    fixture
        .manager
        .stop_replacement(&transition)
        .await
        .unwrap_or_else(|error| panic!("{error:?}; hmux: {}", fixture.hmux_calls()));

    assert_eq!(
        probed(&fixture),
        vec![fixture.base().join("home/accounts/codex-b")]
    );
    assert!(fixture.stopped(), "{}", fixture.hmux_calls());
}

/// A move to another provider's Chat (#2857) stops the source without asking
/// Codex about a login that isn't its own, and leaves no launch folder: the
/// next runtime is the other provider's.
#[tokio::test]
async fn a_move_to_another_provider_asks_codex_nothing_and_prepares_no_folder() {
    let (fixture, mut transition) = switch_to(None, Target::SignedOut).await;
    transition.intent.target_provider_id = Some(ProviderIdV1::new("claude").unwrap());
    transition.intent.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: None,
        effort: None,
        permission_mode: Some(ProviderPermissionModeV1::Default),
    });
    transition.validate().unwrap();
    let mut target = fixture.binding.clone();
    target.runtime = transition_runtime(&transition);
    let target = runtime_files(&fixture.manager.configuration, &target).unwrap();

    fixture
        .manager
        .stop_replacement(&transition)
        .await
        .unwrap_or_else(|error| panic!("{error:?}; hmux: {}", fixture.hmux_calls()));

    assert!(fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(probed(&fixture).is_empty());
    assert!(!target.directory.exists());
}

/// A switch from a Chat whose own folder is gone, to a login Codex confirms,
/// keeps the Chat with the folder's code, the Chat's own.
#[tokio::test]
async fn a_switch_from_a_login_whose_folder_is_gone_names_the_folder() {
    let (fixture, transition) = switch_to(FailedLogin::FolderGone, Target::SignedIn).await;

    let error = fixture
        .manager
        .stop_replacement(&transition)
        .await
        .unwrap_err();

    assert_eq!(
        (error.kind, error.code.as_str()),
        (
            ErrorKind::CredentialUnavailable,
            "managed_provider_credential_unavailable"
        ),
        "{error:?}"
    );
    assert!(error.retains_source(), "{error:?}");
    assert_eq!(error.login, None);
    assert_eq!(
        probed(&fixture),
        vec![fixture.base().join("home/accounts/codex-b")]
    );
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// A Chat on Codex's own login, signed out, keeps a switch to a login Codex
/// confirms: the stop attaches to its driver on that login, which has no
/// folder of Dure's to go on without. The code is the one a signed-out
/// target gets, so only the login it names tells the two apart.
#[tokio::test]
async fn a_switch_from_codex_s_own_signed_out_login_names_no_other_login() {
    let (fixture, transition) = switch_to(FailedLogin::DefaultSignedOut, Target::SignedIn).await;

    let error = fixture
        .manager
        .stop_replacement(&transition)
        .await
        .unwrap_err();

    assert_eq!(
        (error.kind, error.code.as_str()),
        (
            ErrorKind::CredentialUnavailable,
            "codex_app_server_credential_unavailable"
        ),
        "{error:?}"
    );
    assert!(error.retains_source(), "{error:?}");
    assert_eq!(error.login, None);
    assert_eq!(
        probed(&fixture),
        vec![fixture.base().join("home/accounts/codex-b")]
    );
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}
