//! Managed Hosts still negotiate the names implied by their session class
//! and accept every field implied by `agent_state_report_v1` (#2037).
#![cfg(unix)]

use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, AgentStateReportCausality,
    AgentStateReportObservationFence, AgentStateReportOutcome, ConnectionOptions, LocalAttachRole,
    LocalSessionCatalog, LocalSessionObserver, ManagedAgentStateReporter, ManagedAttachRequest,
    ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest,
    ObserverAttachOptions, PermissionMode, ProviderConversationIdentity,
    ProviderConversationIdentitySeed, ProviderStateEnvironment, ReportWait, SessionDescriptor,
    SessionSelector,
};
use hmux_host::local_discovery::SessionClass;
use hmux_host::local_protocol::{
    AGENT_STATE_REPORT_CAPABILITY, IMPLIED_CAPABILITIES_V1, ImpliedBy,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const OMIT_CAPABILITIES_ENV: &str = "HMUX_RUNTIME_TEST_HOST_OMIT_CAPABILITIES";

#[test]
fn a_host_that_lists_only_agent_state_reports_takes_every_field_they_imply() {
    run_isolated_fixture(
        "host_listing_only_agent_state_reports_fixture",
        implied_by(ImpliedBy::Capability(AGENT_STATE_REPORT_CAPABILITY)),
    );
}

#[test]
fn a_managed_host_that_lists_none_of_the_names_its_class_implies_still_offers_them() {
    run_isolated_fixture(
        "managed_host_listing_none_of_its_class_names_fixture",
        implied_by(ImpliedBy::SessionClass(SessionClass::Managed)),
    );
}

/// Runs `fixture` in its own process, with `omitted` left off every Host list
/// it starts and a selector set that the fixture's provider must not inherit.
fn run_isolated_fixture(fixture: &str, omitted: &[&str]) {
    let state = tempfile::tempdir().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("--ignored")
        .arg("--exact")
        .arg(fixture)
        .arg("--nocapture")
        .env(OMIT_CAPABILITIES_ENV, omitted.join(","))
        .env("HOME", state.path().join("home"))
        .env("DURE_HOME", state.path().join("dure"))
        .env("OPENAI_API_KEY", "inherited-selector")
        .env_remove("HEBBIAN_HOME")
        .env_remove("BEADS_ACTOR")
        .status()
        .unwrap();
    assert!(
        status.success(),
        "the isolated fixture {fixture} failed: {status}"
    );
}

#[test]
#[ignore = "run in its own process by the test above, with the class's names left off the Host's list"]
fn managed_host_listing_none_of_its_class_names_fixture() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let selected_home = state.path().join("selected-home");
    std::fs::create_dir(&selected_home).unwrap();
    let marker = state.path().join("provider-environment");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let runtime = Path::new(env!("CARGO_BIN_EXE_hmux-runtime"));
    // provider_state_environment_v1 and provider_state_environment_removal_v1:
    // the create sets one selector and removes an inherited one.
    let environment = ProviderStateEnvironment::from_mutations(
        BTreeMap::from([(
            "CODEX_HOME".to_string(),
            selected_home.to_string_lossy().into_owned(),
        )]),
        BTreeSet::from(["OPENAI_API_KEY".to_string()]),
    )
    .unwrap();
    let created = ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "class-create",
                "class-session",
                "class-workspace",
                "codex",
                PermissionMode::Default,
                &cwd,
                vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "printf '%s|%s' \"$CODEX_HOME\" \"${OPENAI_API_KEY-removed}\" > \"$1\"; sleep 120"
                        .into(),
                    "--".into(),
                    marker.to_string_lossy().into_owned(),
                ],
                24,
                80,
            )
            .unwrap()
            .with_provider_state_environment(environment)
            .unwrap(),
        )
        .unwrap();
    let descriptor = created.session().descriptor();
    let _stop = StopOnDrop {
        runtime,
        cwd: &cwd,
        discovery_root: &discovery_root,
        descriptor,
    };
    let implied = implied_by(ImpliedBy::SessionClass(SessionClass::Managed));
    let mut observer = created
        .session()
        .connect_with_options(
            ConnectionOptions::new(LocalAttachRole::Observer, None)
                .with_optional_capabilities(implied),
        )
        .unwrap();
    for name in implied {
        assert!(
            !descriptor.capabilities.iter().any(|listed| listed == name),
            "the fixture Host still lists {name}",
        );
        assert!(observer.supports(name), "the Host did not select {name}");
    }
    observer.detach("checked_implied_capabilities").unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let seen = loop {
        match std::fs::read_to_string(&marker) {
            Ok(seen) if !seen.is_empty() => break seen,
            _ => {
                assert!(
                    Instant::now() < deadline,
                    "the provider never recorded its environment"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    assert_eq!(seen, format!("{}|removed", selected_home.display()));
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
                vec!["/bin/sh".into(), "-c".into(), "sleep 120".into()],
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
    let implied = implied_by(ImpliedBy::Capability(AGENT_STATE_REPORT_CAPABILITY));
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

    let reporter = ManagedAgentStateReporter::new(runtime, &cwd, ReportWait::Patient)
        .with_discovery_root(&discovery_root);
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
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let observer = observe();
        let counted = observer
            .attachment()
            .initial_snapshot
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.turn_completed_count == "1");
        observer.detach().unwrap();
        if counted {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the Host never counted the identified completion"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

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

fn implied_by(parent: ImpliedBy) -> &'static [&'static str] {
    IMPLIED_CAPABILITIES_V1
        .iter()
        .find(|(candidate, _)| *candidate == parent)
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
        compaction: None,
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
