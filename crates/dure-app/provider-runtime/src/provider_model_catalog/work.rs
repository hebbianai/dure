//! Catalog matches for one already eligible login. Listing a model never
//! establishes permission or the identity of the login that would run it.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use dure_app::{
    AgentSpawnModelSelectionV1, ProviderIdV1, SavedWorkEffortV1, WorkChoiceV1, WorkEffortV1,
    WorkLevelV1, WorkLevelsV1,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Recommendation {
    id: Option<String>,
    display_name: Option<String>,
    effort: SavedWorkEffortV1,
}

type Table = BTreeMap<WorkLevelV1, BTreeMap<String, Recommendation>>;

static RECOMMENDATIONS: LazyLock<Table> =
    LazyLock::new(|| serde_json::from_str(include_str!("work.json")).unwrap_or_default());

/// Providers with initial catalog suggestions for this level.
pub fn suggested_services(level: WorkLevelV1) -> impl Iterator<Item = &'static str> {
    RECOMMENDATIONS
        .get(&level)
        .into_iter()
        .flat_map(|entries| entries.keys().map(String::as_str))
}

pub fn has_recommendation(level: WorkLevelV1, provider: &ProviderIdV1) -> bool {
    RECOMMENDATIONS
        .get(&level)
        .is_some_and(|table| table.contains_key(provider.as_str()))
}

impl Recommendation {
    fn resolve(&self, provider: &ProviderIdV1, rows: &[Value]) -> Option<WorkChoiceV1> {
        // Resolve the label before checking efforts. A second row with a
        // different effort ladder still makes the label ambiguous.
        let mut matches = rows
            .iter()
            .filter(|row| match (&self.id, &self.display_name) {
                (Some(id), None) => row["value"] == id.as_str(),
                (None, Some(name)) => row["displayName"] == name.as_str(),
                _ => false,
            });
        let row = match matches.next() {
            Some(row) => row,
            None if provider.as_str() == "claude" => {
                // Claude may list only an alias alongside the exact ID
                // it resolves to. Do not infer an ID from an alias.
                let id = self.id.as_deref()?;
                let mut aliases = rows.iter().filter(|row| {
                    row["resolvedModel"] == id
                        && row["value"] != "default"
                        && row["value"].as_str().is_some_and(|v| !v.contains('['))
                });
                let alias = aliases.next()?;
                if aliases.next().is_some() {
                    return None;
                }
                alias
            }
            None => return None,
        };
        let id = row["value"].as_str()?;
        if matches.next().is_some() || id == "default" {
            return None;
        }
        Some(WorkChoiceV1 {
            provider_id: provider.clone(),
            model: AgentSpawnModelSelectionV1::parse(id).ok()?,
            effort: self.effort.clone(),
            extra: BTreeMap::new(),
        })
    }
}

/// Resolve suggestions only for an absent level. A saved choice is always
/// an exact ID, including when the catalog now uses its label for another ID.
pub fn choices(
    document: &WorkLevelsV1,
    level: WorkLevelV1,
    provider: &ProviderIdV1,
    catalog: &Value,
    chat: bool,
) -> Vec<WorkChoiceV1> {
    let Some(rows) = catalog["models"].as_array() else {
        return Vec::new();
    };
    let usable = |choice: &WorkChoiceV1| {
        let model = choice.model.as_str();
        let mut matching = rows.iter().filter(|row| row["value"] == model);
        let Some(row) = matching.next() else {
            return false;
        };
        if matching.next().is_some() || row["supportsEffort"] == false {
            return false;
        }
        let supports = |effort: &str| offers(catalog, Some(model), Some(effort), chat);
        match choice.effort.known() {
            Some(WorkEffortV1::Fixed { value }) => supports(value.as_str()),
            Some(WorkEffortV1::Auto { low, high }) => {
                supports(low.as_str()) && supports(high.as_str())
            }
            None => false,
        }
    };
    if let Some(saved) = document.levels.get(level.as_str()) {
        return saved
            .iter()
            .filter(|c| c.provider_id == *provider && usable(c))
            .cloned()
            .collect();
    }
    RECOMMENDATIONS
        .get(&level)
        .and_then(|entries| entries.get(provider.as_str()))
        .and_then(|entry| entry.resolve(provider, rows))
        .filter(usable)
        .into_iter()
        .collect()
}

pub fn offers(catalog: &Value, model: Option<&str>, effort: Option<&str>, chat: bool) -> bool {
    catalog["models"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| {
            model.map_or_else(|| row["isDefault"] == true, |id| row["value"] == id)
                && effort.is_none_or(|level| {
                    row["supportedEffortLevels"]
                        .as_array()
                        .is_some_and(|levels| levels.iter().any(|v| v == level))
                })
                && (!chat
                    || row["minimumRuntimeVersion"].is_null()
                    || version(&catalog["chatRuntimeVersion"])
                        .zip(version(&row["minimumRuntimeVersion"]))
                        .is_some_and(|(actual, minimum)| actual >= minimum))
        })
}

fn version(value: &Value) -> Option<[u64; 3]> {
    let mut parts = value.as_str()?.split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use WorkLevelV1::*;
    use serde_json::json;

    fn from_catalog(provider: &str, level: WorkLevelV1, rows: Value) -> Vec<WorkChoiceV1> {
        choices(
            &WorkLevelsV1::empty(),
            level,
            &ProviderIdV1::new(provider).unwrap(),
            &json!({"models":rows}),
            false,
        )
    }

    #[test]
    fn work_levels_codex_matches_the_catalog_ids_in_both_runtimes() {
        let provider = ProviderIdV1::new("codex").unwrap();
        let mut catalog = json!({"models":[
            {"value": "gpt-6.3-astra", "displayName": "GPT-6.3-Astra", "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"]},
            {"value": "gpt-6.2-sol", "displayName": "GPT-6.2-Sol", "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max", "ultra"]}
        ]});
        let levels = WorkLevelsV1::empty();
        for chat in [true, false] {
            for (level, id, effort) in [
                (
                    Hard,
                    "gpt-6.3-astra",
                    json!({"kind":"fixed","value":"xhigh"}),
                ),
                (
                    Medium,
                    "gpt-6.3-astra",
                    json!({"kind":"auto","low":"medium","high":"high"}),
                ),
                (
                    Easy,
                    "gpt-6.2-sol",
                    json!({"kind":"fixed","value":"medium"}),
                ),
            ] {
                let matches = choices(&levels, level, &provider, &catalog, chat);
                assert_eq!(matches.len(), 1, "{level:?}, chat={chat}");
                assert_eq!(matches[0].model.as_str(), id);
                assert_eq!(json!(matches[0].effort), effort);
            }
        }
        // A matching label on another model cannot substitute for the ID.
        let row = &mut catalog["models"][0];
        row["value"] = json!("other");
        row["displayName"] = json!("GPT-6.3 Astra");
        let other = json!({"models":[row]});
        assert!(choices(&levels, Hard, &provider, &other, true).is_empty());
    }

    #[test]
    fn work_levels_match_resolved_aliases_and_the_two_gemini_ids() {
        let claude = json!({"chatRuntimeVersion":"2.1.290", "models":[
            {"value":"fable","resolvedModel":"claude-fable-5-2","minimumRuntimeVersion":"2.1.290","supportedEffortLevels":["low","medium","high","xhigh","max"]},
            {"value":"opus","resolvedModel":"claude-opus-5-6","supportedEffortLevels":["low","medium","high","xhigh","max"]},
            {"value":"sonnet","resolvedModel":"claude-sonnet-5-6","supportedEffortLevels":["low","medium","high","xhigh","max"]}
        ]});
        let gemini = json!({"models":[
            {"value":"gemini-4-neon","supportedEffortLevels":["low","medium","high","xhigh"]},
            {"value":"gemini-4-hydrogen","supportedEffortLevels":["low","medium","high","xhigh"]}
        ]});
        for (service, catalog, level, model) in [
            ("claude", &claude, Hard, "fable"),
            ("claude", &claude, Medium, "opus"),
            ("claude", &claude, Easy, "sonnet"),
            ("antigravity", &gemini, Medium, "gemini-4-neon"),
            ("antigravity", &gemini, Easy, "gemini-4-hydrogen"),
        ] {
            let provider = ProviderIdV1::new(service).unwrap();
            for chat in [false, true] {
                let result = choices(&WorkLevelsV1::empty(), level, &provider, catalog, chat);
                assert_eq!(result.len(), 1, "{level:?} {service}, chat={chat}");
                assert_eq!(result[0].model.as_str(), model);
            }
        }
    }

    #[test]
    fn work_levels_catalog_resolves_unique_labels_only_within_the_service() {
        let row = json!({"displayName":"Grok 4.7", "value":"opaque/42", "supportedEffortLevels":["medium","high"]});
        let result = from_catalog("grok", Medium, json!([row]));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].model.as_str(), "opaque/42");
        assert_eq!(
            json!(result[0].effort),
            json!({"kind":"fixed","value":"high"})
        );
        assert!(from_catalog("codex", Medium, json!([row])).is_empty());
        let other = json!({"displayName":"Grok 4.7","value":"b","supportedEffortLevels":[]});
        assert!(from_catalog("grok", Medium, json!([row, other])).is_empty());
        assert!(from_catalog("grok", Easy, json!([row, other])).is_empty());
        assert!(from_catalog("grok", Easy, json!([])).is_empty());
        assert!(from_catalog("grok", Hard, json!([row])).is_empty());
    }

    #[test]
    fn work_levels_catalog_never_guesses_an_effort_or_uses_an_unsupported_runtime() {
        let mut row = json!({"displayName":"GPT-6.3-Astra","value":"gpt-6.3-astra","supportedEffortLevels":["medium"]});
        assert!(from_catalog("codex", Medium, json!([row])).is_empty());
        assert!(from_catalog("codex", Hard, json!([row])).is_empty());
        row["supportedEffortLevels"] = json!(["high"]);
        assert!(from_catalog("codex", Medium, json!([row])).is_empty());
        let fable = json!({"value":"fable","resolvedModel":"claude-fable-5-2","supportedEffortLevels":["xhigh"],"minimumRuntimeVersion":"2.1.290"});
        let provider = ProviderIdV1::new("claude").unwrap();
        let mut catalog = json!({"models":[fable], "chatRuntimeVersion":"2.1.289"});
        assert!(choices(&WorkLevelsV1::empty(), Hard, &provider, &catalog, true).is_empty());
        catalog["chatRuntimeVersion"] = json!("2.1.290");
        let hard = choices(&WorkLevelsV1::empty(), Hard, &provider, &catalog, true);
        assert_eq!(hard[0].model.as_str(), "fable");
        assert_eq!(
            json!(hard[0].effort),
            json!({"kind":"fixed","value":"xhigh"})
        );
    }

    #[test]
    fn work_levels_catalog_data_has_the_expected_levels_and_efforts() {
        assert_eq!(RECOMMENDATIONS[&Hard].len(), 2);
        assert_eq!(RECOMMENDATIONS[&Medium].len(), 4);
        assert_eq!(RECOMMENDATIONS[&Easy].len(), 4);
        for (provider, id) in [
            ("claude", "claude-opus-5-6"),
            ("antigravity", "gemini-4-neon"),
        ] {
            let rows = json!([{"value":id,"supportedEffortLevels":["high","xhigh"]}]);
            assert_eq!(
                json!(from_catalog(provider, Medium, rows.clone())[0].effort),
                json!({"kind":"auto","low":"high","high":"xhigh"})
            );
            assert!(from_catalog(provider, Hard, rows).is_empty());
        }
        for (provider, id, label) in [
            ("claude", "claude-sonnet-5-6", ""),
            ("codex", "gpt-6.2-sol", "GPT-6.2-Sol"),
            ("antigravity", "gemini-4-hydrogen", ""),
        ] {
            let rows = json!([{"value":id,"displayName":label,"supportedEffortLevels":["medium"]}]);
            assert_eq!(
                json!(from_catalog(provider, Easy, rows)[0].effort),
                json!({"kind":"fixed","value":"medium"})
            );
        }
        // The data survives even while the login gate excludes this service.
        assert!(!RECOMMENDATIONS[&Hard].contains_key("grok"));
        assert_eq!(
            RECOMMENDATIONS[&Medium]["grok"].display_name.as_deref(),
            Some("Grok 4.7")
        );
        assert_eq!(
            json!(RECOMMENDATIONS[&Medium]["grok"].effort)["value"],
            "high"
        );
        assert_eq!(
            json!(RECOMMENDATIONS[&Easy]["grok"].effort)["value"],
            "medium"
        );
    }

    #[test]
    fn work_levels_catalog_does_not_rewrite_unavailable_explicit_choices() {
        let provider = ProviderIdV1::new("codex").unwrap();
        let catalog = json!({"models":[{"value":"gpt-6.3-astra","displayName":"GPT-6.3-Astra","supportedEffortLevels":["xhigh"]}]});
        let mut document = WorkLevelsV1::empty();
        document.levels.insert("hard".into(), vec![]);
        assert!(choices(&document, Hard, &provider, &catalog, false).is_empty());
        document.levels.insert(
            "hard".into(),
            serde_json::from_value(json!([
                {"providerId":"codex","model":"original","effort":{"kind":"fixed","value":"xhigh"}},
                {"providerId":"codex","model":"gpt-6.3-astra","effort":{"kind":"later","rule":"future"}},
                {"providerId":"claude","model":"gpt-6.3-astra","effort":{"kind":"fixed","value":"xhigh"}}
            ]))
            .unwrap(),
        );
        let saved = document.clone();
        assert!(choices(&document, Hard, &provider, &catalog, false).is_empty());
        assert_eq!(saved, document);
    }
}
