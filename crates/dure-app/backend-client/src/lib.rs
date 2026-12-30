//! The client side of a Dure backend profile.
//!
//! A profile in `backend-profiles.json` names a backend and how to reach it:
//! its local socket, or an SSH host whose `dure-control-plane gateway`
//! forwards to the socket there. This crate reads and validates the catalog,
//! pins the SSH materials a profile references, takes the route of the SSH
//! config alias a profile may follow from Hmux, builds the fixed SSH argv,
//! and holds one persistent connection that exchanges bounded requests and
//! responses. Who sends what, and how often, stays with each caller.
//!
//! The desktop app uses it today. The control plane will use it to read the
//! outbox of a remote backend over that backend's profile (#1799).

mod connection;
mod error;
// The control plane's tests write their fixtures the same way.
#[cfg(all(unix, any(test, feature = "test-support")))]
#[cfg_attr(not(test), allow(dead_code))]
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
pub mod host_links;
mod kept_file;
pub mod local_stream;
pub mod peer;
pub mod pinned_keys;
mod profile;
pub mod profile_removals;
pub mod route_authority;
mod ssh;
pub mod ssh_references;
pub mod ssh_route;
#[cfg(unix)]
pub mod standard_streams;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(all(test, unix))]
mod tests;
mod transient;
#[cfg(all(test, windows))]
mod windows_tests;
mod wire;
pub use transient::{Wiped, WipedBytes, wipe_bytes};

pub use connection::*;
pub use error::*;
pub use kept_file::FileState;
pub use profile::*;
pub use route_authority::{DureBackendRouteAuthorityV1, DureBackendRouteV1};
use ssh::ssh_script_arguments;
pub use ssh::*;
#[cfg(windows)]
pub use ssh_references::remove_ssh_folders_left_in;
pub use ssh_references::{
    every_pinned_key_of, pinned_keys_of, remove_held_ssh_folders, remove_left_ssh_folders,
};
pub use wire::*;
