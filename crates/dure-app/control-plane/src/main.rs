use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use dure_control_plane::{
    ActivateStagedOptions, AwaitGenerationStoppedOptions, ClaudeStructuredRuntimeOptions,
    EndPreviousBackendOptions, GatewayOptions, HubLaunch, LAUNCH_REASON_ENVIRONMENT,
    PreviousBackendOptions, ServeOptions, activate_staged, await_generation_stopped, backend_log,
    codex_connection_driver, control_plane_identity, decode_gateway_socket_hex,
    end_previous_backend, gateway, managed_rehost_preflight, preflight, previous_backend,
    provider_runtime_integration_status, release_use, serve,
};
use hmux_local_platform::user_scope;

enum Command {
    /// The `hmux-runtime` to report to, where the hook names it itself.
    ManagedClaudeHook(Option<PathBuf>),
    McpStdioRelay(Vec<String>),
    McpMemoryRelay(Vec<String>),
    ActivateStaged(ActivateStagedOptions),
    AwaitGenerationStopped(AwaitGenerationStoppedOptions),
    PreviousBackend(PreviousBackendOptions),
    EndPreviousBackend(EndPreviousBackendOptions),
    AcpConnectionDriver(Vec<String>),
    CodexConnectionDriver(Vec<String>),
    CodexNativeDriver(Vec<String>),
    PiConnectionDriver(Vec<String>),
    Gateway(GatewayOptions),
    Identity,
    ProviderIntegrationStatus {
        home: PathBuf,
        providers: Vec<String>,
    },
    ManagedRehostPreflight {
        discovery_root: Option<PathBuf>,
        workspace_id: String,
        session_id: String,
        conversation_id: Option<String>,
    },
    ReleaseUse,
    Preflight(ServeOptions),
    Serve(ServeOptions, HubLaunch),
}

fn usage() -> ! {
    eprintln!(
        "usage: dure-control-plane identity\n       dure-control-plane provider-integration-status --home <DURE_HOME> --provider <ID> [--provider <ID>...]\n       dure-control-plane managed-rehost-preflight --session <SESSION_ID> --workspace <WORKSPACE_ID> [--conversation <ID>] [--hmux-discovery-root <PATH>]\n       dure-control-plane release-use < <REQUEST_JSON>\n       dure-control-plane preflight --home <DURE_HOME> --hmux-bin <PATH> --hmux-runtime-bin <PATH> --hmux-discovery-root <PATH> [--claude-node-bin <PATH> --claude-host-entrypoint <PATH> --claude-relay-bin <PATH> --claude-runtime-root <PATH>]\n       dure-control-plane serve --home <DURE_HOME> [--launch-executable <PATH>] --hmux-bin <PATH> --hmux-runtime-bin <PATH> --hmux-discovery-root <PATH> [--claude-node-bin <PATH> --claude-host-entrypoint <PATH> --claude-relay-bin <PATH> --claude-runtime-root <PATH>] [--expected-generation <GENERATION>] [--activation-source-generation <GENERATION>] [--staged]\n       dure-control-plane activate-staged --home <DURE_HOME> --source-generation <GENERATION> --target-generation <GENERATION> [--require-source-stopped]\n       dure-control-plane await-generation-stopped --home <DURE_HOME> --generation <GENERATION> --timeout-ms <MS>\n       dure-control-plane previous-backend --home <DURE_HOME>\n       dure-control-plane end-previous-backend --home <DURE_HOME> --process <PROCESS>\n       dure-control-plane gateway --socket-hex <HEX> --expected-generation <GENERATION>\n       dure-control-plane codex-connection-driver --endpoint <PATH> --upstream <PATH> -- <CODEX> app-server --listen unix://<PATH>\n       dure-control-plane codex-native-driver --runtime <PATH> -- <CODEX> [ARGS...]\n       dure-control-plane pi-connection-driver [--agent <AGENT_ID>] --endpoint <PATH> -- <PI> --mode rpc\n       dure-control-plane acp-connection-driver [--allow edits|everything] [--account <PROVIDER>] [--secret <VARIABLE>] [--agent <AGENT_ID>] --endpoint <PATH> -- <AGENT> [ARGS...]"
    );
    eprintln!(
        "       dure-control-plane mcp-stdio-relay --node <PATH> --worker <PATH> --catalogue <PATH> --receipt-json <JSON> [--idle-ms <MS>]"
    );
    eprintln!(
        "       dure-control-plane mcp-stdio-relay --launch-env <VAR> [--fallback-env <VAR> [--fallback-unless-path <PATH>]] [--retired-env <VAR>...] [--marker-env <VAR>...]"
    );
    eprintln!(
        "       dure-control-plane mcp-memory-relay --node <PATH> --worker <PATH> --memory-file <PATH> [--idle-ms <MS>]"
    );
    std::process::exit(2);
}

fn parse_args() -> Command {
    let mut arguments = std::env::args().skip(1);
    let command = arguments.next().unwrap_or_else(|| usage());
    #[cfg(all(windows, not(test)))]
    if command == "windows-cli-path" {
        use hebbian_bounded_process::person_launch::update_cli_path;

        // A one-shot call from the app's bundled Node, before any server starts.
        let install = match arguments.next().as_deref() {
            Some("install") => true,
            Some("remove") => false,
            _ => usage(),
        };
        let home = arguments.next().unwrap_or_else(|| usage());
        if arguments.next().is_some() {
            usage();
        }
        if let Err(error) = update_cli_path(&home, install) {
            eprintln!("dure-control-plane: could not update the user PATH: {error}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    #[cfg(windows)]
    if command == dure_control_plane::SEND_CTRL_C {
        // Ends at once: it only joins another program's console to send it.
        let process = arguments.next().and_then(|id| id.parse().ok());
        let (Some(process), None) = (process, arguments.next()) else {
            usage();
        };
        let sent = hebbian_bounded_process::console_interrupt::send_ctrl_c(process);
        std::process::exit(i32::from(sent.is_err()));
    }
    if command == "managed-claude-hook" {
        let runtime = match (arguments.next(), arguments.next(), arguments.next()) {
            (None, ..) => None,
            (Some(option), Some(path), None) if option == "--hmux-runtime" => Some(path.into()),
            _ => usage(),
        };
        return Command::ManagedClaudeHook(runtime);
    }
    if command == "identity" {
        if arguments.next().is_some() {
            usage();
        }
        return Command::Identity;
    }
    if command == "release-use" {
        if arguments.next().is_some() {
            usage();
        }
        return Command::ReleaseUse;
    }
    if command == "provider-integration-status" {
        let mut home = None;
        let mut providers = Vec::new();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--home" => home = arguments.next().map(PathBuf::from),
                "--provider" => providers.push(arguments.next().unwrap_or_else(|| usage())),
                _ => usage(),
            }
        }
        if providers.is_empty() {
            usage();
        }
        return Command::ProviderIntegrationStatus {
            home: home.unwrap_or_else(|| usage()),
            providers,
        };
    }
    if command == "managed-rehost-preflight" {
        let (mut discovery_root, mut workspace_id, mut session_id) = (None, None, None);
        let mut conversation_id = None;
        while let Some(argument) = arguments.next() {
            let value = arguments.next().unwrap_or_else(|| usage());
            match argument.as_str() {
                "--conversation" => conversation_id = Some(value),
                "--hmux-discovery-root" => discovery_root = Some(PathBuf::from(value)),
                "--workspace" => workspace_id = Some(value),
                "--session" => session_id = Some(value),
                _ => usage(),
            }
        }
        return Command::ManagedRehostPreflight {
            discovery_root,
            workspace_id: workspace_id.unwrap_or_else(|| usage()),
            session_id: session_id.unwrap_or_else(|| usage()),
            conversation_id,
        };
    }
    #[cfg(windows)]
    if command == dure_provider_adapter::managed_environment::WINDOWS_LAUNCH_COMMAND {
        // Nothing else of this program is needed beside an agent, so none of it
        // is started. An agent that can't start says why in its terminal.
        let arguments: Vec<_> = arguments.collect();
        std::process::exit(match dure_control_plane::managed_launch(&arguments) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("dure-control-plane: the agent did not start: {error}");
                1
            }
        });
    }
    if command == "mcp-stdio-relay" {
        return Command::McpStdioRelay(arguments.collect());
    }
    if command == "mcp-memory-relay" {
        return Command::McpMemoryRelay(arguments.collect());
    }
    if command == "acp-connection-driver" {
        return Command::AcpConnectionDriver(arguments.collect());
    }
    if command == "codex-connection-driver" {
        return Command::CodexConnectionDriver(arguments.collect());
    }
    if command == "codex-native-driver" {
        return Command::CodexNativeDriver(arguments.collect());
    }
    if command == "pi-connection-driver" {
        return Command::PiConnectionDriver(arguments.collect());
    }
    if command == "activate-staged" {
        let mut home = None;
        let mut source_generation = None;
        let mut target_generation = None;
        let mut require_source_stopped = false;
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--home" => home = arguments.next().map(PathBuf::from),
                "--source-generation" => source_generation = arguments.next(),
                "--target-generation" => target_generation = arguments.next(),
                "--require-source-stopped" => require_source_stopped = true,
                _ => usage(),
            }
        }
        return Command::ActivateStaged(ActivateStagedOptions {
            home: home.unwrap_or_else(|| usage()),
            source_generation: source_generation.unwrap_or_else(|| usage()),
            target_generation: target_generation.unwrap_or_else(|| usage()),
            require_source_stopped,
        });
    }
    if command == "await-generation-stopped" {
        let mut home = None;
        let mut generation = None;
        let mut timeout = None;
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--home" => home = arguments.next().map(PathBuf::from),
                "--generation" => generation = arguments.next(),
                "--timeout-ms" => {
                    timeout = arguments
                        .next()
                        .and_then(|value| value.parse().ok())
                        .map(Duration::from_millis);
                }
                _ => usage(),
            }
        }
        return Command::AwaitGenerationStopped(AwaitGenerationStoppedOptions {
            home: home.unwrap_or_else(|| usage()),
            generation: generation.unwrap_or_else(|| usage()),
            timeout: timeout.unwrap_or_else(|| usage()),
        });
    }
    if matches!(
        command.as_str(),
        "previous-backend" | "end-previous-backend"
    ) {
        let (mut home, mut process) = (None, None);
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--home" => home = arguments.next().map(PathBuf::from),
                "--process" if command == "end-previous-backend" => process = arguments.next(),
                _ => usage(),
            }
        }
        let home = home.unwrap_or_else(|| usage());
        return if command == "previous-backend" {
            Command::PreviousBackend(PreviousBackendOptions { home })
        } else {
            Command::EndPreviousBackend(EndPreviousBackendOptions {
                home,
                process: process.unwrap_or_else(|| usage()),
            })
        };
    }
    if matches!(command.as_str(), "gateway" | "server-once" | "server-apps") {
        let mut socket_hex = None;
        let mut expected_generation = None;
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--socket-hex" => socket_hex = arguments.next(),
                "--expected-generation" => expected_generation = arguments.next(),
                _ => usage(),
            }
        }
        return Command::Gateway(GatewayOptions {
            server_once: command == "server-once",
            server_apps: command == "server-apps",
            socket_path: decode_gateway_socket_hex(&socket_hex.unwrap_or_else(|| usage()))
                .unwrap_or_else(|_| usage()),
            expected_generation: expected_generation.unwrap_or_else(|| usage()),
        });
    }
    if !matches!(command.as_str(), "preflight" | "serve") {
        usage();
    }
    let mut home = None;
    let mut hmux_bin = None;
    let mut hmux_runtime_bin = None;
    let mut hmux_discovery_root = None;
    let mut claude_node_bin = None;
    let mut claude_host_entrypoint = None;
    let mut claude_relay_bin = None;
    let mut claude_runtime_root = None;
    let mut launch_executable = None;
    let mut expected_generation = None;
    let mut activation_source_generation = None;
    let mut staged = false;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--home" => home = arguments.next().map(PathBuf::from),
            "--hmux-bin" => hmux_bin = arguments.next().map(PathBuf::from),
            "--hmux-runtime-bin" => hmux_runtime_bin = arguments.next().map(PathBuf::from),
            "--hmux-discovery-root" => hmux_discovery_root = arguments.next().map(PathBuf::from),
            "--claude-node-bin" => claude_node_bin = arguments.next().map(PathBuf::from),
            "--claude-host-entrypoint" => {
                claude_host_entrypoint = arguments.next().map(PathBuf::from)
            }
            "--claude-relay-bin" => claude_relay_bin = arguments.next().map(PathBuf::from),
            "--claude-runtime-root" => claude_runtime_root = arguments.next().map(PathBuf::from),
            "--launch-executable" if command == "serve" => {
                launch_executable = arguments.next().map(PathBuf::from)
            }
            "--expected-generation" => expected_generation = arguments.next(),
            "--activation-source-generation" if command == "serve" => {
                activation_source_generation = arguments.next()
            }
            "--staged" if command == "serve" => staged = true,
            _ => usage(),
        }
    }
    let claude_structured_runtime = match (
        claude_node_bin,
        claude_host_entrypoint,
        claude_relay_bin,
        claude_runtime_root,
    ) {
        (None, None, None, None) => None,
        (Some(node_bin), Some(host_entrypoint), Some(relay_bin), Some(runtime_root)) => {
            Some(ClaudeStructuredRuntimeOptions {
                node_bin,
                host_entrypoint,
                relay_bin,
                runtime_root,
            })
        }
        _ => usage(),
    };
    let options = ServeOptions {
        home: home.unwrap_or_else(|| usage()),
        hmux_bin: hmux_bin.unwrap_or_else(|| usage()),
        hmux_runtime_bin: hmux_runtime_bin.unwrap_or_else(|| usage()),
        hmux_discovery_root: hmux_discovery_root.unwrap_or_else(|| usage()),
        claude_structured_runtime,
        launch_executable,
        expected_generation,
        activation_source_generation,
        staged,
        person_home: std::env::var_os(dure_control_plane::person_home::VARIABLE)
            .filter(|home| !home.is_empty())
            .map(PathBuf::from),
    };
    if command == "preflight" {
        Command::Preflight(options)
    } else {
        // A backend moves into its own scope of the user's systemd before
        // anything else: from a login of a user who lingers, so it outlives
        // that login (#1429), and from any unit of the user's systemd, such as
        // its boot service or an agent's scope whose `dure` call started it,
        // so a shutdown ends it with SIGTERM, which its run record keeps, and
        // systemd-oomd never ends it with an agent (#1430). The move runs this
        // process again in place, with the same arguments and environment;
        // when the user's systemd gives no scope, the backend stays where it
        // is.
        // SAFETY: arguments are parsed before the runtime starts any thread.
        if let Err(error) = unsafe { user_scope::rerun_in_own_scope() } {
            backend_log::record_once_open(backend_log::event::shares_its_callers_scope(
                error.raw_os_error().map(backend_log::event::SystemCode),
            ));
        }
        #[cfg(target_os = "macos")]
        // Move `serve` under Dure's unchanging signed session starter on macOS
        // so the backend, its Chats, and sessions started while Dure is closed
        // keep Dure's permissions across app restarts (#4060).
        // SAFETY: arguments are parsed before the runtime starts any thread.
        if let Some(fallback) =
            unsafe { dure_control_plane::macos_starter_launch::rerun_via_starter() }
        {
            backend_log::record_once_open(backend_log::event::ran_without_starter(
                fallback.step,
                fallback.code,
                fallback.elapsed,
            ));
        }
        let launch = HubLaunch::observed(std::env::var(LAUNCH_REASON_ENVIRONMENT).ok().as_deref());
        // SAFETY: arguments are parsed before the runtime starts any thread.
        // The reason describes this launch only; processes the hub starts must
        // not inherit it.
        unsafe { std::env::remove_var(LAUNCH_REASON_ENVIRONMENT) };
        Command::Serve(options, launch)
    }
}

async fn execute(command: Command) -> Result<(), dure_control_plane::ControlPlaneError> {
    match command {
        Command::McpMemoryRelay(arguments) => {
            dure_control_plane::mcp_stdio_relay::memory::run_from_arguments(arguments.into_iter())
                .await
                .map_err(|error| dure_control_plane::ControlPlaneError::Message(error.to_string()))
        }
        Command::McpStdioRelay(arguments) => {
            dure_control_plane::mcp_stdio_relay::run_from_arguments(arguments.into_iter())
                .await
                .map_err(|error| dure_control_plane::ControlPlaneError::Message(error.to_string()))
        }
        Command::ManagedClaudeHook(runtime) => {
            dure_control_plane::managed_claude_hook::run(runtime)
                .await
                .map_err(|error| {
                    dure_control_plane::ControlPlaneError::Message(error.code().into())
                })
        }
        Command::ActivateStaged(options) => activate_staged(options).map(|_| ()),
        Command::AwaitGenerationStopped(options) => await_generation_stopped(options),
        Command::PreviousBackend(options) => {
            let previous = previous_backend(options).await?;
            println!(
                "{}",
                serde_json::to_string(&previous).expect("a previous backend is serializable")
            );
            Ok(())
        }
        Command::EndPreviousBackend(options) => {
            let outcome = end_previous_backend(options, |stage| {
                // The end goes on when whoever asked for it went away.
                let _ = writeln!(
                    std::io::stderr(),
                    "{}",
                    serde_json::json!({ "schemaVersion": 1, "stage": stage })
                );
            })
            .await?;
            println!(
                "{}",
                serde_json::to_string(&outcome).expect("an end outcome is serializable")
            );
            Ok(())
        }
        Command::CodexConnectionDriver(arguments) => {
            codex_connection_driver::run_from_arguments(arguments.into_iter().map(Into::into))
                .await
                .map_err(|error| dure_control_plane::ControlPlaneError::Message(error.to_string()))
        }
        Command::CodexNativeDriver(arguments) => {
            codex_connection_driver::native::run_from_arguments(
                arguments.into_iter().map(Into::into),
            )
            .await
            .map_err(|error| dure_control_plane::ControlPlaneError::Message(error.to_string()))
        }
        Command::AcpConnectionDriver(arguments) => {
            dure_control_plane::acp_connection_driver::run_from_arguments(
                arguments.into_iter().map(Into::into),
            )
            .await
            .map_err(|error| dure_control_plane::ControlPlaneError::Message(error.to_string()))
        }
        Command::PiConnectionDriver(arguments) => {
            dure_control_plane::pi_connection_driver::run_from_arguments(
                arguments.into_iter().map(Into::into),
            )
            .await
            .map_err(|error| dure_control_plane::ControlPlaneError::Message(error.to_string()))
        }
        Command::Gateway(options) => gateway(options).await,
        Command::Identity => {
            println!(
                "{}",
                serde_json::to_string(&control_plane_identity())
                    .expect("control-plane identity is serializable")
            );
            Ok(())
        }
        Command::ProviderIntegrationStatus { home, providers } => {
            println!("{}", provider_runtime_integration_status(&home, &providers));
            Ok(())
        }
        Command::ManagedRehostPreflight {
            discovery_root,
            workspace_id,
            session_id,
            conversation_id,
        } => {
            // The same root the native rehost resolves from this environment.
            let report = match discovery_root
                .map_or_else(|| hmux_client::default_discovery_root().ok(), Some)
            {
                Some(root) => {
                    managed_rehost_preflight(&root, &workspace_id, &session_id, conversation_id)
                }
                None => serde_json::json!({ "schemaVersion": 1, "state": "unknown" }),
            };
            println!("{report}");
            Ok(())
        }
        Command::ReleaseUse => {
            let report = release_use(std::io::stdin().lock())
                .map_err(dure_control_plane::ControlPlaneError::Message)?;
            println!(
                "{}",
                serde_json::to_string(&report).expect("release use is serializable")
            );
            Ok(())
        }
        Command::Preflight(options) => match preflight(&options).await {
            Ok(receipt) => {
                println!(
                    "{}",
                    serde_json::to_string(&receipt).expect("preflight receipt is serializable")
                );
                Ok(())
            }
            Err(error) => Err(error),
        },
        Command::Serve(options, launch) => {
            #[cfg(target_os = "macos")]
            std::thread::spawn(dure_control_plane::macos_starter_cleanup::reap_orphaned_jobs);
            serve(options, launch).await
        }
    }
}

fn main() {
    let command = parse_args();
    if let Command::McpStdioRelay(arguments) = &command
        && let Some(result) = dure_control_plane::mcp_stdio_relay::maybe_run_launch_env(arguments)
    {
        if let Err(error) = result {
            eprintln!("dure-control-plane: {error}");
            std::process::exit(1);
        }
        return;
    }
    // Hooks and MCP endpoints forward serial I/O, not service work. Each owns
    // its completed input reader and does not need a resident worker pool.
    let (mut builder, owns_stdin) = match &command {
        Command::ManagedClaudeHook(_) => (tokio::runtime::Builder::new_current_thread(), true),
        Command::McpStdioRelay(_) | Command::McpMemoryRelay(_) => {
            (tokio::runtime::Builder::new_current_thread(), true)
        }
        // Its client keeps its input open for the next request, also after the
        // backend has gone. The relay has ended by then.
        Command::Gateway(_) => (tokio::runtime::Builder::new_multi_thread(), true),
        _ => (tokio::runtime::Builder::new_multi_thread(), false),
    };
    let runtime = builder.enable_all().build().expect("control-plane runtime");
    let result = runtime.block_on(execute(command));
    if owns_stdin {
        // Tokio's stdin reader can remain blocked after the invocation expires.
        // The command has already awaited its owned worker's exit. Do not wait
        // for more client input after it has completed or failed.
        runtime.shutdown_timeout(std::time::Duration::ZERO);
    } else {
        drop(runtime);
    }
    if let Err(error) = result {
        eprintln!("dure-control-plane: {error}");
        std::process::exit(error.exit_status());
    }
}
