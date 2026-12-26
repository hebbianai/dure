//! A runtime that failed before Claude was bound leaves the retirement of the
//! runtime it replaced to the next one, which releases it (#3874).

use super::*;

/// The binding of an earlier runtime of `binding`'s conversation.
fn earlier_runtime(binding: &AgentInteractionBindingV1, name: &str) -> AgentInteractionBindingV1 {
    AgentInteractionBindingV1 {
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: format!("runtime-{name}"),
            provider_epoch: format!("query-{name}"),
        },
        ..binding.clone()
    }
}

impl RefusedHmuxFixture {
    fn identity(&self, binding: &AgentInteractionBindingV1) -> ClaudeDch1QueryIdentity {
        runtime_query_identity(&self.manager.configuration, binding).unwrap()
    }

    fn journal(&self, binding: &AgentInteractionBindingV1) -> ClaudeRuntimeLaunchJournalV1 {
        read_journal(
            &runtime_files(&self.manager.configuration, binding)
                .unwrap()
                .runtime_directory,
        )
        .unwrap()
    }

    /// A runtime whose launch failed before its relay started.
    fn failed_launch(
        &self,
        binding: &AgentInteractionBindingV1,
        replaces: Option<ClaudeDch1QueryIdentity>,
    ) -> PreparedClaudeRuntime {
        let mut failed = self
            .manager
            .create_runtime(
                binding,
                self.workspace_id.as_str(),
                &self.workspace,
                replaces,
            )
            .unwrap();
        failed
            .journal
            .failure_cleanup_pending(ClaudeStructuredRecordedFailureV1::RelayReadiness);
        failed.journal.failure_cleanup_completed();
        write_journal(&failed.files.runtime_directory, &failed.journal).unwrap();
        failed
    }

    /// A stopped runtime whose retirement the live SDK host holds.
    async fn retired(
        &self,
        binding: &AgentInteractionBindingV1,
        allowed_target: &ClaudeDch1QueryIdentity,
    ) -> ClaudeDch1ProviderRetirementAuthority {
        let mut source = self
            .manager
            .create_runtime(binding, self.workspace_id.as_str(), &self.workspace, None)
            .unwrap();
        let authority = self
            .manager
            .host
            .reconcile_proven_retirement(binding, &self.identity(binding), Some(allowed_target))
            .await
            .unwrap();
        source.journal.query_retired(authority.clone());
        source.journal.stopped();
        write_journal(&source.files.runtime_directory, &source.journal).unwrap();
        authority
    }

    /// The live host refuses to release a retirement it no longer holds.
    async fn assert_no_longer_held(
        &self,
        binding: &AgentInteractionBindingV1,
        authority: &ClaudeDch1ProviderRetirementAuthority,
    ) {
        assert_eq!(
            self.journal(binding).retirement_authority().unwrap().phase,
            ClaudeDch1ProviderRetirementPhase::Released
        );
        assert_eq!(
            self.manager
                .host
                .release_retirement(authority)
                .await
                .unwrap_err()
                .reason(),
            "release_retirement_remote_retirement_authority_invalid"
        );
    }
}

/// Two launches in a row failed before they bound Claude, so the first
/// runtime's retirement still names the first of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the pinned Node and Claude driver dependencies"]
async fn a_stop_after_two_failed_launches_releases_the_first_retirement() {
    let fixture = refused_hmux_fixture_with(install_sdk_host).await;
    let first = earlier_runtime(&fixture.binding, "first");
    let failed = earlier_runtime(&fixture.binding, "failed");
    let authority = fixture.retired(&first, &fixture.identity(&failed)).await;
    fixture.failed_launch(&failed, Some(fixture.identity(&first)));
    fixture.failed_launch(&fixture.binding, Some(fixture.identity(&first)));

    assert!(
        fixture
            .manager
            .stop(
                &fixture.binding.interaction_session_id,
                &fixture.binding.runtime.runtime_generation,
            )
            .await
            .unwrap()
    );
    let stopped = fixture.journal(&fixture.binding);
    assert_eq!(stopped.state(), ClaudeRuntimeLaunchStateV1::Stopped);
    assert_eq!(stopped.provider_predecessor(), None);
    fixture.assert_no_longer_held(&first, &authority).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the pinned Node and Claude driver dependencies"]
async fn a_stop_after_a_failed_resume_leaves_no_retirement_in_the_host() {
    let fixture = refused_hmux_fixture_with(install_sdk_host).await;
    let first = earlier_runtime(&fixture.binding, "first");
    let authority = fixture
        .retired(&first, &fixture.identity(&fixture.binding))
        .await;
    fixture.failed_launch(&fixture.binding, Some(fixture.identity(&first)));

    fixture
        .manager
        .resume_existing_with_detail(&fixture.selection, &fixture.binding)
        .await
        .err()
        .unwrap();
    let resumed = fixture
        .conversation_service
        .binding(&fixture.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(resumed.runtime, fixture.binding.runtime);
    assert!(
        fixture
            .manager
            .stop(
                &resumed.interaction_session_id,
                &resumed.runtime.runtime_generation,
            )
            .await
            .unwrap()
    );
    fixture.assert_no_longer_held(&first, &authority).await;
}

/// How far a runtime that never released its predecessor's retirement came.
#[derive(Clone, Copy, Debug)]
enum Unreleased {
    /// Its relay died before it bound Claude.
    RelayReady,
    /// It had bound Claude, and a later attach failed.
    FailedAfterAttach,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the pinned Node and Claude driver dependencies"]
async fn a_resume_releases_the_retirement_its_runtime_can_t_hand_on() {
    for reached in [Unreleased::RelayReady, Unreleased::FailedAfterAttach] {
        let fixture = refused_hmux_fixture_with(install_sdk_host).await;
        let first = earlier_runtime(&fixture.binding, "first");
        let authority = fixture
            .retired(&first, &fixture.identity(&fixture.binding))
            .await;
        let mut runtime = fixture
            .manager
            .create_runtime(
                &fixture.binding,
                fixture.workspace_id.as_str(),
                &fixture.workspace,
                Some(fixture.identity(&first)),
            )
            .unwrap();
        let relay = dead_relay(&runtime.files, fixture.workspace_id.as_str());
        let host_process_id = relay.host_process.process_id;
        runtime.journal.relay_ready(relay);
        fs::remove_file(&runtime.files.capability_file).unwrap();
        if matches!(reached, Unreleased::FailedAfterAttach) {
            runtime.journal.attached(host_process_id);
            runtime
                .journal
                .failure_cleanup_pending(ClaudeStructuredRecordedFailureV1::RelayReadiness);
        }
        write_journal(&runtime.files.runtime_directory, &runtime.journal).unwrap();

        fixture
            .manager
            .resume_existing_with_detail(&fixture.selection, &fixture.binding)
            .await
            .err()
            .unwrap();
        let resumed = fixture
            .conversation_service
            .binding(&fixture.binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(resumed.runtime, fixture.binding.runtime, "{reached:?}");
        assert_eq!(fixture.journal(&resumed).provider_predecessor(), None);
        fixture.assert_no_longer_held(&first, &authority).await;
    }
}

fn fixture_authority(
    source: ClaudeDch1QueryIdentity,
    allowed_target: Option<ClaudeDch1QueryIdentity>,
) -> ClaudeDch1ProviderRetirementAuthority {
    ClaudeDch1ProviderRetirementAuthority {
        source,
        allowed_target,
        source_host: ClaudeDch1HostIdentity {
            host_generation: "host-earlier".into(),
            host_instance_id: "instance-earlier".into(),
        },
        target_host: None,
        phase: ClaudeDch1ProviderRetirementPhase::Retired,
    }
}

/// A failed runtime is replaced in turn: it hands on its own retirement when
/// it had bound Claude, else that of the runtime it replaced.
#[tokio::test]
async fn a_resume_hands_a_failed_runtime_s_predecessor_to_the_next_one() {
    let fixture = refused_hmux_fixture().await;
    let first = fixture.identity(&earlier_runtime(&fixture.binding, "first"));
    fixture.failed_launch(&fixture.binding, Some(first.clone()));

    let mut asked = fixture.binding.clone();
    for had_bound in [false, true] {
        let mut handed_on = first.clone();
        if had_bound {
            handed_on = fixture.identity(&asked);
            let mut bound = fixture.journal(&asked);
            bound.consume_provider_predecessor();
            bound.set_retirement_authority(fixture_authority(handed_on.clone(), None));
            let directory = runtime_files(&fixture.manager.configuration, &asked)
                .unwrap()
                .runtime_directory;
            write_journal(&directory, &bound).unwrap();
        }
        assert_eq!(
            fixture
                .manager
                .resume_existing_with_detail(&fixture.selection, &asked)
                .await
                .err()
                .unwrap()
                .error,
            ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired
        );
        let next = fixture
            .conversation_service
            .binding(&asked.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            fixture.journal(&next).provider_predecessor(),
            Some(&handed_on)
        );
        // A retirement moves on only from a target on record as failed.
        assert_eq!(
            fixture.journal(&asked).state(),
            ClaudeRuntimeLaunchStateV1::Failed
        );
        asked = next;
    }
}

/// A workspace move records the successor in another workspace than the
/// runtime it replaces.
#[tokio::test]
async fn a_predecessor_recorded_in_another_workspace_still_admits_its_successor() {
    let fixture = refused_hmux_fixture().await;
    let first = earlier_runtime(&fixture.binding, "first");
    let authority = fixture_authority(
        fixture.identity(&first),
        Some(fixture.identity(&fixture.binding)),
    );
    let elsewhere = fixture.root.path().join("elsewhere");
    let mut source = fixture
        .manager
        .create_runtime(&first, "workspace-elsewhere", &elsewhere, None)
        .unwrap();
    source.journal.query_retired(authority.clone());
    source.journal.stopped();
    write_journal(&source.files.runtime_directory, &source.journal).unwrap();
    let target = fixture
        .manager
        .create_runtime(
            &fixture.binding,
            fixture.workspace_id.as_str(),
            &fixture.workspace,
            Some(fixture.identity(&first)),
        )
        .unwrap();

    assert_eq!(
        fixture
            .manager
            .replacement_authority_for_target(&fixture.binding, &target.journal)
            .await
            .unwrap(),
        Some(authority)
    );
}
