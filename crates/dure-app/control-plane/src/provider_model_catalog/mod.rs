pub(crate) use dure_provider_runtime::provider_model_catalog::*;

// Provider conformance runs these against the backend's installed programs.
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
        use std::collections::BTreeMap;

        use dure_app::{ProviderIdV1, WorkLevelV1::*, WorkLevelsV1};

        use super::work::{choices, suggested_services};
        use crate::provider_executable::provider_executable_missing;

        let mut entries: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for level in [Hard, Medium, Easy] {
            for service in suggested_services(level) {
                entries.entry(service).or_default().push(level);
            }
        }
        assert!(!entries.is_empty());
        let runtimes = StructuredProviderRuntimeRegistry::default();
        let mut missing = Vec::new();
        for (service, levels) in entries {
            let provider = ProviderIdV1::new(service).unwrap();
            let catalog = match read(
                json!({"schemaVersion": 1, "providerId": service}),
                &runtimes,
            )
            .await
            {
                Ok(catalog) => catalog,
                Err(error) if service == "grok" && provider_executable_missing(&error) => {
                    eprintln!("grok not installed, recommendations unverified");
                    continue;
                }
                Err(error) => panic!("could not read {service} catalog: {}", error.code),
            };
            for level in levels {
                for (runtime, chat) in [("Chat", true), ("Terminal", false)] {
                    if choices(&WorkLevelsV1::empty(), level, &provider, &catalog, chat).len() != 1
                    {
                        missing.push(format!("{service} {level:?} ({runtime})"));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "missing work model or required effort for {}",
            missing.join(", ")
        );
    }
}
