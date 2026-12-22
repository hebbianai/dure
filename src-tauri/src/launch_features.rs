//! The launch features a desktop launch turns on, such as Claude Code's
//! experimental Code Mode. The person turns them on in Settings and the local
//! backend keeps them in its provider launch defaults, so the app asks it; the
//! launch carries them to the provider as a backend launch does.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::LazyLock;

use dure_app::{ProviderIdV1, ProviderLaunchDefaultsV1, ProviderLaunchFeatureIdV1};
use dure_provider_adapter::{
    native_provider_launch_features, native_provider_offers_launch_feature,
};
use serde_json::{json, Value};

use crate::launch_answers::{ask_local, FirstAnswers};

pub(crate) type LaunchFeatures = BTreeSet<ProviderLaunchFeatureIdV1>;

const OPERATION: &str = "provider_launch_defaults.get";

static ANSWERS: LazyLock<FirstAnswers<LaunchFeatures>> = LazyLock::new(FirstAnswers::default);

/// The features a launch `launch_id` of `provider_id` turns on. It starts
/// asking at once, so a launch can ask its other questions meanwhile.
/// `launch_id` is the identity a replay of this launch repeats.
pub(crate) fn turned_on<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    launch_id: &str,
    provider_id: &str,
) -> impl Future<Output = LaunchFeatures> {
    let asked = ProviderIdV1::new(provider_id)
        .ok()
        .filter(|provider| native_provider_launch_features(provider).next().is_some())
        .map(|provider| {
            let (app, launch_id) = (app.clone(), launch_id.to_owned());
            tauri::async_runtime::spawn(async move {
                ANSWERS.first(&launch_id, ask(app, provider)).await
            })
        });
    async move {
        match asked {
            Some(asked) => asked.await.unwrap_or_default(),
            None => LaunchFeatures::new(),
        }
    }
}

/// A backend without launch features refuses the question before it is sent,
/// so its launches turn none on.
async fn ask<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    provider: ProviderIdV1,
) -> LaunchFeatures {
    match ask_local(app, OPERATION, json!({ "schemaVersion": 2 })).await {
        Some(answer) => features_of(&answer, &provider),
        None => {
            eprintln!(
                "launching without the {} features turned on in Settings",
                provider.as_str()
            );
            LaunchFeatures::new()
        }
    }
}

/// The features `answer` turns on for `provider` that its adapter offers.
fn features_of(answer: &Value, provider: &ProviderIdV1) -> LaunchFeatures {
    serde_json::from_value::<ProviderLaunchDefaultsV1>(answer["document"].clone())
        .map(|document| {
            document
                .launch_features(provider)
                .iter()
                .filter(|feature| native_provider_offers_launch_feature(provider, feature))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The launch features of `provider_id` that its provider asks about once
/// before it turns them on: what a managed create names as its first-run
/// prompts, so the Host waits on the person while the provider is behind one.
pub(crate) fn first_run_prompts(provider_id: &str, features: &LaunchFeatures) -> Vec<String> {
    dure_provider_hooks::first_run_prompt::first_run_prompts(
        provider_id,
        features.iter().map(ProviderLaunchFeatureIdV1::as_str),
    )
}

/// [`first_run_prompts`] of a launch on this computer. Off Unix one composes
/// no feature into its provider's settings (`managed_hooks`), so its provider
/// asks nothing.
pub(crate) fn local_first_run_prompts(provider_id: &str, features: &LaunchFeatures) -> Vec<String> {
    if cfg!(unix) {
        first_run_prompts(provider_id, features)
    } else {
        Vec::new()
    }
}

/// The answer a later launch `launch_id` gets without a backend.
#[cfg(all(test, unix))]
pub(crate) fn remember(launch_id: &str, features: LaunchFeatures) {
    ANSWERS.remember(launch_id, features);
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{ProviderLaunchDefaultV1, ProviderLaunchPermissionModeV1};
    use std::collections::BTreeMap;

    fn feature(name: &str) -> ProviderLaunchFeatureIdV1 {
        ProviderLaunchFeatureIdV1::new(name).unwrap()
    }

    fn answer(features: &[&str]) -> Value {
        let claude = ProviderIdV1::new("claude").unwrap();
        let mut entry =
            ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals);
        entry.features = features.iter().map(|name| feature(name)).collect();
        let document = ProviderLaunchDefaultsV1::new(3, BTreeMap::from([(claude, entry)])).unwrap();
        json!({ "schemaVersion": 1, "document": document })
    }

    #[test]
    fn code_mode_is_a_first_run_prompt_of_claude_alone() {
        let code_mode = LaunchFeatures::from([feature("experimental_code_mode")]);
        assert_eq!(
            first_run_prompts("claude", &code_mode),
            ["experimental_code_mode"]
        );
        assert!(first_run_prompts("claude", &LaunchFeatures::new()).is_empty());
        assert!(first_run_prompts("codex", &code_mode).is_empty());
    }

    #[test]
    fn a_launch_turns_on_the_features_its_provider_offers() {
        let claude = ProviderIdV1::new("claude").unwrap();
        assert_eq!(
            features_of(&answer(&["experimental_code_mode"]), &claude),
            LaunchFeatures::from([feature("experimental_code_mode")])
        );
        assert_eq!(
            features_of(
                &answer(&["experimental_code_mode", "retired_feature"]),
                &claude
            ),
            LaunchFeatures::from([feature("experimental_code_mode")]),
            "a stored name the adapter no longer offers turns nothing on"
        );
        assert_eq!(features_of(&answer(&[]), &claude), LaunchFeatures::new());
        assert_eq!(
            features_of(
                &answer(&["experimental_code_mode"]),
                &ProviderIdV1::new("codex").unwrap()
            ),
            LaunchFeatures::new()
        );
        assert_eq!(features_of(&json!({}), &claude), LaunchFeatures::new());
        let mut altered = answer(&["experimental_code_mode"]);
        altered["document"]["defaults"]["claude"]["features"] =
            json!(["experimental_code_mode", "another_feature"]);
        assert_eq!(
            features_of(&altered, &claude),
            LaunchFeatures::new(),
            "a document its fingerprint does not bind turns nothing on"
        );
    }

    #[test]
    fn only_a_provider_that_offers_features_asks() {
        let app = tauri::test::mock_app();
        tauri::async_runtime::block_on(async {
            assert_eq!(
                turned_on(app.handle(), "launch-codex", "codex").await,
                LaunchFeatures::new()
            );
            assert_eq!(
                turned_on(app.handle(), "launch-invalid", "not a provider").await,
                LaunchFeatures::new()
            );
        });
    }
}
