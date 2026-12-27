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
//!
//! On Windows only the local connection ([`local_stream`]) is here yet.

#[cfg(unix)]
mod connection;
#[cfg(unix)]
mod error;
// The control plane's tests write their fixtures the same way.
#[cfg(unix)]
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code))]
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
#[cfg(unix)]
pub mod host_links;
pub mod local_stream;
#[cfg(unix)]
pub mod peer;
#[cfg(unix)]
pub mod pinned_keys;
#[cfg(unix)]
mod profile;
#[cfg(unix)]
pub mod profile_removals;
#[cfg(unix)]
pub mod route_authority;
#[cfg(unix)]
mod ssh;
#[cfg(unix)]
pub mod ssh_references;
#[cfg(unix)]
pub mod ssh_route;
#[cfg(unix)]
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(unix)]
#[cfg(test)]
mod tests;
#[cfg(unix)]
mod transient;
#[cfg(unix)]
mod wire;
#[cfg(unix)]
pub use transient::{Wiped, WipedBytes, wipe_bytes};

#[cfg(unix)]
pub use connection::*;
#[cfg(unix)]
pub use error::*;
#[cfg(unix)]
pub use profile::*;
#[cfg(unix)]
pub use route_authority::{DureBackendRouteAuthorityV1, DureBackendRouteV1};
#[cfg(unix)]
use ssh::ssh_script_arguments;
#[cfg(unix)]
pub use ssh::*;
#[cfg(unix)]
pub use ssh_references::{
    every_pinned_key_of, pinned_keys_of, remove_held_ssh_folders, remove_left_ssh_folders,
};
#[cfg(unix)]
pub use wire::*;
