use dure_control_plane::ControlPlaneError;

#[path = "../src/wall_clock.rs"]
mod wall_clock;
use wall_clock::now_ms;

// The catalog tests use only part of each module's control-plane API.
#[allow(dead_code)]
#[path = "../src/project_catalog.rs"]
mod catalog;
#[cfg(windows)]
#[path = "../src/fixture_files.rs"]
pub mod fixture_files;
#[allow(dead_code)]
#[path = "../src/owner_write_access.rs"]
mod owner_write_access;
#[allow(dead_code)]
#[path = "../src/private_record.rs"]
mod private_record;
#[allow(dead_code)]
#[path = "../src/reread.rs"]
mod reread;

// Preserve the library test names used by filters.
mod project_catalog {
    mod tests;
}
