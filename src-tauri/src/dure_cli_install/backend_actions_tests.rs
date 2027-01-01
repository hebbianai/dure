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
    Result<Option<String>, BackendUpdateError>,
) {
    stages_of_action(BackendAction::Update, command)
}

fn stages_of_action(
    action: BackendAction,
    command: &CommandSpec,
) -> (
    Vec<BackendUpdateStage>,
    Result<Option<String>, BackendUpdateError>,
) {
    let mut stages = Vec::new();
    let result = run_command(action, command, |stage| stages.push(stage))
        .map(|report| report.release.map(|release| release.version));
    (stages, result)
}

fn finished(action: BackendAction, command: &CommandSpec) -> Result<(), BackendUpdateError> {
    run_command(action, command, |_| {}).map(drop)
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
    assert_eq!(result.unwrap().as_deref(), Some("0.2.121"));
}

#[test]
fn a_setup_reports_each_stage_then_the_release_it_installed() {
    let dir = tempfile::tempdir().unwrap();
    let report = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install","hostId":"ssh-vm","release":{"version":"0.2.131","package":"Dure_0.2.131_amd64.deb","sha256":"00"},"previousRelease":null,"cli":{"buildId":"b"},"readiness":{},"replaced":false,"profile":{}}"#;
    let (stages, result) = stages_of_action(
        BackendAction::Setup,
        &fake_cli(dir.path(), PROGRESS, report, 0),
    );
    assert_eq!(stages.len(), 4);
    assert_eq!(result.unwrap().as_deref(), Some("0.2.131"));

    // An update's report is no answer to a set-up, nor the other way round.
    let updated = report.replace("dure.backend.install\"", "dure.backend.update\"");
    let (_, result) =
        stages_of_action(BackendAction::Setup, &fake_cli(dir.path(), "", &updated, 0));
    assert_eq!(result.unwrap_err().code, "backend_update_failed");
    let (_, result) = stages_of(&fake_cli(dir.path(), "", report, 0));
    assert_eq!(result.unwrap_err().code, "backend_update_failed");
}

fn check_of(stdout: &str, code: i32) -> Result<BackendSetupCheck, BackendUpdateError> {
    let dir = tempfile::tempdir().unwrap();
    run_command(
        BackendAction::Check,
        &fake_cli(dir.path(), "", stdout, code),
        |_| {},
    )
    .map(checked)
}

#[test]
fn a_check_says_the_room_the_install_needs_or_why_the_host_cant_take_it() {
    let ready = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.check","hostId":"ssh-vm","release":{"version":"0.2.131","package":"Dure_0.2.131_amd64.deb"},"space":{"neededBytes":1060481024,"freeBytes":137763823616},"refusal":null}"#;
    assert_eq!(
        check_of(ready, 0),
        Ok(BackendSetupCheck {
            needed_bytes: Some(1_060_481_024),
            free_bytes: Some(137_763_823_616),
            stops_at_logout: false,
            refusal: None,
        })
    );
    // A host that ends the user's processes at logout says so; a CLI from
    // before #1948 says nothing, as above.
    let ends_at_logout = ready.replace(
        r#""refusal":null"#,
        r#""stopsAtLogout":true,"refusal":null"#,
    );
    assert_eq!(
        check_of(&ends_at_logout, 0).map(|check| check.stops_at_logout),
        Ok(true)
    );
    // A host that can't take the release is a check that ran: exit 1.
    let mac = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.check","hostId":"ssh-vm","release":{"version":"0.2.131"},"space":null,"refusal":{"code":"backend_install_host_is_mac","message":"dure backend install sets up Linux hosts"}}"#;
    assert_eq!(
        check_of(mac, 1),
        Ok(BackendSetupCheck {
            needed_bytes: None,
            free_bytes: None,
            stops_at_logout: false,
            refusal: Some(refusal(
                "backend_install_host_is_mac",
                "dure backend install sets up Linux hosts"
            )),
        })
    );
    // Exit 1 without a refusal, or a refusal on exit 2, is no check.
    assert_eq!(
        check_of(ready, 1).unwrap_err().code,
        "backend_update_failed"
    );
    assert_eq!(check_of(mac, 2).unwrap_err().code, "backend_update_failed");
    // A check that couldn't run keeps the CLI's code.
    let unknown_key = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.error","error":{"code":"backend_profiles_add_host_key_unknown","message":"no key is trusted for that SSH host"}}"#;
    assert_eq!(
        check_of(unknown_key, 2).unwrap_err().code,
        "backend_profiles_add_host_key_unknown"
    );
    // An install's report is no answer to a check.
    let installed = ready.replace("dure.backend.install.check", "dure.backend.install");
    assert_eq!(
        check_of(&installed, 0).unwrap_err().code,
        "backend_update_failed"
    );
}

#[test]
fn a_check_changes_nothing_so_it_runs_beside_an_action_on_the_profile() {
    assert!(!BackendAction::Check.claims());
    assert!([
        BackendAction::Setup,
        BackendAction::Update,
        BackendAction::Repin,
        BackendAction::PinAgain,
        BackendAction::Remove
    ]
    .into_iter()
    .all(BackendAction::claims));
}

#[test]
fn a_setup_refused_by_the_profile_step_keeps_that_code() {
    let dir = tempfile::tempdir().unwrap();
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.error","error":{"code":"backend_profiles_add_host_key_unknown","message":"no key is trusted for that SSH host"}}"#;
    let (_, result) = stages_of_action(BackendAction::Setup, &fake_cli(dir.path(), "", refused, 2));
    assert_eq!(
        result.unwrap_err(),
        refusal(
            "backend_profiles_add_host_key_unknown",
            "no key is trusted for that SSH host"
        )
    );
}

#[test]
fn a_refused_login_stays_one_when_its_command_is_not_a_line() {
    let dir = tempfile::tempdir().unwrap();
    for (command, passed) in [("icacls key", Some("icacls key")), ("one\\ntwo", None)] {
        let refused = format!(
            r#"{{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.error","error":{{"code":"backend_install_ssh_failed","message":"no","login":{{"reason":"keyFileOpen","keyFile":"C:/key","command":"{command}"}}}}}}"#
        );
        let (_, result) =
            stages_of_action(BackendAction::Setup, &fake_cli(dir.path(), "", &refused, 2));
        let login = result.unwrap_err().login.unwrap();
        assert_eq!(login.reason.as_deref(), Some("keyFileOpen"));
        assert_eq!(login.key_file.as_deref(), Some("C:/key"));
        assert_eq!(login.command.as_deref(), passed);
    }
}

#[test]
fn another_server_key_reaches_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.install.error","error":{"code":"backend_install_ssh_failed","message":"no","serverKey":"refused"}}"#;
    let (_, result) = stages_of_action(BackendAction::Setup, &fake_cli(dir.path(), "", refused, 2));
    assert_eq!(
        serde_json::to_value(result.unwrap_err()).unwrap(),
        serde_json::json!({"code": "backend_install_ssh_failed", "message": "no", "serverKeyRefused": true})
    );
}

#[test]
fn an_install_answers_only_a_release_it_names_as_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let report = |version: &str| {
        format!(
            r#"{{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.update","release":{{"version":"{version}"}}}}"#
        )
    };
    let installed = |stdout: &str| {
        run_command(
            BackendAction::Update,
            &fake_cli(dir.path(), "", stdout, 0),
            |_| {},
        )
        .and_then(|report| installed_release(BackendAction::Update, report))
    };
    assert_eq!(
        installed(&report("0.2.121")),
        Ok(BackendUpdated {
            version: "0.2.121".into(),
        })
    );
    for version in ["", "0.2 121", "-1"] {
        assert_eq!(
            installed(&report(version)).unwrap_err().code,
            "backend_update_failed",
            "{version:?}"
        );
    }
    let no_release = r#"{"schemaVersion":1,"apiVersion":"dure.backend-install/v1","kind":"dure.backend.update"}"#;
    assert_eq!(
        installed(no_release).unwrap_err().code,
        "backend_update_failed"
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
    let first = claim("vm-claim", Duration::ZERO).unwrap();
    assert_eq!(
        claim("vm-claim", Duration::ZERO).err().unwrap().code,
        "backend_update_running"
    );
    let other = claim("vm-other", Duration::ZERO).unwrap();
    drop(first);
    drop(claim("vm-claim", Duration::ZERO).unwrap());
    drop(other);
}

/// A removal waits out an action under way on its profile, such as the
/// backends watch's own re-pin, and is refused only once its wait is over.
#[test]
fn a_removal_waits_for_the_action_under_way_on_its_profile() {
    assert_eq!(BackendAction::Remove.waits_for(), REPIN_TIMEOUT);
    assert_eq!(BackendAction::RepinIfUpdated.waits_for(), Duration::ZERO);

    let running = claim("vm-wait", Duration::ZERO).unwrap();
    let waiting = std::thread::spawn(|| claim("vm-wait", Duration::from_secs(30)).map(drop));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!waiting.is_finished());
    drop(running);
    assert_eq!(waiting.join().unwrap(), Ok(()));

    let running = claim("vm-wait", Duration::ZERO).unwrap();
    assert_eq!(
        claim("vm-wait", Duration::from_millis(50))
            .err()
            .unwrap()
            .code,
        "backend_update_running"
    );
    drop(running);
}

fn command_of(
    action: BackendAction,
    profile_id: &str,
    host_id: Option<&str>,
) -> Result<CommandSpec, BackendUpdateError> {
    backend_command(
        action,
        Path::new("/bin/dure"),
        "beta",
        Path::new("/app/.dure"),
        profile_id,
        host_id,
    )
}

#[test]
fn the_profile_id_is_one_token() {
    for id in ["", "-x", "vm 1", "vm;1", &"v".repeat(129)] {
        assert_eq!(
            command_of(BackendAction::Update, id, None)
                .err()
                .unwrap()
                .code,
            "backend_update_profile_invalid",
            "{id}"
        );
    }
    for (action, command) in [
        (BackendAction::Update, ["backend", "update"]),
        (BackendAction::Repin, ["backend", "repin"]),
        (BackendAction::Remove, ["profiles", "remove"]),
        (BackendAction::RemovalPlan, ["backend", "remove"]),
        (BackendAction::StopForRemoval, ["backend", "remove"]),
        (BackendAction::RemoveBackend, ["backend", "remove"]),
    ] {
        assert_eq!(
            command_of(action, "vm-1", None).unwrap().arguments(),
            [command[0], command[1], "vm-1", "--json"]
        );
    }
    assert_eq!(
        command_of(BackendAction::RepinIfUpdated, "vm-1", None)
            .unwrap()
            .arguments(),
        ["backend", "repin", "vm-1", "--if-updated", "--json"]
    );
}

#[test]
fn only_a_setup_names_its_host_and_it_must_be_a_host_id_the_app_makes() {
    assert_eq!(
        command_of(
            BackendAction::Setup,
            "vm-1",
            Some("ssh-V1StGXR8_Z5jdHi6B-myT")
        )
        .unwrap()
        .arguments(),
        [
            "backend",
            "install",
            "vm-1",
            "--host",
            "ssh-V1StGXR8_Z5jdHi6B-myT",
            "--json"
        ]
    );
    for host in [
        None,
        Some(""),
        Some("--json"),
        Some("ssh vm"),
        Some("ssh.vm"),
    ] {
        assert_eq!(
            command_of(BackendAction::Setup, "vm-1", host)
                .err()
                .unwrap()
                .code,
            "backend_update_host_invalid",
            "{host:?}"
        );
    }
    assert_eq!(
        command_of(BackendAction::Update, "vm-1", Some("ssh-vm"))
            .err()
            .unwrap()
            .code,
        "backend_update_host_invalid"
    );
    assert_eq!(
        command_of(BackendAction::Check, "vm-1", Some("ssh-vm"))
            .unwrap()
            .arguments(),
        ["backend", "check", "vm-1", "--host", "ssh-vm", "--json"]
    );
    assert_eq!(
        command_of(BackendAction::Check, "vm-1", None)
            .err()
            .unwrap()
            .code,
        "backend_update_host_invalid"
    );
    // Pinning a profile again names the Host it is linked to (#2232).
    assert_eq!(
        command_of(BackendAction::PinAgain, "vm-1", Some("ssh-vm"))
            .unwrap()
            .arguments(),
        ["profiles", "add", "vm-1", "--host", "ssh-vm", "--json"]
    );
    assert_eq!(
        command_of(BackendAction::PinAgain, "vm-1", None)
            .err()
            .unwrap()
            .code,
        "backend_update_host_invalid"
    );
}

#[test]
fn the_cli_reads_the_catalog_the_app_shows() {
    let command = command_of(BackendAction::Repin, "vm-1", None).unwrap();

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
    assert_eq!(
        finished(BackendAction::Repin, &fake_cli(dir.path(), "", report, 0)),
        Ok(())
    );
}

/// A profile left pinning no host key is pinned again through
/// `dure profiles add` (#2232): its report answers, and a refusal keeps the
/// CLI's code, such as a key the person hasn't accepted again.
#[test]
fn a_pin_again_answers_with_the_profile_added_and_keeps_the_clis_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let report = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.add","hostId":"ssh-vm","replaced":true,"profile":{}}"#;
    assert_eq!(
        finished(
            BackendAction::PinAgain,
            &fake_cli(dir.path(), "", report, 0)
        ),
        Ok(())
    );
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.error","error":{"code":"backend_profiles_add_host_key_unknown","message":"no key is trusted for that SSH host"}}"#;
    assert_eq!(
        finished(
            BackendAction::PinAgain,
            &fake_cli(dir.path(), "", refused, 2)
        ),
        Err(refusal(
            "backend_profiles_add_host_key_unknown",
            "no key is trusted for that SSH host"
        ))
    );
}

#[test]
fn a_repin_refusal_keeps_the_cli_code_and_a_mismatched_answer_is_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.error","error":{"code":"backend_profiles_repin_other_backend","message":"that host now runs another backend"}}"#;
    assert_eq!(
        finished(BackendAction::Repin, &fake_cli(dir.path(), "", refused, 2)),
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
            finished(
                BackendAction::Repin,
                &fake_cli(dir.path(), "", stdout, code)
            )
            .unwrap_err()
            .code,
            "backend_update_failed",
            "{stdout}"
        );
    }
}

/// A re-pin the app runs by itself answers as a person's does, and its
/// refusal keeps the code that names the check that failed (#1995).
#[test]
fn a_repin_if_updated_answers_as_a_repin_and_keeps_the_check_that_failed() {
    let dir = tempfile::tempdir().unwrap();
    let followed = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.repin","destination":"dure@vm:22","previousGeneration":"local-v1-a","update":{"fromRelease":"0.2.140","toRelease":"0.2.141","atMs":1765000000000},"profile":{}}"#;
    assert_eq!(
        finished(
            BackendAction::RepinIfUpdated,
            &fake_cli(dir.path(), "", followed, 0)
        ),
        Ok(())
    );
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.error","error":{"code":"backend_profiles_repin_older_release","message":"it runs Dure 0.2.139, and this profile pinned 0.2.140","releases":{"running":"0.2.139","pinned":"0.2.140"}}}"#;
    let error = finished(
        BackendAction::RepinIfUpdated,
        &fake_cli(dir.path(), "", refused, 2),
    )
    .unwrap_err();
    assert_eq!(error.code, "backend_profiles_repin_older_release");
    assert_eq!(
        serde_json::to_value(&error).unwrap()["releases"],
        serde_json::json!({ "running": "0.2.139", "pinned": "0.2.140" })
    );
    // Releases it can't show are left out; the refusal stands.
    let odd = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.error","error":{"code":"backend_profiles_repin_older_release","message":"older","releases":{"running":"0.2.139 --x","pinned":"0.2.140"}}}"#;
    assert_eq!(
        finished(
            BackendAction::RepinIfUpdated,
            &fake_cli(dir.path(), "", odd, 2)
        ),
        Err(refusal("backend_profiles_repin_older_release", "older"))
    );
}

#[test]
fn a_removal_answers_once_the_profile_is_out_and_keeps_a_refusal_code() {
    let dir = tempfile::tempdir().unwrap();
    let removed = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.remove","profileId":"vm-1","removed":{"profile":true,"references":true,"route":false,"hostLink":true,"pinnedKeys":true}}"#;
    assert_eq!(
        finished(BackendAction::Remove, &fake_cli(dir.path(), "", removed, 0)),
        Ok(())
    );
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.error","error":{"code":"backend_profiles_selection_not_found","message":"selected backend profile does not exist"}}"#;
    assert_eq!(
        finished(BackendAction::Remove, &fake_cli(dir.path(), "", refused, 2))
            .unwrap_err()
            .code,
        "backend_profiles_selection_not_found"
    );
    // A re-pin's report is no answer to a removal.
    let repinned = r#"{"schemaVersion":1,"apiVersion":"dure.backend-profiles/v1","kind":"dure.backend_profiles.repin","profile":{}}"#;
    assert_eq!(
        finished(
            BackendAction::Remove,
            &fake_cli(dir.path(), "", repinned, 0)
        )
        .unwrap_err()
        .code,
        "backend_update_failed"
    );
}

const REMOVAL_PLAN: &str = r#"{"schemaVersion":1,"apiVersion":"dure.backend-remove/v1","kind":"dure.backend.remove.plan","profileId":"vm-1","refusal":null,"token":"mxtvhe6w-0a1b"}"#;

#[test]
fn a_removals_plan_comes_whole_also_when_it_says_that_the_backend_cant_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let plan = |stdout: &str, code| {
        whole_report(
            BackendAction::RemovalPlan,
            &fake_cli(dir.path(), "", stdout, code),
            |_| {},
        )
    };
    assert_eq!(plan(REMOVAL_PLAN, 0).unwrap()["token"], "mxtvhe6w-0a1b");
    let refused = REMOVAL_PLAN.replace(
        r#""refusal":null"#,
        r#""refusal":{"code":"backend_remove_team_hosted","message":"that backend hosts a team"}"#,
    );
    assert_eq!(
        plan(&refused, 1).unwrap()["refusal"]["code"],
        "backend_remove_team_hosted"
    );
    // One that says nothing against it and still failed is no plan.
    assert_eq!(
        plan(REMOVAL_PLAN, 1).unwrap_err().code,
        "backend_update_failed"
    );
    // It reads only, so it runs beside another action on the profile.
    assert!(!BackendAction::RemovalPlan.claims());
    // Stopping the agents for a removal changes the server.
    assert!(BackendAction::StopForRemoval.claims());
    assert!(BackendAction::RemoveBackend.claims());
}

#[test]
fn a_backends_removal_reports_its_steps_and_how_far_it_got() {
    let dir = tempfile::tempdir().unwrap();
    let line = |kind: &str, stage: &str| {
        format!("{{\"schemaVersion\":1,\"kind\":\"{kind}\",\"stage\":\"{stage}\"}}\n")
    };
    let steps = [
        line("dure.backend.remove.progress", "settings"),
        // An install's stage, and a step this app doesn't know.
        line("dure.backend.install.progress", "download"),
        line("dure.backend.remove.progress", "later"),
        line("dure.backend.remove.progress", "backend"),
    ]
    .concat();
    let run = |stdout: &str, code| {
        let mut stages = Vec::new();
        let answer = whole_report(
            BackendAction::RemoveBackend,
            &fake_cli(dir.path(), &steps, stdout, code),
            |stage| stages.push(stage.stage),
        );
        (stages, answer)
    };
    let done = r#"{"schemaVersion":1,"apiVersion":"dure.backend-remove/v1","kind":"dure.backend.remove.done","profileId":"vm-1","untoldPhones":["Pixel"]}"#;
    let (stages, answer) = run(done, 0);
    assert_eq!(stages, ["settings", "backend"]);
    assert_eq!(answer.unwrap()["untoldPhones"][0], "Pixel");

    let stopped = r#"{"schemaVersion":1,"apiVersion":"dure.backend-remove/v1","kind":"dure.backend.remove.error","error":{"code":"backend_remove_stopped","message":"it stopped","step":"phones","lost":[{"what":"service","command":"dure backend update vm-1"},{"what":"settings","command":"dure integration install --global","there":true},{"what":"phones"},{"what":"odd","command":"two\nlines"}]}}"#;
    let error = run(stopped, 2).1.unwrap_err();
    assert_eq!(error.code, "backend_remove_stopped");
    let removal = error.removal.unwrap();
    assert_eq!(removal.step, Some("phones"));
    assert_eq!(
        removal
            .lost
            .iter()
            .map(|part| (part.what.as_str(), part.command.as_deref(), part.there))
            .collect::<Vec<_>>(),
        [
            ("service", Some("dure backend update vm-1"), false),
            ("settings", Some("dure integration install --global"), true),
            ("phones", None, false),
        ]
    );

    // An agent started since the person looked: the CLI's plan of now says so.
    let now = REMOVAL_PLAN.replace(
        r#""refusal":null"#,
        r#""refusal":{"code":"backend_remove_agents_running","message":"agents run"}"#,
    );
    let error = run(&now, 1).1.unwrap_err();
    assert_eq!(error.code, "backend_remove_agents_running");
    assert_eq!(error.removal.unwrap().step, None);

    // Refused before its first step: nothing has changed there.
    let refused = r#"{"schemaVersion":1,"apiVersion":"dure.backend-remove/v1","kind":"dure.backend.remove.error","error":{"code":"backend_remove_refused","message":"no","reason":"backend_remove_older_in_way"}}"#;
    let removal = run(refused, 2).1.unwrap_err().removal.unwrap();
    assert_eq!(
        (removal.step, removal.reason.as_deref()),
        (None, Some("backend_remove_older_in_way"))
    );
}
