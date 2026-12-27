//! A first-run question the launch asked for, such as Claude Code's one-time
//! Code Mode question, which Claude 2.1.346 draws before it runs any hook or
//! reports any program status. The runtime reads the provider's own answer
//! from the account folder the launch selects; the Host raises the person's
//! wait while the provider stays silent past its grace, and only then. So it
//! does for a Claude that Dure gave its hooks and whose account is not signed
//! in: its onboarding is as silent, with or without a prompt to deliver.

use hmux_client::FreshAgentPromptDelivery;

use super::background_work::observe;
use super::held_fresh_prompt::{
    answer, assert_the_brief_then_the_send, reads_prompts, send_that_waits,
};
use super::*;

const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
/// The Host's grace (`NAMED_OBSTACLE_GRACE`).
const GRACE: Duration = Duration::from_secs(8);
const YES: &str = r#"{"hasCompletedOnboarding":true,"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#;

/// Draws its question and says nothing else until `$1.answer` appears, then
/// reports its program status at rest, as Claude does once it is past the
/// question, and reads prompts (`reads_prompts`).
fn questioning_provider() -> String {
    format!(
        "stty -echo; printf 'TURN_ON_FEATURE?\\r\\n'; \
         while [ ! -e \"$1.answer\" ]; do sleep 0.02; done; \
         printf '{IDLE}ANSWERED\\r\\n'; {}",
        reads_prompts()
    )
}

/// [`questioning_provider`] that first shows the Code Mode variable it started
/// with.
fn shows_code_mode() -> String {
    format!(
        "printf 'CODE_MODE=[%s]\\r\\n' \"$CLAUDE_CODE_EXPERIMENTAL_CODE_MODE\"; {}",
        questioning_provider()
    )
}

/// The folder of an account that is signed in and answered nothing else: Claude
/// asks for the sign-in before any other question.
fn signed_in_account() -> tempfile::TempDir {
    let account = tempfile::tempdir().unwrap();
    fs::write(
        account.path().join(".claude.json"),
        r#"{"hasCompletedOnboarding":true}"#,
    )
    .unwrap();
    account
}

/// The provider state of a launch on the account folder `account`.
fn account_folder(account: &std::path::Path) -> ProviderStateEnvironment {
    ProviderStateEnvironment::new(BTreeMap::from([(
        "CLAUDE_CONFIG_DIR".to_owned(),
        account.to_string_lossy().into_owned(),
    )]))
    .unwrap()
}

/// A Claude launch that asks for Code Mode on the account folder `account`.
/// The provider runs from a file named `claude`, so the Host's process scan
/// sees Claude start, which starts the grace, as it does for the real one.
fn code_mode_launch(label: &str, account: &std::path::Path) -> UnixAgentPromptFixture {
    let bin = account.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let provider = bin.join("claude");
    fs::write(&provider, questioning_provider()).unwrap();
    UnixAgentPromptFixture::with_launch(
        label,
        &format!("exec /bin/sh '{}' \"$1\"", provider.display()),
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| {
            request
                .with_provider_state_environment(account_folder(account))
                .unwrap()
                .with_first_run_prompts(vec!["experimental_code_mode".into()])
                .unwrap()
        },
    )
}

/// A Claude launch as Dure composes every one, with its hooks' settings, on the
/// account folder `account`. It asks for no feature and gets no prompt.
fn hooked_launch(label: &str, account: &std::path::Path) -> UnixAgentPromptFixture {
    let bin = account.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let provider = bin.join("claude");
    fs::write(&provider, questioning_provider()).unwrap();
    UnixAgentPromptFixture::with_launch(
        label,
        &format!(
            "exec /bin/sh '{}' \"$1\" --settings /fixture.json",
            provider.display()
        ),
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| {
            request
                .with_provider_state_environment(account_folder(account))
                .unwrap()
        },
    )
}

/// The sign-in the published state names, if any. The provider can draw its
/// screen before the Host has published a state, which then names none.
fn sign_in_of(fixture: &UnixAgentPromptFixture) -> Option<hmux_client::AgentStartupGate> {
    observe(
        &fixture.discovery_root,
        fixture.created.session().descriptor(),
    )
    .agent_runtime_state
    .as_ref()
    .and_then(|state| state.startup_gate)
}

/// The published wait: attention and the reason the Host raised it for.
fn wait_of(
    fixture: &UnixAgentPromptFixture,
) -> (
    hmux_client::AgentRuntimeAttention,
    Option<hmux_client::AgentInputReason>,
) {
    let snapshot = observe(
        &fixture.discovery_root,
        fixture.created.session().descriptor(),
    );
    let runtime = snapshot.agent_runtime_state.as_ref().unwrap();
    (runtime.attention, runtime.input_reason)
}

const RAISED: (
    hmux_client::AgentRuntimeAttention,
    Option<hmux_client::AgentInputReason>,
) = (
    hmux_client::AgentRuntimeAttention::InputRequired,
    Some(hmux_client::AgentInputReason::FirstRunPrompt),
);

fn wait_until_raised(fixture: &UnixAgentPromptFixture, raised: bool, within: Duration) {
    let deadline = Instant::now() + within;
    while (wait_of(fixture) == RAISED) != raised {
        assert!(
            Instant::now() < deadline,
            "the wait never became raised={raised}"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

/// An account that never said yes, and a provider silent past the grace:
/// the Host raises the wait, and the provider's first program status, once
/// the person answered, ends it.
#[test]
fn a_silent_provider_on_an_unanswered_account_waits_on_the_person_until_it_speaks() {
    let account = signed_in_account();
    let fixture = code_mode_launch("first-run-unanswered", account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);
    thread::sleep(GRACE - Duration::from_secs(3));
    assert_ne!(wait_of(&fixture), RAISED, "not before the grace");
    wait_until_raised(&fixture, true, Duration::from_secs(8));

    fs::write(fixture.marker("answer"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["ANSWERED"]);
    wait_until_raised(&fixture, false, Duration::from_secs(4));
    fixture.stop("first-run-unanswered");
}

/// An account never signed in, with no prompt and no feature asked for: the
/// Host reads that from the account's folder and says that the agent waits for
/// a sign-in, as it does where the provider reports that itself. A signed-in
/// account that is as silent is not raised that early, and is never called
/// signed out.
#[test]
fn a_silent_start_on_an_account_never_signed_in_waits_for_the_sign_in() {
    let signed_out = tempfile::tempdir().unwrap();
    let signed_in = signed_in_account();
    let launched = Instant::now();
    let waiting = hooked_launch("start-signed-out", signed_out.path());
    let slow = hooked_launch("start-signed-in", signed_in.path());
    wait_for_screen_text(waiting.created.session(), &["TURN_ON_FEATURE?"]);
    // A loaded computer may take longer than the grace to come here.
    let early = sign_in_of(&waiting);
    assert!(
        early.is_none() || launched.elapsed() >= GRACE,
        "not before the grace"
    );

    let deadline = Instant::now() + GRACE + Duration::from_secs(8);
    while sign_in_of(&waiting) != Some(hmux_client::AgentStartupGate::Login) {
        assert!(Instant::now() < deadline, "the sign-in was never raised");
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        wait_of(&waiting),
        (hmux_client::AgentRuntimeAttention::InputRequired, None)
    );
    assert_eq!(
        wait_of(&slow),
        (hmux_client::AgentRuntimeAttention::None, None),
        "a slow start is no alarm"
    );

    answer(&waiting, "answer", "ANSWERED");
    let deadline = Instant::now() + Duration::from_secs(4);
    while wait_of(&waiting) != (hmux_client::AgentRuntimeAttention::None, None) {
        assert!(Instant::now() < deadline, "the start never ended the wait");
        thread::sleep(Duration::from_millis(100));
    }
    waiting.stop("start-signed-out");
    slow.stop("start-signed-in");
}

/// No false raise: an account that already said yes, or a program that
/// comes to its prompt within the grace, never waits on the person.
#[test]
fn an_answered_account_or_a_program_at_its_prompt_is_never_raised() {
    let answered = tempfile::tempdir().unwrap();
    fs::write(answered.path().join(".claude.json"), YES).unwrap();
    let quiet = code_mode_launch("first-run-answered", answered.path());

    let unanswered = signed_in_account();
    let prompt = code_mode_launch("first-run-prompt", unanswered.path());
    answer(&prompt, "answer", "ANSWERED");

    thread::sleep(GRACE + Duration::from_secs(3));
    assert_ne!(wait_of(&quiet), RAISED, "an answered account");
    assert_ne!(wait_of(&prompt), RAISED, "a program at its prompt");
    quiet.stop("first-run-answered");
    prompt.stop("first-run-prompt");
}

/// A start report that comes while the question still shows, as an early
/// session start would (#2398), is no proof the question is gone: the Host
/// raises the wait after the grace, holds the brief and a `dure send` well
/// past the grace and through the person's slow answer, and lets them go
/// only once the program reports its status, the brief first.
#[test]
fn an_early_start_report_does_not_end_the_questions_hold() {
    let account = signed_in_account();
    let fixture = code_mode_launch("first-run-early-report", account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);
    fixture.report_waiting_with_identity(None);

    let mut surface = fixture.surface();
    assert!(matches!(
        surface
            .send_or_hold_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(1))
            .unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();
    let (sender, send_finished) = send_that_waits(&fixture, "the question", false);
    wait_until_raised(&fixture, true, GRACE + Duration::from_secs(4));
    assert!(
        send_finished.try_recv().is_err(),
        "the send still waits past the grace"
    );

    answer(&fixture, "answer", "ANSWERED");
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop("first-run-early-report");
}

/// A `dure send` while the question shows: its draft-guarded write waits
/// instead of answering the question, and nothing reaches the terminal. Once
/// the person answered and the provider started, the brief the Host held is
/// written first and the send after it, each once.
#[test]
fn a_send_during_the_question_waits_and_follows_the_held_brief() {
    send_during_the_question("first-run-send", false);
}

/// The same with `--ignore-draft`, which goes over a draft but never into
/// the question (#2361).
#[test]
fn an_ignore_draft_send_during_the_question_waits_and_follows_the_held_brief() {
    send_during_the_question("first-run-send-over-draft", true);
}

fn send_during_the_question(label: &str, over_draft: bool) {
    let account = signed_in_account();
    let fixture = code_mode_launch(label, account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);

    let mut surface = fixture.surface();
    assert!(matches!(
        surface
            .send_or_hold_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(1))
            .unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();

    let (sender, send_finished) = send_that_waits(&fixture, "the question", over_draft);

    // The provider reports its start once it is past the question, as
    // Claude's session start does.
    answer(&fixture, "answer", "ANSWERED");
    fixture.report_waiting_with_identity(None);
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop(label);
}

/// The person answers while the brief's own sender still waits for the
/// start: both writes wake on the provider's report, and the brief still
/// goes first. The sender waits at most the client's cap
/// (`MAX_AGENT_PROMPT_ADMISSION_WAIT_MS`); on a slow runner the brief may be
/// held by then, which goes first as well.
#[test]
fn a_send_during_the_question_follows_a_brief_its_sender_still_waits_with() {
    let account = signed_in_account();
    let fixture = code_mode_launch("first-run-send-waiting", account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);

    let mut surface = fixture.surface();
    let brief = thread::spawn(move || {
        let delivery = surface
            .send_or_hold_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(10))
            .map(drop)
            .map_err(|error| error.code().to_string());
        let _ = surface.detach();
        delivery
    });
    thread::sleep(Duration::from_millis(500));
    let (sender, send_finished) = send_that_waits(&fixture, "the question", false);

    // The provider reports its start once it is past the question, as
    // Claude's session start does.
    answer(&fixture, "answer", "ANSWERED");
    fixture.report_waiting_with_identity(None);
    assert_eq!(
        brief.join().unwrap(),
        Ok(()),
        "the brief is written or held"
    );
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop("first-run-send-waiting");
}

/// Moves a conversation onto `account` by a replacement launch that turns Code
/// Mode on, which its source did not, and hands the new session to `check`.
/// The provider shows the Code Mode variable it started with.
fn moved_onto(
    account: &std::path::Path,
    check: impl FnOnce(&std::path::Path, &hmux_client::SessionDescriptor),
) {
    const CONVERSATION: &str = "conversation-first-run-move";
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let marker = state.path().join("moved");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let provider = account.join("claude");
    fs::write(&provider, shows_code_mode()).unwrap();
    let created = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "first-run-move-create",
                "first-run-move-source",
                "first-run-move-workspace",
                "claude",
                PermissionMode::Default,
                &cwd,
                vec!["/bin/sh".into(), "-c".into(), "sleep 120".into()],
                24,
                80,
            )
            .unwrap()
            .with_required_managed_stop_request_version(
                hmux_client::MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
            )
            .unwrap()
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new("claude", CONVERSATION).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
    let source = created.session().descriptor().clone();

    let replacement = ManagedRehostReplacement::new(
        "claude",
        PermissionMode::Default,
        &cwd,
        24,
        80,
        TerminalEnvironment::default(),
        None,
        account_folder(account),
        ManagedRehostRecipe::new(
            vec![
                "/bin/sh".into(),
                provider.to_string_lossy().into_owned(),
                marker.to_string_lossy().into_owned(),
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
            ],
            None,
        )
        .unwrap(),
    )
    .unwrap()
    .with_first_run_prompts(vec!["experimental_code_mode".into()])
    .unwrap();
    let receipt = ManagedSessionRehoster::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root)
        .rehost(
            exact_managed_rehost_request("first-run-move", &source, true)
                .with_expected_provider_id("claude")
                .unwrap()
                .with_expected_conversation_id(CONVERSATION)
                .unwrap()
                .with_replacement(replacement)
                .unwrap(),
        )
        .unwrap();

    let moved = LocalSessionCatalog::new(&discovery_root)
        .list()
        .unwrap()
        .into_iter()
        .find(|descriptor| descriptor.session_id == receipt.replacement_receipt().session_id())
        .unwrap();
    check(&discovery_root, &moved);
    stop_ready_managed_test_sessions(&discovery_root, &cwd);
}

/// Waits until the moved session shows `text`.
fn wait_for_moved_text(
    discovery_root: &std::path::Path,
    moved: &hmux_client::SessionDescriptor,
    text: &str,
) {
    let attach = prepare_managed_attach_receipt(
        &LocalSessionCatalog::new(discovery_root),
        &ManagedAttachRequest::new(&moved.session_id, &moved.workspace_id).unwrap(),
    )
    .unwrap();
    let session = LocalSession::from_manifest(attach.manifest().clone()).unwrap();
    wait_for_screen_text(&session, &[text]);
}

/// Whether the Host raised the person's wait. There is no runtime state until
/// an inspection has found the program.
fn raised(discovery_root: &std::path::Path, session: &hmux_client::SessionDescriptor) -> bool {
    observe(discovery_root, session)
        .agent_runtime_state
        .as_ref()
        .is_some_and(|runtime| (runtime.attention, runtime.input_reason) == RAISED)
}

/// A conversation that goes on in an account whose record holds no yes: nobody
/// may be there to answer (#4012), so the provider starts with the feature off
/// and the Host expects no question. An account that said yes keeps it.
#[test]
fn a_move_onto_an_account_without_a_yes_starts_with_the_feature_off() {
    for (record, shown) in [(None, "CODE_MODE=[0]"), (Some(YES), "CODE_MODE=[]")] {
        let account = tempfile::tempdir().unwrap();
        if let Some(record) = record {
            fs::write(account.path().join(".claude.json"), record).unwrap();
        }
        moved_onto(account.path(), |discovery_root, moved| {
            wait_for_moved_text(discovery_root, moved, shown);
            thread::sleep(GRACE + Duration::from_secs(3));
            assert!(!raised(discovery_root, moved), "{shown}");
        });
    }
}

/// An agent that goes on without its conversation, in place of its earlier
/// session, is not asked either.
#[test]
fn a_new_conversation_in_place_of_an_earlier_session_starts_with_the_feature_off() {
    let account = tempfile::tempdir().unwrap();
    let bin = account.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let provider = bin.join("claude");
    fs::write(&provider, shows_code_mode()).unwrap();
    let fixture = UnixAgentPromptFixture::with_launch(
        "code-mode-successor",
        &format!("exec /bin/sh '{}' \"$1\"", provider.display()),
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| {
            request
                .with_provider_state_environment(account_folder(account.path()))
                .unwrap()
                .with_presentation_predecessor(
                    PresentationCheckpointPredecessor::new(
                        "earlier-session",
                        "local-user",
                        "runner_earlier",
                        1,
                        "host_earlier",
                        "terminal_earlier",
                    )
                    .unwrap(),
                )
                .unwrap()
        },
    );
    wait_for_screen_text(fixture.created.session(), &["CODE_MODE=[0]"]);
    fixture.stop("code-mode-successor");
}

/// A new agent that nobody attends is not asked either (#4452): it starts with
/// the feature off where the account's record holds no yes, and the Host
/// expects no question. An account that said yes keeps the feature.
#[test]
fn an_unattended_new_agent_starts_with_the_feature_off_unless_its_account_said_yes() {
    for (label, record, shown) in [
        ("unattended-unanswered", None, "CODE_MODE=[0]"),
        ("unattended-answered", Some(YES), "CODE_MODE=[]"),
    ] {
        let account = signed_in_account();
        if let Some(record) = record {
            fs::write(account.path().join(".claude.json"), record).unwrap();
        }
        let bin = account.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let provider = bin.join("claude");
        fs::write(&provider, shows_code_mode()).unwrap();
        let fixture = UnixAgentPromptFixture::with_launch(
            label,
            &format!("exec /bin/sh '{}' \"$1\"", provider.display()),
            std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
            "claude",
            |request| {
                request
                    .with_provider_state_environment(account_folder(account.path()))
                    .unwrap()
                    .with_first_run_prompts(vec!["experimental_code_mode".into()])
                    .unwrap()
                    .with_unattended(true)
            },
        );
        wait_for_screen_text(fixture.created.session(), &[shown]);
        thread::sleep(GRACE + Duration::from_secs(3));
        assert_ne!(wait_of(&fixture), RAISED, "{label}");
        fixture.stop(label);
    }
}

/// A record the runtime cannot read may hold the person's yes, so the feature
/// stays on. The source asked nothing, so the replacement launch's own list is
/// what raises the wait on the new Host.
#[test]
fn a_move_onto_an_account_with_an_unreadable_record_waits_on_the_person() {
    let account = tempfile::tempdir().unwrap();
    fs::write(account.path().join(".claude.json"), "not json").unwrap();
    moved_onto(account.path(), |discovery_root, moved| {
        wait_for_moved_text(discovery_root, moved, "CODE_MODE=[]");
        let deadline = Instant::now() + GRACE + Duration::from_secs(8);
        while !raised(discovery_root, moved) {
            assert!(Instant::now() < deadline, "the new Host never raised it");
            thread::sleep(Duration::from_millis(100));
        }
    });
}
