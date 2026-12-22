//! Provider features Dure turns on when it launches a provider, such as
//! Claude Code's experimental Code Mode. A person turns each on in Dure's
//! settings; the backend's launch defaults keep only the names. This table says
//! which names a provider offers and what each one sets, so every launch path
//! reads the same answer and an unknown name sets nothing.
//!
//! A terminal launch composes the environment into the one settings document
//! the provider reads (`env` in Claude's `--settings`), since Hmux carries no
//! provider environment; a feature of a provider without one needs its
//! carrier first. A Claude Chat launch sends the same settings document over
//! stdin in the Agent SDK's `initialize` request (`settingsDelivery:
//! "initialize"`): Claude Code 2.1.346 ignores
//! `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE` in the process environment of a
//! stream-json session and enables Code Mode (`REPL`) only when it is in the
//! session settings `env` (#2159).

use std::collections::BTreeMap;

use dure_app::{ProviderIdV1, ProviderLaunchFeatureIdV1};

/// What one launch feature sets in the environment of the provider's process.
pub(crate) struct LaunchFeature {
    pub(crate) id: &'static str,
    pub(crate) environment: &'static [(&'static str, &'static str)],
}

/// Claude Code reads `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE` from its process
/// environment or from `env` in a settings document it is given (2.1.346).
/// It turns Code Mode off by itself where Code Mode isn't offered, such as
/// through a gateway or proxy, and starts with the ordinary tools.
pub(crate) const CLAUDE_LAUNCH_FEATURES: &[LaunchFeature] = &[LaunchFeature {
    id: "experimental_code_mode",
    environment: &[("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE", "1")],
}];

fn offered(provider_id: &ProviderIdV1) -> &'static [LaunchFeature] {
    crate::adapter(provider_id).map_or(&[], |adapter| adapter.launch_features)
}

/// The launch features a reviewed provider offers, by name.
pub fn native_provider_launch_features(
    provider_id: &ProviderIdV1,
) -> impl Iterator<Item = &'static str> {
    offered(provider_id).iter().map(|feature| feature.id)
}

/// Whether `provider_id` offers `feature`: what a write of the launch defaults
/// may turn on.
pub fn native_provider_offers_launch_feature(
    provider_id: &ProviderIdV1,
    feature: &ProviderLaunchFeatureIdV1,
) -> bool {
    native_provider_launch_features(provider_id).any(|id| id == feature.as_str())
}

/// The environment `features` set for a launch of `provider_id`. A name the
/// provider does not offer sets nothing.
fn native_provider_launch_feature_environment<'a>(
    provider_id: &ProviderIdV1,
    features: impl IntoIterator<Item = &'a ProviderLaunchFeatureIdV1>,
) -> BTreeMap<String, String> {
    let offered = offered(provider_id);
    features
        .into_iter()
        .filter_map(|feature| offered.iter().find(|known| known.id == feature.as_str()))
        .flat_map(|feature| feature.environment)
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

/// The same environment as settings a host composes into the launch's one
/// settings document, where the provider reads its environment from `env`.
pub fn native_provider_launch_feature_settings<'a>(
    provider_id: &ProviderIdV1,
    features: impl IntoIterator<Item = &'a ProviderLaunchFeatureIdV1>,
) -> serde_json::Map<String, serde_json::Value> {
    let environment = native_provider_launch_feature_environment(provider_id, features);
    if environment.is_empty() {
        return serde_json::Map::new();
    }
    serde_json::Map::from_iter([("env".to_owned(), serde_json::json!(environment))])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(id: &str) -> ProviderLaunchFeatureIdV1 {
        ProviderLaunchFeatureIdV1::new(id).unwrap()
    }

    #[test]
    fn claude_offers_code_mode_through_its_environment() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let code_mode = feature("experimental_code_mode");
        assert_eq!(
            native_provider_launch_features(&claude).collect::<Vec<_>>(),
            ["experimental_code_mode"]
        );
        assert!(native_provider_offers_launch_feature(&claude, &code_mode));
        assert_eq!(
            native_provider_launch_feature_environment(&claude, [&code_mode]),
            BTreeMap::from([(
                "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE".to_owned(),
                "1".to_owned()
            )])
        );
        assert_eq!(
            serde_json::Value::Object(native_provider_launch_feature_settings(
                &claude,
                [&code_mode]
            )),
            serde_json::json!({ "env": { "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1" } })
        );
    }

    #[test]
    fn a_name_the_provider_does_not_offer_sets_nothing() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let codex = ProviderIdV1::new("codex").unwrap();
        let code_mode = feature("experimental_code_mode");
        let unknown = feature("retired_feature");
        assert!(!native_provider_offers_launch_feature(&codex, &code_mode));
        assert!(!native_provider_offers_launch_feature(&claude, &unknown));
        assert!(native_provider_launch_feature_environment(&codex, [&code_mode]).is_empty());
        assert!(native_provider_launch_feature_settings(&claude, [&unknown]).is_empty());
        assert!(native_provider_launch_feature_settings(&claude, []).is_empty());
    }

    #[test]
    fn feature_names_are_unique_valid_tokens() {
        let mut seen = std::collections::BTreeSet::new();
        for provider in crate::reviewed_native_provider_ids() {
            let provider = ProviderIdV1::new(provider).unwrap();
            for id in native_provider_launch_features(&provider) {
                ProviderLaunchFeatureIdV1::new(id).unwrap();
                // Settings copy is keyed by the name alone.
                assert!(seen.insert(id), "{id} is offered twice");
            }
        }
    }
}
