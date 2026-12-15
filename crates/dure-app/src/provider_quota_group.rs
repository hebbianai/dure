//! Which of a provider's quota groups limits a model (#1925).
//!
//! agy limits each group of its models ("Gemini Models", "Claude and GPT
//! models") over windows of its own, and none of them limits the whole
//! login. This is the Rust copy of the frontend's rule
//! (`src/lib/usage/quotaGroup.ts`); both are held to
//! `testdata/provider-quota-group-v1.json`.

/// The family word of a launch model's ID: its first run of letters, when
/// that run has two or more (`gemini-4-neon` → `gemini`). A model without one
/// belongs to no quota group, whatever groups a reading names.
#[must_use]
pub fn quota_family_word(model: &str) -> Option<String> {
    let start = model.find(|character: char| character.is_ascii_alphabetic())?;
    let word = model[start..]
        .split(|character: char| !character.is_ascii_alphabetic())
        .next()?;
    (word.len() >= 2).then(|| word.to_ascii_lowercase())
}

/// The one group among `groups` whose name holds the family word of `model`.
/// A model with no family word, or one no group or more than one group
/// names, has none, so nothing is ever read from a group the model may not
/// belong to.
#[must_use]
pub fn quota_group_for_model<'a>(
    model: Option<&str>,
    groups: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let word = quota_family_word(model?)?;
    let mut named = groups.into_iter().filter(|group| {
        group
            .to_lowercase()
            .split(|character: char| {
                !(character.is_ascii_lowercase() || character.is_ascii_digit())
            })
            .any(|part| part == word)
    });
    let group = named.next()?;
    named.next().is_none().then_some(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Table {
        groups: Vec<String>,
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        model: String,
        #[serde(default)]
        groups: Option<Vec<String>>,
        group: Option<String>,
    }

    #[test]
    fn the_shared_table_holds() {
        let table: Table =
            serde_json::from_str(include_str!("../testdata/provider-quota-group-v1.json")).unwrap();
        assert!(!table.cases.is_empty());
        for case in &table.cases {
            let groups = case.groups.as_ref().unwrap_or(&table.groups);
            assert_eq!(
                quota_group_for_model(Some(&case.model), groups.iter().map(String::as_str)),
                case.group.as_deref(),
                "{} in {groups:?}",
                case.model
            );
        }
    }

    #[test]
    fn a_model_left_unselected_has_no_group() {
        assert_eq!(quota_group_for_model(None, ["Gemini Models"]), None);
        assert_eq!(quota_family_word("GEMINI-4").as_deref(), Some("gemini"));
        assert_eq!(quota_family_word("o3"), None);
    }
}
