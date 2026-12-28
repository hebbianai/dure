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

/// What `dure-control-plane gateway` exits with when another generation of
/// the backend now runs where it was sent: the backend an SSH profile pins was
/// replaced, and the profile can be pinned to the new one. Every other gateway
/// refusal exits 1, as it did before this status, so a client that predates
/// it still reads it as a failed SSH connection.
pub const BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1: i32 =
    include!("../../../../cli/lib/backend-gateway-replaced-status.json");

/// What `dure-control-plane gateway` exits with on Windows when one side runs
/// as administrator and the other does not: they refuse each other, and only
/// the person can start both the same way.
pub const BACKEND_GATEWAY_OTHER_RIGHTS_EXIT_STATUS_V1: i32 =
    include!("../../../../cli/lib/backend-gateway-other-rights-status.json");

/// What `dure-control-plane serve` exits with when its generation already runs
/// under another process, which holds that generation's lock (#2119). The CLI
/// that started it waits for that owner up to its full cap. Every other serve
/// failure exits 1, so a CLI that predates this status keeps its shorter wait.
pub const SERVICE_GENERATION_RUNNING_EXIT_STATUS_V1: i32 =
    include!("../../../../cli/lib/service-generation-running-status.json");

const _: () = assert!(
    BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1 > 2 && BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1 < 64,
    "the status must differ from the gateway's other exits (1, usage 2), the sysexits range \
     (64 and up), a Rust panic (101) and the shell's and ssh's own (126 and up)",
);

const _: () = assert!(
    BACKEND_GATEWAY_OTHER_RIGHTS_EXIT_STATUS_V1 > 2
        && BACKEND_GATEWAY_OTHER_RIGHTS_EXIT_STATUS_V1 < 64
        && BACKEND_GATEWAY_OTHER_RIGHTS_EXIT_STATUS_V1 != BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1
        && BACKEND_GATEWAY_OTHER_RIGHTS_EXIT_STATUS_V1 != SERVICE_GENERATION_RUNNING_EXIT_STATUS_V1,
    "the status must differ from every other exit of the control plane",
);

const _: () = assert!(
    SERVICE_GENERATION_RUNNING_EXIT_STATUS_V1 > 2
        && SERVICE_GENERATION_RUNNING_EXIT_STATUS_V1 < 64
        && SERVICE_GENERATION_RUNNING_EXIT_STATUS_V1 != BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1,
    "the serve status must differ from the usage exit (2), the sysexits range (64 and up), a \
     Rust panic (101), the shell's and ssh's own (126 and up) and the gateway's replaced status",
);

mod backend_profile;
mod domain_id;
mod git_checkout;
mod input_origin;
mod ssh_host_id;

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
pub use input_origin::{AGENT_PERSON_INPUT_CAPABILITY_V1, AgentInputOriginV1};
pub use ssh_host_id::{SshHostIdV1, valid_app_ssh_host_id};
