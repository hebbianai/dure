//! Host process lifecycle boundaries.

mod launcher;
#[cfg(target_os = "macos")]
mod macos_starter;

pub(crate) use launcher::{
    HOST_PACKET_SCHEMA, HostLaunchPacket, HostSpawnFailure, INTERNAL_HOST_SUBCOMMAND, READY_POLL,
    READY_TIMEOUT, fault_inject_host_spawn_before_start_for_test, inject_managed_create_fault,
    pending_host_is_gone, spawn_host, spawn_host_after_preflight,
};
