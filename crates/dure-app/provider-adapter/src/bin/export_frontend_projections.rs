//! Generate the UI projections from the reviewed adapter table, never a
//! second list.
use std::{collections::BTreeMap, env, fs, path::PathBuf};

use serde_json::Value;

use dure_app::{ProviderIdV1, ProviderPermissionModeV1, shell_words};
use dure_provider_adapter::{
    app_only_permissions, native_provider_accepts_input_while_working,
    native_provider_command_approval, native_provider_launch_features,
    native_provider_launch_overrides, native_provider_permission_arguments,
    native_provider_permission_modes, reviewed_native_provider_ids,
};

/// One generated client file and its content.
struct Projection {
    file: &'static str,
    value: fn() -> Value,
}

const PROJECTIONS: &[Projection] = &[
    Projection {
        file: "src/contracts/generated/providerPermissionModes.json",
        value: permission_modes,
    },
    Projection {
        file: "cli/lib/provider-permissions.json",
        value: launch_permissions,
    },
    Projection {
        file: "src/contracts/generated/providerInputWhileWorking.json",
        value: input_while_working,
    },
    Projection {
        file: "src/contracts/generated/providerDefaultLaunchArguments.json",
        value: default_launch_arguments,
    },
    Projection {
        file: "src/contracts/generated/providerLaunchFeatures.json",
        value: launch_features,
    },
];

fn reviewed_providers() -> impl Iterator<Item = (&'static str, ProviderIdV1)> {
    reviewed_native_provider_ids()
        .map(|id| (id, ProviderIdV1::new(id).expect("reviewed provider ID")))
}

impl Projection {
    fn render(&self) -> String {
        format!(
            "{}\n",
            serde_json::to_string_pretty(&(self.value)()).expect("serialize projection")
        )
    }
}

/// The launch permission modes each provider's accepted plans support.
fn permission_modes() -> Value {
    let providers = reviewed_providers()
        .map(|(id, provider)| {
            (
                id,
                native_provider_permission_modes(&provider).collect::<Vec<_>>(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::to_value(providers).expect("serialize permission modes")
}

/// The installed CLI cannot reach the desktop's source tree. The desktop
/// reads the same command approval and skip flag from this projection.
fn launch_permissions() -> Value {
    let mut providers = serde_json::Map::new();
    for (id, provider) in reviewed_providers() {
        let mut policy = serde_json::json!({
            "overrides": native_provider_launch_overrides(&provider),
            "commandApproval": native_provider_command_approval(&provider),
        });
        if dure_provider_adapter::requires_command_approval_capability(&provider) {
            policy["approvalCapability"] = "agent_spawn.command_approval.v1".into();
        }
        if let Some(option) = dure_provider_adapter::terminal_approval_option(id) {
            policy["terminalApprovalOption"] = Value::String(option.to_owned());
        }
        if let Ok(arguments) = native_provider_permission_arguments(
            &provider,
            &ProviderPermissionModeV1::SkipPermissions,
        ) {
            policy["skipArgument"] = Value::String(arguments.join(" "));
        }
        providers.insert(id.to_owned(), policy);
    }
    for (id, approval, flag) in app_only_permissions() {
        let mut policy = serde_json::json!({ "overrides": [], "commandApproval": approval });
        if let Some(flag) = flag {
            policy["skipArgument"] = flag.into();
        }
        assert!(providers.insert(id.to_owned(), policy).is_none());
    }
    Value::Object(providers)
}

/// What a Default launch adds after the program, as the shell words the
/// app's command line carries, for the providers that add anything.
fn default_launch_arguments() -> Value {
    let providers = reviewed_providers()
        .filter_map(|(id, provider)| {
            let arguments =
                native_provider_permission_arguments(&provider, &ProviderPermissionModeV1::Default)
                    .expect("every reviewed provider has a Default launch");
            (!arguments.is_empty()).then(|| {
                let words = arguments
                    .iter()
                    .map(|argument| shell_words::word(argument))
                    .collect::<Vec<_>>();
                (id, words.join(" "))
            })
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::to_value(providers).expect("serialize default launch arguments")
}

/// The launch features each provider offers, for the providers that offer any.
fn launch_features() -> Value {
    let providers = reviewed_providers()
        .filter_map(|(id, provider)| {
            let features = native_provider_launch_features(&provider).collect::<Vec<_>>();
            (!features.is_empty()).then_some((id, features))
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::to_value(providers).expect("serialize launch features")
}

/// The providers whose prompt takes typed input while a turn runs, and the
/// Host capability that admits a prompt to them during a turn.
fn input_while_working() -> Value {
    let mut providers = reviewed_providers()
        .filter(|(_, provider)| native_provider_accepts_input_while_working(provider))
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    providers.sort_unstable();
    serde_json::json!({
        "hostCapability": hmux_session_protocol::AGENT_PROMPT_WHILE_WORKING_CAPABILITY,
        "providers": providers,
    })
}

fn output_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(file)
}

fn stale() -> impl Iterator<Item = &'static str> {
    PROJECTIONS
        .iter()
        .filter(|projection| {
            fs::read_to_string(output_path(projection.file)).unwrap_or_default()
                != projection.render()
        })
        .map(|projection| projection.file)
}

fn main() {
    match env::args().nth(1).as_deref() {
        Some("--write") => {
            for projection in PROJECTIONS {
                fs::write(output_path(projection.file), projection.render())
                    .expect("write projection");
            }
        }
        None | Some("--check") => {
            let stale = stale().collect::<Vec<_>>();
            assert!(
                stale.is_empty(),
                "Stale frontend projections {stale:?}; run cargo run --manifest-path crates/dure-app/Cargo.toml -p dure-provider-adapter --bin export_frontend_projections -- --write"
            );
        }
        _ => panic!("usage: export_frontend_projections [--check|--write]"),
    }
}

#[test]
fn frontend_projections_match_the_reviewed_adapter_table() {
    assert_eq!(stale().collect::<Vec<_>>(), Vec::<&str>::new());
}
