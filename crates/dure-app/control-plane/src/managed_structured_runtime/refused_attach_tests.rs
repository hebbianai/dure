//! An attach to a running provider that refuses it leaves the provider
//! running for a while: stopping it cut its turn, as a backend update did to
//! a Chat whose history it could not read (#3099), and ended the commands it
//! started. Dure can't read those, so a provider with no turn running is kept
//! too (#3100). One that refuses for longer is replaced as before.

use super::left_login_tests::{Fixture, chat_fixture, fixture};
use super::*;
use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentStartTurnIntentV1, AgentTurnIdV1,
};

/// A Codex Chat whose provider runs since an earlier backend, with a turn
/// running in its conversation when `busy`, and that refuses to resume its
/// thread.
async fn refusing_chat(busy: bool) -> Fixture {
    let fixture = fixture(None, if busy { "inProgress" } else { "completed" }).await;
    if busy {
        run_turn(&fixture).await;
    }
    fixture.refused.send_replace(Some("thread/resume"));
    fixture
}

/// A turn of `fixture`'s conversation that Dure started and nothing ended.
async fn run_turn(fixture: &Fixture) {
    fixture
        .manager
        .store
        .record_agent_turn_intent(
            &AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: fixture.binding.interaction_session_id.clone(),
                runtime: fixture.binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new("turn-running").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("message-running").unwrap(),
                input: "a long task".into(),
                requested_at_ms: 10,
            },
            None,
        )
        .await
        .unwrap();
}

async fn attach(fixture: &Fixture) -> Result<AgentInteractionBindingV1, Error> {
    fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding)
        .await
}

async fn replaced(fixture: &Fixture) -> bool {
    let current = fixture
        .manager
        .conversation_service
        .binding(&fixture.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    !current.same_runtime_authority(&fixture.binding)
}

#[tokio::test]
async fn a_refused_attach_leaves_a_provider_that_runs_a_turn_running() {
    let fixture = refusing_chat(true).await;

    let refused = attach(&fixture).await.unwrap_err();

    assert_eq!(refused.code, "managed_provider_attach_pending");
    assert_eq!(refused.kind, ErrorKind::RuntimeUnavailable);
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(!replaced(&fixture).await);

    // Recovery attaches again once Codex serves the thread.
    fixture.refused.send_replace(None);
    let attached = attach(&fixture).await.unwrap();
    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// Codex lists a thread's commands only to a client that asks for its
/// experimental API, which changes what it sends in every turn, so Dure
/// doesn't: a provider with no turn running may still run commands (#3100).
#[tokio::test]
async fn a_refused_attach_leaves_a_quiet_provider_running_too() {
    let fixture = refusing_chat(false).await;

    let refused = attach(&fixture).await.unwrap_err();

    assert_eq!(refused.code, "managed_provider_attach_pending");
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(!replaced(&fixture).await);
}

#[tokio::test]
async fn a_provider_that_refuses_for_long_is_replaced_even_in_a_turn() {
    let fixture = refusing_chat(true).await;
    attach(&fixture).await.unwrap_err();
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(15 * 60)).await;
    tokio::time::resume();
    let _ = attach(&fixture).await;

    assert!(fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(replaced(&fixture).await);
}

/// The driver that Dure 0.3.93 and older ran OpenCode behind answers a
/// connection with its server's address and speaks no ACP. With no turn
/// running it is replaced at once, and with one after the usual while.
#[tokio::test]
async fn an_idle_opencode_of_an_older_dure_is_replaced_at_once() {
    for busy in [false, true] {
        let fixture = chat_fixture(ManagedProviderKind::OpenCode, None, Some("completed")).await;
        let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
        fs::remove_file(&files.endpoint).unwrap();
        let older = tokio::net::UnixListener::bind(&files.endpoint).unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = older.accept().await {
                let address = br#"{"version":1,"port":4242,"password":"fixture"}"#;
                let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, address).await;
            }
        });
        if busy {
            run_turn(&fixture).await;
        }

        let refused = attach(&fixture).await.unwrap_err();

        assert_eq!(
            refused.code == "managed_provider_attach_pending",
            busy,
            "{refused:?}"
        );
        assert_eq!(fixture.stopped(), !busy, "{}", fixture.hmux_calls());
        assert_eq!(replaced(&fixture).await, !busy);
    }
}

/// What the conversation loop tells `fixture`'s Agent now of a turn its
/// runtime's replacement cut off: the input that tells it (#3099).
async fn cut_turn_told(fixture: &Fixture) -> Option<String> {
    let current = fixture
        .manager
        .conversation_service
        .binding(&fixture.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    crate::agent_conversation::continuation::cut_turn::cut_to_tell(
        &fixture.manager.store,
        &current,
        crate::now_ms().unwrap(),
    )
    .await
    .unwrap()
    .map(|cut| cut.input_id)
}

/// A backend update whose Codex could not resume its thread cut the turn
/// it ran (#3099). Its replacement is recovery's and moves the Agent through
/// no runtime transition, so the agent is told of the cut, once.
#[tokio::test]
async fn a_turn_a_backend_update_cut_is_told_once() {
    let fixture = refusing_chat(true).await;
    attach(&fixture).await.unwrap_err();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(15 * 60)).await;
    tokio::time::resume();
    let _ = attach(&fixture).await;
    assert!(replaced(&fixture).await);

    let (transitions, _) = fixture
        .manager
        .store
        .recent_agent_runtime_transitions()
        .await
        .unwrap();
    assert!(
        transitions
            .iter()
            .all(|transition| transition.intent.source.agent_id != fixture.binding.agent_id),
        "{transitions:?}"
    );
    let told = cut_turn_told(&fixture)
        .await
        .expect("the turn the update cut is told of");
    assert_eq!(
        cut_turn_told(&fixture).await,
        Some(told),
        "the same cut is told under the same ID, so only once"
    );
}

/// A Resume after the person's Stop, and a move to another account or
/// project, replace the runtime too, which closes the turn running in it as
/// cut off. They go through a runtime transition the store records: what the
/// person or the agent chose, so the agent is not told to go on (#3099).
#[tokio::test]
async fn a_turn_a_runtime_transition_cut_is_not_told() {
    let fixture = refusing_chat(true).await;
    // A transition changes what runs: here the model, as a switch does.
    let settings = crate::provider_turn_settings::ProviderTurnSettings {
        permission_mode: fixture.selection.permission_mode.clone(),
        model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap()),
        effort: None,
    };
    super::conformance_support::admit(&fixture.manager.store, &fixture.binding, &settings, 1).await;
    // The transition's target replaces the runtime, as its apply does.
    fixture
        .manager
        .conversation_service
        .replace_runtime(&dure_app::AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: fixture.binding.interaction_session_id.clone(),
            expected_binding_revision: fixture.binding.binding_revision,
            source: fixture.binding.runtime.clone(),
            source_execution_profile: fixture.binding.execution_profile.clone(),
            target: dure_app::AgentProviderRuntimeFenceV1 {
                runtime_generation: "transition-target".into(),
                provider_epoch: "transition-target-epoch".into(),
            },
            target_execution_profile: fixture.binding.execution_profile.clone(),
            provider_conversation_ref: fixture.binding.provider_conversation_ref.clone(),
            replaced_at_ms: crate::now_ms().unwrap(),
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert!(replaced(&fixture).await);

    assert_eq!(cut_turn_told(&fixture).await, None);
}

/// A create that Hmux refuses started no runtime, so a Resume pressed before
/// a person's fix doesn't count toward the start hold, which would refuse
/// the Resume after it (#3475).
#[tokio::test]
async fn a_refused_create_does_not_count_toward_the_start_hold() {
    let fixture = fixture(None, "completed").await;
    fixture.answer_creates(&hmux_client::ManagedCreateAdvanceBrokerResponse::refused(
        "hmux_managed_create_request_digest_conflict",
        "fixture create refused",
    ));
    let session = &fixture.binding.interaction_session_id;
    for _ in 0..4 {
        let binding = fixture
            .manager
            .conversation_service
            .binding(session)
            .await
            .unwrap()
            .unwrap();
        let refused = fixture
            .manager
            .attach_existing_runtime(&fixture.selection, &binding)
            .await
            .unwrap_err();
        assert_eq!(refused.code, CREATE_REJECTED, "{refused:?}");
    }
    assert!(!fixture.manager.launch_failures.held(session));
}

/// A Chat whose new runtimes keep failing to start, as one whose history no
/// new runtime could read, got another every few minutes for good while its
/// header said Working (#3099). The third in a row ends its session instead,
/// and none starts for a while.
#[tokio::test]
async fn a_conversation_whose_new_runtimes_keep_failing_ends_its_session_and_waits() {
    let fixture = refusing_chat(false).await;
    let session = &fixture.binding.interaction_session_id;

    let failed = |kind| fixture.manager.start_failed(&fixture.binding, kind);
    assert!(!failed(ErrorKind::LaunchFailed).await);
    assert!(!failed(ErrorKind::LaunchFailed).await);
    // A login refusal on Resume must still reach the sign-in check.
    assert!(!failed(ErrorKind::CredentialUnavailable).await);
    assert!(!failed(ErrorKind::CredentialStale).await);
    assert!(failed(ErrorKind::LaunchFailed).await);

    let page = match fixture
        .manager
        .conversation_service
        .read(&dure_app::AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            direction: dure_app::AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 10,
        })
        .await
        .unwrap()
    {
        dure_app::AgentTimelineReadV1::Page { page } => page,
        other => panic!("{other:?}"),
    };
    let outcome = crate::agent_conversation_outcome::ConversationOutcome::from_page(&page);
    let ended = page
        .rows
        .iter()
        .find(|row| Some(&row.item.item_id) == outcome.provider_exit.as_ref())
        .expect("the session reads as ended");
    assert!(
        matches!(
            &ended.item.body,
            dure_app::AgentTimelineItemBodyV1::Lifecycle { detail: Some(detail), .. }
                if detail == r#"{"reason":"runtime_start_failed"}"#
        ),
        "{ended:?}",
    );
    let observed = outcome.observation(&fixture.binding, None);
    assert_eq!(observed["activity"], "waiting", "{observed}");

    // Recovery starts nothing for a while.
    let calls = fixture.hmux_calls();
    let held = attach(&fixture).await.unwrap_err();
    assert_eq!(held.code, "managed_provider_starts_failed");
    assert_eq!(fixture.hmux_calls(), calls);
}
