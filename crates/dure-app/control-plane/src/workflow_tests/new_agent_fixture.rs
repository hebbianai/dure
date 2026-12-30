use super::*;
use crate::agent_start;
use std::sync::Weak;

pub(crate) struct StartedLauncher(
    pub(crate) FakeLauncher,
    pub(crate) workflow_launch::LaunchPromptObservation,
);

impl StartedLauncher {
    fn ready(launcher: FakeLauncher) -> Self {
        Self(launcher, workflow_launch::LaunchPromptObservation::TakenUp)
    }
}

impl workflow_launch::CredentialAwareWorkflowSessionLauncher for StartedLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        environment: hmux_client::ProviderStateEnvironment,
        predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        workflow_launch::CredentialAwareWorkflowSessionLauncher::launch_with_provider_state(
            &self.0,
            request,
            environment,
            predecessor,
        )
    }

    fn observe_launch_prompt(
        &self,
        _session: WorkflowSessionGenerationV1,
        _watch: workflow_launch::LaunchPromptWatch,
    ) -> workflow_launch::LaunchPromptObservationFuture<'_> {
        let observation = self.1;
        Box::pin(async move { Some(observation) })
    }
}

pub(crate) async fn backend_launching(
    outcomes: Vec<LaunchOutcome>,
) -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    let (root, mut state, launcher, deliverer) = fixture(outcomes).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher.clone()));
    make_fixture_mutation_authority(&mut state);
    state.phone_hub.host(Weak::new()).await.unwrap();
    (root, state, launcher, deliverer)
}

pub(super) async fn phone_recent(
    phone: &crate::phone_hub::test_support::Phone,
    limit: usize,
) -> Vec<Value> {
    phone_recent_page(phone, limit).await["items"]
        .as_array()
        .unwrap()
        .clone()
}

async fn phone_recent_page(phone: &crate::phone_hub::test_support::Phone, limit: usize) -> Value {
    use dure_hub_protocol::personal::PersonalOutcome;
    let query = json!({"read":"recent","kinds":["dm"],"limit":limit});
    let PersonalOutcome::Result(read) =
        super::team_personal_phone_tests::personal_request(phone, query).await
    else {
        panic!("expected the person's recent conversations")
    };
    read["answer"]["with"].clone()
}
