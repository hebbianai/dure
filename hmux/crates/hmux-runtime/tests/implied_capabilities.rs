//! A later Host may stop listing what `agent_state_report_v1` implies
//! (`IMPLIED_CAPABILITIES_V1`, #2037). This runs a managed Host whose list
//! names the parent alone and shows that each report field those names gate
//! still reaches it.
#![cfg(unix)]

use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, AgentStateReportCausality,
    AgentStateReportObservationFence, AgentStateReportOutcome, LocalSessionCatalog,
    LocalSessionObserver, ManagedAgentStateReporter, ManagedAttachRequest, ManagedCreateRequest,
    ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest, ObserverAttachOptions,
    ObserverEvent, PermissionMode, ProviderConversationIdentity, ProviderConversationIdentitySeed,
    SessionDescriptor, SessionSelector,
};
use hmux_host::local_protocol::{AGENT_STATE_REPORT_CAPABILITY, IMPLIED_CAPABILITIES_V1};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const OMIT_CAPABILITIES_ENV: &str = "HMUX_RUNTIME_TEST_HOST_OMIT_CAPABILITIES";

#[test]
fn a_host_that_lists_only_agent_state_reports_takes_every_field_they_imply() {
    let implied = implied_by_agent_state_reports().join(",");
    let state = tempfile::tempdir().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("--ignored")
        .arg("--exact")
        .arg("host_listing_only_agent_state_reports_fixture")
        .arg("--nocapture")
        .env(OMIT_CAPABILITIES_ENV, implied)
        .env("HOME", state.path().join("home"))
        .env("DURE_HOME", state.path().join("dure"))
        .env_remove("HEBBIAN_HOME")
        .env_remove("BEADS_ACTOR")
        .status()
        .unwrap();
    assert!(status.success(), "the isolated fixture failed: {status}");
}

#[test]
#[ignore = "run in its own process by the test above, with the implied names left off the Host's list"]
fn host_listing_only_agent_state_reports_fixture() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let runtime = Path::new(env!("CARGO_BIN_EXE_hmux-runtime"));
    let descriptor = ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "implied-create",
                "implied-session",
                "implied-workspace",
                "codex",
                PermissionMode::Default,
                &cwd,
                vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()],
                24,
                80,
            )
            .unwrap()
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new("codex", "implied-conversation").unwrap(),
            )
            .unwrap(),
        )
        .unwrap()
        .session()
        .descriptor()
        .clone();
    let _stop = StopOnDrop {
        runtime,
        cwd: &cwd,
        discovery_root: &discovery_root,
        descriptor: &descriptor,
    };
    let implied = implied_by_agent_state_reports();
    assert!(
        descriptor
            .capabilities
            .iter()
            .any(|name| name == AGENT_STATE_REPORT_CAPABILITY)
    );
    for name in implied {
        assert!(
            !descriptor.capabilities.iter().any(|listed| listed == name),
            "the fixture Host still lists {name}",
        );
    }

    let reporter =
        ManagedAgentStateReporter::new(runtime, &cwd).with_discovery_root(&discovery_root);
    let report = |report: AgentStateReport| {
        reporter
            .report_agent_state(
                ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id)
                    .unwrap(),
                report,
            )
            .unwrap()
    };

    // provider_conversation_identity_only_report_v1 and
    // provider_conversation_identity_report_fence_v1.
    let identity_only = AgentStateReport {
        identity_only: true,
        conversation_identity: Some(ProviderConversationIdentity {
            provider_id: "codex".into(),
            conversation_id: "implied-conversation".into(),
            previous_conversation_id: None,
            expected_fence: Some(descriptor.fence().unwrap()),
        }),
        ..plain_report(AgentRuntimeActivity::Waiting)
    };
    assert_eq!(report(identity_only), AgentStateReportOutcome::Applied);

    // agent_state_report_causality_v1 and agent_state_report_completion_id_v1.
    let observe = || {
        LocalSessionObserver::connect(
            &LocalSessionCatalog::new(&discovery_root),
            &SessionSelector::new(
                &descriptor.session_id,
                Some(descriptor.workspace_id.clone()),
            ),
            ObserverAttachOptions::default(),
        )
        .unwrap()
    };
    let mut observer = observe();
    let working = AgentStateReport {
        causality: Some(AgentStateReportCausality {
            sequence: 1,
            work_id: Some("implied-turn".into()),
        }),
        ..plain_report(AgentRuntimeActivity::Working)
    };
    assert_eq!(report(working), AgentStateReportOutcome::Applied);
    let completed = AgentStateReport {
        turn_completed: true,
        turn_completion_id: Some("implied-turn".into()),
        causality: Some(AgentStateReportCausality {
            sequence: 2,
            work_id: Some("implied-turn".into()),
        }),
        ..plain_report(AgentRuntimeActivity::Waiting)
    };
    // An identified completion waits until the Host sees the provider quiet,
    // then counts once.
    assert_eq!(report(completed), AgentStateReportOutcome::NoOp);
    wait_for_completed_turns(&mut observer, "1");
    observer.detach().unwrap();

    // agent_state_report_observation_fence_v1: fenced to what an observer saw.
    let observer = observe();
    let snapshot = &observer.attachment().initial_snapshot;
    let boundary = AgentStateReportObservationFence {
        terminal_epoch: snapshot.terminal_epoch.clone(),
        runtime_revision: snapshot
            .agent_runtime_state
            .as_ref()
            .unwrap()
            .revision
            .parse()
            .unwrap(),
        output_sequence: snapshot.sequence_through.parse().unwrap(),
    };
    observer.detach().unwrap();
    let fenced = AgentStateReport {
        attention: AgentRuntimeAttention::Error,
        expected_observation: Some(boundary),
        ..plain_report(AgentRuntimeActivity::Waiting)
    };
    assert_eq!(report(fenced), AgentStateReportOutcome::Applied);
}

fn wait_for_completed_turns(observer: &mut LocalSessionObserver, count: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            Instant::now() < deadline,
            "the Host never counted the identified completion"
        );
        match observer.read_event().unwrap() {
            Some(ObserverEvent::AgentRuntimeState(state))
                if state.turn_completed_count == count =>
            {
                return;
            }
            Some(_) => {}
            None => panic!("the observer disconnected before the completion counted"),
        }
    }
}

fn implied_by_agent_state_reports() -> &'static [&'static str] {
    IMPLIED_CAPABILITIES_V1
        .iter()
        .find(|(parent, _)| *parent == AGENT_STATE_REPORT_CAPABILITY)
        .map(|(_, implied)| *implied)
        .unwrap()
}

fn plain_report(activity: AgentRuntimeActivity) -> AgentStateReport {
    AgentStateReport {
        approval_request: None,
        question_request: None,
        progress: None,
        identity_only: false,
        activity,
        attention: AgentRuntimeAttention::None,
        turn_completed: false,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        conversation_identity: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        turn_failure: None,
        resolved_startup_gate: None,
    }
}

/// Stops the fixture's session however the fixture ends.
struct StopOnDrop<'a> {
    runtime: &'a Path,
    cwd: &'a Path,
    discovery_root: &'a Path,
    descriptor: &'a SessionDescriptor,
}

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        let descriptor = self.descriptor;
        let Ok(request) = ManagedStopRequest::new(
            "implied-stop",
            &descriptor.session_id,
            &descriptor.workspace_id,
        )
        .and_then(|request| {
            request.with_expected_fence(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                descriptor.channel_epoch.parse().unwrap_or_default(),
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        }) else {
            return;
        };
        let _ = ManagedSessionStopper::new(self.runtime, self.cwd)
            .with_discovery_root(self.discovery_root)
            .stop(request);
    }
}
