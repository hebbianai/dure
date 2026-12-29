use super::AgentProviderCommandErrorV1;

pub(crate) use dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE as STEER_UNANSWERED;

/// The error of a steer that left Dure and got no answer: its provider may
/// have taken it. [`super::SteerPolicy`] says what it is recorded as.
pub(crate) fn steer_unanswered(provider: &str) -> AgentProviderCommandErrorV1 {
    AgentProviderCommandErrorV1::new(
        STEER_UNANSWERED,
        format!("{provider} did not confirm delivery."),
    )
}
