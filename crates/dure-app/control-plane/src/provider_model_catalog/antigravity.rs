use serde_json::{Value, json};

/// The levels `agy --effort` takes, lowest first (agy 1.5.30 `--help`).
const EFFORT_LEVELS: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

/// One model of the menu: a base model ID and the effort levels the CLI
/// lists it at.
struct Model {
    value: String,
    display_name: String,
    efforts: Vec<&'static str>,
}

/// Antigravity's `agy models` prints the models the signed-in account can
/// use, one per line: its ID, a tab, its display name, such as
/// `gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)`. An ID that ends in an
/// effort level names that model at that level, and agy 1.5.30 runs
/// `--model <base> --effort <level>` the same, so the menu offers the base
/// model once with the levels the account has. Lines are read as the
/// provider wrote them, never guessed: a line without both parts refuses the
/// whole catalog.
pub(super) fn parse(input: &[u8]) -> Result<Vec<Value>, &'static str> {
    let input = std::str::from_utf8(input).map_err(|_| "provider_catalog_protocol_invalid")?;
    let mut models: Vec<Model> = Vec::new();
    let mut listed = std::collections::BTreeSet::new();
    for line in input.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (id, name) = line
            .split_once(char::is_whitespace)
            .map(|(id, name)| (id, name.trim()))
            .filter(|(id, name)| !name.is_empty() && name.len() <= 1024 && listed.insert(*id))
            .ok_or("provider_catalog_protocol_invalid")?;
        dure_app::AgentSpawnModelSelectionV1::parse(id)
            .map_err(|_| "provider_catalog_model_unsupported")?;
        let (base, effort) = split_effort(id);
        let display_name = match effort {
            Some(_) => base_display_name(name),
            None => name,
        };
        match models.iter_mut().find(|model| model.value == base) {
            Some(model) => match effort {
                Some(effort) => model.efforts.push(effort),
                // The bare ID's own name describes the model best.
                None => model.display_name = display_name.to_owned(),
            },
            None => models.push(Model {
                value: base.to_owned(),
                display_name: display_name.to_owned(),
                efforts: effort.into_iter().collect(),
            }),
        }
    }
    Ok(models
        .into_iter()
        .map(|mut model| {
            model
                .efforts
                .sort_by_key(|effort| EFFORT_LEVELS.iter().position(|level| level == effort));
            json!({
                "value": model.value,
                "displayName": model.display_name,
                "supportsEffort": !model.efforts.is_empty(),
                "supportedEffortLevels": model.efforts,
            })
        })
        .collect())
}

/// `gemini-4-neon-high` is `gemini-4-neon` at `high`. An ID without an effort
/// suffix is a model of its own.
fn split_effort(id: &str) -> (&str, Option<&'static str>) {
    EFFORT_LEVELS
        .iter()
        .find_map(|level| {
            id.strip_suffix(level)
                .and_then(|base| base.strip_suffix('-'))
                .filter(|base| !base.is_empty())
                .map(|base| (base, Some(*level)))
        })
        .unwrap_or((id, None))
}

/// `Gemini 4 Neon (High)` names `Gemini 4 Neon` at one level.
fn base_display_name(name: &str) -> &str {
    name.strip_suffix(')')
        .and_then(|name| name.rsplit_once(" ("))
        .map_or(name, |(base, _)| base)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `agy models` of agy 1.5.30 for an account whose plan has one model.
    #[test]
    fn reads_the_real_listing_as_one_model_with_its_levels() {
        let models = parse(
            b"gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n\
              gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\n\
              gemini-4-hydrogen-medium\tGemini 4 Hydrogen (Medium)\n\
              gemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\n",
        )
        .unwrap();
        assert_eq!(
            models,
            vec![json!({
                "value": "gemini-4-hydrogen", "displayName": "Gemini 4 Hydrogen",
                "supportsEffort": true,
                "supportedEffortLevels": ["low", "medium", "high", "xhigh"],
            })]
        );
    }

    #[test]
    fn offers_each_model_once_with_the_effort_levels_the_cli_lists() {
        let models = parse(
            b"gemini-4-neon-xhigh           Gemini 4 Neon (XHigh)\n\
              gemini-4-neon-high            Gemini 4 Neon (High)\n\
              gemini-4-neon-medium          Gemini 4 Neon (Medium)\n\
              gemini-4-neon-low             Gemini 4 Neon (Low)\n\
              gemini-pro-orchestrator-neon  Orchestrator (Neon)\n\
              \n\
              gemini-3.1-pro-high           Gemini 3.1 Pro (High)\n",
        )
        .unwrap();
        assert_eq!(
            models,
            vec![
                json!({
                    "value": "gemini-4-neon", "displayName": "Gemini 4 Neon",
                    "supportsEffort": true,
                    "supportedEffortLevels": ["low", "medium", "high", "xhigh"],
                }),
                json!({
                    "value": "gemini-pro-orchestrator-neon",
                    "displayName": "Orchestrator (Neon)",
                    "supportsEffort": false, "supportedEffortLevels": [],
                }),
                json!({
                    "value": "gemini-3.1-pro", "displayName": "Gemini 3.1 Pro",
                    "supportsEffort": true, "supportedEffortLevels": ["high"],
                }),
            ]
        );
    }

    #[test]
    fn a_bare_model_id_keeps_its_own_name_beside_its_levels() {
        let models =
            parse(b"future-model-max  Future (Max)\nfuture-model  Future model\n").unwrap();
        assert_eq!(
            models,
            vec![json!({
                "value": "future-model", "displayName": "Future model",
                "supportsEffort": true, "supportedEffortLevels": ["max"],
            })]
        );
    }

    #[test]
    fn refuses_a_line_it_cannot_read_instead_of_guessing() {
        for input in [
            "gemini-4-neon-high\n",
            "gemini-4-neon-high   \n",
            "gemini-4-neon-high  Neon (High)\ngemini-4-neon-high  Neon (High)\n",
            "-high  Effort only\n",
        ] {
            assert!(parse(input.as_bytes()).is_err(), "{input:?}");
        }
    }
}
