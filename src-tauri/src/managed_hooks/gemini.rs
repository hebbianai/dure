//! Gemini's managed integration as the app publishes it into its
//! channel: dure-app renders the files (`managed_hook_integration_v1`) and
//! `integrations::publish_managed_hook` writes them. These tests run them.

use std::path::Path;

fn publish(
    control_dir: &Path,
    runtime: &Path,
) -> std::io::Result<dure_app::ProviderRuntimeIntegrationV1> {
    super::integrations::publish_managed_hook(control_dir, runtime, "gemini")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::{rewrite_fixture_executable, write_fixture_executable};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn published_gemini_launch_preserves_arguments_and_original_settings() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let integration = publish(root, Path::new("/fixture/runtime")).unwrap();
        rewrite_fixture_executable(root.join("managed-gemini-launch.sh"));
        let defaults = root.join("original-defaults.json");
        let source =
            b"// Administrator policy\n{\"security\":{\"folderTrust\":{\"enabled\":true}}}";
        std::fs::write(&defaults, source).unwrap();
        let probe = root.join("provider probe");
        write_fixture_executable(
            &probe,
            b"#!/bin/sh\nif [ \"$1\" = --version ]; then echo 0.74.0; exit; fi\nprintf '%s\\0' \"$GEMINI_CLI_SYSTEM_DEFAULTS_PATH\" \"$DURE_GEMINI_HOOK_PATH\" \"$@\"\n",
        );
        let original = vec![
            "--resume".into(),
            "exact-id".into(),
            "--prompt-interactive".into(),
            "Review 'quoted'\n한글".into(),
        ];
        let mut plan = dure_app::AgentProviderLaunchPlanV1 {
            executable: probe.to_string_lossy().into_owned(),
            arguments: original.clone(),
        };
        dure_provider_adapter::apply_provider_runtime_integration(
            &dure_app::ProviderIdV1::new("gemini").unwrap(),
            &integration,
            &mut plan,
        )
        .unwrap();
        let output = std::process::Command::new(plan.executable)
            .args(plan.arguments)
            .env("GEMINI_CLI_SYSTEM_DEFAULTS_PATH", &defaults)
            .env("GEMINI_CLI_HOME", root.join("home"))
            .output()
            .unwrap();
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
        assert_eq!(arguments[2..], original);
        assert_eq!(Path::new(&arguments[0]), defaults);
        assert_eq!(
            std::fs::canonicalize(&arguments[1]).unwrap(),
            std::fs::canonicalize(root.join("managed-gemini-hook.mjs")).unwrap(),
        );
        assert!(root
            .join("home/.gemini/extensions/dure-lifecycle-v1/hooks/hooks.json")
            .is_file());
        assert_eq!(std::fs::read(defaults).unwrap(), source);
    }

    #[test]
    fn gemini_starts_without_node_or_when_extension_preparation_fails() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        publish(root, Path::new("/fixture/runtime")).unwrap();
        let launcher = root.join("managed-gemini-launch.sh");
        rewrite_fixture_executable(&launcher);
        let provider = root.join("gemini");
        write_fixture_executable(
            &provider,
            r#"#!/bin/sh
if [ "$1" = --version ]; then echo 0.60.0; exit; fi
printf '%s' "${DURE_GEMINI_HOOK_PATH-unset}|${DURE_GEMINI_HOOK_V2_PATH-unset}|$1"
"#,
        );
        for no_node in [true, false] {
            let mut command = std::process::Command::new(&launcher);
            if no_node {
                command.env("PATH", root);
            }
            let output = command
                .arg(&provider)
                .arg("start")
                .env("GEMINI_CLI_HOME", "invalid-relative-home")
                .env("DURE_GEMINI_HOOK_PATH", "outer")
                .env("DURE_GEMINI_HOOK_V2_PATH", "outer")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, b"unset|unset|start");
        }
    }
}
