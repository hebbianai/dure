use super::*;
use agent_runtime_transition_apply::deferred::idle::{IdleRuntime, IdleScan, pass};
use agent_runtime_transition_apply::deferred::{WakeBodyV1, WakeMessageV1, wake};
use dure_app::{AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1};
use schedule_runtime::lifecycle;
use std::time::Duration;

fn git(directory: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Where the provider fixture records the folder each of its starts ran in.
const STARTS: &str = "provider-starts.txt";

/// Where the provider fixture records what was typed into its terminal.
const TYPED: &str = "typed-into-provider";

/// An agent a schedule started on real Hmux, asleep since the schedule
/// idle rule found it idle.
struct AsleepRun {
    hmux: RealHmux,
    state: ServiceState,
    agent: AgentIdV1,
    asleep: AgentRuntimeTransitionRecordV1,
    project_root: PathBuf,
    checkout: PathBuf,
    branch: String,
}

/// One schedule tick. Boxed, as the other large futures of these tests are,
/// so that they don't sit beside each other on a test thread's stack.
async fn tick(state: &ServiceState, at_ms: i64) {
    Box::pin(schedule_runtime::tick(state, at_ms))
        .await
        .unwrap();
}

/// Starts the fixture schedule's agent and lets it sit idle. The saved
/// opt-out stays off, as a person would leave it, and nothing asks for the
/// stop: only the idle rule acts here.
async fn hibernated_run() -> AsleepRun {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    schedule_runtime_tests::prepare_schedule(&root, &state).await;
    let project_root = dunce::canonicalize(root.path()).unwrap();
    git(&project_root, &["branch", "main"]);
    let hmux = RealHmux::install(root, &mut state);
    write_fixture_executable(
        hmux.root.join("codex-fixture"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$PWD\" >> '{}'\nstty raw -echo\nexec cat >> '{}'\n",
            hmux.root.join(STARTS).display(),
            hmux.root.join(TYPED).display()
        ),
    );
    make_fixture_mutation_authority(&mut state);
    state.runtime_idle = IdleRuntime::default();
    state
        .runtime_idle
        .configure(
            &state,
            serde_json::from_value(json!({
                "schemaVersion": 1, "expectedRevision": 0, "policy": {"mode": "disabled"},
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    tick(&state, 120_000).await;
    let (operation, agent) = state
        .store
        .scheduled_agent_spawns(None, 10)
        .await
        .unwrap()
        .remove(0);
    let spawn = state
        .store
        .agent_spawn_receipt(&operation)
        .await
        .unwrap()
        .unwrap();
    let source = spawn
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => {
                Some(session.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("real runtime launch did not commit: {spawn:?}"));
    let AgentSpawnWorktreePolicyV1::Dedicated { branch, .. } = &spawn.plan.request.worktree else {
        panic!("a default schedule uses a dedicated worktree");
    };
    let checkout = PathBuf::from(
        state
            .store
            .workspace(&spawn.plan.workspace_id)
            .await
            .unwrap()
            .unwrap()
            .root_path,
    );
    assert!(checkout.is_dir());
    // The binding learns this identity from the Host, as with a real provider.
    state_reporter::report_conversation(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
        Some(CONVERSATION),
    );
    let descriptor = hmux.session(&source);

    // Only the threshold is shortened; the page, Host clock and stop are real.
    let mut scan = IdleScan::default();
    let asleep = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            pass(&state, &mut scan, Duration::from_secs(2)).await;
            if let Some(transition) = state
                .store
                .active_agent_runtime_transition(&agent)
                .await
                .unwrap()
                && transition.is_dormant()
            {
                break transition;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    let asleep = match asleep {
        Ok(asleep) => asleep,
        Err(_) => panic!(
            "a scheduled agent hibernates despite the saved opt-out: {:?}",
            agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle(
                &state,
                &agent,
                0,
                Duration::from_secs(2),
            )
            .await
        ),
    };
    RealHmux::assert_exited(&descriptor).await;
    AsleepRun {
        branch: branch.clone(),
        hmux,
        state,
        agent,
        asleep,
        project_root,
        checkout,
    }
}

/// Both of the agent's generations ran in its checkout.
fn assert_woke_in_its_checkout(hmux: &RealHmux, checkout: &Path) {
    let started = fs::read_to_string(hmux.root.join(STARTS)).unwrap();
    assert_eq!(started.lines().count(), 2, "{started}");
    let expected = dunce::canonicalize(checkout).unwrap();
    assert!(
        started
            .lines()
            .all(|directory| dunce::canonicalize(Path::new(directory)).unwrap() == expected),
        "both generations run in the same folder: {started}"
    );
}

/// Nothing asks for the removal either. A wake brings back the checkout the
/// lifecycle pass removed while the agent slept.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME; run pnpm test:hmux-schedule"]
async fn idle_schedule_run_uses_real_hmux() {
    let AsleepRun {
        hmux,
        state,
        agent,
        asleep,
        project_root,
        checkout,
        branch,
    } = Box::pin(hibernated_run()).await;
    assert_eq!(
        serde_json::to_value(state.runtime_idle.observe(&state).await).unwrap()["configuration"],
        "disabled"
    );

    let start = git(&checkout, &["rev-parse", "HEAD"]);
    lifecycle::remove_finished_checkouts_page(&state, None).await;
    assert!(
        !checkout.exists(),
        "the stopped agent's clean, merged checkout is removed"
    );
    assert!(git(&project_root, &["branch", "--list", &branch]).is_empty());

    wake(
        &state,
        "wake-scheduled-agent",
        WakeBodyV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            operation_id: asleep.intent.operation_id.clone(),
            expected_journal_revision: asleep.journal_revision,
            expected_provider_conversation_ref: Some(CONVERSATION.into()),
            message: None,
        },
    )
    .await
    .expect("a wake brings back the removed checkout");
    assert_eq!(
        git(&checkout, &["symbolic-ref", "--short", "HEAD"]),
        branch.as_str()
    );
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), start);
    assert_woke_in_its_checkout(&hmux, &checkout);
}

/// A schedule's prompt for an agent asleep in its terminal (#3508). The
/// prompt wakes the agent, which starts in its folder, and waits. A later
/// tick types the prompt into its terminal.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME; run pnpm test:hmux-schedule"]
async fn a_prompt_for_a_hibernated_schedule_run_uses_real_hmux() {
    let AsleepRun {
        hmux,
        state,
        agent,
        asleep,
        checkout,
        ..
    } = Box::pin(hibernated_run()).await;
    Box::pin(terminal_inbox_tests::check_in(&state, &agent)).await;

    // Within the minute the agent was started in: its own schedule is not
    // due again.
    let before = now_ms().unwrap();
    tick(&state, 120_001).await;
    let woken = state
        .store
        .agent_runtime_transition(&asleep.intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        woken.state,
        AgentRuntimeTransitionStateV1::Committed,
        "the prompt wakes the agent: {woken:?}"
    );
    assert_woke_in_its_checkout(&hmux, &checkout);
    // Its first start was its schedule's too: this one is the newer.
    let (cause, started_at_ms) = last_start(&state, &agent).await;
    assert_eq!(cause, "schedule");
    assert!(
        started_at_ms >= before,
        "{started_at_ms} is before {before}"
    );

    // The Host learns the conversation from the provider, as with a real one.
    let awake = native_account_recovery_tests::current_generation(&state, &agent).await;
    state_reporter::report_conversation(
        &hmux,
        &awake,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
        Some(CONVERSATION),
    );
    // Later ticks hand the prompt on, as the schedule's loop does.
    let typed = hmux.root.join(TYPED);
    let handed_on = tokio::time::timeout(Duration::from_secs(20), async {
        for at_ms in 120_002.. {
            tick(&state, at_ms).await;
            let typed = fs::read(&typed).unwrap_or_default();
            if String::from_utf8_lossy(&typed).contains("How is it going?") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    handed_on
        .await
        .expect("the prompt is typed into the woken agent's terminal");
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    let sent = occurrences
        .iter()
        .find(|occurrence| occurrence.schedule_id.as_str() == "check-in")
        .unwrap();
    assert_eq!(sent.launch_state, dure_app::ScheduleLaunchStateV1::Started);
    assert!(
        sent.operation_id
            .as_deref()
            .is_some_and(|sent_as| sent_as.starts_with("schedule-prompt-"))
    );
}

/// A Message for an agent asleep in its terminal (#3928): the one request
/// starts it in its folder and leaves the Message with its Host, which types
/// it once the provider can take it. Asked again, it is typed no second time.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME; run pnpm test:hmux-schedule"]
async fn a_message_for_a_hibernated_schedule_run_uses_real_hmux() {
    let AsleepRun {
        hmux,
        state,
        agent,
        asleep,
        checkout,
        ..
    } = Box::pin(hibernated_run()).await;
    let body = WakeBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
        operation_id: asleep.intent.operation_id.clone(),
        expected_journal_revision: asleep.journal_revision,
        expected_provider_conversation_ref: None,
        message: Some(WakeMessageV1::Given {
            title: "[dure send · from lead]".into(),
            text: "Can you take one more look?".into(),
        }),
    };
    // The provider reports that it is up while the sender still waits.
    let comes_up = async {
        let operation = Some(&asleep.intent.operation_id);
        loop {
            let runs = state.store.agent_runtime_selection(&agent).await;
            if runs.unwrap().unwrap().selected_by_operation_id.as_ref() == operation {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let awake = native_account_recovery_tests::current_generation(&state, &agent).await;
        state_reporter::report_conversation(
            &hmux,
            &awake,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
            Some(CONVERSATION),
        );
    };
    let asked = std::time::Instant::now();
    let (woken, ()) = tokio::join!(Box::pin(wake(&state, "sender", body.clone())), comes_up);
    woken.unwrap();
    println!("woken for a message in {:?}", asked.elapsed());
    assert_woke_in_its_checkout(&hmux, &checkout);
    assert_eq!(last_start(&state, &agent).await.0, "message");

    let typed = || {
        let typed = fs::read(hmux.root.join(TYPED)).unwrap_or_default();
        let typed = String::from_utf8_lossy(&typed).into_owned();
        typed.matches("Can you take one more look?").count()
    };
    let given = tokio::time::timeout(Duration::from_secs(20), async {
        while typed() == 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    given
        .await
        .expect("the message is typed into the woken agent's terminal");
    println!(
        "its message was in the terminal after {:?}",
        asked.elapsed()
    );

    Box::pin(wake(&state, "sender", body)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(typed(), 1, "one request's message is given once");
}
