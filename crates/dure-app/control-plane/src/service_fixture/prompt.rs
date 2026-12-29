use super::*;

#[derive(Clone)]
pub enum DeliveryOutcome {
    Succeed,
    Fail(&'static str, bool),
}

#[derive(Clone)]
pub struct FakePromptDeliverer {
    pub(crate) outcomes: Arc<StdMutex<VecDeque<DeliveryOutcome>>>,
    requests: Arc<StdMutex<Vec<WorkflowPromptDeliveryRequestV1>>>,
    limit_menu_dismiss_outcomes: Arc<StdMutex<VecDeque<WorkflowLimitMenuDismissOutcomeV1>>>,
    limit_menu_dismiss_requests: Arc<StdMutex<Vec<WorkflowSessionGenerationV1>>>,
}

impl FakePromptDeliverer {
    pub(crate) fn new(outcomes: impl IntoIterator<Item = DeliveryOutcome>) -> Self {
        Self {
            outcomes: Arc::new(StdMutex::new(outcomes.into_iter().collect())),
            requests: Arc::new(StdMutex::new(Vec::new())),
            limit_menu_dismiss_outcomes: Arc::new(StdMutex::new(VecDeque::new())),
            limit_menu_dismiss_requests: Arc::new(StdMutex::new(Vec::new())),
        }
    }

    pub fn requests(&self) -> Vec<WorkflowPromptDeliveryRequestV1> {
        self.requests.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub(crate) fn push_limit_menu_dismiss(&self, outcome: WorkflowLimitMenuDismissOutcomeV1) {
        self.limit_menu_dismiss_outcomes
            .lock()
            .unwrap()
            .push_back(outcome);
    }

    #[cfg(test)]
    pub(crate) fn limit_menu_dismiss_requests(&self) -> Vec<WorkflowSessionGenerationV1> {
        self.limit_menu_dismiss_requests.lock().unwrap().clone()
    }
}

impl WorkflowPromptDeliverer for FakePromptDeliverer {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let terminal_epoch = request.session.terminal_epoch.clone();
        self.requests.lock().unwrap().push(request);
        let outcome = self.outcomes.lock().unwrap().pop_front().unwrap();
        Box::pin(async move {
            match outcome {
                DeliveryOutcome::Succeed => Ok(WorkflowPromptDeliveryEvidenceV1::agent_prompt(
                    terminal_epoch,
                    "4",
                    "8",
                    Some("3".into()),
                )),
                DeliveryOutcome::Fail(code, may_have_written) => {
                    Err(WorkflowPromptDeliveryFailureV1::new(code, may_have_written).unwrap())
                }
            }
        })
    }

    fn dismiss_limit_menu(
        &self,
        session: WorkflowSessionGenerationV1,
    ) -> WorkflowLimitMenuDismissFutureV1 {
        self.limit_menu_dismiss_requests
            .lock()
            .unwrap()
            .push(session);
        let outcome = self
            .limit_menu_dismiss_outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(WorkflowLimitMenuDismissOutcomeV1::Unsupported);
        Box::pin(async move { Ok(outcome) })
    }
}

#[derive(Clone)]
pub enum ActivityOutcome {
    Observed(&'static str),
    Stalled(&'static str),
    Fail(&'static str, &'static str),
}

#[derive(Clone)]
pub(crate) struct FakePromptActivityObserver {
    outcomes: Arc<StdMutex<VecDeque<ActivityOutcome>>>,
    requests: Arc<StdMutex<Vec<WorkflowPromptActivityObservationRequestV1>>>,
}

impl FakePromptActivityObserver {
    pub(crate) fn new(outcomes: impl IntoIterator<Item = ActivityOutcome>) -> Self {
        Self {
            outcomes: Arc::new(StdMutex::new(outcomes.into_iter().collect())),
            requests: Arc::new(StdMutex::new(Vec::new())),
        }
    }

    #[cfg(test)]
    pub(crate) fn requests(&self) -> Vec<WorkflowPromptActivityObservationRequestV1> {
        self.requests.lock().unwrap().clone()
    }
}

impl WorkflowPromptActivityObserver for FakePromptActivityObserver {
    fn observe(
        &self,
        request: WorkflowPromptActivityObservationRequestV1,
    ) -> WorkflowPromptActivityFutureV1 {
        self.requests.lock().unwrap().push(request);
        let outcome = self.outcomes.lock().unwrap().pop_front().unwrap();
        Box::pin(async move {
            match outcome {
                ActivityOutcome::Observed(output_seq) => Ok(WorkflowPromptActivityReceiptV1 {
                    state: WorkflowPromptActivityStateV1::Observed,
                    observed_output_seq: output_seq.into(),
                    error_code: None,
                }),
                ActivityOutcome::Stalled(output_seq) => Ok(WorkflowPromptActivityReceiptV1 {
                    state: WorkflowPromptActivityStateV1::Stalled,
                    observed_output_seq: output_seq.into(),
                    error_code: Some("workflow_prompt_stalled".into()),
                }),
                ActivityOutcome::Fail(code, output_seq) => {
                    Err(WorkflowPromptActivityFailureV1::new(code, output_seq).unwrap())
                }
            }
        })
    }
}
