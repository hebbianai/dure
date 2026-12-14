use super::*;

/// A stand-in for the channel CLI: prints `stderr` on stderr, then `stdout`,
/// and exits with `code`. `/bin/sh` reads the script, so no test runs a file
/// it has just written (a sibling test's fork could still hold it open).
fn fake_cli(dir: &Path, stderr: &str, stdout: &str, code: i32) -> CommandSpec {
    let script = dir.join("dure.sh");
    std::fs::write(
        &script,
        format!("cat >&2 <<'ERR'\n{stderr}ERR\ncat <<'OUT'\n{stdout}\nOUT\nexit {code}\n"),
    )
    .unwrap();
    let mut command = CommandSpec::new("/bin/sh");
    command.arg(&script).capture_stderr(true);
    command
}

fn stages_of(
    command: &CommandSpec,
) -> (
    Vec<BackendUpdateStage>,
    Result<BackendUpdated, BackendUpdateError>,
) {
    let mut stages = Vec::new();
    let result = update_backend(command, Duration::from_secs(10), |stage| stages.push(stage));
    (stages, result)
}

/// As `dure backend update --json` printed them updating a real host, with
/// a runtime warning and lines it never prints mixed in.
const PROGRESS: &str = concat!(
    r#"{"schemaVersion":1,"kind":"dure.backend.install.progress","stage":"download","name":"Dure_0.2.121_amd64.deb"}"#,
    "\n(node:42) ExperimentalWarning: a warning on stderr\n",
    r#"{"schemaVersion":1,"kind":"dure.backend.install.progress","stage":"install","name":"Dure_0.2.121_amd64.deb"}"#,
    "\n",
    r#"{"schemaVersion":1,"kind":"dure.backend.install.progress","stage":"reboot"}"#,
    "\n",
    r#"{"schemaVersion":1,"kind":"another.kind","stage":"connect"}"#,
    "\n",
    r#"{"schemaVersion":1,"kind":"dure.backend.install.progress","stage":"connect"}"#,
    "\n",
    r#"{"schemaVersion":1,"kind":"dure.backend.install.progress","stage":"check"}"#,
    "\n",
);

#[test]
fn an_update_reports_each_stage_then_the_release_now_running() {
    let dir = tempfile::tempdir().unwrap();
    let report = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.update","hostId":"vm","release":{"version":"0.2.121","package":"Dure_0.2.121_amd64.deb","sha256":"00"},"previousRelease":"0.2.116","cli":{"buildId":"b"},"readiness":{},"replaced":true,"profile":{},"destination":"vm"}"#;
    let (stages, result) = stages_of(&fake_cli(dir.path(), PROGRESS, report, 0));
    assert_eq!(
        stages,
        [
            BackendUpdateStage {
                stage: "download",
                name: Some("Dure_0.2.121_amd64.deb".into()),
            },
            BackendUpdateStage {
                stage: "install",
                name: Some("Dure_0.2.121_amd64.deb".into()),
            },
            BackendUpdateStage {
                stage: "connect",
                name: None,
            },
            BackendUpdateStage {
                stage: "check",
                name: None,
            },
        ]
    );
    assert_eq!(
        result.unwrap(),
        BackendUpdated {
            version: "0.2.121".into(),
            previous_version: Some("0.2.116".into()),
        }
    );
}

#[test]
fn a_refusal_keeps_the_cli_code() {
    let dir = tempfile::tempdir().unwrap();
    let report = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.error","error":{"code":"backend_install_host_busy","message":"another computer is installing or updating Dure on that host; try again when it is done"}}"#;
    let (_, result) = stages_of(&fake_cli(dir.path(), "", report, 2));
    assert_eq!(
        result.unwrap_err(),
        refusal(
            "backend_install_host_busy",
            "another computer is installing or updating Dure on that host; try again when it is done",
        )
    );
}

#[test]
fn an_answer_that_does_not_match_its_exit_is_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let success = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.update","release":{"version":"0.2.121"},"previousRelease":null}"#;
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.error","error":{"code":"backend_install_host_busy","message":"busy"}}"#;
    for (stdout, code) in [
        (success, 2),
        (refused, 0),
        ("Usage: dure backend update <ID> [--json]", 1),
        (
            r#"{"schemaVersion":2,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.update","release":{"version":"0.2.121"}}"#,
            0,
        ),
    ] {
        let (_, result) = stages_of(&fake_cli(dir.path(), "", stdout, code));
        assert_eq!(
            result.unwrap_err().code,
            "backend_update_failed",
            "{stdout}"
        );
    }
}

#[test]
fn one_update_of_a_backend_at_a_time() {
    let first = claim("vm-claim").unwrap();
    assert_eq!(
        claim("vm-claim").err().unwrap().code,
        "backend_update_running"
    );
    let other = claim("vm-other").unwrap();
    drop(first);
    drop(claim("vm-claim").unwrap());
    drop(other);
}

#[test]
fn the_profile_id_is_one_token() {
    for id in ["", "-x", "vm 1", "vm;1", &"v".repeat(129)] {
        assert_eq!(
            backend_command(
                BackendAction::Update,
                Path::new("/bin/dure"),
                "stable",
                Path::new("/app/.dure"),
                id
            )
            .err()
            .unwrap()
            .code,
            "backend_update_profile_invalid",
            "{id}"
        );
    }
    for (action, subcommand) in [
        (BackendAction::Update, "update"),
        (BackendAction::Repin, "repin"),
    ] {
        let command = backend_command(
            action,
            Path::new("/bin/dure"),
            "beta",
            Path::new("/app/.dure"),
            "vm-1",
        )
        .unwrap();
        assert_eq!(
            command.arguments(),
            ["backend", subcommand, "vm-1", "--json"]
        );
    }
}

#[test]
fn the_cli_reads_the_catalog_the_app_shows() {
    let command = backend_command(
        BackendAction::Repin,
        Path::new("/bin/dure"),
        "beta",
        Path::new("/app/.dure"),
        "vm-1",
    )
    .unwrap();

    assert_eq!(
        crate::dure_cli_install::tests::app_catalog_environment(&command),
        [("DURE_HOME", "/app/.dure"), ("DURE_ORCHESTRATION_HOME", "")]
    );
}

#[test]
fn a_stage_line_split_across_reads_is_passed_on_once_whole() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("dure.sh");
    // The pause lets the watch read the first half before the rest arrives.
    std::fs::write(
        &script,
        concat!(
            "printf '%s' '{\"schemaVersion\":1,\"kind\":\"dure.backend.install.progress\",' >&2\n",
            "sleep 0.3\n",
            "printf '%s\\n' '\"stage\":\"install\"}' >&2\n",
            "printf '%s\\n' '{\"schemaVersion\":1,\"apiVersion\":\"dure.backend-install/v1\",\"kind\":\"dure.backend.install.error\",\"error\":{\"code\":\"backend_install_host_failed\",\"message\":\"failed\"}}'\n",
            "exit 2\n",
        ),
    )
    .unwrap();
    let mut command = CommandSpec::new("/bin/sh");
    command.arg(&script).capture_stderr(true);
    let (stages, result) = stages_of(&command);
    assert_eq!(
        stages,
        [BackendUpdateStage {
            stage: "install",
            name: None,
        }]
    );
    assert_eq!(result.unwrap_err().code, "backend_install_host_failed");
}

#[test]
fn a_repin_answers_once_the_profile_pins_the_backend_running_there() {
    let dir = tempfile::tempdir().unwrap();
    let report = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.repin","destination":"dure@vm:22","previousGeneration":"local-v1-a","profile":{}}"#;
    assert_eq!(repin_backend(&fake_cli(dir.path(), "", report, 0)), Ok(()));
}

#[test]
fn a_repin_refusal_keeps_the_cli_code_and_a_mismatched_answer_is_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.error","error":{"code":"backend_profiles_repin_other_backend","message":"that host now runs another backend"}}"#;
    assert_eq!(
        repin_backend(&fake_cli(dir.path(), "", refused, 2)),
        Err(refusal(
            "backend_profiles_repin_other_backend",
            "that host now runs another backend"
        ))
    );
    let pinned = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.repin","profile":{}}"#;
    for (stdout, code) in [
        (pinned, 2),
        (refused, 0),
        ("Usage: dure backend repin <ID> [--json]", 1),
    ] {
        assert_eq!(
            repin_backend(&fake_cli(dir.path(), "", stdout, code))
                .unwrap_err()
                .code,
            "backend_update_failed",
            "{stdout}"
        );
    }
}
