//! The account's stored permission mode, declared again in Dure's flag settings.
//!
//! Claude Code 2.1.332 offers once, when a session is idle, to make auto mode
//! the account's default permission mode. It makes the offer when the account's
//! user settings store a `permissions.defaultMode` other than `auto` and no
//! project, local, flag or policy settings set one. Yes has focus, so a lone
//! Enter written by automation rewrites the account's settings for every later
//! session. Repeating the stored mode in the launch's flag settings closes the
//! offer and changes nothing else: without a project or local mode the merged
//! settings already resolve to the stored one, and launch flags such as
//! `--permission-mode` outrank every settings layer. The launch's own mode
//! would not be neutral: with no stored mode an unflagged launch starts in auto
//! when auto is available, and `default` in the flag settings turns that off.
//!
//! This is the rule every launch applies, wherever its files are. A host reads
//! the layers on the machine the launch runs on and passes what it found here.

use serde_json::{Map, Value};

/// The user settings file in an account's Claude config directory.
pub const USER_SETTINGS_FILE: &str = "settings.json";
/// The project and local settings files, relative to each directory Claude
/// reads them in: the working directory, the repository's top level and the
/// canonical git root (the main checkout of a linked worktree).
pub const PROJECT_SETTINGS_FILES: [&str; 2] =
    [".claude/settings.json", ".claude/settings.local.json"];
/// A layer larger than this is refused, never read.
pub const MAX_LAYER_BYTES: u64 = 16 * 1024 * 1024;

/// The stored modes Claude 2.1.332 accepts (`manual` is its alias for
/// `default`), less `auto`, which makes no offer. Other values are never
/// copied: an invalid flag-settings document would also lose Dure's hooks.
const OFFERED_MODES: &[&str] = &[
    "acceptEdits",
    "bypassPermissions",
    "default",
    "dontAsk",
    "manual",
    "plan",
];

/// What reading one settings layer found, as far as the rule needs it.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsLayer {
    /// No file is there.
    Absent,
    /// A file is there, but it could not be read as a bounded regular file
    /// holding a JSON object.
    Unreadable,
    /// A JSON object, with the `permissions.defaultMode` value it stores.
    Read { default_mode: Option<Value> },
}

impl SettingsLayer {
    /// The layer whose file holds `bytes`.
    pub fn parse(bytes: &[u8]) -> Self {
        match serde_json::from_slice::<Value>(bytes) {
            Ok(Value::Object(document)) => Self::Read {
                default_mode: default_mode_value(&document).cloned(),
            },
            _ => Self::Unreadable,
        }
    }
}

fn default_mode_value(document: &Map<String, Value>) -> Option<&Value> {
    document.get("permissions")?.get("defaultMode")
}

/// The permission mode a stored `defaultMode` value sets.
fn mode(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|mode| !mode.is_empty())
}

/// The mode a launch declares, given its account's `user` settings and every
/// `project` and local layer Claude may read for it; `None` when Claude would
/// make no offer or a layer is unknown. A project or local mode already closes
/// the offer, and the flag layer would override it, so a launch that has one
/// declares none.
pub fn offered(
    user: SettingsLayer,
    project: impl IntoIterator<Item = SettingsLayer>,
) -> Option<String> {
    for layer in project {
        match layer {
            SettingsLayer::Absent => {}
            SettingsLayer::Read { default_mode } if mode(default_mode.as_ref()).is_none() => {}
            SettingsLayer::Read { .. } | SettingsLayer::Unreadable => return None,
        }
    }
    let SettingsLayer::Read { default_mode } = user else {
        return None;
    };
    mode(default_mode.as_ref())
        .filter(|mode| OFFERED_MODES.contains(mode))
        .map(str::to_owned)
}

/// Whether `document` sets a permission mode.
pub fn declares(document: &Map<String, Value>) -> bool {
    mode(default_mode_value(document)).is_some()
}

/// Declare `mode` in `document`, or remove the declaration, keeping every
/// other permission setting.
pub fn declare(document: &mut Map<String, Value>, mode: Option<&str>) {
    match mode {
        Some(mode) => {
            let permissions = document
                .entry("permissions")
                .or_insert_with(|| Value::Object(Map::new()));
            if !permissions.is_object() {
                *permissions = Value::Object(Map::new());
            }
            if let Value::Object(permissions) = permissions {
                permissions.insert("defaultMode".into(), mode.into());
            }
        }
        None => {
            if let Some(Value::Object(permissions)) = document.get_mut("permissions") {
                permissions.remove("defaultMode");
                if permissions.is_empty() {
                    document.remove("permissions");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn layer(settings: Value) -> SettingsLayer {
        SettingsLayer::parse(settings.to_string().as_bytes())
    }

    fn stored(mode: &str) -> SettingsLayer {
        layer(json!({ "permissions": { "defaultMode": mode, "allow": ["Bash(ls)"] } }))
    }

    #[test]
    fn every_stored_mode_that_prompts_the_offer_is_declared() {
        for mode in OFFERED_MODES {
            assert_eq!(offered(stored(mode), []).as_deref(), Some(*mode));
        }
    }

    #[test]
    fn no_offer_or_an_unreadable_account_means_no_declaration() {
        assert_eq!(offered(SettingsLayer::Absent, []), None, "no user settings");
        assert_eq!(offered(SettingsLayer::Unreadable, []), None);
        for settings in [
            json!({}),
            json!({ "permissions": { "allow": [] } }),
            json!({ "permissions": { "defaultMode": "auto" } }),
            json!({ "permissions": { "defaultMode": "" } }),
            json!({ "permissions": { "defaultMode": "a-future-mode" } }),
            json!({ "permissions": { "defaultMode": 1 } }),
        ] {
            assert_eq!(offered(layer(settings.clone()), []), None, "{settings}");
        }
        for bytes in [&b"{ not json"[..], b"[]", b"\"plan\"", b"\xff"] {
            assert_eq!(SettingsLayer::parse(bytes), SettingsLayer::Unreadable);
        }
    }

    #[test]
    fn a_project_or_local_mode_keeps_its_precedence() {
        assert_eq!(offered(stored("acceptEdits"), [stored("plan")]), None);
        assert_eq!(
            offered(
                stored("acceptEdits"),
                [SettingsLayer::Absent, stored("plan"), SettingsLayer::Absent]
            ),
            None
        );
        assert_eq!(
            offered(
                stored("acceptEdits"),
                [
                    SettingsLayer::Absent,
                    layer(json!({ "permissions": { "allow": [] } }))
                ]
            )
            .as_deref(),
            Some("acceptEdits")
        );
    }

    #[test]
    fn a_settings_layer_dure_cannot_read_means_no_declaration() {
        assert_eq!(
            offered(
                stored("acceptEdits"),
                [SettingsLayer::Absent, SettingsLayer::Unreadable]
            ),
            None
        );
    }

    #[test]
    fn declaring_keeps_every_other_permission_setting() {
        let mut document = json!({
            "hooks": { "Stop": [] },
            "permissions": { "allow": ["Bash(ls)"] },
        })
        .as_object()
        .cloned()
        .unwrap();
        assert!(!declares(&document));
        declare(&mut document, Some("acceptEdits"));
        assert!(declares(&document));
        assert_eq!(
            Value::Object(document.clone()),
            json!({
                "hooks": { "Stop": [] },
                "permissions": { "allow": ["Bash(ls)"], "defaultMode": "acceptEdits" },
            })
        );
        declare(&mut document, None);
        assert_eq!(
            Value::Object(document.clone()),
            json!({ "hooks": { "Stop": [] }, "permissions": { "allow": ["Bash(ls)"] } })
        );

        let mut hooks_only = json!({ "hooks": {} }).as_object().cloned().unwrap();
        declare(&mut hooks_only, Some("default"));
        declare(&mut hooks_only, None);
        assert_eq!(Value::Object(hooks_only), json!({ "hooks": {} }));
    }
}
