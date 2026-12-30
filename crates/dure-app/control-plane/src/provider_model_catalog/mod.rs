pub(crate) use dure_provider_runtime::provider_model_catalog::*;

// Provider conformance runs these against the backend's installed programs.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::read;
    use crate::structured_provider_runtime::StructuredProviderRuntimeRegistry;

    #[tokio::test]
    #[ignore = "requires an isolated HOME and OpenCode on PATH with a configured fixture provider"]
    async fn live_opencode_catalog() {
        let catalog = read(
            json!({"schemaVersion": 1, "providerId": "opencode"}),
            &StructuredProviderRuntimeRegistry::default(),
        )
        .await
        .unwrap();
        let models = catalog["models"].as_array().unwrap();
        assert!(!models.is_empty());
        for model in models {
            assert!(model["value"].as_str().unwrap().contains('/'));
            assert_eq!(model["supportsEffort"], false);
        }
        eprintln!("OpenCode native catalog: {catalog}");
    }

    #[tokio::test]
    #[ignore = "requires installed authenticated provider CLIs; initialization only, no prompts"]
    async fn live_provider_catalogs() {
        for provider in ["codex", "claude"] {
            let catalog = read(
                json!({"schemaVersion": 1, "providerId": provider}),
                &StructuredProviderRuntimeRegistry::default(),
            )
            .await
            .unwrap();
            let models = catalog["models"].as_array().unwrap();
            assert!(!models.is_empty(), "{provider}");
            eprintln!(
                "{provider} catalog: {}",
                serde_json::to_string(
                    &models
                        .iter()
                        .map(|model| model["value"].as_str().unwrap_or_default())
                        .collect::<Vec<_>>()
                )
                .unwrap()
            );
        }
    }
}
