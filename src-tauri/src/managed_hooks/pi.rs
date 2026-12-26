//! Pi's managed integration as the app publishes it into its
//! channel: dure-app renders the files (`managed_hook_integration_v1`) and
//! `integrations::publish_managed_hook` writes them. These tests run them.

use super::write_owner_only_file;
use crate::shell_words;
use std::path::Path;

fn publish(
    control_dir: &Path,
    runtime: &Path,
) -> std::io::Result<dure_app::ProviderRuntimeIntegrationV1> {
    super::integrations::publish_managed_hook(control_dir, runtime, "pi")
}

#[cfg(test)]
mod tests {
    use super::super::integrations::inject_command_wrapper;
    use super::*;
    use crate::fixture_executable::{rewrite_fixture_executable, write_fixture_executable};
    use dure_app::{ProviderIdV1, PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn published_pi_launch_preserves_argv_and_shares_the_channel_contract() {
        let temporary = tempfile::tempdir().unwrap();
        let control = temporary.path().join("channel with spaces");
        std::fs::create_dir(&control).unwrap();
        std::fs::set_permissions(&control, std::fs::Permissions::from_mode(0o700)).unwrap();
        let integration = publish(&control, Path::new("/fixture/runtime")).unwrap();
        rewrite_fixture_executable(control.join("managed-pi-launch.sh"));
        let document = super::super::integrations::provider_runtime_integrations_document(
            "qa-pi",
            None,
            None,
            std::collections::BTreeMap::from([(
                ProviderIdV1::new("pi").unwrap(),
                integration.clone(),
            )]),
        )
        .unwrap();
        let contract = control.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
        write_owner_only_file(
            &control,
            &contract,
            &serde_json::to_vec(&document).unwrap(),
            0o600,
        )
        .unwrap();
        let channel = crate::app_channel::AppChannel {
            name: "qa-pi".into(),
            app_root: temporary.path().into(),
            control_dir: control.clone(),
        };
        let probe = control.join("provider probe");
        write_fixture_executable(
            &probe,
            b"#!/bin/sh\nprintf '%s\\0' \"$@\"\n",
        );
        let command = format!(
            "{} --model 'fixture/model b' --session exact-id --extension '/user/extension.ts'",
            shell_words::quote(&probe.to_string_lossy())
        );
        let injected = inject_command_wrapper("pi", &command, &channel).unwrap();
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &injected])
            .output()
            .unwrap();
        assert!(output.status.success());
        let arguments: Vec<_> = output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8(arg.to_vec()).unwrap())
            .collect();
        assert_eq!(
            arguments,
            [
                "--extension",
                control.join("managed-pi-extension.mjs").to_str().unwrap(),
                "--model",
                "fixture/model b",
                "--session",
                "exact-id",
                "--extension",
                "/user/extension.ts",
            ]
        );
        let mut plan = dure_app::AgentProviderLaunchPlanV1 {
            executable: probe.to_string_lossy().into_owned(),
            arguments: vec!["--model".into(), "fixture/model b".into()],
        };
        dure_provider_adapter::apply_provider_runtime_integration(
            &ProviderIdV1::new("pi").unwrap(),
            &integration,
            &mut plan,
        )
        .unwrap();
        let output = std::process::Command::new(plan.executable)
            .args(plan.arguments)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            output.stdout,
            arguments[..4]
                .join("\0")
                .into_bytes()
                .into_iter()
                .chain([0])
                .collect::<Vec<_>>()
        );

        let wrong_channel = crate::app_channel::AppChannel {
            name: "qa-other".into(),
            ..channel
        };
        assert!(inject_command_wrapper("pi", &command, &wrong_channel).is_err());
    }
}
