//! The managed terminal integrations of the providers whose hooks are
//! scripts: Pi, Gemini, Qwen Code, Antigravity, OpenClaude, OpenCode and Kilo
//! Code. Each
//! is a set of owner-only files in one directory, whose launcher the
//! integration document lists as the provider's `CommandWrapper`. The Dure
//! app writes them into its channel's directory, and a backend on a host
//! without an app writes the same files into a directory of its own (#1804).
//! The scripts import their siblings by these file names, so a directory
//! holds one set.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::{
    ProviderRuntimeIntegrationContractErrorV1, ProviderRuntimeIntegrationV1,
    provider_runtime_integration::absolute_executable, shell_words::quote,
};

/// The providers whose managed integration `managed_hook_integration_v1`
/// renders, in the order a publisher writes them.
pub const MANAGED_HOOK_PROVIDERS_V1: [&str; 7] = [
    "pi",
    "gemini",
    "qwen-code",
    "antigravity",
    "openclaude",
    "opencode",
    "kilocode",
];

/// Whether a launch of `provider`, one of `MANAGED_HOOK_PROVIDERS_V1`, needs
/// its managed integration: Pi, Gemini and Qwen Code take their launch
/// settings from it. The others' integrations only report activity, so a
/// launch without one still starts.
pub fn managed_hook_integration_required_v1(provider: &str) -> bool {
    matches!(provider, "pi" | "gemini" | "qwen-code")
}

/// Whether a launch of `provider` must go through its managed launcher:
/// one that needs its integration does, and so does one whose Dure accounts
/// reach it only through the launcher (`provider_account_invocation_v1`). A
/// launch of that one without the launcher would run on the person's own
/// login, so it is refused, while its launcher still starts the provider
/// when the extension it installs can't be.
pub fn managed_hook_launcher_required_v1(provider: &str) -> bool {
    managed_hook_integration_required_v1(provider)
        || crate::provider_account_invocation_v1(provider).is_some()
}

/// The hooks' placeholder for the `hmux-runtime` they report through.
const RUNTIME_PLACEHOLDER: &str = "\"__DURE_HMUX_RUNTIME_EXECUTABLE__\"";

const REPORT: (&str, &str) = (
    "managed-hook-report.mjs",
    include_str!("../resources/managed-hook-report.mjs"),
);
const HOOK_EXTENSION: (&str, &str) = (
    "managed-hook-extension.mjs",
    include_str!("../resources/managed-hook-extension.mjs"),
);

const PI_EXTENSION_FILE: &str = "managed-pi-extension.mjs";
const OPENCLAUDE_HOOK_FILE: &str = "managed-openclaude-hook.mjs";
const OPENCLAUDE_SETTINGS_FILE: &str = "managed-openclaude-settings.json";
const OPENCODE_PLUGIN_FILE: &str = "managed-opencode-plugin.mjs";

/// The Claude-compatible lifecycle events through which OpenClaude moves an
/// agent between working, waiting for the person and idle.
const OPENCLAUDE_HOOK_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Stop",
    "StopFailure",
    "SessionEnd",
];

/// One file of a managed integration, named within its directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedHookFileV1 {
    pub name: &'static str,
    pub contents: Vec<u8>,
    /// Owner-only: 0o700 for the launcher, 0o600 for the rest.
    pub mode: u32,
}

/// A provider's managed integration: the files to write, in order, the
/// launcher last, and the entry the integration document lists for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedHookIntegrationV1 {
    pub files: Vec<ManagedHookFileV1>,
    pub integration: ProviderRuntimeIntegrationV1,
}

/// A provider that reads the launch's hook path from an environment variable
/// a launcher sets after installing the provider's lifecycle extension, as
/// Gemini and Qwen Code do, or its lifecycle plugin, as Antigravity does.
struct ExtensionLaunch {
    provider: &'static str,
    hook: (&'static str, &'static str),
    extension: (&'static str, &'static str),
    launcher: &'static str,
    variable: &'static str,
}

const GEMINI: ExtensionLaunch = ExtensionLaunch {
    provider: "gemini",
    hook: (
        "managed-gemini-hook.mjs",
        include_str!("../resources/managed-gemini-hook.mjs"),
    ),
    extension: (
        "managed-gemini-extension.mjs",
        include_str!("../resources/managed-gemini-extension.mjs"),
    ),
    launcher: "managed-gemini-launch.sh",
    variable: "DURE_GEMINI_HOOK_PATH",
};

const QWEN: ExtensionLaunch = ExtensionLaunch {
    provider: "qwen-code",
    hook: (
        "managed-qwen-hook.mjs",
        include_str!("../resources/managed-qwen-hook.mjs"),
    ),
    extension: (
        "managed-qwen-extension.mjs",
        include_str!("../resources/managed-qwen-extension.mjs"),
    ),
    launcher: "managed-qwen-launch.sh",
    variable: "DURE_QWEN_HOOK_PATH",
};

const ANTIGRAVITY: ExtensionLaunch = ExtensionLaunch {
    provider: "antigravity",
    hook: (
        "managed-antigravity-hook.mjs",
        include_str!("../resources/managed-antigravity-hook.mjs"),
    ),
    extension: (
        "managed-antigravity-plugin.mjs",
        include_str!("../resources/managed-antigravity-plugin.mjs"),
    ),
    launcher: "managed-antigravity-launch.sh",
    variable: "DURE_ANTIGRAVITY_HOOK_PATH",
};

const EXTENSION_LAUNCHES: [&ExtensionLaunch; 3] = [&GEMINI, &QWEN, &ANTIGRAVITY];

/// A provider built on OpenCode, which loads the reporter plugin through its
/// own inline configuration variable.
struct InlineConfigurationLaunch {
    variable: &'static str,
    launcher: &'static str,
}

const OPENCODE_LAUNCH: InlineConfigurationLaunch = InlineConfigurationLaunch {
    variable: "OPENCODE_CONFIG_CONTENT",
    launcher: "managed-opencode-launch.sh",
};

/// Kilo Code is built on OpenCode and keeps its plugin events and inline
/// configuration under its own variable.
const KILO_LAUNCH: InlineConfigurationLaunch = InlineConfigurationLaunch {
    variable: "KILO_CONFIG_CONTENT",
    launcher: "managed-kilo-launch.sh",
};

/// The managed integration of `provider`, one of `MANAGED_HOOK_PROVIDERS_V1`,
/// as files for `directory`, an owner-only directory whose absolute path the
/// launchers and settings name. Its hooks report through `hmux_runtime`.
/// `None` for any other provider.
pub fn managed_hook_integration_v1(
    provider: &str,
    directory: &Path,
    hmux_runtime: &Path,
) -> Result<Option<ManagedHookIntegrationV1>, ProviderRuntimeIntegrationContractErrorV1> {
    if !MANAGED_HOOK_PROVIDERS_V1.contains(&provider) {
        return Ok(None);
    }
    let directory = directory
        .to_str()
        .filter(|directory| Path::new(directory).is_absolute())
        .ok_or(ProviderRuntimeIntegrationContractErrorV1::InvalidWrapperPath)?;
    let runtime = serde_json::to_string(absolute_executable(hmux_runtime)?)
        .map_err(|_| ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)?;
    let hook = |(name, template): (&'static str, &str)| ManagedHookFileV1 {
        name,
        contents: template
            .replacen(RUNTIME_PLACEHOLDER, &runtime, 1)
            .into_bytes(),
        mode: 0o600,
    };
    let path = |name: &str| {
        Path::new(directory)
            .join(name)
            .to_string_lossy()
            .into_owned()
    };
    let extension_launch = EXTENSION_LAUNCHES
        .iter()
        .find(|launch| launch.provider == provider);
    let (mut files, launcher, script) = match (provider, extension_launch) {
        (_, Some(launch)) => {
            let install = quote(&path(launch.extension.0));
            // A launch on a Dure account moves onto the account's folder
            // first, and the extension installs there.
            let (account, install) = match crate::provider_account_invocation_v1(provider) {
                Some(invocation) => (
                    invocation.launcher_lines(),
                    format!("{install} ${{provider_folder+\"$provider_folder\"}}"),
                ),
                None => (String::new(), install),
            };
            // A provider that needs its integration stops when the extension
            // can't be installed; one whose integration only reports activity
            // starts without it, and the installer's refusal stays on screen.
            let script = if managed_hook_integration_required_v1(provider) {
                format!(
                    "#!/bin/sh\nset -eu\n{account}hook=$(node {install})\nexport {variable}=\"$hook\"\nexec \"$@\"\n",
                    variable = launch.variable,
                )
            } else {
                format!(
                    "#!/bin/sh\nset -u\n{account}if hook=$(node {install}); then\n  export {variable}=\"$hook\"\nfi\nexec \"$@\"\n",
                    variable = launch.variable,
                )
            };
            let files = vec![
                hook(launch.hook),
                file(HOOK_EXTENSION),
                file(REPORT),
                file(launch.extension),
            ];
            (files, launch.launcher, script)
        }
        ("pi", None) => {
            let extension = hook((
                PI_EXTENSION_FILE,
                include_str!("../resources/managed-pi-extension.mjs"),
            ));
            let script = format!(
                "#!/bin/sh\nset -eu\nprovider=$1\nshift\nexec \"$provider\" --extension {} \"$@\"\n",
                quote(&path(extension.name)),
            );
            (vec![extension], "managed-pi-launch.sh", script)
        }
        ("openclaude", None) => {
            let settings = path(OPENCLAUDE_SETTINGS_FILE);
            let script = format!(
                "#!/bin/sh\nset -eu\nprovider=$1\nshift\nexec \"$provider\" --settings {} \"$@\"\n",
                quote(&settings),
            );
            let files = vec![
                hook((
                    OPENCLAUDE_HOOK_FILE,
                    include_str!("../resources/managed-openclaude-hook.mjs"),
                )),
                file(REPORT),
                ManagedHookFileV1 {
                    name: OPENCLAUDE_SETTINGS_FILE,
                    contents: openclaude_settings(&path(OPENCLAUDE_HOOK_FILE)),
                    mode: 0o600,
                },
            ];
            (files, "managed-openclaude-launch.sh", script)
        }
        ("opencode" | "kilocode", None) => {
            let launch = if provider == "opencode" {
                &OPENCODE_LAUNCH
            } else {
                &KILO_LAUNCH
            };
            let configuration =
                json!({ "plugin": [file_url(&path(OPENCODE_PLUGIN_FILE))] }).to_string();
            // A value the person set stays theirs: that launch runs without
            // activity reporting rather than losing their settings.
            let script = format!(
                "#!/bin/sh\nset -eu\nprovider=$1\nshift\nif [ -z \"${{{variable}:-}}\" ]; then\n  {variable}={}\n  export {variable}\nfi\nunset DURE_OPENCODE_REPORTER_PID\nexec \"$provider\" \"$@\"\n",
                quote(&configuration),
                variable = launch.variable,
            );
            let files = vec![
                hook((
                    OPENCODE_PLUGIN_FILE,
                    include_str!("../resources/managed-opencode-plugin.mjs"),
                )),
                file((
                    "managed-opencode-state.mjs",
                    include_str!("../resources/managed-opencode-state.mjs"),
                )),
                file(REPORT),
            ];
            (files, launch.launcher, script)
        }
        _ => unreachable!("every provider in MANAGED_HOOK_PROVIDERS_V1 has an arm"),
    };
    files.push(ManagedHookFileV1 {
        name: launcher,
        contents: script.into_bytes(),
        mode: 0o700,
    });
    Ok(Some(ManagedHookIntegrationV1 {
        files,
        integration: ProviderRuntimeIntegrationV1::CommandWrapper {
            path: path(launcher),
        },
    }))
}

fn file((name, contents): (&'static str, &str)) -> ManagedHookFileV1 {
    ManagedHookFileV1 {
        name,
        contents: contents.as_bytes().to_vec(),
        mode: 0o600,
    }
}

/// OpenClaude reads hooks from an extra `--settings` file and merges them
/// with the person's own settings, so each launch gets the reporter without
/// any provider configuration being rewritten.
fn openclaude_settings(hook: &str) -> Vec<u8> {
    let command = format!("node {}", quote(hook));
    let hooks: Map<String, Value> = OPENCLAUDE_HOOK_EVENTS
        .iter()
        .map(|event| {
            (
                (*event).to_string(),
                json!([{ "hooks": [{ "type": "command", "command": command, "timeout": 3 }] }]),
            )
        })
        .collect();
    let mut contents =
        serde_json::to_vec_pretty(&json!({ "hooks": hooks })).expect("a JSON value serializes");
    contents.push(b'\n');
    contents
}

/// The `file://` URL of an absolute Unix `path`.
fn file_url(path: &str) -> String {
    let mut url = String::from("file://");
    for byte in path.bytes() {
        match byte {
            b'/' | b'-' | b'_' | b'.' | b'~' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                url.push(char::from(byte));
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn rendered(provider: &str) -> ManagedHookIntegrationV1 {
        managed_hook_integration_v1(
            provider,
            Path::new("/home/a b/.dure/channel"),
            Path::new("/opt/dure/hmux-runtime"),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn a_provider_whose_integration_only_reports_activity_starts_without_its_extension() {
        let directory =
            std::env::temp_dir().join(format!("dure-extension-launcher-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        for (provider, starts) in [
            ("antigravity", true),
            ("gemini", false),
            ("qwen-code", false),
        ] {
            let integration = rendered(provider);
            let launcher = integration.files.last().unwrap();
            let script = directory.join(launcher.name);
            std::fs::write(&script, &launcher.contents).unwrap();
            // With no `node` on PATH the extension installer cannot run.
            let output = std::process::Command::new("/bin/sh")
                .arg(&script)
                .args(["/bin/echo", "provider started"])
                .env_clear()
                .env("PATH", &directory)
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).contains("provider started"),
                starts,
                "{provider}: {output:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_antigravity_account_launch_runs_on_its_folder_and_installs_the_plugin_there() {
        use std::os::unix::fs::PermissionsExt;
        let directory = crate::provider_account_invocation::ScratchDir::new();
        let launcher = rendered("antigravity").files.pop().unwrap();
        let script = directory.path().join(launcher.name);
        std::fs::write(&script, &launcher.contents).unwrap();
        let provider = directory.path().join("agy");
        std::fs::write(
            &provider,
            "#!/bin/sh\nprintf '%s|' \"$@\" \"${AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-unset}\" \"${DURE_ANTIGRAVITY_HOOK_PATH:-none}\"\n",
        )
        .unwrap();
        // The installer answers with the folder it was given.
        let node = directory.path().join("bin");
        std::fs::create_dir(&node).unwrap();
        std::fs::write(node.join("node"), "#!/bin/sh\nprintf '%s' \"${2:-home}\"\n").unwrap();
        for file in [&provider, &node.join("node")] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let run = |path: &Path, account: Option<&str>| {
            let mut command = std::process::Command::new("/bin/sh");
            command
                .arg(&script)
                .arg(&provider)
                .args(["--model", "gemini-4-neon"])
                .env_clear()
                .env("PATH", path);
            if let Some(account) = account {
                command.env("DURE_ANTIGRAVITY_CONFIG_DIR", account);
            }
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        assert_eq!(run(&node, None), "--model|gemini-4-neon|unset|home|");
        assert_eq!(
            run(&node, Some("/a b/antigravity-work")),
            "--gemini_dir|/a b/antigravity-work/.gemini|--model|gemini-4-neon|1|/a b/antigravity-work/.gemini|"
        );
        // Without the plugin the account launch still runs on its folder.
        assert_eq!(
            run(directory.path(), Some("/a b/antigravity-work")),
            "--gemini_dir|/a b/antigravity-work/.gemini|--model|gemini-4-neon|1|none|"
        );
    }

    #[test]
    fn every_provider_names_its_launcher_last_and_the_runtime_in_its_hook() {
        for provider in MANAGED_HOOK_PROVIDERS_V1 {
            let integration = rendered(provider);
            let launcher = integration.files.last().unwrap();
            assert_eq!(launcher.mode, 0o700, "{provider}");
            assert!(
                integration.files[..integration.files.len() - 1]
                    .iter()
                    .all(|file| file.mode == 0o600)
            );
            assert_eq!(
                integration.integration,
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: format!("/home/a b/.dure/channel/{}", launcher.name),
                }
            );
            let hook = std::str::from_utf8(&integration.files[0].contents).unwrap();
            assert!(hook.contains("\"/opt/dure/hmux-runtime\""), "{provider}");
            assert!(
                !hook.contains("__DURE_HMUX_RUNTIME_EXECUTABLE__"),
                "{provider}"
            );
        }
    }

    #[test]
    fn launchers_quote_the_directory() {
        let pi = rendered("pi");
        assert!(
            std::str::from_utf8(&pi.files.last().unwrap().contents)
                .unwrap()
                .contains("--extension '/home/a b/.dure/channel/managed-pi-extension.mjs'")
        );
        // A directory named with a trailing slash names the same files.
        assert_eq!(
            managed_hook_integration_v1(
                "pi",
                Path::new("/home/a b/.dure/channel/"),
                Path::new("/opt/dure/hmux-runtime"),
            )
            .unwrap()
            .unwrap(),
            pi
        );
        let kilo = rendered("kilocode");
        let script = std::str::from_utf8(&kilo.files.last().unwrap().contents).unwrap();
        assert!(script.contains("KILO_CONFIG_CONTENT="));
        assert!(script.contains("file:///home/a%20b/.dure/channel/managed-opencode-plugin.mjs"));
    }

    #[test]
    fn unknown_providers_and_relative_paths_have_no_integration() {
        assert_eq!(
            managed_hook_integration_v1("claude", Path::new("/d"), Path::new("/r")),
            Ok(None)
        );
        assert_eq!(
            managed_hook_integration_v1("pi", Path::new("d"), Path::new("/r")),
            Err(ProviderRuntimeIntegrationContractErrorV1::InvalidWrapperPath)
        );
        assert_eq!(
            managed_hook_integration_v1("pi", Path::new("/d"), Path::new("r")),
            Err(ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)
        );
    }
}
