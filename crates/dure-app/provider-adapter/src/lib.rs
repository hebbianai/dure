//! Provider-owned native CLI launch arguments shared by every Dure host.
//!
//! The control plane journals semantic selections; OS adapters execute the
//! resulting argv. Keeping the reviewed provider spellings here prevents
//! spawn, recovery, and rehost paths from silently drifting apart.

use std::sync::LazyLock;

pub mod claude_permission_mode;
pub mod cli_channel;
mod codex_account;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, unix))]
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
mod launch_features;
pub mod managed_environment;
mod managed_input;
pub mod program_files;
mod recorded_resume;
mod shutdown;
pub use shutdown::provider_shutdown_message;

pub use managed_input::ManagedInput;
pub use recorded_resume::{
    native_provider_resume_command_selection, native_provider_resume_command_with_selection,
    resume_with_recorded_approvals,
};

pub use codex_account::{codex_account_confirmed, codex_account_signed_out};
use launch_features::{CLAUDE_LAUNCH_FEATURES, LaunchFeature};
pub use launch_features::{
    native_provider_launch_feature_settings, native_provider_launch_features,
    native_provider_offers_launch_feature,
};

use dure_app::{
    AgentProviderLaunchPlanV1, AgentProviderPreflightPlanV1, AgentProviderPromptTargetV1,
    AgentProviderSessionLaunchPlanV1, AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1,
    ExtensionFailureCodeV1, ProviderIdV1, ProviderLaunchPermissionOverrideV1,
    ProviderPermissionModeV1, ProviderRuntimeIntegrationV1, agent_provider_launch_prompt_is_valid,
    managed_hook_integration_required_v1,
};

const CODEX_MANAGED_STARTUP_CONFIG: &str = "check_for_update_on_startup=false";

/// Codex 0.166.0 opens a full-screen model migration prompt ("Try new model /
/// Use existing model") before the session is usable whenever the launch's
/// resolved model carries an `upgrade` in its model catalog and the home's
/// `[notice.model_migrations]` does not already record that pair. The prompt
/// also appears behind `--remote`, so a managed launch or resume that selects
/// such a model waits on a person. A model selected through Dure is explicit:
/// pass the acknowledgement Codex itself persists for "Use existing model" as
/// a launch-local override, leaving the user's config.toml untouched. Pairs
/// are the `upgrade` field of Codex `model/list` (0.166.0); unknown pairs keep
/// the provider's own prompt.
const CODEX_SUPERSEDED_MODELS: &[(&str, &str)] = &[
    ("gpt-5.5", "gpt-6-sol"),
    ("gpt-5.6-luna", "gpt-6-luna"),
    ("gpt-5.6-sol", "gpt-6-sol"),
    ("gpt-5.6-terra", "gpt-6-sol"),
];

/// The `-c` value acknowledging Codex's migration prompt for a superseded
/// model selection, or `None` when Codex has no upgrade to prompt about.
pub fn codex_model_migration_acknowledgement(model: &str) -> Option<String> {
    CODEX_SUPERSEDED_MODELS
        .iter()
        .find(|(superseded, _)| *superseded == model)
        .map(|(superseded, target)| {
            format!("notice.model_migrations={{\"{superseded}\"=\"{target}\"}}")
        })
}

#[derive(Clone, Copy)]
enum ResumeArgument {
    Unsupported,
    Adjacent(&'static [&'static str]),
    Inline(&'static str),
}

#[derive(Clone, Copy)]
enum ExactIdentity {
    Any,
    Uuid,
    UuidOrUlid,
    UuidOrSnowflake,
}

impl ExactIdentity {
    fn accepts(self, value: &str) -> bool {
        safe_cli_identity(value)
            && match self {
                Self::Any => true,
                Self::Uuid => exact_uuid_identity(value),
                Self::UuidOrSnowflake => {
                    exact_uuid_identity(value)
                        || (value.len() == 16
                            && value
                                .bytes()
                                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
                }
                Self::UuidOrUlid => exact_uuid_identity(value) || exact_ulid_identity(value),
            }
    }
}

#[derive(Clone, Copy)]
enum EffortArgument {
    /// `flag <level>`. A mode selection runs at its level with its setting on.
    Flag(&'static str, &'static [EffortMode]),
    CodexConfig,
}

/// An effort selection that is a mode rather than a level: the session runs at
/// `level`, and the provider turns the mode on from a boolean `setting` in its
/// settings document. A host composes that setting with the settings it
/// manages, because a provider reads one settings document per launch.
struct EffortMode {
    selection: &'static str,
    level: &'static str,
    setting: &'static str,
}

const CLAUDE_EFFORT_MODES: &[EffortMode] = &[EffortMode {
    selection: "ultracode",
    level: "xhigh",
    setting: "ultracode",
}];

/// A native flag may be accepted by the parser but ignored by its resume route.
/// Prompt and model delivery consume the same reviewed applicability rule.
#[derive(Clone, Copy)]
enum LaunchFlag {
    Always(&'static str),
    FreshOnly(&'static str),
}

impl LaunchFlag {
    fn resolve(self, conversation: Option<&str>) -> Option<&'static str> {
        match self {
            Self::Always(flag) => Some(flag),
            Self::FreshOnly(flag) if conversation.is_none() => Some(flag),
            Self::FreshOnly(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
enum PromptDelivery {
    ProviderEvent,
    Stdin,
    Positional,
    PositionalWithHelpSwitches,
    FramedPositional,
    StdinOrFramedPositional,
    InstructionsOrText,
    FreshFramedPositional,
    Named(LaunchFlag),
    /// The provider says when it takes a prompt through the hook that a
    /// managed launch installs. A launch without that hook would hold the
    /// prompt for good, so it carries it: a managed one on Windows, and a
    /// direct one (#2178).
    NamedWithoutHook(LaunchFlag),
    /// The same for Pi. No `--`: Pi before 0.84.3 reads it as an option that
    /// takes the prompt as its value. The leading newline keeps a prompt from
    /// being read as an option, a file or a command.
    FramedWithoutHook,
}

impl PromptDelivery {
    fn target(self, conversation: Option<&str>) -> AgentProviderPromptTargetV1 {
        match self {
            Self::ProviderEvent => AgentProviderPromptTargetV1::ProviderEvent,
            Self::FreshFramedPositional if conversation.is_some() => {
                AgentProviderPromptTargetV1::ProviderEvent
            }
            Self::Named(flag) | Self::NamedWithoutHook(flag)
                if flag.resolve(conversation).is_none() =>
            {
                AgentProviderPromptTargetV1::ProviderEvent
            }
            Self::Stdin
            | Self::Positional
            | Self::PositionalWithHelpSwitches
            | Self::FramedPositional
            | Self::StdinOrFramedPositional
            | Self::FreshFramedPositional
            | Self::InstructionsOrText
            | Self::Named(_)
            | Self::NamedWithoutHook(_)
            | Self::FramedWithoutHook => AgentProviderPromptTargetV1::LaunchArgument,
        }
    }

    fn arguments(
        self,
        conversation: Option<&str>,
        prompt: &str,
    ) -> Result<Vec<String>, ExtensionFailureCodeV1> {
        if self.target(conversation) != AgentProviderPromptTargetV1::LaunchArgument {
            return Err(failure("initial_prompt_launch_unsupported"));
        }
        match self {
            Self::ProviderEvent | Self::Stdin | Self::InstructionsOrText => {
                Err(failure("initial_prompt_launch_unsupported"))
            }
            // Oh My Pi checks these two words before its parser sees `--`.
            Self::PositionalWithHelpSwitches if !matches!(prompt, "-h" | "--help") => {
                Ok(vec!["--".to_owned(), prompt.to_owned()])
            }
            Self::Positional => Ok(vec!["--".to_owned(), prompt.to_owned()]),
            // ponytail: these CLIs dispatch positional command words even after
            // --. A leading newline frames literal input until they expose an
            // unambiguous interactive prompt option.
            Self::PositionalWithHelpSwitches
            | Self::FramedPositional
            | Self::StdinOrFramedPositional
            | Self::FreshFramedPositional => Ok(vec!["--".to_owned(), format!("\n{prompt}")]),
            Self::FramedWithoutHook => Ok(vec![format!("\n{prompt}")]),
            Self::Named(flag) | Self::NamedWithoutHook(flag) => flag
                .resolve(conversation)
                .map(|flag| {
                    if prompt.starts_with('-') {
                        vec![format!("{flag}={prompt}")]
                    } else {
                        vec![flag.to_owned(), prompt.to_owned()]
                    }
                })
                .ok_or_else(|| failure("initial_prompt_launch_unsupported")),
        }
    }
}

/// Whether a normal start asks before running a shell command, with the
/// provider's own settings unchanged. This is independent of skip support.
#[derive(Clone, Copy)]
enum CommandApproval {
    Asks,
    DoesNotAsk,
    Unknown,
}

impl CommandApproval {
    fn as_str(self) -> &'static str {
        match self {
            Self::Asks => "asks",
            Self::DoesNotAsk => "does_not_ask",
            Self::Unknown => "unknown",
        }
    }
}

/// The app can build these commands itself. They have no Host launcher or phone offer.
pub fn app_only_permissions()
-> impl Iterator<Item = (&'static str, &'static str, Option<&'static str>)> {
    [
        ("charm", CommandApproval::Asks, Some("--yolo")),
        ("kiro", CommandApproval::Unknown, Some("--trust-all-tools")),
        ("rovo-dev", CommandApproval::Unknown, None),
    ]
    .into_iter()
    .map(|(id, approval, flag)| (id, approval.as_str(), flag))
}

#[derive(Clone, Copy)]
struct NativeProviderAdapter {
    provider_id: &'static str,
    executable: &'static str,
    startup_arguments: &'static [&'static str],
    prompt_delivery: PromptDelivery,
    command_approval: CommandApproval,
    /// What a launch in the Default mode passes so the provider asks before
    /// it acts, where its own default approves on its own.
    default_arguments: &'static [&'static str],
    auto_edit_arguments: Option<&'static [&'static str]>,
    plan_arguments: Option<&'static [&'static str]>,
    skip_permissions_argument: Option<&'static str>,
    model_argument: Option<LaunchFlag>,
    effort_argument: Option<EffortArgument>,
    resume: ResumeArgument,
    exact_identity: ExactIdentity,
    /// The provider's own prompt takes typed input while a turn runs: it
    /// queues the text or steers the turn with it, so a prompt need not wait
    /// for the turn to end. Reviewed per provider; unknown stays idle-only.
    accepts_input_while_working: bool,
    /// The provider features a person can have Dure turn on at launch.
    launch_features: &'static [LaunchFeature],
}

const ADAPTERS: &[NativeProviderAdapter] = &[
    NativeProviderAdapter {
        provider_id: "claude",
        executable: "claude",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        // A launch prompt on the command line is readable by anyone who can
        // list processes, and `pkill -f` style cleanups that match its text
        // stop the agent (#865). The Host types the first prompt once
        // Claude's SessionStart hook reports it ready and no dialog is open,
        // and holds it behind the folder-trust prompt, which fires no
        // SessionStart, until the person answers it.
        prompt_delivery: PromptDelivery::ProviderEvent,
        default_arguments: &[],
        auto_edit_arguments: Some(&["--permission-mode", "acceptEdits"]),
        plan_arguments: Some(&["--permission-mode", "plan"]),
        skip_permissions_argument: Some("--dangerously-skip-permissions"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: Some(EffortArgument::Flag("--effort", CLAUDE_EFFORT_MODES)),
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: true,
        launch_features: CLAUDE_LAUNCH_FEATURES,
    },
    NativeProviderAdapter {
        provider_id: "codex",
        executable: "codex",
        command_approval: CommandApproval::Unknown,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Positional,
        default_arguments: &[],
        auto_edit_arguments: Some(&[
            "--sandbox",
            "workspace-write",
            "--ask-for-approval",
            "on-request",
        ]),
        plan_arguments: None,
        skip_permissions_argument: Some("--dangerously-bypass-approvals-and-sandbox"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: Some(EffortArgument::CodexConfig),
        resume: ResumeArgument::Adjacent(&["resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "kimi",
        executable: "kimi",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::ProviderEvent,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--yolo"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["-S"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "gemini",
        executable: "gemini",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        // The Host types a resumed start's prompt: 0.74.1 can submit one from
        // its arguments before it has loaded the history.
        prompt_delivery: PromptDelivery::Named(LaunchFlag::FreshOnly("--prompt-interactive")),
        default_arguments: &[],
        auto_edit_arguments: Some(&["--approval-mode=auto_edit"]),
        plan_arguments: None,
        skip_permissions_argument: Some("--approval-mode=yolo"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "cursor",
        executable: "cursor-agent",
        command_approval: CommandApproval::Asks,
        startup_arguments: &["agent"],
        prompt_delivery: PromptDelivery::Positional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: Some(&["--mode", "plan"]),
        skip_permissions_argument: Some("--force"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: Some(EffortArgument::Flag("--reasoning-effort", &[])),
        resume: ResumeArgument::Inline("--resume"),
        exact_identity: ExactIdentity::Uuid,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "copilot",
        executable: "copilot",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Named(LaunchFlag::Always("--interactive")),
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--allow-all"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Inline("--resume"),
        exact_identity: ExactIdentity::Uuid,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "opencode",
        executable: "opencode",
        command_approval: CommandApproval::DoesNotAsk,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Named(LaunchFlag::FreshOnly("--prompt")),
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--auto"),
        model_argument: Some(LaunchFlag::FreshOnly("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--session"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "grok",
        executable: "grok",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Positional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--always-approve"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: Some(EffortArgument::Flag("--reasoning-effort", &[])),
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Uuid,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "pi",
        executable: "pi",
        command_approval: CommandApproval::DoesNotAsk,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::FramedWithoutHook,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: Some(EffortArgument::Flag("--thinking", &[])),
        resume: ResumeArgument::Adjacent(&["--session"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "amp",
        executable: "amp",
        // Amp's built-in rules allow some commands (such as "touch *") and
        // may ask for others.
        command_approval: CommandApproval::Unknown,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Stdin,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: None,
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["threads", "continue"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "droid",
        executable: "droid",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::FramedPositional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: None,
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "auggie",
        executable: "auggie",
        command_approval: CommandApproval::Unknown,
        startup_arguments: &[],
        // Auggie 1.x stops parsing options and @files at --, but still
        // dispatches a leading slash as a command when it takes the prompt.
        prompt_delivery: PromptDelivery::FramedPositional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--session"]),
        // --session takes the first prefix match, so require a complete ID.
        exact_identity: ExactIdentity::UuidOrUlid,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "qwen-code",
        executable: "qwen",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::NamedWithoutHook(LaunchFlag::Always(
            "--prompt-interactive",
        )),
        // Qwen 0.24 defaults to auto mode.
        default_arguments: &["--approval-mode=default"],
        auto_edit_arguments: Some(&["--approval-mode=auto-edit"]),
        plan_arguments: None,
        skip_permissions_argument: Some("--approval-mode=yolo"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "cline",
        executable: "cline",
        command_approval: CommandApproval::Asks,
        startup_arguments: &["--tui"],
        // Cline 3.0.77 clears its positional prompt when --id selects a chat.
        prompt_delivery: PromptDelivery::FreshFramedPositional,
        default_arguments: &["--auto-approve=false"],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--auto-approve=true"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--id"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "continue",
        executable: "cn",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::FramedPositional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--auto"),
        // cn --model adds a Hub package. It does not select the active model.
        model_argument: None,
        effort_argument: None,
        resume: ResumeArgument::Unsupported,
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "kilocode",
        executable: "kilo",
        command_approval: CommandApproval::DoesNotAsk,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Named(LaunchFlag::FreshOnly("--prompt")),
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--dangerously-skip-permissions"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--session"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "mistral-vibe",
        executable: "vibe",
        command_approval: CommandApproval::Unknown,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Positional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: None,
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "antigravity",
        executable: "agy",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::Named(LaunchFlag::Always("--prompt-interactive")),
        // agy 1.5.30 starts in Auto mode, which approves edits and the commands it
        // deems safe. `--mode` has no value for the mode that asks first; the
        // session-only `agentMode` setting selects it with an empty value.
        default_arguments: &["--settings", "{\"agentMode\":\"\"}"],
        auto_edit_arguments: Some(&["--mode", "accept-edits"]),
        plan_arguments: Some(&["--mode", "plan"]),
        skip_permissions_argument: Some("--dangerously-skip-permissions"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: Some(EffortArgument::Flag("--effort", &[])),
        resume: ResumeArgument::Adjacent(&["--conversation"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "openclaude",
        executable: "openclaude",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::StdinOrFramedPositional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "oh-my-pi",
        executable: "omp",
        command_approval: CommandApproval::Asks,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::PositionalWithHelpSwitches,
        default_arguments: &["--approval-mode=always-ask"],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--approval-mode=yolo"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        // --resume also accepts a prefix or a transcript path.
        // Older versions wrote Snowflake.next() as 16 lowercase hex digits.
        exact_identity: ExactIdentity::UuidOrSnowflake,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "command-code",
        executable: "cmd",
        command_approval: CommandApproval::Unknown,
        startup_arguments: &[],
        prompt_delivery: PromptDelivery::FreshFramedPositional,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "goose",
        executable: "goose",
        command_approval: CommandApproval::DoesNotAsk,
        startup_arguments: &["session"],
        prompt_delivery: PromptDelivery::InstructionsOrText,
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: None,
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume", "--session-id"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
    NativeProviderAdapter {
        provider_id: "hermes",
        executable: "hermes",
        command_approval: CommandApproval::DoesNotAsk,
        startup_arguments: &["chat", "--tui"],
        prompt_delivery: PromptDelivery::Named(LaunchFlag::Always("-q")),
        default_arguments: &[],
        auto_edit_arguments: None,
        plan_arguments: None,
        skip_permissions_argument: Some("--yolo"),
        model_argument: Some(LaunchFlag::Always("--model")),
        effort_argument: None,
        resume: ResumeArgument::Adjacent(&["--resume"]),
        exact_identity: ExactIdentity::Any,
        accepts_input_while_working: false,
        launch_features: &[],
    },
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeProviderConversationReference<'a> {
    Fresh,
    Exact(&'a str),
    TemplatePlaceholder(&'a str),
    /// A new conversation that starts with the history of `source`. Some
    /// providers take the new conversation's ID; the others make their own.
    Fork {
        source: &'a str,
        conversation: Option<&'a str>,
    },
}

impl<'a> NativeProviderConversationReference<'a> {
    fn as_option(self) -> Option<&'a str> {
        match self {
            Self::Fresh => None,
            Self::Exact(reference)
            | Self::TemplatePlaceholder(reference)
            | Self::Fork {
                source: reference, ..
            } => Some(reference),
        }
    }
}

static ACTIVE_ADAPTERS: LazyLock<Vec<&NativeProviderAdapter>> = LazyLock::new(|| {
    ADAPTERS
        .iter()
        .filter(|adapter| provider_shutdown_message(adapter.provider_id).is_none())
        .collect()
});

pub fn reviewed_native_provider_ids() -> impl ExactSizeIterator<Item = &'static str> {
    ACTIVE_ADAPTERS.iter().map(|adapter| adapter.provider_id)
}

/// The wire spelling shared by New on the phone and the generated clients.
pub fn native_provider_command_approval(provider: &ProviderIdV1) -> &'static str {
    adapter(provider)
        .map_or(CommandApproval::Unknown, |entry| entry.command_approval)
        .as_str()
}

/// Older hosts started these agents without an explicit approval posture.
/// Both modes now set the same option, including on a recorded restart.
fn approval_switches(entry: &NativeProviderAdapter) -> Option<(&'static str, &'static str)> {
    let ([default], Some(skip), None) = (
        entry.default_arguments,
        entry.skip_permissions_argument,
        entry.auto_edit_arguments,
    ) else {
        return None;
    };
    (default.split_once('=')?.0 == skip.split_once('=')?.0).then_some((*default, skip))
}

pub fn requires_command_approval_capability(provider: &ProviderIdV1) -> bool {
    adapter(provider).and_then(approval_switches).is_some()
}

/// Only a request to ask needs a version check. Older Oh My Pi releases
/// silently ignore the switch, which is fine for an explicit bypass.
pub fn terminal_approval_argument(provider: &str) -> Option<&'static str> {
    if provider != "oh-my-pi" {
        return None;
    }
    approval_switches(adapter(&ProviderIdV1::new(provider).ok()?)?).map(|(ask, _)| ask)
}

pub fn terminal_approval_option(provider: &str) -> Option<&'static str> {
    Some(terminal_approval_argument(provider)?.split_once('=')?.0)
}

/// Match the complete output of `omp --version`, as in the Unix launch prefix.
pub fn oh_my_pi_supports_approvals(output: &str) -> Option<bool> {
    let mut parts = output.trim().strip_prefix("omp/")?.split('.');
    let mut numbers = [0_u32; 3];
    for n in &mut numbers {
        let part = parts
            .next()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))?;
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers >= [15, 5, 0])
}

/// The modes each provider's accepted plans support.
pub fn native_provider_permission_modes(
    provider: &ProviderIdV1,
) -> impl Iterator<Item = ProviderPermissionModeV1> {
    [
        ProviderPermissionModeV1::Default,
        ProviderPermissionModeV1::AutoEdit,
        ProviderPermissionModeV1::Plan,
        ProviderPermissionModeV1::SkipPermissions,
    ]
    .into_iter()
    .filter(|mode| {
        native_provider_launch_plan(
            provider,
            mode,
            None,
            None,
            NativeProviderConversationReference::Fresh,
        )
        .is_ok_and(|plan| plan.is_some())
    })
}

/// Plan is a pane selection and has no Run override.
pub fn native_provider_launch_overrides(
    provider: &ProviderIdV1,
) -> Vec<ProviderLaunchPermissionOverrideV1> {
    native_provider_permission_modes(provider)
        .filter(|mode| *mode != ProviderPermissionModeV1::Plan)
        .map(|mode| ProviderLaunchPermissionOverrideV1::from_concrete(&mode))
        .collect()
}

pub fn native_provider_preflight_plan(
    provider_id: &ProviderIdV1,
) -> Option<AgentProviderPreflightPlanV1> {
    adapter(provider_id).map(|adapter| AgentProviderPreflightPlanV1 {
        executable: adapter.executable.to_string(),
    })
}

pub const MODEL_SELECTION_UNSUPPORTED: &str = "model_selection_unsupported";

/// Whether a fresh launch can select a model. Resume may keep a stored model instead.
pub fn native_provider_accepts_model(provider_id: &ProviderIdV1) -> bool {
    adapter(provider_id).is_some_and(|adapter| adapter.model_argument.is_some())
}

/// Whether the provider's own prompt takes typed input while a turn runs,
/// queueing it or steering the turn with it, so the Host may admit a prompt
/// to its conversation during a turn. Unknown providers wait for a ready
/// prompt.
pub fn native_provider_accepts_input_while_working(provider_id: &ProviderIdV1) -> bool {
    adapter(provider_id).is_some_and(|adapter| adapter.accepts_input_while_working)
}

/// Whether the launcher installs the provider hooks a launch requires
/// (`managed_hook_integration_required_v1`).
#[derive(Clone, Copy)]
pub enum NativeProviderLaunch {
    Managed,
    Direct,
}

impl NativeProviderLaunch {
    fn delivery(self, adapter: &NativeProviderAdapter) -> PromptDelivery {
        match (self, adapter.prompt_delivery) {
            (
                Self::Managed,
                PromptDelivery::NamedWithoutHook(_) | PromptDelivery::FramedWithoutHook,
            ) if managed_hook_integration_required_v1(adapter.provider_id) => {
                PromptDelivery::ProviderEvent
            }
            (_, delivery) => delivery,
        }
    }

    pub fn prompt_target(
        self,
        provider_id: &ProviderIdV1,
        conversation: Option<&str>,
    ) -> Option<AgentProviderPromptTargetV1> {
        adapter(provider_id).map(|adapter| self.delivery(adapter).target(conversation))
    }
}

/// Apply initial input to an already prepared command, preserving pinned
/// executables, model selections and runtime integration wrappers.
pub fn native_provider_command_with_initial_prompt(
    provider_id: &ProviderIdV1,
    conversation: Option<&str>,
    command: Vec<String>,
    prompt: &str,
) -> Result<Vec<String>, ExtensionFailureCodeV1> {
    let adapter =
        adapter(provider_id).ok_or_else(|| failure("initial_prompt_launch_unsupported"))?;
    command_with_initial_prompt(
        NativeProviderLaunch::Managed.delivery(adapter),
        conversation,
        command,
        prompt,
    )
}

fn command_with_initial_prompt(
    delivery: PromptDelivery,
    conversation: Option<&str>,
    mut command: Vec<String>,
    prompt: &str,
) -> Result<Vec<String>, ExtensionFailureCodeV1> {
    if !agent_provider_launch_prompt_is_valid(prompt) {
        return Err(failure("initial_prompt_invalid"));
    }
    if command.is_empty() {
        return Err(failure("launch_plan_missing"));
    }
    if matches!(delivery, PromptDelivery::Stdin) {
        let mut wrapped = vec![
            "/bin/sh".into(),
            "-c".into(),
            "prompt=$1; shift; printf '%s' \"$prompt\" | \"$@\"".into(),
            "dure-provider-stdin".into(),
            prompt.into(),
        ];
        wrapped.extend(command);
        return Ok(wrapped);
    }
    if matches!(delivery, PromptDelivery::InstructionsOrText) {
        let mut arguments = command.split_off(1);
        managed_input::prepare_run(&mut arguments, [format!("--text={prompt}")])?;
        command.extend(arguments);
    } else {
        command.extend(delivery.arguments(conversation, prompt)?);
    }
    Ok(command)
}

/// The reviewed permission mapping is shared by native launch and managed
/// providers whose structured protocol has the same approval semantics.
pub fn native_provider_permission_arguments(
    provider_id: &ProviderIdV1,
    permission_mode: &ProviderPermissionModeV1,
) -> Result<Vec<String>, ExtensionFailureCodeV1> {
    let adapter = adapter(provider_id).ok_or_else(|| failure("permission_mode_unsupported"))?;
    let mut arguments = Vec::new();
    match permission_mode {
        ProviderPermissionModeV1::Default => {
            arguments.extend(
                adapter
                    .default_arguments
                    .iter()
                    .map(|value| (*value).to_string()),
            );
        }
        ProviderPermissionModeV1::AutoEdit => {
            let values = adapter
                .auto_edit_arguments
                .ok_or_else(|| failure("permission_mode_unsupported"))?;
            arguments.extend(values.iter().map(|value| (*value).to_string()));
        }
        ProviderPermissionModeV1::Plan => {
            let values = adapter
                .plan_arguments
                .ok_or_else(|| failure("permission_mode_unsupported"))?;
            arguments.extend(values.iter().map(|value| (*value).to_string()));
        }
        ProviderPermissionModeV1::SkipPermissions => {
            let value = adapter
                .skip_permissions_argument
                .ok_or_else(|| failure("permission_mode_unsupported"))?;
            arguments.push(value.to_string());
        }
    }
    Ok(arguments)
}

pub fn native_provider_launch_plan(
    provider_id: &ProviderIdV1,
    permission_mode: &ProviderPermissionModeV1,
    model: Option<&AgentSpawnModelSelectionV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
    conversation: NativeProviderConversationReference<'_>,
) -> Result<Option<AgentProviderLaunchPlanV1>, ExtensionFailureCodeV1> {
    native_provider_launch_plan_with_initial_prompt(
        provider_id,
        permission_mode,
        model,
        effort,
        conversation,
        None,
    )
}

pub fn native_provider_session_launch_plan(
    provider_id: &ProviderIdV1,
    permission_mode: &ProviderPermissionModeV1,
    model: Option<&AgentSpawnModelSelectionV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
    conversation: NativeProviderConversationReference<'_>,
    conversation_placeholder: &str,
) -> Result<Option<AgentProviderSessionLaunchPlanV1>, ExtensionFailureCodeV1> {
    let Some(launch) =
        native_provider_launch_plan(provider_id, permission_mode, model, effort, conversation)?
    else {
        return Ok(None);
    };
    // A retained recipe resumes the conversation's persisted selection. A
    // fresh-only flag cannot override that selection during native resume.
    let resume_model = match adapter(provider_id).and_then(|adapter| adapter.model_argument) {
        Some(LaunchFlag::FreshOnly(_)) => None,
        _ => model,
    };
    let resume = if matches!(
        adapter(provider_id).map(|adapter| adapter.resume),
        Some(ResumeArgument::Unsupported)
    ) {
        None
    } else {
        native_provider_launch_plan(
            provider_id,
            permission_mode,
            resume_model,
            effort,
            NativeProviderConversationReference::TemplatePlaceholder(conversation_placeholder),
        )?
    };
    Ok(Some(AgentProviderSessionLaunchPlanV1 {
        launch,
        resume_arguments: resume.map(|plan| plan.arguments),
        first_run_prompts: Vec::new(),
    }))
}

pub fn native_provider_launch_plan_with_initial_prompt(
    provider_id: &ProviderIdV1,
    permission_mode: &ProviderPermissionModeV1,
    model: Option<&AgentSpawnModelSelectionV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
    conversation: NativeProviderConversationReference<'_>,
    initial_prompt: Option<&str>,
) -> Result<Option<AgentProviderLaunchPlanV1>, ExtensionFailureCodeV1> {
    if provider_shutdown_message(provider_id.as_str()).is_some() {
        return Err(failure("provider_service_ended"));
    }
    let Some(adapter) = adapter(provider_id) else {
        return Ok(None);
    };
    let mut arguments = adapter
        .startup_arguments
        .iter()
        .map(|argument| (*argument).to_string())
        .collect::<Vec<_>>();
    arguments.extend(native_provider_permission_arguments(
        provider_id,
        permission_mode,
    )?);
    if adapter.provider_id == "codex" {
        arguments.extend(["-c".to_string(), CODEX_MANAGED_STARTUP_CONFIG.to_string()]);
    }
    arguments.extend(
        selection_options(
            provider_id,
            adapter,
            conversation.as_option(),
            model,
            effort,
        )?
        .into_iter()
        .flatten(),
    );
    if let Some((reference, identity)) = match conversation {
        NativeProviderConversationReference::Fresh => None,
        NativeProviderConversationReference::Exact(reference) => {
            Some((reference, adapter.exact_identity))
        }
        NativeProviderConversationReference::TemplatePlaceholder(reference) => {
            Some((reference, ExactIdentity::Any))
        }
        NativeProviderConversationReference::Fork {
            source,
            conversation,
        } => {
            arguments.extend(fork_arguments(adapter, source, conversation)?);
            None
        }
    } {
        if !identity.accepts(reference) {
            return Err(failure("conversation_resume_identity_invalid"));
        }
        match adapter.resume {
            ResumeArgument::Unsupported => return Err(failure("conversation_resume_unsupported")),
            ResumeArgument::Adjacent(prefix) => {
                arguments.extend(prefix.iter().map(|argument| (*argument).to_string()));
                arguments.push(reference.to_string());
            }
            ResumeArgument::Inline(flag) => {
                arguments.push(format!("{flag}={reference}"));
            }
        }
    }
    let mut plan = AgentProviderLaunchPlanV1 {
        executable: adapter.executable.to_string(),
        arguments,
    };
    if let Some(prompt) = initial_prompt {
        let mut command = command_with_initial_prompt(
            NativeProviderLaunch::Direct.delivery(adapter),
            conversation.as_option(),
            std::iter::once(plan.executable)
                .chain(plan.arguments)
                .collect(),
            prompt,
        )?
        .into_iter();
        plan.executable = command.next().expect("validated provider command");
        plan.arguments = command.collect();
    }
    Ok(Some(plan))
}

/// The options that launch `adapter`'s provider on a model and effort.
fn selection_options(
    provider_id: &ProviderIdV1,
    adapter: &NativeProviderAdapter,
    conversation: Option<&str>,
    model: Option<&AgentSpawnModelSelectionV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
) -> Result<Vec<[String; 2]>, ExtensionFailureCodeV1> {
    let mut options = Vec::new();
    if let Some(model) = model {
        let flag = adapter
            .model_argument
            .and_then(|flag| flag.resolve(conversation))
            .ok_or_else(|| failure(MODEL_SELECTION_UNSUPPORTED))?;
        options.push([flag.to_string(), model.as_str().to_string()]);
        if adapter.provider_id == "codex"
            && let Some(acknowledgement) = codex_model_migration_acknowledgement(model.as_str())
        {
            options.push(["-c".to_string(), acknowledgement]);
        }
    }
    if let Some(effort) = effort {
        options.push(
            match adapter
                .effort_argument
                .ok_or_else(|| failure("effort_selection_unsupported"))?
            {
                EffortArgument::Flag(flag, _) => [
                    flag.to_string(),
                    native_provider_effort_level(provider_id, effort).to_string(),
                ],
                EffortArgument::CodexConfig => [
                    "-c".to_string(),
                    format!("model_reasoning_effort={}", effort.as_str()),
                ],
            },
        );
    }
    Ok(options)
}

/// Whether a fork takes an ID chosen before launch. Validate the same source
/// the launch will use, before the backend journals a plan or creates a checkout.
pub fn native_provider_fork_takes_id(
    provider: &ProviderIdV1,
    source: &str,
) -> Result<bool, ExtensionFailureCodeV1> {
    let adapter = adapter(provider).ok_or_else(|| failure("conversation_fork_unsupported"))?;
    let takes_id = match adapter.provider_id {
        "grok" | "pi" => true,
        "claude" | "codex" => false,
        _ => return Err(failure("conversation_fork_unsupported")),
    };
    if !fork_identity(adapter).accepts(source) {
        return Err(failure("conversation_resume_identity_invalid"));
    }
    Ok(takes_id)
}

fn fork_identity(adapter: &NativeProviderAdapter) -> ExactIdentity {
    // Forks enforce the UUID requirement. The UUID-or-ULID rule guards
    // against prefix matching on resume and does not apply to forks.
    match adapter.exact_identity {
        ExactIdentity::Uuid => ExactIdentity::Uuid,
        ExactIdentity::Any | ExactIdentity::UuidOrUlid | ExactIdentity::UuidOrSnowflake => {
            ExactIdentity::Any
        }
    }
}

/// The reviewed ways to start a new conversation with another one's history,
/// the same ones as `conversationFork` in the CLI's provider catalog.
fn fork_arguments(
    adapter: &NativeProviderAdapter,
    source: &str,
    conversation: Option<&str>,
) -> Result<Vec<String>, ExtensionFailureCodeV1> {
    let identity = fork_identity(adapter);
    if !identity.accepts(source) || conversation.is_some_and(|id| !identity.accepts(id)) {
        return Err(failure("conversation_resume_identity_invalid"));
    }
    let arguments = match (adapter.provider_id, conversation) {
        ("claude", None) => vec!["--resume", source, "--fork-session"],
        // `-C .` keeps the fork in its own worktree, not the source's.
        ("codex", None) => vec!["-C", ".", "fork", source],
        ("grok", Some(new)) => vec!["--resume", source, "--fork-session", "--session-id", new],
        ("pi", Some(new)) => vec!["--fork", source, "--session-id", new],
        _ => return Err(failure("conversation_fork_unsupported")),
    };
    Ok(arguments.into_iter().map(str::to_owned).collect())
}

fn effort_mode(
    provider_id: &ProviderIdV1,
    effort: &AgentSpawnEffortSelectionV1,
) -> Option<&'static EffortMode> {
    let Some(EffortArgument::Flag(_, modes)) = adapter(provider_id)?.effort_argument else {
        return None;
    };
    modes.iter().find(|mode| mode.selection == effort.as_str())
}

/// The effort level a native session runs and records for an effort
/// selection. They differ only where the selection is a mode, such as
/// Claude's `ultracode`.
pub fn native_provider_effort_level<'a>(
    provider_id: &ProviderIdV1,
    effort: &'a AgentSpawnEffortSelectionV1,
) -> &'a str {
    effort_mode(provider_id, effort).map_or(effort.as_str(), |mode| mode.level)
}

/// The settings a launch selection contributes to the provider's settings
/// document, such as `{"ultracode": true}` for Claude's `ultracode`. The launch
/// plan never passes them itself: Claude reads one `--settings` per launch,
/// so the host composes them into the settings document its runtime
/// integration publishes.
pub fn native_provider_launch_settings(
    provider_id: &ProviderIdV1,
    effort: Option<&AgentSpawnEffortSelectionV1>,
) -> serde_json::Map<String, serde_json::Value> {
    effort
        .and_then(|effort| effort_mode(provider_id, effort))
        .map(|mode| (mode.setting.to_string(), serde_json::Value::Bool(true)))
        .into_iter()
        .collect()
}

/// Has every start of `plan` name the provider's own Default permission mode,
/// which outranks the mode its settings store. Claude Code alone has a name
/// for it.
pub fn name_default_permission_mode(
    provider_id: &ProviderIdV1,
    plan: &mut AgentProviderSessionLaunchPlanV1,
) {
    if provider_id.as_str() != "claude" {
        return;
    }
    let starts = [
        Some(&mut plan.launch.arguments),
        plan.resume_arguments.as_mut(),
    ];
    for arguments in starts.into_iter().flatten() {
        arguments.splice(0..0, CLAUDE_DEFAULT_MODE.map(str::to_owned));
    }
}

/// How Claude Code is told to start in its Default permission mode.
pub const CLAUDE_DEFAULT_MODE: [&str; 2] = ["--permission-mode", "default"];

/// The settings that let a provider continue a conversation Dure moved to
/// another account. Claude Code records the account a conversation began on
/// and, on every later launch under another login, first asks who continues
/// it. Dure's move already answered that, and nobody may be there to answer
/// again. Claude ignores this variable for a conversation of an organization
/// that keeps history for a limited time, and refuses to open it.
pub fn native_provider_moved_account_settings(
    provider_id: &ProviderIdV1,
) -> serde_json::Map<String, serde_json::Value> {
    match provider_id.as_str() {
        "claude" => serde_json::Map::from_iter([(
            "env".to_string(),
            serde_json::json!({ "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1" }),
        )]),
        _ => serde_json::Map::new(),
    }
}

/// Set a launch's settings over the settings document a host publishes for
/// the launch. A key replaces the same top-level key, except that an object
/// such as `env` keeps the document's other entries.
pub fn merge_native_provider_launch_settings(
    document: &mut serde_json::Map<String, serde_json::Value>,
    settings: serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in settings {
        match (document.get_mut(&key), value) {
            (Some(serde_json::Value::Object(existing)), serde_json::Value::Object(added)) => {
                existing.extend(added);
            }
            (_, value) => {
                document.insert(key, value);
            }
        }
    }
}

/// Render provider-native runtime integration arguments beside the native
/// launch plan. The integration must already have been parsed at its source
/// boundary; execution adapters do not reinterpret that contract.
pub fn provider_runtime_integration_arguments(
    provider_id: &ProviderIdV1,
    integration: &ProviderRuntimeIntegrationV1,
) -> Result<Vec<String>, ExtensionFailureCodeV1> {
    match (provider_id.as_str(), integration) {
        ("codex", ProviderRuntimeIntegrationV1::NotificationCommand { command }) => {
            integration
                .validate()
                .map_err(|_| failure("provider_runtime_integration_invalid"))?;
            let notify = command
                .iter()
                .map(serde_json::to_string)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| failure("provider_runtime_integration_invalid"))?
                .join(",");
            Ok(vec!["-c".into(), format!("notify=[{notify}]")])
        }
        ("claude", ProviderRuntimeIntegrationV1::SettingsFile { path }) => {
            Ok(vec!["--settings".into(), path.clone()])
        }
        _ => Err(failure("provider_runtime_integration_unsupported")),
    }
}

/// Apply the parsed channel integration to both executable and argv. Wrappers
/// receive the original executable, preserving pinned provider selection.
pub fn apply_provider_runtime_integration(
    provider_id: &ProviderIdV1,
    integration: &ProviderRuntimeIntegrationV1,
    plan: &mut AgentProviderLaunchPlanV1,
) -> Result<(), ExtensionFailureCodeV1> {
    match (provider_id.as_str(), integration) {
        // Codex and the providers whose hooks are scripts start through
        // their integration's launcher.
        (provider, ProviderRuntimeIntegrationV1::CommandWrapper { path })
            if provider == "codex" || dure_app::MANAGED_HOOK_PROVIDERS_V1.contains(&provider) =>
        {
            plan.arguments
                .insert(0, std::mem::replace(&mut plan.executable, path.clone()));
        }
        _ => {
            plan.arguments.splice(
                0..0,
                provider_runtime_integration_arguments(provider_id, integration)?,
            );
        }
    }
    Ok(())
}

pub fn exact_uuid_identity(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn exact_ulid_identity(value: &str) -> bool {
    value.len() == 26
        && value
            .bytes()
            .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b.to_ascii_uppercase()))
}

fn adapter(provider_id: &ProviderIdV1) -> Option<&'static NativeProviderAdapter> {
    ACTIVE_ADAPTERS
        .iter()
        .copied()
        .find(|adapter| adapter.provider_id == provider_id.as_str())
}

fn safe_cli_identity(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value.len() <= 256
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
        })
}

fn failure(code: &'static str) -> ExtensionFailureCodeV1 {
    ExtensionFailureCodeV1::new(code).expect("static provider failure code is valid")
}

/// The first version with exact cross-project lookup, and the first whose
/// --resume opens a background session that still runs, which stopping the
/// terminal doesn't stop. The execution adapter probes the version before
/// stopping the source, and from the second one looks for such a session.
pub fn native_provider_project_move_versions(
    provider_id: &ProviderIdV1,
) -> Option<([u64; 3], [u64; 3])> {
    (provider_id.as_str() == "claude").then_some(([2, 1, 223], [2, 1, 285]))
}

/// Pin the provider's logical root as well as its process cwd. Claude Code
/// 2.1.223+ searches all project directories for an exact --resume UUID:
/// https://code.claude.com/docs/en/cli-reference#cli-flags
/// Keep that identity and the ordinary recovery template; never fork or copy
/// its project history. Older CLIs may refuse cross-project resume; the move
/// journal must observe a live exact conversation at the destination to commit.
pub fn native_provider_project_move(
    provider_id: &ProviderIdV1,
    plan: &mut AgentProviderSessionLaunchPlanV1,
    directory: &std::path::Path,
) -> Result<(), ExtensionFailureCodeV1> {
    let directory = directory
        .to_str()
        .filter(|_| directory.is_absolute())
        .ok_or_else(|| failure("conversation_project_move_path_invalid"))?;
    match provider_id.as_str() {
        "codex" => {
            let flags = || ["--cd".to_owned(), directory.to_owned()];
            plan.launch.arguments.splice(0..0, flags());
            if let Some(arguments) = &mut plan.resume_arguments {
                arguments.splice(0..0, flags());
            }
        }
        "claude" => {
            // A name can resolve to another session. Only a concrete UUID may
            // cross project namespaces; the history owner preflights it too.
            if plan
                .launch
                .arguments
                .iter()
                .chain(plan.resume_arguments.iter().flatten())
                .any(|argument| {
                    [
                        "--fork-session",
                        "--continue",
                        "-c",
                        "--session-id",
                        "--resume-session-at",
                    ]
                    .iter()
                    .any(|flag| {
                        argument.as_str() == *flag
                            || argument
                                .strip_prefix(*flag)
                                .is_some_and(|suffix| suffix.starts_with('='))
                    })
                })
            {
                return Err(failure("conversation_resume_identity_invalid"));
            }
            let mut resumes = plan
                .launch
                .arguments
                .windows(2)
                .filter(|pair| pair[0] == "--resume");
            if !resumes
                .next()
                .is_some_and(|pair| exact_uuid_identity(&pair[1]))
                || resumes.next().is_some()
            {
                return Err(failure("conversation_resume_identity_invalid"));
            }
        }
        _ => return Err(failure("conversation_project_move_unsupported")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(value: &str) -> ProviderIdV1 {
        ProviderIdV1::new(value).unwrap()
    }

    #[test]
    fn one_integration_renderer_serves_every_execution_adapter() {
        let codex = ProviderRuntimeIntegrationV1::NotificationCommand {
            command: vec![
                "/fixture/managed-codex-notify.sh".into(),
                "/fixture/managed-codex-user-notify.sh".into(),
            ],
        };
        assert_eq!(
            provider_runtime_integration_arguments(&provider("codex"), &codex).unwrap(),
            [
                "-c",
                "notify=[\"/fixture/managed-codex-notify.sh\",\"/fixture/managed-codex-user-notify.sh\"]",
            ]
        );

        let claude = ProviderRuntimeIntegrationV1::SettingsFile {
            path: "/fixture/managed-claude-settings.json".into(),
        };
        assert_eq!(
            provider_runtime_integration_arguments(&provider("claude"), &claude).unwrap(),
            ["--settings", "/fixture/managed-claude-settings.json"]
        );
        assert_eq!(
            provider_runtime_integration_arguments(&provider("claude"), &codex)
                .unwrap_err()
                .as_str(),
            "provider_runtime_integration_unsupported"
        );
    }

    #[test]
    fn pi_and_kimi_compile_reviewed_launch_arguments() {
        let model = AgentSpawnModelSelectionV1::parse("reviewed-model").unwrap();
        let effort = AgentSpawnEffortSelectionV1::parse("high").unwrap();
        assert_eq!(
            native_provider_launch_plan(
                &provider("pi"),
                &ProviderPermissionModeV1::Default,
                Some(&model),
                Some(&effort),
                NativeProviderConversationReference::Exact("pi-session-1"),
            )
            .unwrap()
            .unwrap(),
            AgentProviderLaunchPlanV1 {
                executable: "pi".into(),
                arguments: [
                    "--model",
                    "reviewed-model",
                    "--thinking",
                    "high",
                    "--session",
                    "pi-session-1",
                ]
                .map(str::to_string)
                .into(),
            }
        );
        assert_eq!(
            native_provider_launch_plan(
                &provider("kimi"),
                &ProviderPermissionModeV1::SkipPermissions,
                Some(&model),
                None,
                NativeProviderConversationReference::Exact("kimi-session-1"),
            )
            .unwrap()
            .unwrap(),
            AgentProviderLaunchPlanV1 {
                executable: "kimi".into(),
                arguments: [
                    "--yolo",
                    "--model",
                    "reviewed-model",
                    "-S",
                    "kimi-session-1"
                ]
                .map(str::to_string)
                .into(),
            }
        );
    }

    #[test]
    fn a_fork_names_its_source_and_its_own_conversation_where_the_provider_takes_one() {
        const SOURCE: &str = "019f0000-0000-7000-8000-000000000001";
        const NEW: &str = "019f0000-0000-7000-8000-000000000002";
        let fork = |id: &str, source, conversation| {
            native_provider_launch_plan(
                &provider(id),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Fork {
                    source,
                    conversation,
                },
            )
            .map(|plan| plan.unwrap().arguments)
        };
        let ends_with = |id, conversation, expected: &[&str]| {
            let arguments = fork(id, SOURCE, conversation).unwrap();
            assert!(
                arguments.ends_with(&expected.iter().map(ToString::to_string).collect::<Vec<_>>()),
                "{id}: {arguments:?}"
            );
        };
        ends_with("claude", None, &["--resume", SOURCE, "--fork-session"]);
        ends_with("codex", None, &["-C", ".", "fork", SOURCE]);
        ends_with(
            "grok",
            Some(NEW),
            &["--resume", SOURCE, "--fork-session", "--session-id", NEW],
        );
        ends_with("pi", Some(NEW), &["--fork", SOURCE, "--session-id", NEW]);

        // Never a launch that would drop the history or share the source's ID.
        for (id, conversation) in [("grok", None), ("claude", Some(NEW)), ("kimi", None)] {
            assert_eq!(
                fork(id, SOURCE, conversation).unwrap_err().as_str(),
                "conversation_fork_unsupported",
                "{id}"
            );
        }
        assert_eq!(
            fork("claude", "--continue", None).unwrap_err().as_str(),
            "conversation_resume_identity_invalid"
        );
    }

    #[test]
    fn effort_level_names_the_level_a_mapped_selection_runs_at() {
        let level = |provider: &str, effort: &str| {
            native_provider_effort_level(
                &ProviderIdV1::new(provider).unwrap(),
                &AgentSpawnEffortSelectionV1::parse(effort).unwrap(),
            )
            .to_owned()
        };
        assert_eq!(level("claude", "ultracode"), "xhigh");
        assert_eq!(level("claude", "max"), "max");
        assert_eq!(level("codex", "ultracode"), "ultracode");
        assert_eq!(level("codex", "low"), "low");
    }

    #[test]
    fn a_mode_selection_contributes_its_setting_to_the_settings_document_not_argv() {
        let effort = |value: &str| AgentSpawnEffortSelectionV1::parse(value).unwrap();
        let ultracode = effort("ultracode");
        let plan = native_provider_launch_plan(
            &provider("claude"),
            &ProviderPermissionModeV1::Default,
            None,
            Some(&ultracode),
            NativeProviderConversationReference::Fresh,
        )
        .unwrap()
        .unwrap();
        assert_eq!(plan.arguments, ["--effort", "xhigh"]);
        let settings = native_provider_launch_settings(&provider("claude"), Some(&ultracode));
        assert_eq!(
            serde_json::Value::Object(settings.clone()),
            serde_json::json!({"ultracode": true})
        );
        for (provider_id, selection) in [("claude", "max"), ("codex", "ultracode"), ("pi", "high")]
        {
            assert!(
                native_provider_launch_settings(&provider(provider_id), Some(&effort(selection)))
                    .is_empty(),
                "{provider_id} {selection}"
            );
        }
        assert!(native_provider_launch_settings(&provider("claude"), None).is_empty());

        let mut document = serde_json::json!({"hooks": {"Stop": []}, "ultracode": false})
            .as_object()
            .unwrap()
            .clone();
        merge_native_provider_launch_settings(&mut document, settings);
        assert_eq!(
            serde_json::Value::Object(document),
            serde_json::json!({"hooks": {"Stop": []}, "ultracode": true})
        );
    }

    #[test]
    fn moved_account_settings_join_the_environment_the_document_already_sets() {
        let mut document = serde_json::json!({"hooks": {}, "env": {"KEPT": "1"}})
            .as_object()
            .unwrap()
            .clone();
        merge_native_provider_launch_settings(
            &mut document,
            native_provider_moved_account_settings(&provider("claude")),
        );
        assert_eq!(
            serde_json::Value::Object(document),
            serde_json::json!({
                "hooks": {},
                "env": { "KEPT": "1", "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1" },
            })
        );
        assert!(native_provider_moved_account_settings(&provider("codex")).is_empty());
    }

    #[test]
    fn unsupported_permission_and_effort_selections_fail_closed() {
        let effort = AgentSpawnEffortSelectionV1::parse("high").unwrap();
        let pi_permission = native_provider_launch_plan(
            &provider("pi"),
            &ProviderPermissionModeV1::SkipPermissions,
            None,
            None,
            NativeProviderConversationReference::Fresh,
        )
        .unwrap_err();
        assert_eq!(pi_permission.as_str(), "permission_mode_unsupported");
        let kimi_effort = native_provider_launch_plan(
            &provider("kimi"),
            &ProviderPermissionModeV1::Default,
            None,
            Some(&effort),
            NativeProviderConversationReference::Fresh,
        )
        .unwrap_err();
        assert_eq!(kimi_effort.as_str(), "effort_selection_unsupported");
    }

    #[test]
    fn app_only_permissions_do_not_register_native_launchers() {
        for id in ["charm", "kiro", "rovo-dev"] {
            assert!(
                native_provider_launch_plan(
                    &provider(id),
                    &ProviderPermissionModeV1::SkipPermissions,
                    None,
                    None,
                    NativeProviderConversationReference::Fresh,
                )
                .unwrap()
                .is_none(),
                "{id}"
            );
        }
    }

    #[test]
    fn measured_skip_flags_apply_to_fresh_and_supported_resumed_sessions() {
        for (id, flag, resume) in [
            ("continue", "--auto", None),
            ("hermes", "--yolo", Some("--resume")),
            (
                "kilocode",
                "--dangerously-skip-permissions",
                Some("--session"),
            ),
        ] {
            let plan = native_provider_session_launch_plan(
                &provider(id),
                &ProviderPermissionModeV1::SkipPermissions,
                None,
                None,
                NativeProviderConversationReference::Fresh,
                "conversation",
            )
            .unwrap()
            .unwrap();
            let mut expected = if id == "hermes" {
                vec!["chat", "--tui"]
            } else {
                vec![]
            };
            expected.push(flag);
            assert_eq!(plan.launch.arguments, expected, "{id}");
            assert_eq!(
                plan.resume_arguments,
                resume.map(|key| {
                    expected.extend([key, "conversation"]);
                    expected.into_iter().map(str::to_owned).collect()
                }),
                "{id}"
            );
        }
    }

    #[test]
    fn plan_mode_launches_only_where_the_adapter_declares_it() {
        let claude = native_provider_permission_arguments(
            &provider("claude"),
            &ProviderPermissionModeV1::Plan,
        )
        .unwrap();
        assert_eq!(claude, ["--permission-mode", "plan"]);
        for id in ["codex", "gemini", "opencode"] {
            let refused = native_provider_permission_arguments(
                &provider(id),
                &ProviderPermissionModeV1::Plan,
            )
            .unwrap_err();
            assert_eq!(refused.as_str(), "permission_mode_unsupported", "{id}");
        }
    }

    #[test]
    fn codex_launch_disables_the_interactive_startup_update_check() {
        let fresh = native_provider_launch_plan(
            &provider("codex"),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            fresh.arguments,
            ["-c", "check_for_update_on_startup=false"].map(str::to_string)
        );
    }

    #[test]
    fn codex_launch_and_resume_acknowledge_the_migration_prompt_of_a_superseded_model() {
        let model = AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap();
        let session = native_provider_session_launch_plan(
            &provider("codex"),
            &ProviderPermissionModeV1::Default,
            Some(&model),
            None,
            NativeProviderConversationReference::Fresh,
            "conversation-id",
        )
        .unwrap()
        .unwrap();
        let acknowledgement = "notice.model_migrations={\"gpt-5.6-sol\"=\"gpt-6-sol\"}";
        assert_eq!(
            session.launch.arguments,
            [
                "-c",
                "check_for_update_on_startup=false",
                "--model",
                "gpt-5.6-sol",
                "-c",
                acknowledgement,
            ]
            .map(str::to_string)
        );
        // The retained resume recipe reapplies the selection, so an account
        // switch or rehost must not wait on the prompt either.
        assert_eq!(
            session.resume_arguments.unwrap(),
            [
                "-c",
                "check_for_update_on_startup=false",
                "--model",
                "gpt-5.6-sol",
                "-c",
                acknowledgement,
                "resume",
                "conversation-id",
            ]
            .map(str::to_string)
        );
    }

    #[test]
    fn codex_launch_keeps_the_provider_prompt_for_models_without_a_known_upgrade() {
        for (provider_id, model) in [
            ("codex", "gpt-6-astra"),
            ("codex", "gpt-6-sol"),
            ("claude", "opus"),
        ] {
            let model = AgentSpawnModelSelectionV1::parse(model).unwrap();
            let plan = native_provider_launch_plan(
                &provider(provider_id),
                &ProviderPermissionModeV1::Default,
                Some(&model),
                None,
                NativeProviderConversationReference::Fresh,
            )
            .unwrap()
            .unwrap();
            assert!(
                !plan
                    .arguments
                    .iter()
                    .any(|argument| argument.starts_with("notice.model_migrations=")),
                "{provider_id} {}: {:?}",
                model.as_str(),
                plan.arguments
            );
        }
        assert_eq!(codex_model_migration_acknowledgement("gpt-6-astra"), None);
    }

    #[test]
    fn codex_superseded_model_pairs_are_valid_launch_selections() {
        for (superseded, target) in CODEX_SUPERSEDED_MODELS {
            AgentSpawnModelSelectionV1::parse(superseded).unwrap();
            AgentSpawnModelSelectionV1::parse(target).unwrap();
            assert_ne!(superseded, target);
            // The pair enters a TOML inline table verbatim.
            assert!(!superseded.contains(['"', '\\', '{', '}', '=']));
            assert!(!target.contains(['"', '\\', '{', '}', '=']));
        }
    }

    #[test]
    fn exact_uuid_providers_reject_ambiguous_ids_but_allow_recipe_placeholders() {
        let cursor = provider("cursor");
        assert!(
            native_provider_launch_plan(
                &cursor,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Exact("not-a-full-uuid"),
            )
            .is_err()
        );
        assert!(
            native_provider_launch_plan(
                &cursor,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::TemplatePlaceholder("conversation-id"),
            )
            .unwrap()
            .is_some()
        );
    }

    #[test]
    fn every_reviewed_provider_has_one_preflight_plan() {
        let ended = ADAPTERS
            .iter()
            .filter(|row| provider_shutdown_message(row.provider_id).is_some())
            .count();
        assert_eq!(reviewed_native_provider_ids().len(), ADAPTERS.len() - ended);
        for provider_id in reviewed_native_provider_ids() {
            assert!(native_provider_preflight_plan(&provider(provider_id)).is_some());
        }
        assert!(native_provider_preflight_plan(&provider("unknown")).is_none());
    }

    #[test]
    fn codex_bootstraps_its_first_turn_in_the_managed_launch() {
        assert_eq!(
            NativeProviderLaunch::Direct.prompt_target(&provider("codex"), None),
            Some(AgentProviderPromptTargetV1::LaunchArgument),
        );
        assert_eq!(
            NativeProviderLaunch::Direct.prompt_target(&provider("unknown"), None),
            None
        );
    }

    #[test]
    fn codex_launch_owns_fresh_and_exact_initial_prompts() {
        let fresh = native_provider_launch_plan_with_initial_prompt(
            &provider("codex"),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some("ship 'this' safely\nnow"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(fresh.arguments.last().unwrap(), "ship 'this' safely\nnow");

        let exact = native_provider_launch_plan_with_initial_prompt(
            &provider("codex"),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Exact("conversation-1"),
            Some("continue"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            &exact.arguments[exact.arguments.len() - 4..],
            ["resume", "conversation-1", "--", "continue"]
        );

        assert_eq!(
            native_provider_launch_plan_with_initial_prompt(
                &provider("kimi"),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Fresh,
                Some("ship it"),
            )
            .unwrap_err()
            .as_str(),
            "initial_prompt_launch_unsupported"
        );

        assert_eq!(
            native_provider_launch_plan_with_initial_prompt(
                &provider("codex"),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Fresh,
                Some(&"x".repeat(16385)),
            )
            .unwrap_err()
            .as_str(),
            "initial_prompt_invalid"
        );
    }
}
