//! Copy a plugin shows to people, carried with its own translations.
//!
//! A plugin cannot add keys to the host's catalogs, so each string travels as
//! an English `default` plus an optional table keyed by language code, and the
//! client picks the entry for its language.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::PluginContractValidationErrorV2;

const MAX_TRANSLATIONS_V1: usize = 16;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct PluginLocalizedTextV1 {
    pub default: String,
    pub translations: BTreeMap<String, String>,
}

/// Setting copy and the manifest description were bare strings before they
/// carried translations. For one compatibility window a bare string still
/// reads as untranslated text, so packages written for older hosts load
/// unchanged; the host always hands clients the object form.
impl<'de> Deserialize<'de> for PluginLocalizedTextV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Localized {
            default: String,
            #[serde(default)]
            translations: BTreeMap<String, String>,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Plain(String),
            Localized(Localized),
        }

        Ok(match Wire::deserialize(deserializer)? {
            Wire::Plain(default) => Self {
                default,
                translations: BTreeMap::new(),
            },
            Wire::Localized(Localized {
                default,
                translations,
            }) => Self {
                default,
                translations,
            },
        })
    }
}

impl PluginLocalizedTextV1 {
    /// Checks the translation table and applies the field's own copy rule to
    /// the default and to every translation.
    pub(crate) fn validate_each(
        &self,
        subject: &str,
        field: &str,
        validate_copy: impl Fn(&str) -> Result<(), PluginContractValidationErrorV2>,
    ) -> Result<(), PluginContractValidationErrorV2> {
        validate_copy(&self.default)?;
        if self.translations.len() > MAX_TRANSLATIONS_V1 {
            return Err(PluginContractValidationErrorV2::new(format!(
                "{subject} {field} has too many translations"
            )));
        }
        for (locale, value) in &self.translations {
            if locale.is_empty()
                || locale.len() > 32
                || locale.starts_with('-')
                || locale.ends_with('-')
                || !locale
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '-')
            {
                return Err(PluginContractValidationErrorV2::new(format!(
                    "{subject} {field} has invalid locale {locale:?}"
                )));
            }
            validate_copy(value)?;
        }
        Ok(())
    }

    /// Validates a short host-rendered label: a view or workflow title.
    pub(crate) fn validate_for(
        &self,
        subject: &str,
        field: &str,
    ) -> Result<(), PluginContractValidationErrorV2> {
        self.validate_each(subject, field, |value| {
            validate_label(subject, field, value)
        })
    }
}

fn validate_label(
    subject: &str,
    field: &str,
    value: &str,
) -> Result<(), PluginContractValidationErrorV2> {
    if value.trim().is_empty()
        || value.trim() != value
        || value.len() > 128
        || value.chars().any(char::is_control)
    {
        return Err(PluginContractValidationErrorV2::new(format!(
            "{subject} {field} must be non-empty, trimmed, control-free, and at most 128 bytes"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Fields {
        text: PluginLocalizedTextV1,
        #[serde(default)]
        optional: Option<PluginLocalizedTextV1>,
    }

    #[test]
    fn a_bare_string_reads_as_untranslated_text() {
        let fields: Fields = serde_json::from_str(r#"{"text":"Refresh interval"}"#).unwrap();
        assert_eq!(
            fields.text,
            PluginLocalizedTextV1 {
                default: "Refresh interval".to_owned(),
                translations: BTreeMap::new(),
            }
        );
        assert_eq!(fields.optional, None);
        assert_eq!(
            serde_json::to_value(&fields.text).unwrap(),
            serde_json::json!({ "default": "Refresh interval", "translations": {} })
        );
    }

    #[test]
    fn the_object_form_keeps_its_translations() {
        let fields: Fields = serde_json::from_str(
            r#"{"text":{"default":"Refresh interval","translations":{"ko":"새로 고침 주기"}},
                "optional":"Package"}"#,
        )
        .unwrap();
        assert_eq!(fields.text.translations["ko"], "새로 고침 주기");
        assert_eq!(fields.optional.unwrap().default, "Package");
        assert!(serde_json::from_str::<Fields>(r#"{"text":7}"#).is_err());
    }

    #[test]
    fn each_string_follows_the_field_rule_and_locales_stay_tags() {
        let text = |translations: &[(&str, &str)]| PluginLocalizedTextV1 {
            default: "Issues".to_owned(),
            translations: translations
                .iter()
                .map(|(locale, value)| ((*locale).to_owned(), (*value).to_owned()))
                .collect(),
        };
        text(&[("ko", "이슈"), ("pt-BR", "Issues")])
            .validate_for("plugin view", "title")
            .unwrap();
        assert!(
            text(&[("ko", " 이슈")])
                .validate_for("plugin view", "title")
                .is_err()
        );
        assert!(
            text(&[("ko_KR", "이슈")])
                .validate_for("plugin view", "title")
                .is_err()
        );
        assert!(
            text(&[("ko", &"가".repeat(43))])
                .validate_for("plugin view", "title")
                .is_err()
        );
        let many = (0..17)
            .map(|index| (format!("x{index}"), "Issues".to_owned()))
            .collect::<Vec<_>>();
        let many = many
            .iter()
            .map(|(locale, value)| (locale.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        assert!(text(&many).validate_for("plugin view", "title").is_err());
    }
}
