// Declared before the modules so every command module prints through them.
macro_rules! cli_print {
    ($($argument:tt)*) => {
        crate::output::write(format_args!($($argument)*))
    };
}

macro_rules! cli_println {
    ($($argument:tt)*) => {
        crate::output::writeln(format_args!($($argument)*))
    };
}

mod attach_recovery;
#[cfg(unix)]
mod build_prune;
mod capabilities;
mod command_bridge;
mod command_bridge_executable;
mod conversation_sessions;
#[cfg(unix)]
mod doctor;
mod exact_probe_batch;
mod exited_session_cleanup;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, unix))]
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;
mod key_removal;
#[cfg(unix)]
mod left_routes;
#[cfg(unix)]
mod local_state_gc;
mod managed_attach;
mod managed_rehost_execution;
mod managed_rehost_identity;
mod managed_rehost_observation;
mod mobile_gateway;
mod output;
mod pairing;
#[cfg(unix)]
mod process_inspection;
mod remote_managed_attach;
mod resume_settings;
mod resurrection;
#[cfg(unix)]
mod route_end;
mod runtime_info;
mod runtime_status;
mod screen_read;
mod semantic_input;
mod semantic_keys;
#[cfg(unix)]
mod session_file_route;
mod session_inspection;
mod session_kill;
mod session_list;
mod session_resolution;
mod session_retirement;
mod source_control;
#[cfg(unix)]
mod ssh_route_stdio;
mod standalone_attach;
mod standalone_create;
#[cfg(unix)]
mod standalone_create_operation;
mod standalone_upgrade;
mod terminal_attach_ui;
mod terminal_mutation;
#[cfg(test)]
mod test_support;
use runtime_info::runtime_build_id;

use clap::{Parser, Subcommand};
use hmux_client::{LocalSessionCatalog, serve_catalog_census, serve_exact_discovery_lookup};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

const SESSION_INSPECTION_WORKERS: usize = 8;
const CATALOG_CENSUS_BUDGET: Duration = Duration::from_millis(1_500);
const CLI_BUILD_ID: &str = env!("HMUX_BUILD_ID");
const BUILD_PROVENANCE_TEXT: &str = concat!(
    "{\"schemaVersion\":1,\"product\":\"hmux\",\"binary\":\"hmux\",\"buildId\":\"",
    env!("HMUX_BUILD_ID"),
    "\",\"sourceCommit\":\"",
    env!("HMUX_SOURCE_COMMIT"),
    "\",\"targetTriple\":\"",
    env!("HMUX_TARGET_TRIPLE"),
    "\"}"
);
#[used]
#[cfg_attr(target_os = "linux", unsafe(link_section = ".hmux.build"))]
static BUILD_PROVENANCE: [u8; BUILD_PROVENANCE_TEXT.len()] =
    string_bytes::<{ BUILD_PROVENANCE_TEXT.len() }>(BUILD_PROVENANCE_TEXT);

const fn string_bytes<const LENGTH: usize>(value: &str) -> [u8; LENGTH] {
    let source = value.as_bytes();
    let mut result = [0_u8; LENGTH];
    let mut index = 0;
    while index < LENGTH {
        result[index] = source[index];
        index += 1;
    }
    result
}

#[derive(Debug, Parser)]
#[command(
    name = "hmux",
    version,
    about = "Attach to and inspect Hmux sessions",
    long_about = None
)]
struct Cli {
    /// Read manifests from this discovery root.
    #[arg(long, global = true, value_name = "PATH")]
    discovery_root: Option<PathBuf>,

    /// Emit stable machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print stable CLI capability identifiers for automation.
    Capabilities,

    /// Inspect the app-independent terminal backend runtime.
    Runtime {
        #[command(subcommand)]
        command: runtime_status::RuntimeCommand,
    },

    /// Start a detached standalone shell or command.
    New(standalone_create::NewArgs),

    /// List locally discoverable Hmux sessions.
    #[command(alias = "list")]
    Ls(session_list::ListArgs),

    /// Preview or apply bounded cleanup of retired or abandoned local state.
    #[cfg(unix)]
    Gc(local_state_gc::GcArgs),

    /// Preview or remove the Hmux builds installed in a store.
    #[cfg(unix)]
    Builds {
        #[command(subcommand)]
        command: build_prune::BuildsCommand,
    },

    /// Inspect local session liveness and cleanup candidates without mutation.
    #[cfg(unix)]
    Doctor(doctor::DoctorArgs),

    /// Inspect one exact local OS process generation without signaling it.
    #[cfg(unix)]
    Process {
        #[command(subcommand)]
        command: process_inspection::ProcessInspectionCommand,
    },

    /// Attach to a standalone session.
    #[command(aliases = ["a", "at", "attach-session"])]
    Attach(standalone_attach::AttachArgs),

    /// Attach to one exact managed session through the runtime authorization broker.
    #[command(name = "managed-attach")]
    ManagedAttach(managed_attach::ManagedAttachArgs),

    /// Attach to one exact managed session through a no-PTY SSH frame relay.
    #[command(name = "remote-managed-attach")]
    RemoteManagedAttach(remote_managed_attach::RemoteManagedAttachArgs),

    /// Carry one OpenSSH connection over an SSH config alias's route, as its
    /// ProxyCommand.
    #[cfg(unix)]
    #[command(name = "ssh-route-stdio")]
    SshRouteStdio(ssh_route_stdio::SshRouteStdioArgs),

    /// Print the current canonical screen.
    Screen(screen_read::ScreenArgs),

    /// Send keys without opening an interactive client.
    #[command(name = "send-keys", alias = "send")]
    SendKeys(terminal_mutation::SendKeysArgs),

    /// Send semantic command text and an optional submit key.
    #[command(name = "command-input")]
    AutomationInput(semantic_input::CommandInputArgs),

    /// Apply one exact terminal geometry without opening an interactive client.
    Resize(terminal_mutation::ResizeArgs),

    /// Print recent visible terminal lines.
    Read(screen_read::ReadArgs),

    /// Terminate one exact local session's provider.
    Kill(session_kill::KillArgs),

    /// Rehost one exact managed provider without depending on a Dure app process.
    #[command(name = "managed-rehost")]
    ManagedRehost(managed_rehost_execution::ManagedRehostArgs),

    /// Continue an existing journaled rehost; never admit a fresh operation.
    #[command(name = "managed-rehost-reconcile")]
    ManagedRehostReconcile(managed_rehost_execution::ManagedRehostOperationArgs),

    /// Start or replay a same-conversation rehost of one exact original source.
    #[command(name = "managed-rehost-start")]
    ManagedRehostStart(managed_rehost_execution::ManagedRehostStartArgs),

    /// Resolve a retired managed source to its latest durable generation.
    #[command(name = "managed-rehost-resolve")]
    ManagedRehostResolve(managed_rehost_observation::ManagedRehostResolveArgs),

    /// Recreate a saved standalone session after reboot or exit.
    Restore(standalone_create::RestoreArgs),

    /// Restart a healthy standalone session on another Hmux runtime build.
    Upgrade(standalone_upgrade::UpgradeArgs),

    /// Show the Hmux session hosting the current shell.
    Current,

    /// Bridge one local session onto stdio for an SSH-invoked remote client.
    ///
    /// Intended as an `authorized_keys` forced command, which is why it takes no
    /// required arguments: sshd replaces the client's argv with the pinned line,
    /// so anything a phone must be able to ask for travels on the stream.
    /// `command="\"$HOME/.local/bin/hmux\" mobile-gateway",restrict` is the shape
    /// `hmux pair` installs; adding `--session <id>` narrows the same key to one
    /// session.
    ///
    /// The path is absolute because the forced command is not always what runs.
    /// A host that authenticates the connection some other way — Tailscale SSH
    /// serves the session itself and never opens `authorized_keys` — executes
    /// the client's own string instead, and `~/.local/bin` is not on a
    /// non-interactive `PATH`. Both sides therefore send the same absolute
    /// invocation; see `hmux_client::gateway_invocation`.
    MobileGateway(mobile_gateway::MobileGatewayArgs),

    /// Launch a provider in a managed Host from a Dure-scoped command bridge.
    #[command(name = "command-bridge", hide = true)]
    ProviderBridge(command_bridge::CommandBridgeArgs),

    /// Resolve one exact discovery manifest for a bounded parent process.
    #[command(name = "internal-exact-discovery-lookup", hide = true)]
    ExactDiscoveryLookup,

    /// Enumerate local discovery for a bounded parent process.
    #[command(name = "internal-discovery-census", hide = true)]
    DiscoveryCensus,

    /// Say what model and effort a conversation goes on with, for its restart.
    #[command(name = hmux_client::resume_launch::RESUME_SETTINGS_SUBCOMMAND, hide = true)]
    ResumeSettings(resume_settings::ResumeSettingsArgs),

    /// Create or replay one journaled standalone session operation.
    #[cfg(unix)]
    #[command(name = "internal-standalone-create-operation", hide = true)]
    StandaloneCreateOperation,

    /// Pair a phone with this laptop and every SSH host it has configured.
    ///
    /// The laptop is on the path once, at the desk. Afterwards the phone
    /// reaches each server directly and the laptop can be closed.
    Pair {
        #[command(subcommand)]
        command: pairing::PairCommand,
    },

    /// Inspect Hmux sessions.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
}

#[derive(Debug, Subcommand)]
enum SessionCommand {
    /// Route staged files into the exact session's foreground SSH filesystem.
    #[cfg(unix)]
    RouteFiles(session_file_route::RouteFilesArgs),

    /// List locally discoverable Hmux sessions.
    #[command(alias = "ls")]
    List(session_list::ListArgs),

    /// Show one exact Hmux session descriptor.
    Show {
        #[command(flatten)]
        target: session_inspection::ExactSessionArgs,
        /// Check the first prompt held for this terminal epoch.
        #[arg(long, value_name = "EPOCH", requires = "workspace")]
        first_prompt: Option<String>,
    },

    /// Say which sessions run, or last ran, one exact provider conversation.
    Conversation(conversation_sessions::ConversationSessionsArgs),

    /// Perform one bounded observer handshake without opening a terminal.
    Probe(session_inspection::ExactSessionArgs),

    /// Probe a bounded JSON batch of exact workspace/session identities.
    ///
    /// This command never enumerates the local catalog, so unrelated discovery
    /// entries cannot delay a requested target. Each target receives an
    /// alive/dead/unknown receipt under one shared deadline.
    ProbeBatch(exact_probe_batch::SessionProbeBatchArgs),

    /// Read one bounded canonical snapshot without opening a terminal.
    Snapshot(session_inspection::ExactSessionArgs),

    /// Preview or apply generation-fenced archival of exited sessions.
    CleanupExited(exited_session_cleanup::CleanupExitedArgs),

    /// Inspect or exercise one standalone session's retirement contract.
    Retirement {
        #[command(subcommand)]
        command: session_retirement::SessionRetirementCommand,
    },
}

#[derive(Debug)]
struct CliError(String);

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for CliError {}

fn main() {
    std::hint::black_box(&BUILD_PROVENANCE);
    if let Err(error) = run(Cli::parse()) {
        if output::is_broken_pipe(error.as_ref()) {
            return;
        }
        eprintln!("hmux: error: {error}");
        std::process::exit(1);
    }
}

/// Dispatches every command once, handing each handler only the authority it
/// reads. Pairing, the capability probe, process inspection and the census
/// worker never open a manifest; managed attach owns discovery through its
/// authorization broker and remote attach owns none; runtime status reports an
/// unusable discovery root instead of failing on it. Every other command runs
/// against the local catalog, resolved before the handler starts.
fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let Cli {
        discovery_root,
        json,
        command,
    } = cli;
    let catalog = || match &discovery_root {
        Some(root) => Ok(LocalSessionCatalog::new(root.clone())),
        None => LocalSessionCatalog::from_environment(),
    };
    match command {
        Command::Capabilities => capabilities::print(json),
        Command::Pair { command } => pairing::execute(command, json),
        Command::DiscoveryCensus => {
            let _ = hmux_local_platform::parent_process::exit_with();
            Ok(serve_catalog_census(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
            )?)
        }
        Command::ManagedAttach(args) => managed_attach::execute(args, discovery_root.as_deref()),
        Command::RemoteManagedAttach(args) => remote_managed_attach::execute(args),
        #[cfg(unix)]
        Command::SshRouteStdio(args) => ssh_route_stdio::execute(args),
        Command::Runtime { command } => runtime_status::execute(command, catalog(), json),
        Command::ExactDiscoveryLookup => {
            let _ = hmux_local_platform::parent_process::exit_with();
            Ok(serve_exact_discovery_lookup(
                &catalog()?,
                std::io::stdin().lock(),
                std::io::stdout().lock(),
            )?)
        }
        Command::ResumeSettings(args) => {
            resume_settings::execute(&args, catalog()?.discovery_root())
        }
        #[cfg(unix)]
        Command::StandaloneCreateOperation => Ok(standalone_create_operation::serve(
            &catalog()?,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        )?),
        #[cfg(unix)]
        Command::Doctor(args) => doctor::execute(args, &catalog()?, json),
        #[cfg(unix)]
        Command::Gc(args) => local_state_gc::execute(args, &catalog()?, json),
        #[cfg(unix)]
        Command::Builds { command } => build_prune::execute(command, &catalog()?, json),
        #[cfg(unix)]
        Command::Process { command } => process_inspection::execute(command, json),
        Command::New(args) => {
            // `new` reads no manifest, but the session it starts registers in
            // local discovery, so a root this CLI could not list is refused
            // before anything starts.
            catalog()?;
            standalone_create::new(args, discovery_root.as_deref(), json)
        }
        Command::Ls(args) => session_list::execute(args, &catalog()?, json),
        Command::Session { command } => execute_session_command(command, &catalog()?, json),
        Command::Current => session_inspection::current(&catalog()?, json),
        Command::MobileGateway(args) => mobile_gateway::execute(args, &catalog()?),
        Command::ProviderBridge(args) => command_bridge::execute(args, &catalog()?),
        Command::Attach(args) => standalone_attach::execute(args, &catalog()?, json),
        Command::Screen(args) => screen_read::screen(args, &catalog()?, json),
        Command::SendKeys(args) => terminal_mutation::send_keys(args, &catalog()?, json),
        Command::AutomationInput(args) => semantic_input::execute(args, &catalog()?, json),
        Command::Resize(args) => terminal_mutation::resize(args, &catalog()?, json),
        Command::Read(args) => screen_read::read(args, &catalog()?, json),
        Command::Kill(args) => session_kill::execute(args, &catalog()?, json),
        Command::ManagedRehost(args) => managed_rehost_execution::rehost(args, &catalog()?, json),
        Command::ManagedRehostReconcile(args) => {
            managed_rehost_execution::reconcile(args, &catalog()?, json)
        }
        Command::ManagedRehostStart(args) => {
            managed_rehost_execution::start(args, &catalog()?, json)
        }
        Command::ManagedRehostResolve(args) => {
            managed_rehost_observation::execute(args, &catalog()?, json)
        }
        Command::Restore(args) => standalone_create::restore(args, &catalog()?, json),
        Command::Upgrade(args) => standalone_upgrade::run(args, &catalog()?, json),
    }
}

fn execute_session_command(
    command: SessionCommand,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        #[cfg(unix)]
        SessionCommand::RouteFiles(args) => session_file_route::execute(args, catalog),
        SessionCommand::List(args) => session_list::execute(args, catalog, json),
        SessionCommand::Show {
            target,
            first_prompt,
        } => match first_prompt {
            Some(epoch) => semantic_input::report_prompt(
                catalog,
                &target.session_id,
                target.workspace.as_deref().unwrap_or_default(),
                &epoch,
                None,
                json,
            ),
            None => session_inspection::show(target, catalog, json),
        },
        SessionCommand::Conversation(args) => conversation_sessions::execute(args, catalog, json),
        SessionCommand::Probe(args) => session_inspection::probe(args, catalog, json),
        SessionCommand::ProbeBatch(args) => exact_probe_batch::execute(args, catalog, json),
        SessionCommand::Snapshot(args) => session_inspection::snapshot(args, catalog),
        SessionCommand::CleanupExited(args) => exited_session_cleanup::execute(args, catalog, json),
        SessionCommand::Retirement { command } => {
            session_retirement::execute(command, catalog, json)
        }
    }
}

/// Returns this CLI process's own executable path, resolving symlinks so
/// helper processes and sibling `hmux-runtime` lookups stay pinned to this
/// build even on macOS where `std::env::current_exe()` keeps an invoking
/// symlink such as `~/.local/bin/hmux` (which follows `current`).
///
/// Falls back to the unresolved path if canonicalizing fails (for example,
/// when the binary was replaced or removed while this process kept running).
pub(crate) fn current_hmux_executable() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(resolve_current_executable)
}

fn resolve_current_executable(executable: PathBuf) -> PathBuf {
    std::fs::canonicalize(&executable).unwrap_or(executable)
}

pub(crate) fn resolve_runtime_executable(configured: Option<PathBuf>) -> Result<PathBuf, CliError> {
    resolve_runtime_executable_from(
        configured,
        std::env::var_os("HMUX_RUNTIME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        std::env::var_os("HEBBIAN_HMUX_RUNTIME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        current_hmux_executable().ok(),
    )
}

fn resolve_runtime_executable_from(
    configured: Option<PathBuf>,
    hmux_runtime_env: Option<PathBuf>,
    hebbian_runtime_env: Option<PathBuf>,
    current_exe: Option<PathBuf>,
) -> Result<PathBuf, CliError> {
    let candidates = configured
        .into_iter()
        .chain(hmux_runtime_env)
        .chain(hebbian_runtime_env)
        .chain(
            current_exe
                .map(resolve_current_executable)
                .and_then(|path| path.parent().map(|parent| parent.join("hmux-runtime"))),
        )
        // No fallback to `~/.local/share/hmux/current` or `~/.local/bin`: every
        // installed `hmux` ships beside the runtime of its own build, and a
        // runtime found elsewhere can be a different build. Sessions created
        // through it would run a Host this CLI was never built against.
        .chain([
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/hmux-runtime"),
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release/hmux-runtime"),
        ]);
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(CliError(
        "hmux-runtime was not found; build the workspace or set HMUX_RUNTIME".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grouped_show_with_global_flags_after_subcommands() {
        let cli = Cli::try_parse_from([
            "hmux",
            "session",
            "show",
            "session-1",
            "--workspace",
            "workspace-1",
            "--json",
            "--discovery-root",
            "/tmp/hmux",
        ])
        .unwrap();
        assert!(cli.json);
        assert_eq!(cli.discovery_root, Some(PathBuf::from("/tmp/hmux")));
    }

    #[test]
    fn parses_current_with_json_after_subcommand() {
        let cli = Cli::try_parse_from(["hmux", "current", "--json"]).unwrap();
        assert!(matches!(cli.command, Command::Current));
        assert!(cli.json);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_current_executable_follows_symlinks_and_keeps_unresolved_missing_path() {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir().unwrap();
        let build_bin = fixture.path().join("versions/build-1/bin");
        let local_bin = fixture.path().join("local-bin");
        std::fs::create_dir_all(&build_bin).unwrap();
        std::fs::create_dir_all(&local_bin).unwrap();
        let real_hmux = build_bin.join("hmux");
        std::fs::write(&real_hmux, b"hmux-v1").unwrap();
        let link = local_bin.join("hmux");
        symlink(&real_hmux, &link).unwrap();

        assert_eq!(
            resolve_current_executable(link),
            std::fs::canonicalize(&real_hmux).unwrap()
        );

        let missing = fixture.path().join("removed/hmux");
        assert_eq!(resolve_current_executable(missing.clone()), missing);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_runtime_executable_uses_symlink_targets_own_build_not_current_dir() {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir().unwrap();
        let build_1 = fixture.path().join("versions/build-1/bin");
        let build_2 = fixture.path().join("versions/build-2/bin");
        let local_bin = fixture.path().join("local-bin");
        std::fs::create_dir_all(&build_1).unwrap();
        std::fs::create_dir_all(&build_2).unwrap();
        std::fs::create_dir_all(&local_bin).unwrap();
        let hmux_1 = build_1.join("hmux");
        let runtime_1 = build_1.join("hmux-runtime");
        let runtime_2 = build_2.join("hmux-runtime");
        std::fs::write(&hmux_1, b"hmux-v1").unwrap();
        std::fs::write(&runtime_1, b"runtime-v1").unwrap();
        std::fs::write(&runtime_2, b"runtime-v2").unwrap();

        // Simulate macOS where `current_exe()` returns the invoking symlink
        // `~/.local/bin/hmux` while `~/.local/bin/hmux-runtime` already points
        // at a newer build via `current`.
        let bin_hmux = local_bin.join("hmux");
        let bin_runtime = local_bin.join("hmux-runtime");
        symlink(&hmux_1, &bin_hmux).unwrap();
        symlink(&runtime_2, &bin_runtime).unwrap();

        let resolved = resolve_runtime_executable_from(None, None, None, Some(bin_hmux)).unwrap();
        assert_eq!(resolved, std::fs::canonicalize(&runtime_1).unwrap());
    }
}
