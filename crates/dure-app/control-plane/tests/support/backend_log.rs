// Load the log and its dependencies from their normal source directory.
// A test program calls only the entries used by the module it exercises.
#[path = "../../../provider-runtime/src"]
#[allow(dead_code)]
mod source {
    pub(crate) mod backend_log;
    pub(crate) mod bounded_log;
    pub(crate) mod control_plane_build_identity;
    pub(crate) mod file_access;
    pub(crate) mod fixture_files;
    pub(crate) mod private_record;
    pub(crate) mod wall_clock;
}

#[path = "../../../provider-runtime/src/structured_provider_runtime/error_kind.rs"]
// The log classifies errors but does not perform the runtime's login checks.
#[allow(dead_code)]
pub(crate) mod structured_provider_runtime;

pub(crate) use dure_control_plane::ControlPlaneError;
pub(crate) use dure_private_files::ensure_owner_subdirectory;
pub(crate) use source::file_access::owner_append_file;
pub(crate) use source::wall_clock::now_ms;
pub(crate) use source::*;
