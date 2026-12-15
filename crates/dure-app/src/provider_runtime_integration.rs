use std::{collections::BTreeMap, error::Error, fmt, path::Path};

use serde::{Deserialize, Serialize};

use crate::ProviderIdV1;

pub const PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1: u16 = 1;
pub const PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1: &str = "managed-provider-integrations-v1.json";

const MAX_CHANNEL_BYTES: usize = 64;
const MAX_INTEGRATIONS: usize = 64;
const MAX_COMMAND_ARGUMENTS: usize = 8;
const MAX_VALUE_BYTES: usize = 4 * 1024;

/// Token-free launch material published by the app channel that owns the
/// provider event ingress. A runtime adapter can carry this document across a
/// local, SSH, or future cloud boundary without learning provider semantics.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRuntimeIntegrationsV1 {
    pub schema_version: u16,
    pub channel: String,
    pub integrations: BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>,
}

/// Provider-native ways to install one typed runtime-event bridge.
///
/// The provider adapter chooses and renders the supported variant. The
/// orchestration core only carries the adapter's resulting launch plan.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderRuntimeIntegrationV1 {
    NotificationCommand {
        command: Vec<String>,
    },
    SettingsFile {
        path: String,
    },
    /// A channel-owned launcher receives the original executable and argv.
    CommandWrapper {
        path: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderRuntimeIntegrationContractErrorV1 {
    UnsupportedSchema,
    InvalidChannel,
    TooManyIntegrations,
    InvalidNotificationCommand,
    InvalidSettingsPath,
    InvalidWrapperPath,
    InvalidHookExecutable,
}

const CODEX_SESSION_START_MATCHER: &str = "startup|resume|clear";
const CODEX_LIFECYCLE_HOOK_TIMEOUT_SECONDS: u64 = 3;

impl fmt::Display for ProviderRuntimeIntegrationContractErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedSchema => "provider runtime integration schema is unsupported",
            Self::InvalidChannel => "provider runtime integration channel is invalid",
            Self::TooManyIntegrations => "provider runtime integration document is too large",
            Self::InvalidNotificationCommand => "provider runtime notification command is invalid",
            Self::InvalidSettingsPath => "provider runtime settings path is invalid",
            Self::InvalidWrapperPath => "provider runtime wrapper path is invalid",
            Self::InvalidHookExecutable => {
                "managed provider hook executables must be absolute UTF-8 paths without control characters"
            }
        })
    }
}

impl Error for ProviderRuntimeIntegrationContractErrorV1 {}

impl ProviderRuntimeIntegrationsV1 {
    pub fn validate(&self) -> Result<(), ProviderRuntimeIntegrationContractErrorV1> {
        if self.schema_version != PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1 {
            return Err(ProviderRuntimeIntegrationContractErrorV1::UnsupportedSchema);
        }
        if !is_app_channel_name_v1(&self.channel) {
            return Err(ProviderRuntimeIntegrationContractErrorV1::InvalidChannel);
        }
        if self.integrations.len() > MAX_INTEGRATIONS {
            return Err(ProviderRuntimeIntegrationContractErrorV1::TooManyIntegrations);
        }
        for integration in self.integrations.values() {
            integration.validate()?;
        }
        Ok(())
    }

    pub fn integration(&self, provider_id: &ProviderIdV1) -> Option<&ProviderRuntimeIntegrationV1> {
        self.integrations.get(provider_id)
    }
}

impl ProviderRuntimeIntegrationV1 {
    pub fn validate(&self) -> Result<(), ProviderRuntimeIntegrationContractErrorV1> {
        match self {
            Self::NotificationCommand { command } => {
                if command.is_empty()
                    || command.len() > MAX_COMMAND_ARGUMENTS
                    || command.iter().any(|argument| {
                        !valid_bounded_value(argument) || !absolute_execution_path(argument)
                    })
                {
                    return Err(
                        ProviderRuntimeIntegrationContractErrorV1::InvalidNotificationCommand,
                    );
                }
            }
            Self::SettingsFile { path } => {
                if !valid_bounded_value(path) || !absolute_execution_path(path) {
                    return Err(ProviderRuntimeIntegrationContractErrorV1::InvalidSettingsPath);
                }
            }
            Self::CommandWrapper { path } => {
                if !valid_bounded_value(path) || !absolute_execution_path(path) {
                    return Err(ProviderRuntimeIntegrationContractErrorV1::InvalidWrapperPath);
                }
            }
        }
        Ok(())
    }
}

/// Render the stable Codex lifecycle arguments used by both native launch
/// paths. The command is an owner-only path from the provider integration
/// contract, so this managed invocation can bypass Codex's interactive trust
/// prompt without changing persistent trust for user or project hooks.
/// Completion is delivered by the paired notify command, not a second Stop
/// hook that repeats the same goal lookup and Host report on the blocking path.
pub fn codex_lifecycle_hook_arguments_v1(
    command: &str,
) -> Result<Vec<String>, ProviderRuntimeIntegrationContractErrorV1> {
    if !valid_bounded_value(command) || !absolute_execution_path(command) {
        return Err(ProviderRuntimeIntegrationContractErrorV1::InvalidNotificationCommand);
    }
    let quoted_command = serde_json::to_string(command)
        .map_err(|_| ProviderRuntimeIntegrationContractErrorV1::InvalidNotificationCommand)?;
    Ok(vec![
        "--dangerously-bypass-hook-trust".to_string(),
        "-c".to_string(),
        "features.hooks=true".to_string(),
        "-c".to_string(),
        format!(
            "hooks.SessionStart=[{{matcher=\"{CODEX_SESSION_START_MATCHER}\",hooks=[{{type=\"command\",command={quoted_command},timeout={CODEX_LIFECYCLE_HOOK_TIMEOUT_SECONDS}}}]}}]"
        ),
        "-c".to_string(),
        format!(
            "hooks.UserPromptSubmit=[{{hooks=[{{type=\"command\",command={quoted_command},timeout={CODEX_LIFECYCLE_HOOK_TIMEOUT_SECONDS}}}]}}]"
        ),
        "-c".to_string(),
        format!(
            "hooks.Interrupt=[{{hooks=[{{type=\"command\",command={quoted_command},timeout={CODEX_LIFECYCLE_HOOK_TIMEOUT_SECONDS}}}]}}]"
        ),
    ])
}

/// The managed Claude settings: every hook event runs `hook_command`, which
/// hands the event to the Host's state-report broker. The app and a backend
/// without one publish the same settings, each with its own hook.
pub fn claude_managed_hook_settings_v1(hook_command: &str) -> serde_json::Value {
    let hook_group = || {
        serde_json::json!([{ "hooks": [{
            "type": "command",
            "command": hook_command,
            "args": ["claude", "--managed-direct", "--terminal-events"],
            "timeout": 3,
        }] }])
    };
    serde_json::json!({
        "hooks": {
            "SessionStart": hook_group(),
            "UserPromptSubmit": hook_group(),
            "PreToolUse": hook_group(),
            // The permission prompt's content: tool, input and offered
            // answers. It only reports; it never answers the prompt.
            "PermissionRequest": hook_group(),
            "Stop": hook_group(),
            // A turn that ends on an API error fires StopFailure instead of
            // Stop; a failed sign-in is the one the Host must show.
            "StopFailure": hook_group(),
            "Notification": hook_group(),
        },
    })
}

/// The hook Claude runs on a Unix host: the control plane at `control_plane`,
/// told which `hmux-runtime` broker decides its events (#1277). The runtime
/// goes in its own line so the `exec` line stays the one readers of this file
/// match. It needs no `PATH`.
pub fn claude_native_hook_shim_v1(
    control_plane: &Path,
    hmux_runtime: &Path,
) -> Result<Vec<u8>, ProviderRuntimeIntegrationContractErrorV1> {
    Ok(format!(
        "#!/bin/sh\nexport DURE_HMUX_RUNTIME_EXECUTABLE={}\nexec {} managed-claude-hook\n",
        crate::shell_words::quote(absolute_executable(hmux_runtime)?),
        crate::shell_words::quote(absolute_executable(control_plane)?),
    )
    .into_bytes())
}

/// The file of the app's managed Codex notify hook. A person's own notify
/// chain read from Codex's config never includes it.
pub const CODEX_NOTIFY_SCRIPT_FILE_V1: &str = "managed-codex-notify.sh";

/// The owner-only wrapper that runs a person's own Codex `notify` argv after
/// the managed reporter, with the original Codex JSON as its last argument.
/// The argv stays out of the launch command and Host discovery records.
pub const CODEX_USER_NOTIFY_WRAPPER_TEMPLATE_V1: &str = "#!/bin/sh\n# Dure managed Codex user notify chain — content addressed\nexec __DURE_NOTIFY_ARGV__ \"$@\"\n";

/// The user notify wrapper for `chain`, and its content address, which names
/// its file so that different chains never race on one path.
pub fn codex_user_notify_wrapper_v1(chain: &[String]) -> (String, Vec<u8>) {
    use sha2::{Digest, Sha256};
    let serialized = serde_json::to_vec(chain).expect("a string list serializes");
    let digest = format!("{:x}", Sha256::digest(&serialized));
    let argv = crate::shell_words::join(chain);
    let contents = CODEX_USER_NOTIFY_WRAPPER_TEMPLATE_V1.replacen("__DURE_NOTIFY_ARGV__", &argv, 1);
    (digest, contents.into_bytes())
}

/// The launcher a native Codex terminal starts through on a Unix host. It
/// receives the provider executable first, keeping the pinned program, and
/// runs it under the control plane's Codex driver, which reports lifecycle to
/// the `hmux-runtime` broker. Codex's `notify` carries only the person's own
/// chain, through its wrapper. The app and a backend without one publish the
/// same launcher, each with its own executables.
pub fn codex_native_launcher_v1(
    control_plane: &Path,
    hmux_runtime: &Path,
    user_notify: Option<&Path>,
) -> Result<Vec<u8>, ProviderRuntimeIntegrationContractErrorV1> {
    let notify = user_notify
        .map(absolute_executable)
        .transpose()?
        .into_iter()
        .collect::<Vec<_>>();
    let notification = serde_json::to_string(&notify)
        .map_err(|_| ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)?;
    Ok(format!(
        "#!/bin/sh\nprovider_executable=$1\nshift\nexec {} codex-native-driver --runtime {} -- \"$provider_executable\" -c {} \"$@\"\n",
        crate::shell_words::quote(absolute_executable(control_plane)?),
        crate::shell_words::quote(absolute_executable(hmux_runtime)?),
        crate::shell_words::quote(&format!("notify={notification}")),
    )
    .into_bytes())
}

pub(crate) fn absolute_executable(
    path: &Path,
) -> Result<&str, ProviderRuntimeIntegrationContractErrorV1> {
    path.to_str()
        .filter(|path| valid_bounded_value(path) && Path::new(path).is_absolute())
        .ok_or(ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)
}

/// Whether `value` names an app channel, which is also a directory name.
pub fn is_app_channel_name_v1(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_CHANNEL_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_bounded_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_VALUE_BYTES && !value.chars().any(char::is_control)
}

fn absolute_execution_path(value: &str) -> bool {
    value.starts_with('/') || Path::new(value).is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> ProviderRuntimeIntegrationsV1 {
        ProviderRuntimeIntegrationsV1 {
            schema_version: PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
            channel: "dev-fixture-a1b2c3d4".into(),
            integrations: BTreeMap::from([
                (
                    ProviderIdV1::new("codex").unwrap(),
                    ProviderRuntimeIntegrationV1::NotificationCommand {
                        command: vec![
                            "/fixture/managed-codex-notify.sh".into(),
                            "/fixture/managed-codex-user-notify.sh".into(),
                        ],
                    },
                ),
                (
                    ProviderIdV1::new("claude").unwrap(),
                    ProviderRuntimeIntegrationV1::SettingsFile {
                        path: "/fixture/managed-claude-settings.json".into(),
                    },
                ),
            ]),
        }
    }

    #[test]
    fn provider_runtime_integration_document_is_token_free_and_bounded() {
        let document = document();
        document.validate().unwrap();
        let encoded = serde_json::to_string(&document).unwrap();
        let decoded: ProviderRuntimeIntegrationsV1 = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, document);
        assert!(!encoded.contains("Bearer"));
    }

    #[test]
    fn provider_runtime_integration_rejects_relative_or_control_paths() {
        let mut document = document();
        document.integrations.insert(
            ProviderIdV1::new("codex").unwrap(),
            ProviderRuntimeIntegrationV1::NotificationCommand {
                command: vec!["relative/notify.sh".into()],
            },
        );
        assert_eq!(
            document.validate(),
            Err(ProviderRuntimeIntegrationContractErrorV1::InvalidNotificationCommand)
        );

        document.integrations.insert(
            ProviderIdV1::new("codex").unwrap(),
            ProviderRuntimeIntegrationV1::NotificationCommand {
                command: vec!["/fixture/notify\n.sh".into()],
            },
        );
        assert_eq!(
            document.validate(),
            Err(ProviderRuntimeIntegrationContractErrorV1::InvalidNotificationCommand)
        );
    }

    #[test]
    fn claude_settings_send_every_managed_event_to_the_one_hook() {
        let settings = claude_managed_hook_settings_v1("/managed/hook.sh");
        let hooks = settings["hooks"].as_object().unwrap();
        assert_eq!(
            hooks.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "Notification",
                "PermissionRequest",
                "PreToolUse",
                "SessionStart",
                "Stop",
                "StopFailure",
                "UserPromptSubmit",
            ]
        );
        for group in hooks.values() {
            assert_eq!(group[0]["hooks"][0]["command"], "/managed/hook.sh");
            assert_eq!(group[0]["hooks"][0]["timeout"], 3);
        }
    }

    /// The QA fake Claude runs these settings' hooks as Claude does, and its
    /// readiness test (`scripts/qa/fake-provider/fake-claude-readiness.test.mjs`)
    /// runs it with this vector, so a change to the settings reaches the fake.
    #[test]
    fn claude_settings_are_the_vector_the_qa_fake_claude_is_tested_with() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../testdata/claude-managed-hook-settings-v1.json"
        ))
        .unwrap();
        assert_eq!(claude_managed_hook_settings_v1("/managed/hook.sh"), vector);
    }

    #[cfg(unix)]
    #[test]
    fn claude_hook_shim_quotes_both_executables_and_refuses_relative_ones() {
        let shim = claude_native_hook_shim_v1(
            Path::new("/opt/dure's/bin/dure-control-plane"),
            Path::new("/opt/dure's/bin/hmux-runtime"),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(shim).unwrap(),
            "#!/bin/sh\n\
             export DURE_HMUX_RUNTIME_EXECUTABLE='/opt/dure'\"'\"'s/bin/hmux-runtime'\n\
             exec '/opt/dure'\"'\"'s/bin/dure-control-plane' managed-claude-hook\n"
        );
        for (control_plane, hmux_runtime) in [
            ("relative/dure-control-plane", "/bin/hmux-runtime"),
            ("/bin/dure-control-plane", "relative/hmux-runtime"),
            ("/bin/dure-control-plane", "/bin/hmux\nruntime"),
        ] {
            assert_eq!(
                claude_native_hook_shim_v1(Path::new(control_plane), Path::new(hmux_runtime)),
                Err(ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)
            );
        }
    }

    #[test]
    fn codex_lifecycle_hook_arguments_enable_only_managed_lifecycle_handlers() {
        let arguments =
            codex_lifecycle_hook_arguments_v1("/fixture/managed-codex-notify.sh").unwrap();
        assert_eq!(arguments[0], "--dangerously-bypass-hook-trust");
        assert_eq!(arguments[1], "-c");
        assert_eq!(arguments[2], "features.hooks=true");
        assert!(
            arguments
                .iter()
                .any(|value| value.contains("hooks.SessionStart=")
                    && value.contains("startup|resume|clear"))
        );
        assert!(
            arguments
                .iter()
                .any(|value| value.contains("hooks.UserPromptSubmit="))
        );
        assert!(!arguments.iter().any(|value| value.contains("hooks.Stop=")));
        assert!(
            arguments
                .iter()
                .any(|value| value.contains("hooks.Interrupt="))
        );
        assert_eq!(
            arguments
                .iter()
                .filter(|value| value.contains("managed-codex-notify.sh"))
                .count(),
            3
        );
        assert!(
            !arguments
                .iter()
                .any(|value| value.starts_with("hooks.state="))
        );
    }
}
