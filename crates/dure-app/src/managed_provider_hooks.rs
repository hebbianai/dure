//! Managed terminal launchers and their optional activity hooks. Each
//! integration is a set of owner-only files in one directory, whose launcher the
//! integration document lists as a Unix wrapper or a Windows launch input. The Dure
//! app writes them into its channel's directory, and a backend on a host
//! without an app writes the same files into a directory of its own (#1804).
//! The scripts import their siblings by these file names, so a directory
//! holds one set.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    ProviderRuntimeIntegrationContractErrorV1, ProviderRuntimeIntegrationV1,
    provider_runtime_integration::absolute_executable, shell_words::quote,
};

/// The providers whose managed integration `managed_hook_integration_v1`
/// renders, in the order a publisher writes them.
pub const MANAGED_HOOK_PROVIDERS_V1: [&str; 9] = [
    "pi",
    "gemini",
    "qwen-code",
    "antigravity",
    "cursor",
    "openclaude",
    "opencode",
    "kilocode",
    "cline",
];

/// Activity is a property of the shipped integration, not the serialized
/// command wrapper. Cline only checks a resume target before launch.
pub fn managed_hook_reports_activity_v1(provider: &str) -> bool {
    MANAGED_HOOK_PROVIDERS_V1.contains(&provider) && provider != "cline"
}

/// Windows publishes only the providers with a native launch step, and Codex,
/// whose integration has a publisher of its own elsewhere.
pub fn published_hook_providers_v1() -> impl Iterator<Item = &'static str> {
    MANAGED_HOOK_PROVIDERS_V1
        .into_iter()
        .chain(cfg!(windows).then_some("codex"))
        .filter(|provider| !cfg!(windows) || managed_hook_step_v1(provider).is_some())
}

/// Whether a launch of `provider`, one of `MANAGED_HOOK_PROVIDERS_V1`, needs
/// its managed integration: Pi and Qwen Code take their launch
/// settings from it. Other integrations can be absent on older hosts, and
/// a launch without one still starts. On Windows these two do too: their
/// reports are optional and the native launcher handles the step itself.
pub fn managed_hook_integration_required_v1(provider: &str) -> bool {
    cfg!(not(windows)) && takes_launch_settings(provider)
}

fn takes_launch_settings(provider: &str) -> bool {
    matches!(provider, "pi" | "qwen-code")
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
const ORCHESTRATION_LAUNCH: (&str, &str) = (
    "managed-orchestration-launch.mjs",
    include_str!("../resources/managed-orchestration-launch.mjs"),
);

const PI_EXTENSION_FILE: &str = "managed-pi-extension.mjs";
/// Names the `hmux-runtime` that Codex's driver reports to on Windows.
const CODEX_DRIVER_FILE: &str = "managed-codex-driver.json";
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
/// Unix launcher last, and the entry the integration document lists for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedHookIntegrationV1 {
    pub files: Vec<ManagedHookFileV1>,
    pub integration: ProviderRuntimeIntegrationV1,
}

/// A provider that reads the launch's hook path from an environment variable
/// a launcher sets after installing the provider's lifecycle extension, as
/// Gemini and Qwen Code do, or its lifecycle plugin, as Antigravity and Cursor do.
struct ExtensionLaunch {
    provider: &'static str,
    hook: (&'static str, &'static str),
    extension: (&'static str, &'static str),
    /// Other files the installer copies into the extension.
    extension_files: &'static [(&'static str, &'static str)],
    launcher: &'static str,
    variable: &'static str,
    /// The variables of the extension's earlier versions. The launcher unsets
    /// them with its own, so a launch selects exactly one version: an earlier
    /// version an older channel still installs beside this one stays inert.
    retired_variables: &'static [&'static str],
    /// A plugin passed to this launch only. Its installer takes the selected
    /// executable and returns the plugin directory instead of the hook path.
    plugin_argument: Option<&'static str>,
    /// What the hook does beside the provider as it starts, for a provider
    /// with such a step.
    beside: Option<LaunchStep>,
}

/// What the hook of a provider does as a launch starts (`--launched`): it opens
/// the Session's inbox, and reports how the conversation a launch resumes had
/// ended. Neither has a hook of the provider's own.
struct LaunchStep {
    /// The variable that carries the provider's orchestration integration,
    /// which each launch delivers: the channel's `dure integration launch`
    /// prints it. A launch without it still starts, with no inbox.
    orchestration: &'static str,
    /// The variable of an earlier plugin version, exported when the installer
    /// exits with `LEGACY_INBOX_EXIT` and unset beside `orchestration` on
    /// every launch.
    legacy_orchestration: Option<&'static str>,
    /// The argument before the conversation a launch resumes.
    resume_flag: Option<&'static str>,
}

const GEMINI_V1_VARIABLE: &str = "DURE_GEMINI_HOOK_PATH";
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
    extension_files: &[],
    launcher: "managed-gemini-launch.sh",
    variable: "DURE_GEMINI_HOOK_V2_PATH",
    retired_variables: &[GEMINI_V1_VARIABLE],
    plugin_argument: None,
    beside: None,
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
    extension_files: &[],
    launcher: "managed-qwen-launch.sh",
    variable: "DURE_QWEN_HOOK_PATH",
    retired_variables: &[],
    plugin_argument: None,
    beside: None,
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
    // The inbox's MCP server, which agy starts with no shell, and the hook
    // that lets agy read that inbox without a question.
    extension_files: &[
        (
            "managed-antigravity-mcp.mjs",
            include_str!("../resources/managed-antigravity-mcp.mjs"),
        ),
        (
            "managed-antigravity-inbox-read.mjs",
            include_str!("../resources/managed-antigravity-inbox-read.mjs"),
        ),
    ],
    launcher: "managed-antigravity-launch.sh",
    variable: "DURE_ANTIGRAVITY_HOOK_V2_PATH",
    retired_variables: &["DURE_ANTIGRAVITY_HOOK_PATH"],
    plugin_argument: None,
    beside: Some(LaunchStep {
        orchestration: "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
        legacy_orchestration: Some("DURE_ANTIGRAVITY_ORCHESTRATION"),
        resume_flag: Some("--conversation"),
    }),
};

const CURSOR: ExtensionLaunch = ExtensionLaunch {
    provider: "cursor",
    hook: (
        "managed-cursor-hook.mjs",
        include_str!("../resources/managed-cursor-hook.mjs"),
    ),
    extension: (
        "managed-cursor-plugin.mjs",
        include_str!("../resources/managed-cursor-plugin.mjs"),
    ),
    extension_files: &[],
    launcher: "managed-cursor-launch.sh",
    variable: "DURE_CURSOR_HOOK_V2_PATH",
    retired_variables: &["DURE_CURSOR_HOOK_PATH"],
    plugin_argument: Some("--plugin-dir"),
    beside: Some(LaunchStep {
        orchestration: "DURE_CURSOR_ORCHESTRATION",
        legacy_orchestration: None,
        resume_flag: None,
    }),
};

const EXTENSION_LAUNCHES: [&ExtensionLaunch; 4] = [&GEMINI, &QWEN, &ANTIGRAVITY, &CURSOR];

/// What the native Windows launcher does with a provider's published file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedHookStepV1 {
    pub entry: &'static str,
    pub activation: ManagedHookActivationV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagedHookActivationV1 {
    /// The provider loads the file itself, named directly after this flag.
    Argument(&'static str),
    /// Node runs the file, which installs an extension that the provider's
    /// installations share. The variable then names this launch's reporter.
    Installer {
        variable: &'static str,
        reporter: &'static str,
    },
    /// The agent runs under Dure's own driver for it, which reads the file as
    /// a [`CodexDriverV1`].
    Driver,
}

/// What Codex's driver needs from the channel on Windows.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexDriverV1 {
    pub hmux_runtime: PathBuf,
}

impl ManagedHookStepV1 {
    /// Whether nothing may start without this step. Without its driver Dure
    /// can neither read Codex nor send to it; the others' steps only report.
    pub fn is_required(&self) -> bool {
        self.activation == ManagedHookActivationV1::Driver
    }

    /// A channel can publish many providers. Only accept this step's own
    /// file, including when reading a document written by another version.
    pub fn published_path<'a>(
        &self,
        integration: &'a ProviderRuntimeIntegrationV1,
    ) -> Option<&'a str> {
        let ProviderRuntimeIntegrationV1::SettingsFile { path } = integration else {
            return None;
        };
        let file = Path::new(path);
        (file.is_absolute() && file.file_name() == Some(self.entry.as_ref())).then_some(path)
    }

    /// A missing sibling must not leave Pi trying to import a broken
    /// extension, or a hook enabled without its reporter.
    pub fn files(&self) -> impl Iterator<Item = &'static str> {
        let (reporter, installer) = match self.activation {
            ManagedHookActivationV1::Driver => (None, None),
            ManagedHookActivationV1::Argument(_) => (Some(REPORT.0), None),
            ManagedHookActivationV1::Installer { reporter, .. } => {
                (Some(REPORT.0), Some([HOOK_EXTENSION.0, reporter]))
            }
        };
        std::iter::once(self.entry)
            .chain(reporter)
            .chain(installer.into_iter().flatten())
    }
}

/// The step of `provider` on Windows, if it has one. Gemini CLI has none: it
/// loads no extension that its own command didn't install.
pub fn managed_hook_step_v1(provider: &str) -> Option<ManagedHookStepV1> {
    match provider {
        "pi" => Some(ManagedHookStepV1 {
            entry: PI_EXTENSION_FILE,
            activation: ManagedHookActivationV1::Argument("--extension"),
        }),
        "qwen-code" => Some(ManagedHookStepV1 {
            entry: QWEN.extension.0,
            activation: ManagedHookActivationV1::Installer {
                variable: QWEN.variable,
                reporter: QWEN.hook.0,
            },
        }),
        "codex" => Some(ManagedHookStepV1 {
            entry: CODEX_DRIVER_FILE,
            activation: ManagedHookActivationV1::Driver,
        }),
        _ => None,
    }
}

/// The exit status of an installer (`managed-antigravity-plugin.mjs`) that put
/// the hooks in but left the inbox's server out: the launch reports activity
/// and has no inbox.
const HOOKS_ONLY_EXIT: u8 = 80;
/// The exit status of an installer (`managed-antigravity-plugin.mjs`) that
/// fell back to the v1 inbox server plugin because the trusted stable CLI
/// predates `mcp-stdio-relay --launch-env`.
const LEGACY_INBOX_EXIT: u8 = 81;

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

/// The variables with which these launches select their reporter and their
/// orchestration integration. A launch takes only the ones it sets itself,
/// never what it inherited from a terminal around Dure.
pub fn managed_launch_selections_v1() -> impl Iterator<Item = &'static str> {
    EXTENSION_LAUNCHES.iter().flat_map(|launch| {
        let beside = launch.beside.iter();
        std::iter::once(launch.variable)
            .chain(launch.retired_variables.iter().copied())
            .chain(beside.flat_map(|step| {
                std::iter::once(step.orchestration).chain(step.legacy_orchestration)
            }))
    })
}

/// The managed integration of `provider`, one of `published_hook_providers_v1`,
/// as files for `directory`, an owner-only directory whose absolute path the
/// launchers and settings name. Its hooks report through `hmux_runtime`.
/// `None` for any other provider.
pub fn managed_hook_integration_v1(
    provider: &str,
    directory: &Path,
    hmux_runtime: &Path,
) -> Result<Option<ManagedHookIntegrationV1>, ProviderRuntimeIntegrationContractErrorV1> {
    render(provider, directory, hmux_runtime, cfg!(windows))
}

fn codex_driver(
    directory: &Path,
    hmux_runtime: &Path,
) -> Result<ManagedHookIntegrationV1, ProviderRuntimeIntegrationContractErrorV1> {
    let entry = directory.join(CODEX_DRIVER_FILE);
    let driver = CodexDriverV1 {
        hmux_runtime: absolute_executable(hmux_runtime)?.into(),
    };
    Ok(ManagedHookIntegrationV1 {
        files: vec![ManagedHookFileV1 {
            name: CODEX_DRIVER_FILE,
            contents: serde_json::to_vec(&driver)
                .map_err(|_| ProviderRuntimeIntegrationContractErrorV1::InvalidHookExecutable)?,
            mode: 0o600,
        }],
        integration: ProviderRuntimeIntegrationV1::SettingsFile {
            path: absolute_executable(&entry)?.to_owned(),
        },
    })
}

fn render(
    provider: &str,
    directory: &Path,
    hmux_runtime: &Path,
    windows: bool,
) -> Result<Option<ManagedHookIntegrationV1>, ProviderRuntimeIntegrationContractErrorV1> {
    if windows && provider == "codex" {
        return codex_driver(directory, hmux_runtime).map(Some);
    }
    let step = managed_hook_step_v1(provider);
    if !MANAGED_HOOK_PROVIDERS_V1.contains(&provider) || (windows && step.is_none()) {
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
        // Cline 3 accepts an unknown --id and creates it on the first turn.
        // Check the saved messages with the same binary and account first.
        ("cline", _) => (
            Vec::new(),
            "managed-cline-launch.sh",
            format!(
                "#!/bin/sh\nset -eu\nprovider=$1\nshift\n{}exec \"$provider\" \"$@\"\n",
                resume_check("--id", "Cline", CLINE_LOOKUP),
            ),
        ),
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
            let (install, activate) = match launch.plugin_argument {
                Some(argument) => (
                    format!("{install} \"$1\""),
                    format!(
                        "plugin=$hook\nhook={}\nprovider=$1\nshift\nset -- \"$provider\" {} \"$plugin\" \"$@\"\n",
                        quote(&path(launch.hook.0)),
                        quote(argument),
                    ),
                ),
                None => (install, String::new()),
            };
            let unset = managed_launch_selections_v1().collect::<Vec<_>>().join(" ");
            // A provider that needs its integration stops when the extension
            // can't be installed; one whose integration only reports activity
            // starts without it, and the installer's refusal stays on screen.
            let script = match (takes_launch_settings(provider), &launch.beside) {
                (true, _) => format!(
                    "#!/bin/sh\nset -eu\n{account}unset {unset}\nhook=$(node {install})\nexport {variable}=\"$hook\"\nexec \"$@\"\n",
                    variable = launch.variable,
                ),
                // Gemini reports which extension this executable can load.
                // No selection (including a failed probe) leaves both unset.
                (false, None) if provider == GEMINI.provider => format!(
                    "#!/bin/sh\n\
                     set -u\n\
                     unset {unset}\n\
                     if version=$(node {install} \"$1\" 2>/dev/null); then\n\
                       case \"$version\" in\n\
                         v2) export {variable}={hook} ;;\n\
                         v1) export {GEMINI_V1_VARIABLE}={hook} ;;\n\
                       esac\n\
                     fi\n\
                     exec \"$@\"\n",
                    variable = launch.variable,
                    hook = quote(&path(launch.hook.0)),
                ),
                (false, None) => format!(
                    "#!/bin/sh\nset -u\n{account}unset {unset}\nif hook=$(node {install}); then\n  export {variable}=\"$hook\"\nfi\nexec \"$@\"\n",
                    variable = launch.variable,
                ),
                // The inbox goes in only when the installer put its server
                // in, so a Session never opens an inbox without its tools.
                // An older channel's CLI that lacks `integration launch`
                // fails quietly: its usage text never reaches the terminal.
                // The hook runs once as the provider starts (`LaunchStep`),
                // since a resumed conversation fires no session-start hook.
                // It is told the conversation and the provider's folder, and
                // never the other arguments, which may hold a whole brief. It
                // runs apart from the provider, retrying the inbox for a few
                // minutes at most: a restart's Session is bound to its agent
                // only after this launch has begun. It reads nothing typed
                // for the provider, and the lifecycle's output, which carries
                // the Session's capabilities, never reaches the terminal.
                (false, Some(step)) => {
                    let orchestration = step.orchestration;
                    let unset_step = match step.legacy_orchestration {
                        Some(legacy) => format!("{orchestration} {legacy}"),
                        None => orchestration.to_owned(),
                    };
                    let select = match step.legacy_orchestration {
                        Some(legacy) => format!(
                            "if command -v dure >/dev/null 2>&1 && orchestration=$(dure integration launch --provider {provider} 2>/dev/null); then\n\
                             if [ \"$status\" -eq {LEGACY_INBOX_EXIT} ]; then\n\
                             export {legacy}=\"$orchestration\"\n\
                             else\n\
                             export {orchestration}=\"$orchestration\"\n\
                             fi\n\
                             fi\n",
                        ),
                        None => format!(
                            "if command -v dure >/dev/null 2>&1 && orchestration=$(dure integration launch --provider {provider} 2>/dev/null); then\nexport {orchestration}=\"$orchestration\"\nfi\n",
                        ),
                    };
                    let ok_status = if step.legacy_orchestration.is_some() {
                        format!("[ \"$status\" -eq 0 ] || [ \"$status\" -eq {LEGACY_INBOX_EXIT} ]")
                    } else {
                        "[ \"$status\" -eq 0 ]".to_owned()
                    };
                    // A launch-local plugin embeds the canonical MCP command;
                    // an installed plugin reads the selected environment.
                    let (before, after) = if launch.plugin_argument.is_some() {
                        (select, String::new())
                    } else {
                        (String::new(), format!("if {ok_status}; then\n{select}fi\n"))
                    };
                    let resume = step.resume_flag.map_or_else(
                        || "conversation=\n".to_owned(),
                        |flag| format!(
                            "conversation=\nprevious=\nfor argument do\nif [ \"$previous\" = {} ]; then conversation=$argument; fi\nprevious=$argument\ndone\n",
                            quote(flag),
                        ),
                    );
                    format!(
                        "#!/bin/sh\n\
                         set -u\n\
                         {account}unset {unset}\n\
                         {before}status=0\n\
                         hook=$(node {install}) || status=$?\n\
                         if {ok_status} || [ \"$status\" -eq {HOOKS_ONLY_EXIT} ]; then\n\
                         {activate}export {variable}=\"$hook\"\n\
                         if [ \"$status\" -eq {HOOKS_ONLY_EXIT} ]; then unset {unset_step}; fi\n\
                         {after}{resume}( node \"$hook\" --launched \"$conversation\" \"${{provider_folder-}}\" </dev/null >/dev/null 2>&1 & )\n\
                         else\n\
                         unset {unset_step}\n\
                         fi\n\
                         exec \"$@\"\n",
                        variable = launch.variable,
                    )
                }
            };
            let mut files = vec![
                hook(launch.hook),
                file(launch.extension),
                file(HOOK_EXTENSION),
                file(REPORT),
            ];
            files.extend(launch.extension_files.iter().copied().map(file));
            if launch.beside.is_some() {
                files.push(file(ORCHESTRATION_LAUNCH));
            }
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
            (
                vec![extension, file(REPORT)],
                "managed-pi-launch.sh",
                script,
            )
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
            let (launch, before_launch) = if provider == "opencode" {
                // OpenCode 2 creates a missing --session on the first turn.
                // Its export command moved under `session` in 2.x.
                let check = resume_check("--session", "OpenCode", OPENCODE_LOOKUP);
                (&OPENCODE_LAUNCH, check)
            } else {
                (&KILO_LAUNCH, String::new())
            };
            let configuration =
                json!({ "plugin": [file_url(&path(OPENCODE_PLUGIN_FILE))] }).to_string();
            // A value the person set stays theirs: that launch runs without
            // activity reporting rather than losing their settings.
            let script = format!(
                "#!/bin/sh\nset -eu\nprovider=$1\nshift\n{before_launch}if [ -z \"${{{variable}:-}}\" ]; then\n  {variable}={}\n  export {variable}\nfi\nunset DURE_OPENCODE_REPORTER_PID\nexec \"$provider\" \"$@\"\n",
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
    // Each arm lists a script before the siblings it imports. They are written
    // the other way round: a script that starts while an update is written
    // finds siblings at least as new as itself.
    files.reverse();
    if windows && let Some(step) = step {
        // The existing launcher's input, never an executable wrapper.
        return Ok(Some(ManagedHookIntegrationV1 {
            files,
            integration: ProviderRuntimeIntegrationV1::SettingsFile {
                path: path(step.entry),
            },
        }));
    }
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

// Cline 2 only lists history. Cline 3 can export a session, but rendering
// large histories as HTML is slow. Check the saved messages directly in
// the standard store. Let Cline resolve other layouts and report errors.
const CLINE_LOOKUP: &str = r#"read_help history
    if advertises export; then
      case "$argument" in
        ''|*[!A-Za-z0-9_-]*) ;;
        *)
          record="${HOME:-}/.cline/data/sessions/$argument/$argument.messages.json"
          if [ -n "${HOME:-}" ] && [ -z "${CLINE_DIR:-}${CLINE_CONFIG_DIR:-}${CLINE_SANDBOX:-}" ] &&
             [ -z "${CLINE_DATA_DIR:-}${CLINE_SESSION_DATA_DIR:-}" ] &&
             [ -f "$record" ] && [ -r "$record" ] && [ -s "$record" ]; then
            break
          fi
          ;;
      esac
      check history export "$argument" --output /dev/null
    fi"#;

// A subcommand unknown to OpenCode can name a project directory instead.
// Only run commands advertised by this executable, never try the other
// spelling after an error from the one it supports.
const OPENCODE_LOOKUP: &str = r#"read_help
    if advertises 'opencode[[:space:]]+export'; then
      # OpenCode 1 can list IDs without serializing the entire conversation.
      # Only a positive match suffices. Older or nested sessions may be absent.
      if advertises 'opencode[[:space:]]+session'; then
        read_help session list
        if advertises --format && sessions=$("$provider" session list --format json </dev/null 2>/dev/null) &&
           printf '%s\n' "$sessions" | awk -F'"' -v id="$argument" '
             /^[[:space:]]*"id":[[:space:]]*"/ && $4 == id { found = 1 }
             END { exit !found }'; then
          break
        fi
      fi
      check export "$argument"
    elif advertises '(opencode[[:space:]]+)?session'; then
      read_help session
      if advertises '(opencode session )?export'; then
        check session export "$argument"
      fi
    fi"#;

fn resume_check(flag: &str, name: &str, lookup: &str) -> String {
    format!(
        r#"previous=
for argument do
  if [ "$previous" = {flag} ]; then
    echo "Checking {name} session…" >&2
    failed() {{
      echo "Could not open the requested {name} session." >&2
      printf '%s\n' "$1" | awk 'NF {{ last=$0 }} END {{ if (length(last)) print last }}' >&2
      exit 1
    }}
    read_help() {{
      help=$("$provider" "$@" --help </dev/null 2>&1) || failed "$help"
    }}
    advertises() {{
      printf '%s\n' "$help" | grep -Eq "^[[:space:]]*$1[[:space:]]"
    }}
    check() {{
      error=$("$provider" "$@" </dev/null 2>&1 >/dev/null) || failed "$error"
    }}
    {lookup}
    break
  fi
  [ "$argument" != -- ] || break
  previous=$argument
done
"#
    )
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
    use crate::fixture_executable::write_fixture_executable;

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
            ("cursor", true),
            ("gemini", true),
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
    fn gemini_needs_neither_a_published_launcher_nor_an_extension() {
        assert!(!managed_hook_integration_required_v1("gemini"));
        assert!(!managed_hook_launcher_required_v1("gemini"));
        for provider in ["pi", "qwen-code"] {
            assert!(managed_hook_integration_required_v1(provider));
            assert!(managed_hook_launcher_required_v1(provider));
        }
    }

    #[test]
    fn gemini_selects_only_the_installed_reporter_and_preserves_the_command() {
        let directory = crate::provider_account_invocation::ScratchDir::new();
        let root = directory.path();
        let integration =
            managed_hook_integration_v1("gemini", root, Path::new("/fixture/runtime"))
                .unwrap()
                .unwrap();
        for file in integration.files {
            std::fs::write(root.join(file.name), file.contents).unwrap();
        }
        let provider = root.join("Gemini 'probe'");
        write_fixture_executable(
            &provider,
            r#"#!/bin/sh
if [ "$1" = --version ]; then echo "$VERSION"; exit; fi
printf '%s|' "${DURE_GEMINI_HOOK_PATH-unset}" "${DURE_GEMINI_HOOK_V2_PATH-unset}" "$@"
"#,
        );
        let run = |version: &str| {
            let output = std::process::Command::new("/bin/sh")
                .arg(root.join(GEMINI.launcher))
                .arg(&provider)
                .args(["--resume", "a b"])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("HOME", root)
                .env("VERSION", version)
                .env("DURE_GEMINI_HOOK_PATH", "outer")
                .env("DURE_GEMINI_HOOK_V2_PATH", "outer")
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{output:?}"
            );
            String::from_utf8(output.stdout).unwrap()
        };
        let hook = root.join(GEMINI.hook.0);
        let v1 = format!("{}|unset|--resume|a b|", hook.display());
        let v2 = format!("unset|{}|--resume|a b|", hook.display());
        assert_eq!(run("0.74.0"), v1);
        assert_eq!(run("0.74.1"), "unset|unset|--resume|a b|");
        let extensions = root.join(".gemini/extensions");
        let first = extensions.join("dure-lifecycle-v1");
        assert!(!first.exists());
        assert_eq!(run("0.60.0"), v1);
        let write_marker = |dir: &Path| {
            use std::os::unix::fs::PermissionsExt;
            let marker = dir.join(".gemini-extension-install.json");
            std::fs::write(&marker, "{}").unwrap();
            std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o644)).unwrap();
        };
        write_marker(&first);
        assert_eq!(run("0.74.1"), v1);
        let second = extensions.join("dure-lifecycle-v2");
        std::fs::rename(root.join("gemini-extensions/dure-lifecycle-v2"), &second).unwrap();
        write_marker(&second);
        assert_eq!(run("0.74.1"), v2);
        assert!(first.join(".gemini-extension-install.json").is_file());
    }

    #[test]
    fn an_antigravity_account_launch_runs_on_its_folder_and_installs_the_plugin_there() {
        let directory = crate::provider_account_invocation::ScratchDir::new();
        let launcher = rendered("antigravity").files.pop().unwrap();
        let script = directory.path().join(launcher.name);
        std::fs::write(&script, &launcher.contents).unwrap();
        let provider = directory.path().join("agy");
        write_fixture_executable(
            &provider,
            "#!/bin/sh\nprintf '%s|' \"$@\" \"${AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-unset}\" \"${DURE_ANTIGRAVITY_HOOK_V2_PATH:-none}\"\n",
        );
        // The installer answers with the folder it was given.
        let node = directory.path().join("bin");
        std::fs::create_dir(&node).unwrap();
        write_fixture_executable(node.join("node"), "#!/bin/sh\nprintf '%s' \"${2:-home}\"\n");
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
    fn an_antigravity_launch_selects_only_its_own_plugin_version_and_inbox() {
        let directory = crate::provider_account_invocation::ScratchDir::new();
        let integration = rendered("antigravity");
        let names = integration
            .files
            .iter()
            .map(|file| file.name)
            .collect::<Vec<_>>();
        // The installer copies the inbox's server and hook from beside itself.
        for file in [
            "managed-antigravity-mcp.mjs",
            "managed-antigravity-inbox-read.mjs",
        ] {
            assert!(names.contains(&file), "{names:?}");
        }
        let launcher = integration.files.last().unwrap();
        let script = directory.path().join(launcher.name);
        std::fs::write(&script, &launcher.contents).unwrap();
        let provider = directory.path().join("agy");
        write_fixture_executable(
            &provider,
            "#!/bin/sh\nprintf '%s|' \"${DURE_ANTIGRAVITY_HOOK_V2_PATH:-none}\" \"${DURE_ANTIGRAVITY_HOOK_PATH:-none}\" \"${DURE_ANTIGRAVITY_ORCHESTRATION_V2:-none}\" \"${DURE_ANTIGRAVITY_ORCHESTRATION:-none}\"\n",
        );
        let bin = directory.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let node = bin.join("node");
        // Every installer stub also stands in for the hook beside agy, which
        // opens the inbox: it records what it was given, including any input
        // it could read, prints what must never reach the terminal, and
        // fails, which must not stop agy.
        let beside = directory.path().join("beside");
        let installer = |status: u8| {
            format!(
                "#!/bin/sh\nif [ \"${{2:-}}\" = --launched ]; then\n  if IFS= read -r typed; then input=\"$typed\"; else input=none; fi\n  printf '%s %s %s %s %s\\n' \"$1\" \"$2\" \"${{DURE_ANTIGRAVITY_ORCHESTRATION_V2:-none}}\" \"${{DURE_ANTIGRAVITY_ORCHESTRATION:-none}}\" \"$input\" >> {log}\n  printf capabilities\n  exit 1\nfi\nprintf '/channel/hook.mjs'\nexit {status}\n",
                log = quote(&beside.to_string_lossy()),
            )
        };
        write_fixture_executable(&node, installer(0));
        // The channel's CLI prints the launch's integration, once asked for it.
        let dure = bin.join("dure");
        write_fixture_executable(
            &dure,
            "#!/bin/sh\n[ \"$*\" = 'integration launch --provider antigravity' ] || exit 2\nprintf '{\"schemaVersion\":1}'\n",
        );
        // The launch's input is a terminal the person types into: a line
        // waits there for the provider.
        let launch = |path: &Path| {
            use std::io::Write;
            // The line is in the pipe before the script starts: a launch
            // that never reads it can end before a later write.
            let (typed, mut input) = std::io::pipe().unwrap();
            input.write_all(b"typed for agy\n").unwrap();
            let child = std::process::Command::new("/bin/sh")
                .arg(&script)
                .arg(&provider)
                .env_clear()
                .env("PATH", path)
                // An outer launch's selections never carry into this one.
                .env("DURE_ANTIGRAVITY_HOOK_PATH", "/outer/v1.mjs")
                .env("DURE_ANTIGRAVITY_HOOK_V2_PATH", "/outer/v2.mjs")
                .env("DURE_ANTIGRAVITY_ORCHESTRATION_V2", "outer-v2")
                .env("DURE_ANTIGRAVITY_ORCHESTRATION", "outer")
                .stdin(typed)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let output = child.wait_with_output().unwrap();
            drop(input);
            output
        };
        let run = |path: &Path| String::from_utf8(launch(path).stdout).unwrap();
        let stderr = |path: &Path| String::from_utf8(launch(path).stderr).unwrap();
        // The hook runs beside agy, so it may finish after agy printed. Each
        // line is what one launch gave it: its inbox, if any, and its input.
        let given = |launches: usize| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let lines = std::fs::read_to_string(&beside).unwrap_or_default();
                if lines.lines().count() >= launches || std::time::Instant::now() > deadline {
                    let _ = std::fs::remove_file(&beside);
                    return lines;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let no_inbox = "/channel/hook.mjs --launched none none none\n";
        let nothing_ran = || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            !beside.exists()
        };
        let output = launch(&bin);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "/channel/hook.mjs|none|{\"schemaVersion\":1}|none|"
        );
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
        assert_eq!(
            given(1),
            "/channel/hook.mjs --launched {\"schemaVersion\":1} none none\n"
        );
        // Legacy fallback (exit 81) selects the v1 variable and unsets v2.
        write_fixture_executable(&node, installer(81));
        let legacy_output = launch(&bin);
        assert_eq!(
            String::from_utf8(legacy_output.stdout).unwrap(),
            "/channel/hook.mjs|none|none|{\"schemaVersion\":1}|"
        );
        assert_eq!(String::from_utf8(legacy_output.stderr).unwrap(), "");
        assert_eq!(
            given(1),
            "/channel/hook.mjs --launched none {\"schemaVersion\":1} none\n"
        );
        write_fixture_executable(&node, installer(0));
        // A CLI that cannot say leaves the launch without an inbox, and
        // without its usage text on the agent's terminal.
        write_fixture_executable(&dure, "#!/bin/sh\necho 'Usage: dure ...' >&2\nexit 1\n");
        assert_eq!(run(&bin), "/channel/hook.mjs|none|none|none|");
        assert_eq!(stderr(&bin), "");
        assert_eq!(given(2), no_inbox.repeat(2));
        std::fs::remove_file(&dure).unwrap();
        assert_eq!(run(&bin), "/channel/hook.mjs|none|none|none|");
        assert_eq!(given(1), no_inbox);
        // Without the plugin agy still starts, with neither.
        assert_eq!(run(directory.path()), "none|none|none|none|");
        assert!(nothing_ran());
        // Hooks without the inbox's server: the reporter, and no inbox. The
        // CLI is not even asked.
        write_fixture_executable(&dure, "#!/bin/sh\nprintf asked >&2\nprintf '{}'\n");
        write_fixture_executable(&node, installer(80));
        assert_eq!(run(&bin), "/channel/hook.mjs|none|none|none|");
        assert_eq!(stderr(&bin), "");
        assert_eq!(given(2), no_inbox.repeat(2));
        // Any other failure leaves the hooks out too.
        write_fixture_executable(&node, installer(1));
        assert_eq!(run(&bin), "none|none|none|none|");
        assert!(nothing_ran());
    }

    /// The hook beside agy reads how a resumed conversation had ended, so it
    /// is told which one and where agy keeps it, and nothing else of the
    /// command line, which may hold a whole brief.
    #[test]
    fn an_antigravity_launch_tells_its_hook_the_conversation_it_resumes() {
        let directory = crate::provider_account_invocation::ScratchDir::new();
        let launcher = rendered("antigravity").files.pop().unwrap();
        let script = directory.path().join(launcher.name);
        std::fs::write(&script, &launcher.contents).unwrap();
        let told = directory.path().join("told");
        let node = directory.path().join("node");
        write_fixture_executable(
            &node,
            format!(
                "#!/bin/sh\nif [ \"${{2:-}}\" = --launched ]; then\n  shift 2\n  printf '%s|' \"$#\" \"$@\" > {told}.part\n  mv {told}.part {told}\nelse\n  printf /channel/hook.mjs\nfi\n",
                told = quote(&told.to_string_lossy()),
            ),
        );
        for (arguments, account, expected) in [
            (vec!["--model", "m"], None, "2|||"),
            (
                vec![
                    "--settings",
                    "{}",
                    "--conversation",
                    "c-1",
                    "--prompt-interactive",
                    "a brief",
                ],
                None,
                "2|c-1||",
            ),
            (
                vec!["--conversation", "c-1"],
                Some("/a b/antigravity-work"),
                "2|c-1|/a b/antigravity-work/.gemini|",
            ),
        ] {
            let mut command = std::process::Command::new("/bin/sh");
            command
                .arg(&script)
                .arg("/bin/echo")
                .args(&arguments)
                .env_clear()
                .env(
                    "PATH",
                    format!("{}:/bin:/usr/bin", directory.path().display()),
                )
                .env("provider_folder", "/inherited");
            if let Some(account) = account {
                command.env("DURE_ANTIGRAVITY_CONFIG_DIR", account);
            }
            let shown = String::from_utf8(command.output().unwrap().stdout).unwrap();
            assert!(shown.trim_end().ends_with(&arguments.join(" ")), "{shown}");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !told.exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(std::fs::read_to_string(&told).unwrap(), expected);
            std::fs::remove_file(&told).unwrap();
        }
    }

    #[test]
    fn cursor_selects_its_launch_local_plugin_and_inbox_and_preserves_arguments() {
        let directory = crate::provider_account_invocation::ScratchDir::new();
        let integration = rendered("cursor");
        let launcher = integration.files.last().unwrap();
        let script = directory.path().join(launcher.name);
        std::fs::write(&script, &launcher.contents).unwrap();
        let node = directory.path().join("node");
        write_fixture_executable(
            &node,
            "#!/bin/sh\n[ \"${2:-}\" = --launched ] && exit 0\n[ \"$#\" -eq 2 ] && [ -x \"$2\" ] || exit 2\n[ \"${DURE_CURSOR_ORCHESTRATION:-none}\" = \"$EXPECTED_INBOX\" ] || exit 3\n[ -z \"${DURE_ANTIGRAVITY_ORCHESTRATION:-}\" ] || exit 4\n[ -z \"${DURE_ANTIGRAVITY_ORCHESTRATION_V2:-}\" ] || exit 6\n[ -z \"${DURE_CURSOR_HOOK_PATH:-}\" ] || exit 5\nprintf '%s' '/fixture/plugin with spaces'\n",
        );
        let dure = directory.path().join("dure");
        write_fixture_executable(
            &dure,
            "#!/bin/sh\n[ \"$*\" = 'integration launch --provider cursor' ] || exit 2\nprintf selected-inbox\n",
        );
        let provider = directory.path().join("provider with spaces");
        write_fixture_executable(
            &provider,
            "#!/bin/sh\nprintf '%s\\n' \"${DURE_CURSOR_HOOK_V2_PATH:-none}\" \"${DURE_CURSOR_ORCHESTRATION:-none}\" \"${DURE_ANTIGRAVITY_ORCHESTRATION_V2:-none}\" \"${DURE_ANTIGRAVITY_ORCHESTRATION:-none}\" \"$@\"\n",
        );
        let run = |expected: &str| {
            let output = std::process::Command::new("/bin/sh")
                .arg(&script)
                .arg(&provider)
                .args(["agent", "--mode", "plan", "a 'quoted' prompt"])
                .env_clear()
                .env("PATH", directory.path())
                .env("DURE_CURSOR_HOOK_V2_PATH", "/inherited/reporter")
                .env("DURE_CURSOR_HOOK_PATH", "/older/channel/reporter")
                .env("DURE_CURSOR_ORCHESTRATION", "inherited-cursor")
                .env(
                    "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
                    "inherited-antigravity-v2",
                )
                .env("DURE_ANTIGRAVITY_ORCHESTRATION", "inherited-antigravity")
                .env("EXPECTED_INBOX", expected)
                .output()
                .unwrap();
            assert!(output.status.success());
            assert!(output.stderr.is_empty(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        assert_eq!(
            run("selected-inbox"),
            "/home/a b/.dure/channel/managed-cursor-hook.mjs\nselected-inbox\nnone\nnone\n--plugin-dir\n/fixture/plugin with spaces\nagent\n--mode\nplan\na 'quoted' prompt\n"
        );
        // A plugin refusal removes the receipt before the provider starts.
        write_fixture_executable(&node, "#!/bin/sh\nexit 1\n");
        assert_eq!(
            run("selected-inbox"),
            "none\nnone\nnone\nnone\nagent\n--mode\nplan\na 'quoted' prompt\n"
        );
    }

    #[test]
    fn a_launch_check_does_not_advertise_an_activity_reporter() {
        assert!(!managed_hook_reports_activity_v1("cline"));
        assert!(!managed_hook_reports_activity_v1("unknown"));
        assert!(managed_hook_reports_activity_v1("opencode"));
        assert!(managed_hook_reports_activity_v1("pi"));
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
            let scripts: Vec<_> = integration
                .files
                .iter()
                .map(|file| std::str::from_utf8(&file.contents).unwrap())
                .collect();
            let hook = scripts
                .iter()
                .find(|script| script.contains("\"/opt/dure/hmux-runtime\""));
            if !managed_hook_reports_activity_v1(provider) {
                assert_eq!(scripts.len(), 1);
                assert!(hook.is_none());
            } else {
                assert!(hook.is_some(), "{provider}");
            }
            assert!(
                scripts
                    .iter()
                    .all(|script| !script.contains("__DURE_HMUX_RUNTIME_EXECUTABLE__")),
                "{provider}"
            );
            // A script does not load without its siblings, so each is written
            // before the script that imports it.
            for (index, script) in scripts.iter().enumerate() {
                for import in script.split("from \"./").skip(1) {
                    let sibling = import.split('"').next().unwrap();
                    assert!(
                        integration.files[..index]
                            .iter()
                            .any(|file| file.name == sibling),
                        "{provider}: {} imports {sibling}",
                        integration.files[index].name
                    );
                }
            }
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

#[cfg(test)]
mod launch_tests {
    use super::*;

    #[test]
    fn the_launch_step_is_data_and_the_unix_launchers_are_byte_exact() {
        let directory = Path::new(if cfg!(windows) { r"C:\a & b" } else { "/a & b" }).to_owned();
        let runtime = directory.join("hmux-runtime");
        let path = |name| directory.join(name).to_str().unwrap().to_owned();
        for (provider, entry, variable) in [
            ("pi", "managed-pi-extension.mjs", None),
            (
                "gemini",
                "managed-gemini-extension.mjs",
                Some("DURE_GEMINI_HOOK_V2_PATH"),
            ),
            (
                "qwen-code",
                "managed-qwen-extension.mjs",
                Some("DURE_QWEN_HOOK_PATH"),
            ),
        ] {
            let unset = managed_launch_selections_v1().collect::<Vec<_>>().join(" ");
            let script = if provider == "gemini" {
                let install = path(entry);
                let hook = path("managed-gemini-hook.mjs");
                format!(
                    r#"#!/bin/sh
set -u
unset {unset}
if version=$(node '{install}' "$1" 2>/dev/null); then
case "$version" in
v2) export DURE_GEMINI_HOOK_V2_PATH='{hook}' ;;
v1) export DURE_GEMINI_HOOK_PATH='{hook}' ;;
esac
fi
exec "$@"
"#
                )
            } else if let Some(variable) = variable {
                format!(
                    "#!/bin/sh\nset -eu\nunset {unset}\nhook=$(node '{}')\nexport {variable}=\"$hook\"\nexec \"$@\"\n",
                    path(entry)
                )
            } else {
                format!(
                    "#!/bin/sh\nset -eu\nprovider=$1\nshift\nexec \"$provider\" --extension '{}' \"$@\"\n",
                    path(entry)
                )
            };
            let unix = render(provider, &directory, &runtime, false)
                .unwrap()
                .unwrap();
            assert_eq!(unix.files.last().unwrap().contents, script.as_bytes());
            let Some(step) = managed_hook_step_v1(provider) else {
                assert_eq!(provider, "gemini");
                continue;
            };
            assert_eq!(step.entry, entry);
            assert_eq!(
                step.activation,
                variable.map_or(
                    ManagedHookActivationV1::Argument("--extension"),
                    |variable| ManagedHookActivationV1::Installer {
                        variable,
                        reporter: "managed-qwen-hook.mjs",
                    }
                )
            );
            let windows = render(provider, &directory, &runtime, true)
                .unwrap()
                .unwrap();
            assert_eq!(
                windows.integration,
                ProviderRuntimeIntegrationV1::SettingsFile { path: path(entry) }
            );
            assert_eq!(
                step.published_path(&windows.integration),
                Some(path(entry).as_str())
            );
            assert_eq!(step.published_path(&unix.integration), None);
            assert_eq!(
                step.published_path(&ProviderRuntimeIntegrationV1::SettingsFile {
                    path: path("another.mjs")
                }),
                None
            );
            assert_eq!(
                step.files().collect::<std::collections::BTreeSet<_>>(),
                windows.files.iter().map(|file| file.name).collect()
            );
            assert_eq!(windows.files, unix.files[..unix.files.len() - 1]);
            assert!(windows.files.iter().any(|file| file.name == entry));
            assert!(windows.files.iter().all(|file| file.name.ends_with(".mjs")));
        }
        for provider in [
            "gemini",
            "antigravity",
            "cursor",
            "openclaude",
            "opencode",
            "kilocode",
        ] {
            assert!(managed_hook_step_v1(provider).is_none());
            assert!(
                render(provider, &directory, &runtime, true)
                    .unwrap()
                    .is_none()
            );
        }
    }
}
