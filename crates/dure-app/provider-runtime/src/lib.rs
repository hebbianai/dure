//! Provider sessions, conversation commands and timeline bridges.
#![cfg_attr(not(test), deny(clippy::print_stderr))]

use dure_agent_transcripts::person_home;
#[cfg(any(test, feature = "test-support"))]
use dure_app_sqlite::SqliteDomainStore;
use dure_private_files::ensure_owner_subdirectory;

use backend_dispatch_error::{BackendDispatchError, BackendFailureDispositionV1};
pub use control_plane_error::ControlPlaneError;
use file_access::{made_or_opened, may_run, owner_append_file};
use provider_executable::resolve_provider_executable;
use wall_clock::now_ms;

#[path = "backend_endpoint.rs"]
pub mod backend_runtime_root;

pub mod managed_structured_runtime {
    pub mod cloud;
}
pub mod agent_turn_model {
    mod model_name;
    pub use model_name::*;
}

pub mod acp_connection_driver;
pub mod acp_timeline_bridge;
pub mod activity;
pub mod agent_conversation;
pub mod agent_conversation_api;
pub mod agent_conversation_outcome;
pub mod attach_progress;
pub mod backend_dispatch_error;
pub mod backend_log;
pub mod bounded_log;
pub mod claude_conversation_host;
pub mod claude_sdk_host_client;
pub mod claude_sdk_host_supervisor;
pub mod claude_structured_runtime;
pub mod claude_timeline_bridge {
    mod turn_settings;
    include!("claude_timeline_bridge.rs");

    #[cfg(test)]
    mod tests;
}
mod codex_app_server_protocol;
pub mod codex_connection_driver;
mod codex_connection_driver_protocol;
pub mod codex_structured_connection;
mod codex_timeline_bridge;
pub mod control_plane_build_identity;
mod control_plane_error;
pub mod exact_path;
pub mod file_access;
#[cfg(any(test, feature = "test-support"))]
#[path = "../../control-plane/src/fixture_executable.rs"]
pub mod fixture_executable;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture_files;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture_programs;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture_store;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture_stream;
mod json_rpc_socket_client;
pub mod launch_failures;
mod listed_sign_ins;
pub mod managed_conversation_identity;
#[cfg(all(any(test, feature = "test-support"), unix))]
pub mod managed_create_recovery_test_support;
pub mod managed_launch_left;
pub mod managed_provider_connection;
pub mod managed_stop;
pub mod owned_process_group;
pub mod owner_write_access;
pub mod pi_session_client;
pub mod pi_timeline_bridge;
pub mod primary_checkout;
#[cfg(unix)]
pub mod private_driver_socket;
#[cfg(windows)]
#[path = "private_driver_socket_windows.rs"]
pub mod private_driver_socket;
pub mod private_record;
pub mod project_catalog;
mod provider_account_process;
pub mod provider_credential_profile;
pub mod provider_executable;
pub mod provider_extension;
pub mod provider_login_observation;
pub mod provider_model_catalog;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_move_test_support;
pub mod provider_sign_in;
pub mod provider_timeline_journal;
pub mod provider_turn_boundary;
pub mod provider_turn_settings;
pub mod reread;
pub mod runtime_login_failures;
pub mod stdio_connection_driver;
pub mod structured_provider_runtime;
#[cfg(any(test, feature = "test-support"))]
pub mod timeline_bridge_test_support;
pub mod wall_clock;
pub mod workspace_git;
