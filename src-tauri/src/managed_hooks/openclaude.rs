//! OpenClaude's managed integration as the app publishes it into its
//! channel: dure-app renders the files (`managed_hook_integration_v1`) and
//! `integrations::publish_managed_hook` writes them. These tests run them.

use super::write_owner_only_file;
use crate::shell_words;
use serde_json::Value;
use std::path::Path;

const RUNTIME_PLACEHOLDER: &str = "\"__DURE_HMUX_RUNTIME_EXECUTABLE__\"";
const HOOK_FILE: &str = "managed-openclaude-hook.mjs";
const SETTINGS_FILE: &str = "managed-openclaude-settings.json";
const LAUNCHER_FILE: &str = "managed-openclaude-launch.sh";
/// The Claude-compatible lifecycle events that move an agent between
/// working, waiting for the person and idle.
const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Stop",
    "StopFailure",
    "SessionEnd",
];

fn publish(
    control_dir: &Path,
    runtime: &Path,
) -> std::io::Result<dure_app::ProviderRuntimeIntegrationV1> {
    super::integrations::publish_managed_hook(control_dir, runtime, "openclaude")
}

#[cfg(test)]
mod tests {
    use super::super::integrations::inject_command_wrapper;
    use super::*;
    use crate::fixture_executable::{rewrite_fixture_executable, write_fixture_executable};
    use dure_app::{ProviderIdV1, PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn published_openclaude_launch_adds_only_the_channel_settings() {
        let temporary = tempfile::tempdir().unwrap();
        let control = temporary.path().join("channel with 'spaces");
        std::fs::create_dir(&control).unwrap();
        std::fs::set_permissions(&control, std::fs::Permissions::from_mode(0o700)).unwrap();
        let integration = publish(&control, Path::new("/fixture/runtime")).unwrap();

        let hook = std::fs::read_to_string(control.join(HOOK_FILE)).unwrap();
        assert!(hook.contains("const runtime = \"/fixture/runtime\";"));
        assert!(!hook.contains(RUNTIME_PLACEHOLDER));
        let settings: Value =
            serde_json::from_slice(&std::fs::read(control.join(SETTINGS_FILE)).unwrap()).unwrap();
        let hooks = settings["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), EVENTS.len());
        for event in EVENTS {
            let command = hooks[*event][0]["hooks"][0]["command"].as_str().unwrap();
            let quoted = shell_words::quote(&control.join(HOOK_FILE).to_string_lossy());
            assert_eq!(command, format!("node {quoted}"));
        }
        for (file, mode) in [
            (HOOK_FILE, 0o600),
            (SETTINGS_FILE, 0o600),
            ("managed-hook-report.mjs", 0o600),
            (LAUNCHER_FILE, 0o700),
        ] {
            let metadata = std::fs::metadata(control.join(file)).unwrap();
            assert_eq!(metadata.permissions().mode() & 0o777, mode, "{file}");
        }
        rewrite_fixture_executable(control.join(LAUNCHER_FILE));

        let document = super::super::integrations::provider_runtime_integrations_document(
            "qa-openclaude",
            None,
            None,
            std::collections::BTreeMap::from([(
                ProviderIdV1::new("openclaude").unwrap(),
                integration.clone(),
            )]),
        )
        .unwrap();
        write_owner_only_file(
            &control,
            &control.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1),
            &serde_json::to_vec(&document).unwrap(),
            0o600,
        )
        .unwrap();
        let channel = crate::app_channel::AppChannel {
            name: "qa-openclaude".into(),
            app_root: temporary.path().into(),
            control_dir: control.clone(),
        };
        let probe = control.join("provider probe");
        write_fixture_executable(
            &probe,
            b"#!/bin/sh\nprintf '%s\\0' \"$@\"\n",
        );
        let original = [
            "--resume".to_string(),
            "exact-id".to_string(),
            "--".to_string(),
            "\nReview 'quoted'\n한글".to_string(),
        ];
        let command = format!(
            "{} {}",
            shell_words::quote(&probe.to_string_lossy()),
            shell_words::join(&original)
        );
        let injected = inject_command_wrapper("openclaude", &command, &channel).unwrap();
        let mut plan = dure_app::AgentProviderLaunchPlanV1 {
            executable: probe.to_string_lossy().into_owned(),
            arguments: original.to_vec(),
        };
        dure_provider_adapter::apply_provider_runtime_integration(
            &ProviderIdV1::new("openclaude").unwrap(),
            &integration,
            &mut plan,
        )
        .unwrap();
        let settings_path = control.join(SETTINGS_FILE).to_string_lossy().into_owned();
        let expected: Vec<String> = ["--settings".to_string(), settings_path]
            .into_iter()
            .chain(original.iter().cloned())
            .collect();
        for output in [
            std::process::Command::new("/bin/sh")
                .args(["-c", &injected])
                .output()
                .unwrap(),
            std::process::Command::new(&plan.executable)
                .args(&plan.arguments)
                .output()
                .unwrap(),
        ] {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let arguments: Vec<_> = output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|value| !value.is_empty())
                .map(|value| String::from_utf8(value.to_vec()).unwrap())
                .collect();
            assert_eq!(arguments, expected);
        }
    }
}
