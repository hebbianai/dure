//! An agent's worktree gets the umask its backend was started with: the files
//! Git checks out, and the folders around them that the backend makes itself.

use std::os::unix::process::CommandExt;

use super::*;

#[test]
fn an_agent_worktree_gets_the_umask_the_backend_was_started_with() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-worktree-umask-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    write_provider_runtime_integration_fixture(root);
    let hmux = write_session_query_fixture(root);
    let project = project_catalog_fixture_repository(root);
    let mut bootstrap = cli_command(root, &hmux, &["profiles", "list", "--json"]);
    // SAFETY: umask is async-signal-safe.
    unsafe {
        bootstrap.pre_exec(|| {
            libc::umask(0o027);
            Ok(())
        });
    }
    assert!(output_with_recovery(&mut bootstrap).status.success());
    let register = register_project_cli(root, &hmux, "fixture", "Fixture", project.to_str());
    assert!(register.status.success());

    // The fixture Hmux creates no Host, so the run ends after its checkout.
    let run = command(
        root,
        &hmux,
        &[
            "run",
            "--project",
            "fixture",
            "--provider",
            "claude",
            "--runtime",
            "terminal",
            "--account",
            "default",
            "--no-parent",
            "--name",
            "umask-worker",
            "--worktree",
            "umask-worker",
            "--backend",
            "local",
            "--json",
            "hello",
        ],
    );
    let run = String::from_utf8_lossy(&run.stdout).into_owned();
    stop_owned_service(root, &read_descriptor(root));

    let mode = |path: PathBuf| match fs::metadata(&path) {
        Ok(metadata) => format!("{:o}", metadata.permissions().mode() & 0o777),
        Err(error) => panic!("{}: {error}; {run}", path.display()),
    };
    let worktrees = project.join(".worktrees");
    let worktree = worktrees.join("umask-worker");
    assert_eq!(mode(worktree.join("README.md")), "640");
    assert_eq!(mode(worktree), "750");
    assert_eq!(mode(worktrees), "750");
}
