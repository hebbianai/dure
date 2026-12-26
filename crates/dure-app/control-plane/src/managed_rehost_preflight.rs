//! Product check run before a native rehost replays a session's recorded
//! recipe. Hmux replays the recipe verbatim and cannot tell which argument is
//! the provider behind Dure's launch wrapper, so a recipe whose provider was
//! removed (for example a versioned install directory deleted by an upgrade)
//! would retire a live source for a successor that cannot start. Nor can it
//! tell which argument puts `dure` on the provider's PATH, so a recipe recorded
//! under an older launch rule is refreshed here and handed to Hmux as the
//! operation's explicit replacement. So is one that names another model or
//! effort than the conversation last ran on (#4180).

use std::path::{Path, PathBuf};

use dure_provider_adapter::cli_channel::current_managed_launch;
use dure_provider_adapter::managed_environment::unix_managed_launch_program;
use dure_provider_profile::resume_settings::resume_command_with_session_settings;
use hmux_client::recovery_journal::managed_create_ledger::managed_rehost_recipe;
use hmux_client::{LocalSessionCatalog, SessionSelector, inspect_local_session};
use hmux_runtime_contract::ManagedRehostSourceRecipe;
use serde_json::{Value, json};

use crate::provider_executable::recorded_program_unavailable;

pub const MANAGED_REHOST_PROVIDER_UNAVAILABLE: &str = "managed_rehost_provider_unavailable";

/// `ready` when the recorded provider program can still run, `refused` when it
/// is proven gone, and `unknown` when no recipe could be read; only `refused`
/// should stop a caller before it asks Hmux to rehost. A `ready` report carries
/// a `replacement` when the recorded launch is outdated: the caller starts the
/// rehost with it instead of the recorded one. `conversation` is the one the
/// caller continues, when it knows; otherwise Hmux says which one it was.
pub fn managed_rehost_preflight(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    conversation: Option<String>,
) -> Value {
    match managed_rehost_recipe(discovery_root, workspace_id, session_id) {
        Ok(Some(source)) => {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let conversation = conversation
                .or_else(|| session_conversation(discovery_root, workspace_id, session_id));
            source_preflight(&source, home.as_deref().zip(conversation.as_deref()))
        }
        Ok(None) | Err(_) => json!({ "schemaVersion": 1, "state": "unknown" }),
    }
}

/// The conversation Hmux says the session runs, or ran last.
fn session_conversation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Option<String> {
    let catalog = LocalSessionCatalog::new(discovery_root);
    let selector = SessionSelector::new(session_id, Some(workspace_id.to_owned()));
    let session = catalog.find(&selector).ok()?;
    inspect_local_session(&catalog, session)
        .provider_conversation_identity
        .map(|identity| identity.conversation_id)
}

/// `history` is the person's home and the conversation the rehost resumes.
fn source_preflight(source: &ManagedRehostSourceRecipe, history: Option<(&Path, &str)>) -> Value {
    let command = source.rehost().command_template();
    if let Some(error) = provider_unavailable(command) {
        return json!({ "schemaVersion": 1, "state": "refused", "error": error });
    }
    // A launch recorded before the channel command rule keeps its version's
    // `dure`; its successor resumes the same conversation with the channel's.
    let refreshed = current_managed_launch(command);
    let selected = history.and_then(|(home, conversation)| {
        resume_command_with_session_settings(
            source.provider_id(),
            refreshed.as_deref().unwrap_or(command),
            source.provider_state_environment(),
            home,
            conversation,
        )
    });
    let replacement = selected
        .or(refreshed)
        .and_then(|template| source.exact_resume_replacement(template).ok())
        .and_then(|replacement| serde_json::to_value(replacement).ok());
    match replacement {
        Some(replacement) => {
            json!({ "schemaVersion": 1, "state": "ready", "replacement": replacement })
        }
        None => json!({ "schemaVersion": 1, "state": "ready" }),
    }
}

fn provider_unavailable(command: &[String]) -> Option<Value> {
    // A bare name is resolved through PATH by the launch itself.
    let program = unix_managed_launch_program(command)
        .map(Path::new)
        .filter(|program| program.is_absolute() && recorded_program_unavailable(program))?;
    Some(json!({
        "code": MANAGED_REHOST_PROVIDER_UNAVAILABLE,
        "message": format!(
            "The provider program this session was started with, {}, no longer exists or cannot run (often after a provider upgrade). The session was left running; start it with a fresh launch instead, such as Refresh in its pane.",
            program.display()
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use dure_provider_adapter::managed_environment::unix_managed_launch_prefix;
    use hmux_runtime_contract::{
        MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
        ManagedCreateRequest, ManagedRehostRecipe, ManagedRehostReplacement, PermissionMode,
    };
    use std::os::unix::fs::symlink;

    /// The source recipe a control-plane launch records: Dure's launch
    /// wrapper with `command_directory` on PATH, then the provider program
    /// and its resume arguments.
    fn recorded_source(program: &Path, command_directory: &Path) -> ManagedRehostSourceRecipe {
        let mut command = unix_managed_launch_prefix("stable", Some(command_directory));
        command.extend([
            program.to_str().unwrap().to_string(),
            "--resume".into(),
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
        ]);
        let create = ManagedCreateRequest::new(
            "create-1",
            "session-1",
            "workspace-1",
            "claude",
            PermissionMode::BypassApprovals,
            "/tmp",
            vec![program.to_str().unwrap().to_string()],
            30,
            120,
        )
        .and_then(|request| {
            request.with_required_managed_stop_request_version(
                MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
            )
        })
        .and_then(|request| {
            request.with_managed_rehost_recipe(
                ManagedRehostRecipe::new(command, Some("credential-1".into())).unwrap(),
            )
        })
        .unwrap();
        ManagedRehostSourceRecipe::from_create_request(&create)
            .unwrap()
            .unwrap()
    }

    fn executable(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_fixture_executable(path, "#!/bin/sh\nexit 0\n");
    }

    /// A channel install as `dure install` lays it out, with the version a
    /// session was launched from before the channel command rule.
    fn channel_install(root: &Path) -> PathBuf {
        let version = root.join("versions/0.2.81");
        executable(&version.join("bin/dure"));
        std::fs::create_dir(version.join("commands")).unwrap();
        symlink("../bin/dure", version.join("commands/dure")).unwrap();
        symlink("versions/0.2.81", root.join("current")).unwrap();
        executable(&root.join("launcher/dure.mjs"));
        std::fs::create_dir(root.join("bin")).unwrap();
        symlink("../launcher/dure.mjs", root.join("bin/dure")).unwrap();
        version.join("commands")
    }

    #[test]
    fn a_wrapped_recipe_is_refused_once_its_provider_program_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("Caskroom/provider/1.0.0");
        let program = install.join("provider");
        executable(&program);
        let source = recorded_source(&program, Path::new("/cli/versions/0.2.70/commands"));
        assert_eq!(
            source.rehost().command_template()[0],
            "/bin/sh",
            "the recipe starts with the wrapper"
        );
        assert_eq!(source_preflight(&source, None)["state"], "ready");

        std::fs::remove_dir_all(&install).unwrap();
        let refused = source_preflight(&source, None);
        assert_eq!(refused["state"], "refused");
        assert_eq!(
            refused["error"]["code"],
            MANAGED_REHOST_PROVIDER_UNAVAILABLE
        );
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains(program.to_str().unwrap())
        );
    }

    #[test]
    fn bare_and_unwrapped_programs_follow_their_own_resolution() {
        let bare = vec!["provider".to_string(), "--resume".into()];
        assert_eq!(provider_unavailable(&bare), None);
        let missing = vec!["/nonexistent/provider".to_string(), "--resume".into()];
        assert_eq!(
            provider_unavailable(&missing).unwrap()["code"],
            MANAGED_REHOST_PROVIDER_UNAVAILABLE
        );
    }

    #[test]
    fn a_recipe_recorded_with_a_version_command_directory_resumes_with_the_channel_command() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("cli");
        let commands = channel_install(&root);
        let program = temporary.path().join("provider");
        executable(&program);
        let source = recorded_source(&program, &commands);

        let report = source_preflight(&source, None);
        assert_eq!(report["state"], "ready");
        let replacement: ManagedRehostReplacement =
            serde_json::from_value(report["replacement"].clone()).unwrap();
        replacement.validate().unwrap();
        assert!(replacement.launch().is_exact_resume());
        assert_eq!(replacement.provider_id(), "claude");
        assert_eq!(
            replacement.permission_mode(),
            PermissionMode::BypassApprovals
        );
        assert_eq!(replacement.launch_reference(), Some("credential-1"));
        let refreshed = recorded_source(&program, &root.join("bin"));
        assert_eq!(replacement.rehost(), refreshed.rehost());

        // A recipe already on the channel command is replayed as recorded.
        assert_eq!(
            source_preflight(&refreshed, None),
            json!({ "schemaVersion": 1, "state": "ready" })
        );
        // So is one whose install has no launcher-served command.
        std::fs::remove_file(root.join("bin/dure")).unwrap();
        assert_eq!(
            source_preflight(&source, None),
            json!({ "schemaVersion": 1, "state": "ready" })
        );
    }

    #[test]
    fn a_recipe_resumes_on_the_model_and_effort_its_conversation_last_ran() {
        let home = tempfile::tempdir().unwrap();
        let program = home.path().join("provider");
        executable(&program);
        let source = recorded_source(&program, Path::new("/cli/bin"));
        let history = Some((home.path(), "conversation-1"));
        let ready = json!({ "schemaVersion": 1, "state": "ready" });
        assert_eq!(source_preflight(&source, history), ready, "no turn yet");

        let project = home.path().join(".claude/projects/project");
        std::fs::create_dir_all(&project).unwrap();
        let turn = json!({ "type": "assistant", "requestedModel": "claude-fable-5-2",
            "effort": "xhigh", "message": { "model": "claude-fable-5-2", "content": "ok" } });
        std::fs::write(project.join("conversation-1.jsonl"), format!("{turn}\n")).unwrap();

        let report = source_preflight(&source, history);
        let replacement: ManagedRehostReplacement =
            serde_json::from_value(report["replacement"].clone()).unwrap();
        replacement.validate().unwrap();
        let command = replacement.rehost().command_template();
        let resume = [
            "--model",
            "claude-fable-5-2",
            "--effort",
            "xhigh",
            "--resume",
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
        ];
        assert!(command.ends_with(&resume.map(String::from)), "{command:?}");
        assert_eq!(source_preflight(&source, None), ready);
    }

    #[test]
    fn a_session_without_a_readable_recipe_is_unknown() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            managed_rehost_preflight(root.path(), "workspace", "session", None)["state"],
            "unknown"
        );
    }
}
