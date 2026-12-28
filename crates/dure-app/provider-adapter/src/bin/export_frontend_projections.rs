//! Generate the UI projections from the reviewed adapter table, never a
//! second list.
use std::{collections::BTreeMap, env, fs, path::PathBuf};

use serde_json::Value;

use dure_app::{ProviderIdV1, ProviderPermissionModeV1, shell_words};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_accepts_input_while_working,
    native_provider_launch_features, native_provider_launch_plan,
    native_provider_permission_arguments, provider_shutdowns, reviewed_native_provider_ids,
};

/// One generated file under `src/contracts/generated` and its content.
struct Projection {
    file: &'static str,
    value: fn() -> Value,
}

const PROJECTIONS: &[Projection] = &[
    Projection {
        file: "providerShutdowns.json",
        value: shutdowns,
    },
    Projection {
        file: "providerPermissionModes.json",
        value: permission_modes,
    },
    Projection {
        file: "providerInputWhileWorking.json",
        value: input_while_working,
    },
    Projection {
        file: "providerDefaultLaunchArguments.json",
        value: default_launch_arguments,
    },
    Projection {
        file: "providerLaunchFeatures.json",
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

fn shutdowns() -> Value {
    Value::Object(
        provider_shutdowns()
            .map(|(id, shutdown)| {
                (
                    id.to_owned(),
                    serde_json::json!({
                        "date": shutdown.date,
                        "message": shutdown.message,
                    }),
                )
            })
            .collect(),
    )
}

/// The launch permission modes each provider's accepted plans support.
fn permission_modes() -> Value {
    let providers = reviewed_providers()
        .map(|(id, provider)| {
            let modes = [
                ProviderPermissionModeV1::Default,
                ProviderPermissionModeV1::AutoEdit,
                ProviderPermissionModeV1::Plan,
                ProviderPermissionModeV1::SkipPermissions,
            ]
            .into_iter()
            .filter(|mode| {
                native_provider_launch_plan(
                    &provider,
                    mode,
                    None,
                    None,
                    NativeProviderConversationReference::Fresh,
                )
                .is_ok_and(|plan| plan.is_some())
            })
            .collect::<Vec<_>>();
            (id, modes)
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::to_value(providers).expect("serialize permission modes")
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
        .join("../../../src/contracts/generated")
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
