#[path = "support/backend_log.rs"]
mod support;
use support::*;

#[path = "phone_hub/mod.rs"]
mod phone_hub;

use dure_private_files::{NotOwnerOnly, assert_owner_directory};
use file_access::owner_file;

#[path = "../../provider-runtime/src/owner_write_access"]
mod owner_write_access {
    pub(crate) mod account;
}

#[path = "phone_hub/team/mod.rs"]
#[allow(
    dead_code,
    reason = "the service also drives the team host and its gate"
)]
mod team;
