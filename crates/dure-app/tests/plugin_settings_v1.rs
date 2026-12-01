use std::collections::BTreeMap;

use dure_app::{
    PluginLocalizedTextV1, PluginSettingDefinitionV1, PluginSettingKeyV1, PluginSettingScopeV1,
    PluginSettingValueV1, PluginSettingsSchemaV1,
};

fn schema() -> PluginSettingsSchemaV1 {
    serde_json::from_str(include_str!(
        "../../../plugins/beads/contributions/settings.json"
    ))
    .expect("bundled Beads settings must deserialize")
}

fn github_schema() -> PluginSettingsSchemaV1 {
    serde_json::from_str(include_str!(
        "../../../plugins/github/contributions/settings.json"
    ))
    .expect("bundled GitHub settings must deserialize")
}

fn titles(schema: &PluginSettingsSchemaV1) -> Vec<&PluginLocalizedTextV1> {
    schema
        .settings
        .iter()
        .map(|definition| match definition {
            PluginSettingDefinitionV1::Boolean { title, .. }
            | PluginSettingDefinitionV1::Integer { title, .. }
            | PluginSettingDefinitionV1::Choice { title, .. } => title,
        })
        .collect()
}

#[test]
fn bundled_beads_settings_are_valid_and_scope_defaults() {
    let schema = schema();
    schema.validate().unwrap();

    let user = schema.defaults(PluginSettingScopeV1::User);
    assert_eq!(
        user.get(&PluginSettingKeyV1::new("notifications").unwrap()),
        Some(&PluginSettingValueV1::Boolean(true))
    );
    let workspace = schema.defaults(PluginSettingScopeV1::Workspace);
    assert_eq!(
        workspace.get(&PluginSettingKeyV1::new("watch_interval_seconds").unwrap()),
        Some(&PluginSettingValueV1::Integer(30))
    );
}

#[test]
fn settings_reject_unknown_wrong_scope_and_out_of_range_values() {
    let schema = schema();
    let cases = [
        (
            PluginSettingScopeV1::User,
            "unknown",
            PluginSettingValueV1::Boolean(true),
        ),
        (
            PluginSettingScopeV1::User,
            "watch_interval_seconds",
            PluginSettingValueV1::Integer(30),
        ),
        (
            PluginSettingScopeV1::Workspace,
            "watch_interval_seconds",
            PluginSettingValueV1::Integer(2),
        ),
    ];
    for (scope, key, value) in cases {
        let values = BTreeMap::from([(PluginSettingKeyV1::new(key).unwrap(), value)]);
        assert!(schema.validate_values(scope, &values).is_err());
    }
}

#[test]
fn choice_defaults_must_be_declared_options() {
    let mut schema = schema();
    let choice = schema
        .settings
        .iter_mut()
        .find(|definition| {
            matches!(
                definition,
                PluginSettingDefinitionV1::Choice { key, .. }
                    if key.as_str() == "default_view"
            )
        })
        .expect("default view choice exists");
    let PluginSettingDefinitionV1::Choice { default, .. } = choice else {
        unreachable!()
    };
    *default = "missing".to_owned();
    assert!(schema.validate().is_err());
}

#[test]
fn bundled_settings_carry_their_own_translations() {
    let github = github_schema();
    github.validate().unwrap();
    let github_titles = titles(&github);
    assert_eq!(github_titles[0].default, "Refresh interval");
    assert_eq!(github_titles[0].translations["ko"], "새로 고침 주기");

    let beads = schema();
    let beads_titles = titles(&beads);
    assert_eq!(beads_titles[0].default, "Change polling interval");
    assert_eq!(beads_titles[0].translations["ko"], "변경 확인 주기");
}

#[test]
fn settings_written_with_bare_strings_still_load() {
    let schema: PluginSettingsSchemaV1 = serde_json::from_str(
        r#"{
            "schema_version": 1,
            "settings": [{
                "kind": "choice",
                "key": "density",
                "title": "Density",
                "description": "How much each row shows.",
                "scope": "user",
                "default": "compact",
                "options": [{ "value": "compact", "label": "Compact" }]
            }]
        }"#,
    )
    .unwrap();
    schema.validate().unwrap();
    let PluginSettingDefinitionV1::Choice { title, options, .. } = &schema.settings[0] else {
        panic!("choice setting");
    };
    assert_eq!(title.default, "Density");
    assert!(title.translations.is_empty());
    assert_eq!(options[0].label.default, "Compact");
}

#[test]
fn every_translation_follows_the_setting_copy_rule() {
    let mut schema = github_schema();
    let PluginSettingDefinitionV1::Choice { options, .. } = &mut schema.settings[1] else {
        panic!("default view is a choice");
    };
    options[0]
        .label
        .translations
        .insert("ko".to_owned(), " 열린 이슈".to_owned());
    assert!(schema.validate().is_err());

    let mut schema = github_schema();
    let PluginSettingDefinitionV1::Integer { description, .. } = &mut schema.settings[0] else {
        panic!("refresh interval is an integer");
    };
    description
        .translations
        .insert("ko_KR".to_owned(), "새로 고침".to_owned());
    assert!(schema.validate().is_err());
}
