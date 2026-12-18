//! Whether a stop that cannot reach its Host may go on without the idle and
//! conversation fences only that Host could check.
use super::*;

/// What keeps a stop that cannot reach its Host from going on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedStopProviderNotGone {
    /// Discovery no longer names the exact generation the request fences.
    GenerationChanged,
    /// The exact provider generation still runs.
    ProviderLive,
    /// This member of the provider's POSIX session still runs.
    SessionMemberLive(u32),
    /// No complete reading proved the provider gone, for this reason.
    Unproven(String),
}

impl fmt::Display for ManagedStopProviderNotGone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GenerationChanged => formatter.write_str("its Hmux generation changed"),
            Self::ProviderLive => formatter.write_str("its provider still runs"),
            Self::SessionMemberLive(process_id) => write!(
                formatter,
                "process {process_id} in its provider's session still runs"
            ),
            Self::Unproven(reason) => {
                write!(formatter, "nothing proved its provider gone: {reason}")
            }
        }
    }
}

impl LocalSessionCatalog {
    /// Proves, without asking its Host, that the exact generation `request`
    /// fences has lost its provider and every member of the provider's POSIX
    /// session. A stop that cannot reach the Host may then go on without its
    /// idle and conversation fences, since nothing they protect runs. The stop
    /// broker applies the same rule before it retires the generation, so a
    /// process the provider started in a session of its own, such as a
    /// detached watch loop, neither holds the stop back nor is ended by it.
    /// Only a complete proof is `Ok`.
    pub fn require_managed_stop_provider_gone(
        &self,
        request: &ManagedStopRequest,
    ) -> Result<(), ManagedStopProviderNotGone> {
        request
            .validate_complete_fence()
            .map_err(|error| ManagedStopProviderNotGone::Unproven(error.to_string()))?;
        let descriptor = self
            .find(&SessionSelector::new(
                request.session_id(),
                Some(request.workspace_id().to_string()),
            ))
            .map_err(|error| ManagedStopProviderNotGone::Unproven(error.to_string()))?;
        if !stop_request_names_generation(request, &descriptor) {
            return Err(ManagedStopProviderNotGone::GenerationChanged);
        }
        provider_session_gone(&descriptor)
    }
}

#[cfg(unix)]
fn provider_session_gone(descriptor: &SessionDescriptor) -> Result<(), ManagedStopProviderNotGone> {
    use crate::legacy_terminate::{ProviderSessionCensus, provider_process_session_census};
    match provider_process_session_census(&descriptor.provider_process) {
        Ok(ProviderSessionCensus::Empty) => Ok(()),
        Ok(ProviderSessionCensus::ProviderLive) => Err(ManagedStopProviderNotGone::ProviderLive),
        Ok(ProviderSessionCensus::MemberLive(process_id)) => {
            Err(ManagedStopProviderNotGone::SessionMemberLive(process_id))
        }
        Err(error) => Err(ManagedStopProviderNotGone::Unproven(error.to_string())),
    }
}

/// Without a POSIX session census the provider cannot be proven gone; such a
/// stop waits for the Host's own exit.
#[cfg(not(unix))]
fn provider_session_gone(
    _descriptor: &SessionDescriptor,
) -> Result<(), ManagedStopProviderNotGone> {
    Err(ManagedStopProviderNotGone::Unproven(
        "this platform has no POSIX session census".to_string(),
    ))
}
