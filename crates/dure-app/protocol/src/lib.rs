//! Dependency-light wire contracts shared by Dure application adapters.

// Clients and backends update independently, so a build advertises only as
// many capabilities as the oldest reader still in use accepts (CONTRIBUTING.md,
// "Backend capabilities"). A JSON integer is also a Rust integer expression;
// the installed CLI reads the same files without a second constant.

/// How many capabilities a build's own control-plane manifest may list.
pub const MAX_ADVERTISED_BACKEND_CAPABILITIES_V1: usize =
    include!("../../../../cli/lib/backend-capability-limit.json");

/// How many capabilities a build accepts in a list it reads from elsewhere:
/// a backend's handshake or a stored backend profile.
pub const MAX_ACCEPTED_BACKEND_CAPABILITIES_V1: usize =
    include!("../../../../cli/lib/backend-capability-accept-limit.json");

const _: () = assert!(
    MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 <= MAX_ACCEPTED_BACKEND_CAPABILITIES_V1,
    "a build must accept every capability list it may advertise",
);

mod backend_profile;
mod domain_id;
mod git_checkout;

pub use backend_profile::{valid_backend_profile_id, valid_ssh_host, valid_ssh_user};
pub use domain_id::{DomainIdErrorV1, OperationIdV1, validate_domain_id};
pub use git_checkout::{
    GIT_CHECKOUT_SCHEMA_VERSION_V1, GIT_CHECKOUT_USE_SCHEMA_VERSION_V1,
    GitCheckoutCaptureRequestV1, GitCheckoutCreationReservationV1, GitCheckoutInstanceV1,
    GitCheckoutLocationV1, GitCheckoutPathObservationV1, GitCheckoutReferenceV1,
    GitCheckoutRegistrationV1, GitCheckoutRemovalOutcomeV1, GitCheckoutRemovalPermitV1,
    GitCheckoutRemovalPolicyV1, GitCheckoutRemovalReceiptV1, GitCheckoutRemovalRequestV1,
    GitCheckoutUseActionV1, GitCheckoutUseClaimV1, GitCheckoutUseOutcomeV1, GitCheckoutUsePhaseV1,
    GitCheckoutUsePhysicalRemovalRequestV1, GitCheckoutUseReceiptV1, GitCheckoutUseRequestV1,
    GitCheckoutUseRevisionV1, MAX_GIT_CHECKOUT_USE_ACTIVE_CLAIMS_V1,
    MAX_GIT_CHECKOUT_USE_PATH_BYTES_V1, MAX_GIT_CHECKOUT_USE_REVISION_V1,
};
