//! An Antigravity agent moves to another account and goes on in the same
//! conversation (#2046). The Hosts, the stop and the folders are real; a
//! script stands in for agy, on made-up conversations in a temporary home.

use super::native_at_rest_tests::{ask, held};
use super::*;
use dure_app::AgentRuntimeAtRestStore;
use hmux_client::{AgentRuntimeActivity, AgentRuntimeAttention};

const AGY: &str = "antigravity";
const STATE: &str = ".gemini/antigravity-cli";
const OTHER: &str = "22222222-2222-4222-8222-222222222222";
const PROJECTS: &str = ".gemini/config/projects";
/// A project that only `work` knows, with a permission given there.
const GARDEN: &str = r#"{"id":"garden","name":"Garden","permissionGrants":{"permissionGrants":{"allow":["command(*)"]}}}"#;

/// Finds its conversation by its folder and locks it while it is open. The
/// conversation names its project; like agy 1.6.1, it goes on only where the
/// account has a record of that project. A process of its own session keeps
/// the lock two seconds longer, as a server agy left behind would.
const STAND_IN: &str = r#"#!/usr/bin/env python3
import fcntl, json, os, subprocess, sys, time

arguments = sys.argv[1:]
events = os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])), "events")
folder = arguments[arguments.index("--gemini_dir") + 1]
conversation = arguments[arguments.index("--conversation") + 1]
account = os.path.basename(os.path.dirname(folder))
state = os.path.join(folder, "antigravity-cli")
database = os.path.join(state, "conversations", conversation + ".db")

def event(text):
    with open(events, "a") as file:
        file.write(f"{account} {text}\n")

if not os.path.exists(database):
    event("has no such conversation")
    sys.exit(3)
lock = open(os.path.join(state, "presence", conversation + ".lock"), "a")
try:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    event("opened")
except OSError:
    event("found it already open")
with open(database) as file:
    project = file.readline().split()[-1]
try:
    with open(os.path.join(folder, "config", "projects", project + ".json")) as file:
        record = json.load(file)
    allows = "what work allowed" if "permissionGrants" in record else "nothing allowed yet"
    event(f"went on in {record['name']} with {allows}")
except OSError:
    event("found no record of its project")
with open(database, "a") as file:
    file.write(f"turn on {account}\n")
subprocess.Popen(
    [sys.executable, "-c", """
import os, sys, time
while os.getppid() == int(sys.argv[1]):
    time.sleep(0.02)
time.sleep(2)
open(sys.argv[2], "a").write(sys.argv[3] + " let go\\n")
""", str(os.getpid()), events, account],
    start_new_session=True, pass_fds=[lock.fileno()],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

while True:
    time.sleep(60)
"#;

struct Accounts {
    hmux: RealHmux,
    state: ServiceState,
    home: std::path::PathBuf,
    profiles: Vec<AgentExecutionProfileV1>,
}

impl Accounts {
    /// Two accounts from before accounts shared conversations, each with one
    /// of its own; `work` also has the agent's.
    async fn new() -> Self {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        write_fixture_executable(root.path().join("agy-fixture"), STAND_IN);
        // The lines of the launcher Dure gives agy, without its hooks.
        let launcher = root.path().join("agy-launch.sh");
        write_fixture_executable(
            &launcher,
            format!(
                "#!/bin/sh\nset -u\n{}exec \"$@\"\n",
                dure_app::provider_account_invocation_v1(AGY)
                    .unwrap()
                    .launcher_lines()
            ),
        );
        state.agent_providers = Arc::new(provider_extension::test_integrated_provider_registry(
            AGY,
            root.path().join("agy-fixture").to_str().unwrap(),
            dure_app::ProviderRuntimeIntegrationV1::CommandWrapper {
                path: launcher.to_str().unwrap().into(),
            },
            None,
        ));
        let home = state
            .descriptor
            .database_path
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap();
        let mut profiles = Vec::new();
        for (name, conversations) in [("work", vec![CONVERSATION, OTHER]), ("home", vec![])] {
            let folder = format!("antigravity-{name}");
            let agy = home.join("accounts").join(&folder).join(STATE);
            for part in ["conversations", "brain", "annotations", "presence"] {
                fs::create_dir_all(agy.join(part)).unwrap();
            }
            for private in [
                home.join("accounts"),
                home.join("accounts").join(&folder),
                home.join("accounts").join(&folder).join(".gemini"),
                agy.clone(),
            ] {
                fs::set_permissions(private, fs::Permissions::from_mode(0o700)).unwrap();
            }
            for id in conversations {
                fs::write(
                    agy.join(format!("conversations/{id}.db")),
                    "begun in garden\n",
                )
                .unwrap();
                fs::write(agy.join(format!("presence/{id}.lock")), "").unwrap();
            }
            if name == "work" {
                let projects = home.join("accounts").join(&folder).join(PROJECTS);
                fs::create_dir_all(&projects).unwrap();
                fs::write(projects.join("garden.json"), GARDEN).unwrap();
            }
            let profile = state
                .credential_profiles
                .register(
                    provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                        schema_version: 1,
                        provider_id: AGY.into(),
                        reference_id: name.into(),
                        profile_directory_name: folder,
                    },
                )
                .await
                .unwrap();
            profiles.push(AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id,
                credential_generation: Some(profile.credential_generation),
            });
        }
        let hmux = RealHmux::install(root, &mut state);
        Self {
            hmux,
            state,
            home,
            profiles,
        }
    }

    fn agy(&self, account: &str) -> std::path::PathBuf {
        self.home
            .join(format!("accounts/antigravity-{account}"))
            .join(STATE)
    }

    fn events(&self) -> Vec<String> {
        fs::read_to_string(self.hmux.root.join("events"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    async fn until(&self, event: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !self.events().iter().any(|seen| seen == event) {
            assert!(
                std::time::Instant::now() < deadline,
                "{event} in {:?}",
                self.events()
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    async fn until_count(&self, count: usize) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while self.events().len() < count {
            assert!(
                std::time::Instant::now() < deadline,
                "{count} events in {:?}",
                self.events()
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// The agent, idle in its conversation on `work`.
    async fn agent(&self, key: &str) -> (AgentIdV1, WorkflowSessionGenerationV1) {
        let provider_id = ProviderIdV1::new(AGY).unwrap();
        let prepared = self
            .state
            .credential_profiles
            .prepare_for_launch(&provider_id, &self.profiles[0])
            .await
            .unwrap();
        let path = |name: &str| self.hmux.root.join(name).to_str().unwrap().to_owned();
        let source = self
            .state
            .credential_aware_workflow_launcher
            .launch_with_provider_state(
                WorkflowSessionLaunchRequestV1 {
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    launch_idempotency_key: key.into(),
                    session_id: key.into(),
                    workspace_id: "workspace-1".into(),
                    provider_id,
                    provider_conversation_ref: Some(CONVERSATION.into()),
                    permission_mode: ProviderPermissionModeV1::Default,
                    provider_executable: path("agy-launch.sh"),
                    provider_arguments: vec![
                        path("agy-fixture"),
                        "--conversation".into(),
                        CONVERSATION.into(),
                    ],
                    provider_resume: None,
                    initial_prompt: None,
                    working_directory: self.hmux.root.to_str().unwrap().into(),
                    prelaunch_command: None,
                    first_run_prompts: Vec::new(),
                    unattended: false,
                },
                prepared.environment(),
                None,
            )
            .await
            .unwrap()
            .session;
        let agent_id = AgentIdV1::new(format!("{key}-agent")).unwrap();
        // The backend knows no conversation yet, as for a Run no app shows:
        // the switch asks the Host, which heard it from agy's hook.
        bind_source_profile(
            &self.state,
            &agent_id,
            &source,
            None,
            self.profiles[0].clone(),
        )
        .await;
        self.until("antigravity-work opened").await;
        state_reporter::report_conversation(
            &self.hmux,
            &source,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
            Some(CONVERSATION),
        );
        (agent_id, source)
    }

    fn to_home(
        &self,
        agent_id: &AgentIdV1,
        share_conversations: bool,
    ) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations,
            target_execution_profile: Some(self.profiles[1].clone()),
            target_launch_selection: None,
            target_provider_id: None,
        }
    }

    async fn own_conversations(&self) -> serde_json::Value {
        crate::provider_recovery_api::invoke(
            &self.state,
            "provider_recovery.get",
            &json!({ "schemaVersion": 1, "providerId": AGY }),
        )
        .await
        .unwrap()["ownConversations"]
            .clone()
    }
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-shared-conversations"]
async fn an_agy_conversation_goes_on_under_another_account_uses_real_hmux() {
    let accounts = Accounts::new().await;
    let (agent_id, source) = accounts.agent("shared").await;
    let original = accounts.hmux.session(&source);
    let own: Vec<_> = accounts
        .own_conversations()
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|one| (one["referenceId"].clone(), one["keptFolder"].clone()))
        .collect();
    assert_eq!(
        own,
        ["home", "work"].map(|name| (
            json!(name),
            json!(format!(
                "~/accounts/antigravity-{name}/{STATE}/before-sharing"
            ))
        ))
    );

    // Nobody agreed: refused, with the agent and the folders as they were.
    let refused = agent_runtime_transition_apply::apply(
        &accounts.state,
        "not-agreed",
        accounts.to_home(&agent_id, false),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "account_switch_shares_conversations");
    // Agreed, but agy has another conversation of the account open.
    let held = fs::File::open(accounts.agy("work").join(format!("presence/{OTHER}.lock"))).unwrap();
    let locked = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&held), libc::LOCK_EX) };
    assert_eq!(locked, 0);
    let refused = agent_runtime_transition_apply::apply(
        &accounts.state,
        "in-use",
        accounts.to_home(&agent_id, true),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "account_conversations_in_use", "{refused:?}");
    drop(held);
    let untouched = accounts.hmux.session(&source);
    assert!(untouched.same_generation(&original));
    assert_eq!(untouched.lifecycle, hmux_client::SessionLifecycle::Ready);
    for name in ["work", "home"] {
        assert!(!accounts.agy(name).join("before-sharing").exists());
    }

    let receipt = agent_runtime_transition_apply::apply(
        &accounts.state,
        "agreed",
        accounts.to_home(&agent_id, true),
    )
    .await
    .unwrap();
    let receipt = serde_json::to_value(&receipt).unwrap();
    assert_eq!(receipt["selectionRevision"], 2, "{receipt}");
    assert_eq!(receipt["providerConversationRef"], CONVERSATION);
    RealHmux::assert_exited(&original).await;
    accounts.until_count(5).await;
    // The new agy opened the conversation after everything of the old one had
    // let it go, also what outlived its terminal. It knows the project, and
    // asks again there.
    assert_eq!(
        accounts.events(),
        [
            "antigravity-work opened",
            "antigravity-work went on in Garden with what work allowed",
            "antigravity-work let go",
            "antigravity-home opened",
            "antigravity-home went on in Garden with nothing allowed yet",
        ]
    );
    let shared = accounts.home.join(STATE);
    let conversation = format!("conversations/{CONVERSATION}.db");
    for folder in [&shared, &accounts.agy("work"), &accounts.agy("home")] {
        assert_eq!(
            fs::read_to_string(folder.join(&conversation)).unwrap(),
            "begun in garden\nturn on antigravity-work\nturn on antigravity-home\n"
        );
        assert!(folder.join(format!("conversations/{OTHER}.db")).is_file());
    }
    assert_eq!(
        fs::read_to_string(
            accounts
                .agy("work")
                .join("before-sharing")
                .join(&conversation)
        )
        .unwrap(),
        "begun in garden\nturn on antigravity-work\n"
    );
    assert_eq!(accounts.own_conversations().await, json!([]));

    agent_runtime_close_apply::apply(
        &accounts.state,
        "close-shared-conversation-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// What its person agreed to for an account holds while that account waits
/// (#3902). A request that replaces the change, and the same change asked
/// at once, name the account and not the agreement: no client is shown it,
/// so none could say it again.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-shared-conversations"]
async fn an_agreement_holds_for_the_account_that_waits_uses_real_hmux() {
    let accounts = Accounts::new().await;
    let (agent_id, source) = accounts.agent("agreed").await;
    let original = accounts.hmux.session(&source);
    state_reporter::report_conversation(
        &accounts.hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );

    // Nobody agreed: nothing waits.
    let refused = ask(
        &accounts.state,
        "waits-not-agreed",
        &accounts.to_home(&agent_id, false),
        json!({}),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "account_switch_shares_conversations");
    assert_eq!(held(&accounts.state, &agent_id).await, None);

    let waits = ask(
        &accounts.state,
        "waits-agreed",
        &accounts.to_home(&agent_id, true),
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"account": {"id": "home"}}),
        "{waits}"
    );

    // The request that replaces it names the account again.
    let again = ask(
        &accounts.state,
        "waits-again",
        &accounts.to_home(&agent_id, false),
        json!({"replaces": waits["atRest"]["changeId"], "withinMs": 60_000}),
    )
    .await
    .unwrap();
    assert_ne!(again["atRest"]["changeId"], waits["atRest"]["changeId"]);
    let kept = held(&accounts.state, &agent_id).await.unwrap();
    assert!(kept.shares_conversations, "{kept:?}");

    // So does the same change asked at once, which ends the turn.
    let mut at_once = accounts.to_home(&agent_id, false);
    at_once.source_stop_policy = dure_app::AgentRuntimeSourceStopPolicyV1::Discard;
    let receipt = agent_runtime_transition_apply::apply(&accounts.state, "at-once", at_once)
        .await
        .unwrap();
    let receipt = serde_json::to_value(&receipt).unwrap();
    assert_eq!(receipt["selectionRevision"], 2, "{receipt}");
    assert_eq!(receipt["providerConversationRef"], CONVERSATION);
    assert_eq!(held(&accounts.state, &agent_id).await, None);
    RealHmux::assert_exited(&original).await;
    accounts.until("antigravity-home opened").await;
    assert!(accounts.agy("work").join("before-sharing").exists());

    agent_runtime_close_apply::apply(
        &accounts.state,
        "close-agreed-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// Only a change that still waits lends its agreement (#3902). One that
/// ended shows why and no more: its person agrees again for the next.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-shared-conversations"]
async fn an_ended_change_lends_no_agreement_uses_real_hmux() {
    let accounts = Accounts::new().await;
    let (agent_id, source) = accounts.agent("ended").await;
    let original = accounts.hmux.session(&source);
    state_reporter::report_conversation(
        &accounts.hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    let waits = ask(
        &accounts.state,
        "ended-agreed",
        &accounts.to_home(&agent_id, true),
        json!({}),
    )
    .await
    .unwrap();
    let change_id = waits["atRest"]["changeId"].as_str().unwrap();
    accounts
        .state
        .store
        .end_agent_runtime_at_rest_change(&agent_id, change_id, "qa_target_rejected")
        .await
        .unwrap();

    // The request that replaces it has to carry the agreement itself.
    let refused = ask(
        &accounts.state,
        "ended-again",
        &accounts.to_home(&agent_id, false),
        json!({"replaces": change_id}),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "account_switch_shares_conversations");

    // So does the same change asked at once, and the turn goes on.
    let mut at_once = accounts.to_home(&agent_id, false);
    at_once.source_stop_policy = dure_app::AgentRuntimeSourceStopPolicyV1::Discard;
    let refused = agent_runtime_transition_apply::apply(&accounts.state, "ended-at-once", at_once)
        .await
        .map(|receipt| serde_json::to_value(&receipt).unwrap())
        .unwrap_err();
    assert_eq!(refused.code, "account_switch_shares_conversations");
    assert!(accounts.hmux.session(&source).same_generation(&original));

    // The ended change stays to be read, with why it ended.
    let kept = held(&accounts.state, &agent_id).await.unwrap();
    assert_eq!(kept.change_id, change_id);
    assert_eq!(kept.cause.as_deref(), Some("qa_target_rejected"));

    agent_runtime_close_apply::apply(
        &accounts.state,
        "close-ended-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}
