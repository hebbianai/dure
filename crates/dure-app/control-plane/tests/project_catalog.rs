use dure_control_plane::ControlPlaneError;

#[path = "../../provider-runtime/src/wall_clock.rs"]
mod wall_clock;
use wall_clock::now_ms;

// The catalog tests use only part of each module's control-plane API.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/project_catalog.rs"]
mod catalog;
#[cfg(windows)]
#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;
#[allow(dead_code)]
#[path = "../../provider-runtime/src/owner_write_access.rs"]
mod owner_write_access;
#[allow(dead_code)]
#[path = "../../provider-runtime/src/private_record.rs"]
mod private_record;
#[allow(dead_code)]
#[path = "../../provider-runtime/src/reread.rs"]
mod reread;

// Preserve the library test names used by filters.
mod project_catalog {
    mod tests;
}
