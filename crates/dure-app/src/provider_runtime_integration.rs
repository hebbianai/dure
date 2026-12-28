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

/// How long Claude waits for the managed hook, in seconds, before it kills it.
/// The hook runs inside the turn, so a slow Host must not hold the turn up.
pub const CLAUDE_HOOK_TIMEOUT_SECONDS_V1: u64 = 3;

/// One deadline for the transcript search in the native and Python hooks.
pub const CLAUDE_PRE_COMPACT_SEARCH_MS_V1: u64 = 300;

/// The same for `SessionStart`. Claude reports its start once, and a resumed
/// Claude at rest reports nothing after it: without this report the Host
/// refuses every message to the session (#3458). On a busy machine the report
/// first waits for the Host to be published, which may take its launcher's
/// 20 s. The hook keeps the short limit for the start Claude reports after a
/// compaction, which can come inside a turn.
pub const CLAUDE_SESSION_START_HOOK_TIMEOUT_SECONDS_V1: u64 = 30;

/// The same for a question Claude asks. Its hook waits for the person's
/// answers (#2359), up to a day, while the dialog in the terminal takes them
/// as well. Without a limit here Claude would end the hook after ten minutes.
pub const CLAUDE_QUESTION_HOOK_TIMEOUT_SECONDS_V1: u64 = 24 * 60 * 60;

/// Claude runs the hooks of every `PermissionRequest` group whose matcher
/// fits the tool, so the group of all other tools leaves this one out: one
/// report for each question. A matcher of a plain name is that exact name, any
/// other a regular expression.
const CLAUDE_QUESTION_MATCHER: &str = "AskUserQuestion";
const CLAUDE_OTHER_TOOLS_MATCHER: &str = "^(?!AskUserQuestion$)";

/// The app and a standalone backend publish the same Claude settings.
/// The hook handles PreCompact locally and reports lifecycle events to the Host.
pub fn claude_managed_hook_settings_v1(hook_command: &str) -> serde_json::Value {
    claude_settings_running(
        hook_command,
        &["claude", "--managed-direct", "--terminal-events"],
    )
}

/// The managed Claude settings of a computer with Windows, which runs no
/// script by itself: the hook is the control plane at `control_plane`, and its
/// arguments say what [`claude_native_hook_shim_v1`] says elsewhere.
pub fn claude_program_hook_settings_v1(
    control_plane: &Path,
    hmux_runtime: &Path,
) -> Result<serde_json::Value, ProviderRuntimeIntegrationContractErrorV1> {
    Ok(claude_settings_running(
        absolute_executable(control_plane)?,
        &[
            "managed-claude-hook",
            "--hmux-runtime",
            absolute_executable(hmux_runtime)?,
        ],
    ))
}

fn claude_settings_running(program: &str, arguments: &[&str]) -> serde_json::Value {
    let hooks_within = |timeout_seconds: u64| {
        serde_json::json!([{
            "type": "command",
            "command": program,
            "args": arguments,
            "timeout": timeout_seconds,
        }])
    };
    let hook_group_within =
        |timeout_seconds: u64| serde_json::json!([{ "hooks": hooks_within(timeout_seconds) }]);
    let hook_group = || hook_group_within(CLAUDE_HOOK_TIMEOUT_SECONDS_V1);
    serde_json::json!({
        "hooks": {
            "SessionStart": hook_group_within(CLAUDE_SESSION_START_HOOK_TIMEOUT_SECONDS_V1),
            "UserPromptSubmit": hook_group(),
            "PreCompact": hook_group(),
            "PreToolUse": hook_group(),
            // The permission prompt's content: tool, input and offered
            // answers. It only reports an approval, and never answers one;
            // for a question it also waits for the person's answers.
            "PermissionRequest": [
                {
                    "matcher": CLAUDE_QUESTION_MATCHER,
                    "hooks": hooks_within(CLAUDE_QUESTION_HOOK_TIMEOUT_SECONDS_V1),
                },
                {
                    "matcher": CLAUDE_OTHER_TOOLS_MATCHER,
                    "hooks": hooks_within(CLAUDE_HOOK_TIMEOUT_SECONDS_V1),
                },
            ],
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
                "PreCompact",
                "PreToolUse",
                "SessionStart",
                "Stop",
                "StopFailure",
                "UserPromptSubmit",
            ]
        );
        for (event, groups) in hooks {
            // Only the start report, which nothing repeats, may take longer,
            // and the hook of a question, which waits for the person. The
            // matchers are proven as Claude reads them beside the vector's
            // other readers, in `fake-claude-readiness.test.mjs`.
            let expected = match event.as_str() {
                "SessionStart" => vec![(None, 30)],
                "PermissionRequest" => vec![
                    (Some("AskUserQuestion"), 86_400),
                    (Some("^(?!AskUserQuestion$)"), 3),
                ],
                _ => vec![(None, 3)],
            };
            let groups: Vec<_> = groups
                .as_array()
                .unwrap()
                .iter()
                .map(|group| {
                    assert_eq!(group["hooks"].as_array().unwrap().len(), 1, "{event}");
                    let hook = &group["hooks"][0];
                    assert_eq!(hook["command"], "/managed/hook.sh");
                    (group["matcher"].as_str(), hook["timeout"].as_u64().unwrap())
                })
                .collect();
            assert_eq!(groups, expected, "{event}");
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

    #[test]
    fn a_program_is_the_same_hook_with_other_arguments() {
        let folder = std::env::current_dir().unwrap();
        let (program, runtime) = (folder.join("a program.exe"), folder.join("hmux.exe"));
        let settings = claude_program_hook_settings_v1(&program, &runtime).unwrap();
        let arguments = serde_json::json!(["managed-claude-hook", "--hmux-runtime", runtime]);
        let mut script = claude_managed_hook_settings_v1(program.to_str().unwrap());
        for groups in script["hooks"].as_object_mut().unwrap().values_mut() {
            for group in groups.as_array_mut().unwrap() {
                group["hooks"][0]["args"] = arguments.clone();
            }
        }
        assert_eq!(settings, script);
        for (program, runtime) in [
            (Path::new("dure.exe"), &*runtime),
            (&*program, Path::new("hmux.exe")),
        ] {
            assert_eq!(
                claude_program_hook_settings_v1(program, runtime),
                Err(ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)
            );
        }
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
}
