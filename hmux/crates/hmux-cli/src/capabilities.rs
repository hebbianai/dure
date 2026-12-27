//! Stable capability identifiers this CLI publishes for automation.

use crate::{
    CLI_BUILD_ID, conversation_sessions, exact_probe_batch, managed_rehost_execution,
    managed_rehost_identity, managed_rehost_observation, runtime_status, semantic_input,
    semantic_keys,
};
#[cfg(unix)]
use crate::{build_prune, ssh_route_stdio, standalone_create_operation};

/// Every published capability, once. An entry gated to a platform is
/// published only on that platform.
pub(crate) const CLI_CAPABILITIES: &[&str] = &[
    "pairing_v1",
    "pairing_host_ids_v1",
    crate::pairing::installer::LEGACY_ACCESS_CAPABILITY,
    crate::pairing::installer::ACCESS_CAPABILITY,
    "pairing_revoke_inventory_v1",
    // `mobile-gateway --login`: our own programs ask for this before they say
    // who opened the gateway.
    hmux_client::gateway_invocation::LOGIN_CAPABILITY,
    #[cfg(unix)]
    "managed_interactive_attach_v1",
    #[cfg(unix)]
    "ssh_managed_interactive_attach_v1",
    // `remote-managed-attach --ssh-config-alias`.
    #[cfg(unix)]
    "ssh_managed_interactive_attach_route_v1",
    // `ssh-route-stdio`, an SSH config alias's route as a ProxyCommand.
    #[cfg(unix)]
    ssh_route_stdio::CAPABILITY,
    "managed_screen_read_v1",
    "bounded_screen_read_v1",
    "session_liveness_v1",
    "bounded_discovery_census_v1",
    "bounded_session_catalog_query_v1",
    "bounded_session_catalog_pagination_v1",
    #[cfg(unix)]
    "local_state_gc_v1",
    #[cfg(unix)]
    "local_state_gc_all_eligible_v1",
    #[cfg(unix)]
    "local_state_doctor_v1",
    #[cfg(unix)]
    build_prune::CAPABILITY,
    "generation_fenced_kill_v1",
    "managed_generation_fenced_kill_v1",
    "managed_rehost_exact_fence_v1",
    "managed_rehost_resolution_v1",
    managed_rehost_observation::CAPABILITY,
    managed_rehost_execution::RECONCILE_CAPABILITY,
    managed_rehost_execution::START_CAPABILITY,
    managed_rehost_execution::HOST_ABSENT_START_CAPABILITY,
    conversation_sessions::CAPABILITY,
    managed_rehost_execution::REPLACEMENT_START_CAPABILITY,
    managed_rehost_identity::CAPABILITY,
    "semantic_command_input_v1",
    semantic_input::DRAFT_GUARDED_COMMAND_INPUT_CAPABILITY,
    semantic_input::DRAFT_GUARDED_OVER_DRAFT_COMMAND_INPUT_CAPABILITY,
    semantic_keys::CAPABILITY,
    semantic_keys::DRAFT_GUARDED_CAPABILITY,
    semantic_keys::DRAFT_GUARDED_OPTION_CAPABILITY,
    "session_inspection_v1",
    #[cfg(unix)]
    hmux_client::SESSION_FILE_ROUTE_CAPABILITY,
    "session_probe_status_v1",
    "exact_session_probe_batch_v1",
    exact_probe_batch::RUNTIME_STATE_CAPABILITY,
    exact_probe_batch::WORKING_DIRECTORY_CAPABILITY,
    exact_probe_batch::SEMANTIC_IDLE_CAPABILITY,
    exact_probe_batch::PROCESS_LOAD_CAPABILITY,
    exact_probe_batch::PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    "session_retirement_v1",
    #[cfg(unix)]
    "exited_session_cleanup_v1",
    #[cfg(unix)]
    "process_generation_probe_v1",
    #[cfg(unix)]
    standalone_create_operation::CAPABILITY,
    #[cfg(unix)]
    standalone_create_operation::RECONCILE_CAPABILITY,
    #[cfg(unix)]
    standalone_create_operation::RETIRE_CAPABILITY,
    #[cfg(unix)]
    standalone_create_operation::ACKNOWLEDGE_CAPABILITY,
    runtime_status::RUNTIME_STATUS_CAPABILITY,
];

pub(crate) fn print(json: bool) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 2,
                "cliVersion": env!("CARGO_PKG_VERSION"),
                "buildInfo": {
                    "buildId": CLI_BUILD_ID,
                    "source": "hmux_cli",
                    "platform": {
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                    },
                    "protocol": {
                        "minimum": "1.0",
                        "maximum": "1.0",
                    },
                },
                "capabilities": CLI_CAPABILITIES,
            }))?
        )?;
    } else {
        cli_println!("{}", CLI_CAPABILITIES.join("\n"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_machine_readable_cli_capability_probe() {
        let cli = Cli::try_parse_from(["hmux", "capabilities", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.command, Command::Capabilities));
    }

    /// The published wire set per platform. Callers test membership, so this
    /// compares sets; a duplicate entry fails as well.
    #[test]
    fn cli_capabilities_are_exactly_the_published_set_for_this_platform() {
        const EVERY_PLATFORM: &[&str] = &[
            "pairing_v1",
            "pairing_host_ids_v1",
            "pairing_access_v1",
            "pairing_access_v2",
            "pairing_revoke_inventory_v1",
            "mobile_gateway_login_v1",
            "managed_screen_read_v1",
            "bounded_screen_read_v1",
            "session_liveness_v1",
            "bounded_discovery_census_v1",
            "bounded_session_catalog_query_v1",
            "bounded_session_catalog_pagination_v1",
            "generation_fenced_kill_v1",
            "managed_generation_fenced_kill_v1",
            "managed_rehost_exact_fence_v1",
            "managed_rehost_resolution_v1",
            "managed_rehost_operation_observation_v1",
            "managed_rehost_operation_reconcile_v1",
            "managed_rehost_operation_start_v1",
            "managed_rehost_host_absent_start_v1",
            "conversation_sessions_v1",
            "managed_rehost_replacement_start_v1",
            "managed_rehost_operation_source_lookup_v1",
            "semantic_command_input_v1",
            "draft_guarded_command_input_v1",
            "draft_guarded_over_draft_command_input_v1",
            "semantic_key_input_v1",
            "draft_guarded_key_input_v1",
            "draft_guarded_option_key_input_v1",
            "session_inspection_v1",
            "session_probe_status_v1",
            "exact_session_probe_batch_v1",
            "exact_session_probe_runtime_state_v1",
            "exact_session_probe_working_directory_v1",
            "exact_session_probe_semantic_idle_v1",
            "exact_session_probe_process_load_v1",
            "exact_session_probe_provider_conversation_identity_v1",
            "session_retirement_v1",
            "runtime_status_v1",
        ];
        const UNIX_ONLY: &[&str] = &[
            "managed_interactive_attach_v1",
            "ssh_managed_interactive_attach_v1",
            "ssh_managed_interactive_attach_route_v1",
            "ssh_route_stdio_v1",
            "local_state_gc_v1",
            "local_state_gc_all_eligible_v1",
            "local_state_doctor_v1",
            "installed_build_prune_v1",
            "session_file_route_v1",
            "exited_session_cleanup_v1",
            "process_generation_probe_v1",
            "standalone_create_operation_v1",
            "standalone_create_operation_reconcile_v1",
            "standalone_create_operation_retire_completed_target_v1",
            "standalone_create_operation_retirement_acknowledge_v1",
        ];
        let mut expected = EVERY_PLATFORM.to_vec();
        if cfg!(unix) {
            expected.extend_from_slice(UNIX_ONLY);
        }
        expected.sort_unstable();
        let mut published = CLI_CAPABILITIES.to_vec();
        published.sort_unstable();
        assert_eq!(published, expected);
    }
}
