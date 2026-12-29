#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StructuredProviderRuntimeErrorKindV1 {
    RequestInvalid,
    RuntimeUnavailable,
    CredentialUnavailable,
    CredentialStale,
    SourceBusy,
    RuntimeConflict,
    LaunchFailed,
    /// Durable provider state is quiescent until an explicit mutation advances it.
    ExplicitRecoveryRequired,
    StopFailed,
}

impl StructuredProviderRuntimeErrorKindV1 {
    /// The login the provider would run on can't be used: it is signed out,
    /// gone, or not the one the binding names any more.
    pub(crate) fn is_login_failure(self) -> bool {
        matches!(self, Self::CredentialUnavailable | Self::CredentialStale)
    }
}
