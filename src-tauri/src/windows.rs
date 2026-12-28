use serde::Serialize;

use crate::full_window;

const APP_PROTOCOL_VERSION: u32 = 1;
const WINDOWS_FEATURES: &[&str] = &[
    "app.runtime-fingerprint-v1",
    "windows.desktop-native-v1",
    "git.local-v1",
    "git.remote-checkout-helper-v1",
    "ssh.utility-v1",
    // An alias resolves through OpenSSH; one routed through a proxy is
    // refused here, at registration and at dial (#1216).
    "ssh.config-alias-route-v1",
    "ssh.host-refusal-v1",
    "ssh.host-trust-v1",
    "ssh.host-given-key-v1",
    "ssh.host-accepted-keys-v1",
    "ssh.host-key-asks-v1",
    "hmux.terminal-state-binary-v1",
    "hmux.standalone-terminal-surface-v1",
    "hmux.standalone-command-v1",
    "hmux.managed-create-advance-v1",
    "hmux.managed-create-chain-stop-v2",
    "hmux.managed-shell-v1",
    "hmux.managed-stop-v1",
    "hmux.initial-agent-prompt-v1",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppCapabilities {
    name: &'static str,
    package_version: &'static str,
    protocol_version: u32,
    build_id: &'static str,
    runtime_fingerprint: Option<&'static str>,
    features: &'static [&'static str],
}

fn embedded_runtime_fingerprint() -> Option<&'static str> {
    match env!("DURE_BACKEND_RUNTIME_FINGERPRINT") {
        "unavailable" => None,
        value => Some(value),
    }
}

#[tauri::command]
fn app_caps() -> AppCapabilities {
    AppCapabilities {
        name: "dure-backend-windows",
        package_version: env!("CARGO_PKG_VERSION"),
        protocol_version: APP_PROTOCOL_VERSION,
        build_id: env!("DURE_BUILD_ID"),
        runtime_fingerprint: embedded_runtime_fingerprint(),
        features: WINDOWS_FEATURES,
    }
}

// The provider-profile crate's account preparation is Unix-only. Share
// its settings decision with the Windows shell, which runs the CLI locally.
#[path = "../../crates/dure-app/provider-profile/src/sign_in/store.rs"]
mod codex_store;

#[tauri::command(async)]
fn codex_sign_in_warning(dir: Option<String>) -> Option<&'static str> {
    use std::path::PathBuf;
    let account = match dir {
        Some(dir) => {
            let root = crate::app_home::app_root_resolution()
                .ok()?
                .0
                .join("accounts");
            let path = PathBuf::from(dir).canonicalize().ok()?;
            if path.parent()? != root.canonicalize().ok()?
                || !path.file_name()?.to_str()?.starts_with("codex-")
            {
                return None;
            }
            path
        }
        None => dure_app::effective_codex_config_root_v1(
            None,
            false,
            std::env::var_os("CODEX_HOME").map(PathBuf::from),
            dirs::home_dir(),
        )
        .ok()?,
    };
    let system = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("OpenAI/Codex");
    codex_store::sign_in_warning(&account, &system)
}

#[tauri::command]
fn home_dir() -> String {
    dirs::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\"))
        .to_string_lossy()
        .into_owned()
}

#[tauri::command(async)]
fn git_status(path: String) -> crate::gitx::GitStatus {
    crate::gitx::status(&path)
}

#[tauri::command(async)]
fn git_exec(path: String, args: Vec<String>) -> crate::gitx::ExecOut {
    crate::gitx::exec(&path, &args)
}

#[tauri::command(async)]
fn git_exec_bounded(path: String, args: Vec<String>, timeout_ms: u64) -> crate::gitx::ExecOut {
    crate::gitx::exec_bounded(&path, &args, timeout_ms)
}

#[tauri::command(async)]
fn provision_worktree(
    plan: crate::gitx::WorktreeProvisionPlan,
) -> Result<crate::gitx::WorktreeInfo, String> {
    crate::gitx::provision_worktree(&plan)
}

#[tauri::command]
fn provision_worktree_command(plan: crate::gitx::WorktreeProvisionPlan) -> (String, String) {
    crate::gitx::provision_worktree_command(&plan)
}

#[tauri::command(async)]
fn list_branches(repo: String) -> Result<Vec<crate::gitx::BranchInfo>, String> {
    crate::gitx::list_branches(&repo)
}

#[tauri::command]
fn list_branches_command(repo: String) -> String {
    crate::gitx::list_branches_command(&repo)
}

#[tauri::command]
fn parse_branches(output: String) -> Vec<crate::gitx::BranchInfo> {
    crate::gitx::parse_branches(&output)
}

#[tauri::command(async)]
fn list_dir(
    path: String,
    include_hidden: Option<bool>,
    mark_ignored: Option<bool>,
) -> Result<Vec<crate::gitx::DirEntry>, String> {
    crate::gitx::list_dir(
        &path,
        include_hidden.unwrap_or(false),
        mark_ignored.unwrap_or(false),
    )
}

#[tauri::command(async)]
fn system_resources(path: Option<String>) -> crate::resources::SystemResources {
    crate::resources::sample(path.as_deref())
}

#[tauri::command(async)]
fn volume_space(paths: Vec<String>) -> Vec<Option<crate::resources::VolumeSpace>> {
    crate::resources::volume_spaces(&paths)
}

#[tauri::command(async)]
fn run_shell(command: String) -> crate::gitx::ExecOut {
    let output = crate::login_shell::run(&command);
    match output {
        Ok(output) => crate::gitx::ExecOut {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            code: output.status.code().unwrap_or(-1),
        },
        Err(error) => crate::gitx::ExecOut {
            stdout: String::new(),
            stderr: format!("shell: {error}"),
            code: -1,
        },
    }
}

#[tauri::command(async)]
fn read_file(path: String, max_bytes: Option<u64>) -> Result<crate::files::FileContent, String> {
    crate::files::read_local(&path, max_bytes)
}

#[tauri::command(async)]
fn write_file(path: String, content: String) -> Result<u64, String> {
    crate::files::write_local(&path, &content)
}

#[tauri::command(async)]
fn find_file_candidates(path: String, limit: Option<usize>) -> Vec<String> {
    crate::files::find_local_candidates(&path, limit.unwrap_or(20).clamp(1, 100))
}

#[tauri::command(async)]
fn ssh_read_file(
    opts: Option<crate::ssh::SshOptions>,
    path: String,
) -> Result<crate::files::FileContent, String> {
    let opts = opts.ok_or_else(|| "SSH connection options are required".to_string())?;
    crate::files::read_remote(
        |command| crate::ssh::exec_once(&opts, command).map(|result| result.stdout),
        &path,
    )
}

#[tauri::command(async)]
fn ssh_write_file(
    opts: Option<crate::ssh::SshOptions>,
    path: String,
    content: String,
) -> Result<u64, String> {
    let opts = opts.ok_or_else(|| "SSH connection options are required".to_string())?;
    crate::remote_save::write_remote(
        |command, input| {
            crate::ssh::exec_with_input(&opts, command, input).map(|result| result.stdout)
        },
        &path,
        &content,
    )
}

#[tauri::command(async)]
fn ssh_delete_file(
    opts: crate::ssh::SshOptions,
    root: String,
    path: String,
    is_directory: bool,
) -> Result<(), String> {
    crate::files::delete_remote(
        |command| crate::ssh::exec_once(&opts, command).map(|result| result.stdout),
        &root,
        &path,
        is_directory,
    )
}

#[tauri::command(async)]
fn ssh_find_file_candidates(
    opts: Option<crate::ssh::SshOptions>,
    path: String,
    limit: Option<usize>,
) -> Vec<String> {
    let limit = limit.unwrap_or(20).clamp(1, 100);
    let Some(opts) = opts else {
        return Vec::new();
    };
    crate::files::find_remote_candidates(
        |command| crate::ssh::exec_once(&opts, command).map(|result| result.stdout),
        &path,
        limit,
    )
}

#[tauri::command(async)]
fn ssh_exec_once(
    opts: crate::ssh::SshOptions,
    cmd: String,
    stdin: Option<String>,
    budget: Option<crate::ssh::ExecBudgetName>,
) -> Result<crate::ssh::ExecResult, String> {
    let budget = budget.map_or(
        crate::ssh::DEFAULT_BUDGET,
        crate::ssh::ExecBudgetName::budget,
    );
    crate::ssh::exec_once_within(&opts, &cmd, stdin.as_deref(), budget)
}

#[tauri::command(async)]
fn ssh_secret_set(id: String, value: String) -> Result<(), String> {
    crate::secrets::set_ssh_secret(&id, &value)
}

#[tauri::command(async)]
fn ssh_secret_copy(source: String, destination: String) -> Result<(), String> {
    crate::secrets::copy_ssh_secret(&source, &destination)
}

#[tauri::command(async)]
fn ssh_credential_claim_stage(
    claims: Vec<crate::ssh_credential_registry::SshCredentialClaimV1>,
) -> Result<(), String> {
    crate::ssh_credential_registry::stage(claims)
}

#[tauri::command(async)]
fn ssh_credential_claim_activate(
    claims: Vec<crate::ssh_credential_registry::SshCredentialClaimV1>,
) -> Result<(), String> {
    crate::ssh_credential_registry::activate(claims)
}

#[tauri::command(async)]
fn ssh_credential_claim_retire(
    claims: Vec<crate::ssh_credential_registry::SshCredentialClaimV1>,
) -> Result<(), String> {
    crate::ssh_credential_registry::retire(claims)
}

#[tauri::command(async)]
fn ssh_credential_claim_reconcile(
    live_claims: Vec<crate::ssh_credential_registry::SshCredentialClaimV1>,
    referenced_ids: Vec<String>,
) -> Result<crate::ssh_credential_registry::SshCredentialCleanupReport, String> {
    crate::ssh_credential_registry::reconcile(live_claims, referenced_ids)
}

#[tauri::command(async)]
fn gh_exec(
    repo: Option<String>,
    args: Vec<String>,
    timeout_ms: Option<u64>,
) -> crate::ghx::GhExecOut {
    crate::ghx::exec(repo.as_deref(), &args, timeout_ms.unwrap_or(15_000))
}

fn control_file(name: &str) -> Result<std::path::PathBuf, String> {
    if name != "agents.json" {
        return Err("invalid control file name".to_string());
    }
    let channel = crate::app_channel::current().map_err(|error| error.to_string())?;
    Ok(channel.control_dir.join(name))
}

#[tauri::command(async)]
fn write_agent_registry(json: String) -> Result<(), String> {
    let channel = crate::app_channel::current().map_err(|error| error.to_string())?;
    crate::agent_registry::publish(&channel.control_dir.join("agents.json"), &json)
}

#[tauri::command(async)]
fn hebbian_read(name: String) -> Result<String, String> {
    Ok(std::fs::read_to_string(control_file(&name)?).unwrap_or_default())
}

#[tauri::command(async)]
fn read_clipboard_files() -> Result<Vec<crate::dropped_files::DroppedFilePayload>, String> {
    Ok(Vec::new())
}

pub fn run() {
    // First, while this is the only thread: everything the app starts inherits
    // this environment, including the updater's relaunch.
    crate::launch_environment::remove_terminal_scoped_variables();
    // As on the other desktops: a refused key is kept before it is printed,
    // and the SSH Hosts an earlier release left start seen.
    hmux_ssh_transport::report_rejected_keys_to(crate::ssh::accepted::keep_rejected_key);
    crate::ssh::accepted::make_record_at_start();
    let mut context = tauri::generate_context!();
    crate::worktree_release::apply(&mut context).expect("invalid worktree release profile");
    // Before any service, as on Unix: the Dure folder's one owner makes it
    // this account's, or refuses a folder another account owns.
    if let Err(error) = crate::app_channel::current() {
        eprintln!("[app-startup] app_channel_ownership_unavailable: {error}");
        return;
    }
    crate::dropped_files::tidy_attachment_folders();
    // As on the other desktops: main is a full window, and the quick message
    // box is the app's own.
    let builder = full_window::configure(tauri::Builder::default());
    let builder = crate::dictation::configure(builder);
    let builder = crate::windows_hmux::configure(builder);
    // And a window whose web process ended loads its page again.
    let builder = crate::webview_recovery::configure(builder);
    let app = crate::quick_message::configure(builder)
        .manage(crate::durable_writes::DurableWrites::default())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            // Tauri has built the configured windows by now.
            full_window::main_opened(app.handle());
            Ok(())
        })
        .invoke_handler(full_window::for_listed_windows(tauri::generate_handler![
            app_caps,
            crate::app_update::app_update_check,
            crate::app_update::app_update_download,
            crate::app_update::app_update_cancel,
            crate::app_update::app_update_install,
            crate::file_drafts::file_draft_read,
            crate::file_drafts::file_draft_write,
            crate::file_drafts::file_draft_remove,
            crate::file_drafts::file_drafts_remove_under,
            crate::webview_storage::webview_storage_options,
            full_window::open_desktop_window,
            full_window::open_secondary_window,
            home_dir,
            codex_sign_in_warning,
            crate::durable_writes::durable_write_take,
            crate::durable_writes::durable_write_newest,
            crate::durable_writes::durable_write_unseen,
            crate::spawn::spawn_saga_create,
            crate::spawn::spawn_journal_append,
            crate::spawn::spawn_receipt_get,
            crate::spawn::spawn_receipt_find,
            crate::spawn::spawn_receipts_list_running,
            crate::session_checkout::session_checkout_reconcile_managed_close_v1,
            crate::codex_trust::trust_project_folder,
            crate::windows_hmux::provider_preflight,
            crate::windows_hmux::hmux_list_sessions,
            crate::windows_hmux::hmux_inspect_sessions_exact,
            crate::windows_hmux::hmux_standalone_create,
            crate::windows_hmux::hmux_standalone_abandon_unpresented,
            crate::windows_hmux::hmux_pane_depart_gracefully,
            crate::windows_hmux::hmux_pane_attachment_status,
            crate::windows_hmux::hmux_managed_create_advance_v1,
            crate::windows_hmux::hmux_managed_shell_create,
            crate::windows_hmux::hmux_structured_terminal_attach,
            crate::windows_hmux::hmux_structured_terminal_next,
            crate::windows_hmux::hmux_structured_terminal_detach,
            crate::windows_hmux::hmux_structured_terminal_upstream,
            crate::windows_hmux::hmux_structured_terminal_set_background,
            crate::windows_hmux::hmux_command_input,
            crate::windows_hmux::hmux_initial_agent_prompt,
            crate::windows_hmux::hmux_standalone_terminate,
            crate::windows_hmux::hmux_session_terminate_exact,
            crate::windows_hmux::hmux_managed_stop,
            crate::hmux_exact_termination::hmux_managed_stop_completed,
            crate::hmux_exact_termination::hmux_managed_session_retirement,
            crate::windows_hmux::hmux_managed_create_chain_stop_v2,
            crate::hardware_profile::system_hardware_profile,
            git_status,
            crate::git_availability::git_availability,
            crate::git_repository::local_repository_status,
            git_exec,
            git_exec_bounded,
            provision_worktree,
            provision_worktree_command,
            crate::git_checkout_instance::capture_git_checkout_instance,
            crate::git_checkout_instance::locate_git_checkout_paths,
            crate::git_checkout_instance::remove_git_checkout_instance,
            crate::git_checkout_instance::scan_reclaimable_worktrees,
            crate::git_checkout_instance::inspect_checkout_storage,
            crate::git_checkout_instance::reclaim_worktrees,
            crate::remote_git_checkout_helper::prepare_remote_git_checkout_helper,
            list_branches,
            list_branches_command,
            parse_branches,
            list_dir,
            crate::files::inspect_local_directory,
            system_resources,
            volume_space,
            run_shell,
            read_file,
            write_file,
            find_file_candidates,
            ssh_read_file,
            ssh_write_file,
            ssh_delete_file,
            ssh_find_file_candidates,
            ssh_exec_once,
            crate::ssh_directory_commands::ssh_browse_directory,
            crate::ssh_directory_commands::ssh_project_directory,
            ssh_secret_set,
            ssh_secret_copy,
            ssh_credential_claim_stage,
            ssh_credential_claim_activate,
            ssh_credential_claim_retire,
            ssh_credential_claim_reconcile,
            crate::sshconfig::ssh_config_hosts,
            crate::ssh::route::ssh_config_alias_route,
            crate::ssh::refusal::ssh_host_refusal,
            crate::ssh::trust::ssh_host_trusted_keys,
            crate::ssh::trust::ssh_host_key_check,
            crate::ssh::trust::ssh_host_key_given,
            crate::ssh::accepted::listing::ssh_dure_accepted_keys,
            crate::ssh::accepted::listing::ssh_host_key_withdraw,
            crate::ssh::accepted::listing::ssh_host_keys_forget,
            crate::ssh::accepted::listing::ssh_host_registered,
            crate::ssh::accepted::asks::ssh_host_key_asks,
            crate::ssh::accepted::asks::ssh_host_key_ask_again,
            crate::ssh::trust::ssh_host_key_answer,
            gh_exec,
            write_agent_registry,
            hebbian_read,
            crate::worktree_release::read_worktree_presentation,
            crate::worktree_release::complete_worktree_presentation,
            crate::native_title_bar::set_native_title_bar_colors,
            crate::shell_corner::set_shell_glass,
            crate::shell_corner::native_window_corner_radius,
            crate::traffic_lights::set_traffic_light_drop,
            crate::menu_bar::menu_bar_show,
            crate::quick_message::quick_message_shortcut_set,
            crate::quick_message::quick_message_shortcut_state,
            crate::quick_message::quick_message_show,
            crate::quick_message::quick_message_hide,
            crate::quick_message::quick_message_in_box,
            crate::quick_message::quick_message_resize,
            crate::quick_message::capture::quick_message_capture,
            crate::quick_message::capture::quick_message_capture_ask,
            crate::quick_message::capture::quick_message_capture_settings,
            crate::quick_message::capture::quick_message_capture_target,
            read_clipboard_files,
            crate::dictation::dictation_status,
            crate::dictation::dictation_model_download,
            crate::dictation::dictation_start,
            crate::dictation::dictation_cancel,
            crate::dictation::dictation_finish,
            crate::dropped_files::save_temp_file,
            crate::dropped_files::save_file_as,
            crate::dropped_files::copy_file_as,
            crate::dropped_files::save_received_copy,
            crate::dropped_files::save_temp_files,
            crate::dropped_files::save_received_file,
            crate::dropped_files::save_files_to_directory,
            crate::dropped_files::ssh_upload_files_to_directory,
            crate::dropped_files::ssh_upload_files_to_temp_directory,
            crate::dropped_files::route_session_files,
            crate::dropped_files::save_quick_dispatch_attachments,
            crate::dropped_files::save_chat_attachments,
            crate::dropped_files::read_chat_attachment,
            crate::desktop_notification::notification_status,
            crate::desktop_notification::notification_request_authorization,
            crate::desktop_notification::notification_dispatch,
            crate::notification_withdrawal::notification_withdraw,
            crate::desktop_notification::notification_activation_take,
            crate::desktop_notification::notification_open_settings,
        ]))
        .build(context)
        .expect("failed to build the Dure Windows desktop app");
    crate::ssh::accepted::tell_windows_of_changes(app.handle());
    crate::ssh::route::tell_windows_of_learned_routes(app.handle());
    let mut durable_exit = crate::durable_window_exit::DurableWindowExitCoordinator::default();
    app.run(move |app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            crate::dictation::end(app);
        }
        durable_exit.handle(app, event);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_capabilities_claim_the_implemented_local_hmux_surface() {
        assert!(super::WINDOWS_FEATURES.contains(&"windows.desktop-native-v1"));
        assert!(super::WINDOWS_FEATURES.contains(&"git.remote-checkout-helper-v1"));
        assert!(super::WINDOWS_FEATURES.contains(&"hmux.terminal-state-binary-v1"));
        assert!(
            super::WINDOWS_FEATURES.contains(&"hmux.standalone-terminal-surface-v1")
        );
        assert!(super::WINDOWS_FEATURES.contains(&"hmux.managed-create-advance-v1"));
        assert!(super::WINDOWS_FEATURES.contains(&"hmux.managed-create-chain-stop-v2"));
        assert!(super::WINDOWS_FEATURES.contains(&"hmux.managed-shell-v1"));
        assert!(super::WINDOWS_FEATURES.contains(&"hmux.managed-stop-v1"));
        assert!(super::WINDOWS_FEATURES.contains(&"hmux.initial-agent-prompt-v1"));
    }
}
