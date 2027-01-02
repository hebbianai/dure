#![forbid(unsafe_op_in_unsafe_fn)]

mod agent_prompt_admission;
#[cfg(unix)]
mod capacity_maintenance;
mod controller_input;
mod controller_input_effect;
mod direct_launch;
mod held_fresh_prompt;
mod input_receipt;
mod input_transaction;
#[cfg(any(unix, windows))]
mod managed_question_wait;
#[cfg(any(windows, test))]
mod pending_runtime_state;
mod process_load;
mod provider_exit;
mod provider_start;
#[cfg(any(unix, windows))]
mod question_wait;
mod resubmit;
mod structured_upstream;
mod terminal_geometry;

fn runtime_arguments(arguments: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut arguments = arguments.into_iter().collect::<Vec<_>>();
    if arguments
        .first()
        .is_some_and(|argument| argument == "--no-autostart")
    {
        arguments.remove(0);
    }
    arguments
}

fn prepare_host_admission_capacity(discovery_root: &std::path::Path) {
    // Available headroom needs no global ledger/lifecycle sweep. In particular,
    // unrelated create-shard owners must not serialize a new pane's startup.
    if hmux_host::local_discovery::DiscoveryRoot::open(discovery_root)
        .and_then(|root| root.registration_capacity())
        .is_ok_and(|capacity| {
            #[cfg(unix)]
            {
                capacity.remaining > 0
            }
            #[cfg(not(unix))]
            {
                capacity.used
                    < hmux_host::local_discovery::DiscoveryGcPolicy::default().max_session_entries
            }
        })
    {
        return;
    }
    // Cleanup is preparatory. Run it before a create transaction acquires
    // recovery locks; Host registration remains the sole admission authority.
    #[cfg(unix)]
    let _ = managed_abandonment::maintain_completed_create_lifecycles(discovery_root);
    let _ = hmux_client::maintain_registration_capacity(discovery_root);
}

#[cfg(test)]
fn assert_implied_capabilities(class: SessionClass, listed: &[String]) {
    use hmux_host::local_protocol::{IMPLIED_CAPABILITIES_V1, ImpliedBy, lists_capability};

    let names = |name: &str| listed.iter().any(|entry| entry == name);
    for (parent, implied) in IMPLIED_CAPABILITIES_V1 {
        let applies = match parent {
            ImpliedBy::Capability(parent) => {
                assert!(names(parent), "a {class:?} Host must list {parent}");
                true
            }
            ImpliedBy::SessionClass(required) => *required == class,
        };
        for &name in *implied {
            let needed_by_older_clients = matches!(
                name,
                hmux_host::local_protocol::AGENT_STATE_REPORT_CAUSALITY_CAPABILITY
                    | AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY
                    | FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY
                    | PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY
                    | PROVIDER_STATE_ENVIRONMENT_CAPABILITY
                    | PROVIDER_STATE_ENVIRONMENT_REMOVAL_CAPABILITY
            );
            assert_eq!(
                names(name),
                applies && needed_by_older_clients,
                "unexpected advertisement of {name} on {class:?}",
            );
            assert_eq!(lists_capability(class, listed, name), applies, "{name}");
        }
    }
}

#[cfg(test)]
mod runtime_argument_tests {
    use super::runtime_arguments;

    #[test]
    fn only_the_leading_runtime_option_is_consumed() {
        assert_eq!(
            runtime_arguments(
                [
                    "--no-autostart",
                    "internal-command",
                    "provider",
                    "--no-autostart",
                ]
                .map(str::to_string),
            ),
            ["internal-command", "provider", "--no-autostart"]
        );
        assert_eq!(
            runtime_arguments(
                ["internal-command", "provider", "--no-autostart"].map(str::to_string),
            ),
            ["internal-command", "provider", "--no-autostart"]
        );
    }
}

#[cfg(unix)]
include!("unix_runtime.rs");

#[cfg(windows)]
include!("windows_runtime.rs");

#[cfg(not(any(unix, windows)))]
compile_error!("hmux-runtime requires a supported Unix or Windows target");
