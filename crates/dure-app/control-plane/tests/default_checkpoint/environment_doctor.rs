//! #1946 end to end: `dure environment doctor --provision` runs a recipe's
//! create through this build's backend, logs in over real SSH with the
//! details create returned, and runs destroy, also when create or the login
//! fails. A private `sshd` on loopback (`backend-client/tests/support/sshd.rs`)
//! plays the guest. The doctor's login offers only the lab's key and files the
//! lab's host key in a known-hosts file of its own. Linux only, as that lab.

use super::sshd::{Machine, current_username, keygen};
use super::*;

/// One fixture recipe: its create script prints `result` or runs `create`.
fn recipe(project: &Path, id: &str, create: &str) -> Value {
    let script = format!("{id}-create.sh");
    fs::write(project.join(&script), create).unwrap();
    json!({ "id": id, "name": format!("Lab {id}"), "create": script, "destroy": "destroy.sh" })
}

fn doctor(root: &Path, hmux: &Path, project: &Path, arguments: &[&str]) -> Output {
    let mut command = cli_command(
        root,
        hmux,
        &[
            "environment",
            "doctor",
            "--project",
            project.to_str().unwrap(),
        ],
    );
    command.args(arguments);
    command.output().unwrap()
}

fn destroyed(project: &Path) -> Vec<String> {
    fs::read_to_string(project.join("destroyed.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn text(output: &Output) -> String {
    format!(
        "status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn doctor_provisions_logs_in_and_destroys_through_the_backend() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-environment-doctor-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    let hmux = write_session_query_fixture(root);
    let bootstrap = output_with_recovery(&mut cli_command(
        root,
        &hmux,
        &["profiles", "list", "--json"],
    ));
    assert!(bootstrap.status.success(), "{}", text(&bootstrap));

    let lab = root.join("lab");
    fs::create_dir(&lab).unwrap();
    fs::set_permissions(&lab, fs::Permissions::from_mode(0o700)).unwrap();
    let key = lab.join("guest_key");
    keygen(&key);
    fs::copy(key.with_extension("pub"), lab.join("authorized_keys")).unwrap();
    let guest = Machine::start(&lab, "guest", "");
    let guest_root = root.join("guest-project");
    fs::create_dir(&guest_root).unwrap();

    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let result = |project_root: &Path| {
        json!({
            "schemaVersion": 1,
            "resourceId": "lab-guest",
            "connection": {
                "host": "127.0.0.1", "port": guest.port, "user": current_username(),
                "keyPath": key, "projectRoot": project_root,
            },
        })
        .to_string()
    };
    let recipes = vec![
        recipe(
            &project,
            "lab",
            &format!("cat <<'EOF'\n{}\nEOF\n", result(&guest_root)),
        ),
        recipe(&project, "failing", "echo 'provider said no' >&2\nexit 7\n"),
        recipe(
            &project,
            "no-root",
            &format!("cat <<'EOF'\n{}\nEOF\n", result(&root.join("absent"))),
        ),
    ];
    fs::write(
        project.join("destroy.sh"),
        "printf '%s\\n' \"$DURE_ENVIRONMENT_ID\" >> \"$DURE_PROJECT_PATH/destroyed.log\"\n",
    )
    .unwrap();
    fs::write(
        project.join("dure.environments.json"),
        json!({ "schemaVersion": 1, "environments": recipes }).to_string(),
    )
    .unwrap();

    let checked = doctor(root, &hmux, &project, &[]);
    assert!(checked.status.success(), "{}", text(&checked));
    assert!(
        String::from_utf8_lossy(&checked.stdout)
            .contains("✓ recipes — dure.environments.json has 3 recipes: lab, failing, no-root"),
        "{}",
        text(&checked)
    );
    assert!(destroyed(&project).is_empty(), "validation runs no script");

    let passed = doctor(
        root,
        &hmux,
        &project,
        &["--provision", "--recipe", "lab", "--json"],
    );
    assert!(passed.status.success(), "{}", text(&passed));
    let report: Value = serde_json::from_slice(&passed.stdout).unwrap();
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(
        steps
            .iter()
            .map(|step| format!("{}:{}", step["step"].as_str().unwrap(), step["ok"]))
            .collect::<Vec<_>>(),
        [
            "recipes:true",
            "recipe:true",
            "create:true",
            "result:true",
            "ssh:true",
            "destroy:true"
        ],
        "{report}"
    );
    let environment = steps[2]["environment"].as_str().unwrap().to_owned();
    assert_eq!(destroyed(&project), [environment]);
    assert_eq!(guest.logins().lines().count(), 1, "{}", guest.logins());

    let failed = doctor(
        root,
        &hmux,
        &project,
        &["--provision", "--recipe", "failing"],
    );
    assert_eq!(failed.status.code(), Some(2), "{}", text(&failed));
    let lines = String::from_utf8_lossy(&failed.stdout);
    assert!(
        lines.contains("✗ create — environment_create_exit_7: create exited with status 7"),
        "{}",
        text(&failed)
    );
    assert!(
        lines.contains("✓ destroy — ran after the failed create;"),
        "{}",
        text(&failed)
    );
    assert!(
        !lines.contains("provider said no"),
        "provider output stays private"
    );
    assert_eq!(
        destroyed(&project).len(),
        2,
        "destroy ran after the failed create"
    );

    let unreachable = doctor(
        root,
        &hmux,
        &project,
        &["--provision", "--recipe", "no-root", "--json"],
    );
    assert_eq!(unreachable.status.code(), Some(2), "{}", text(&unreachable));
    let report: Value = serde_json::from_slice(&unreachable.stdout).unwrap();
    let ssh = report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == "ssh")
        .unwrap();
    assert_eq!(
        ssh["code"], "environment_doctor_project_root_missing",
        "{report}"
    );
    assert_eq!(
        report["steps"].as_array().unwrap().last().unwrap()["ok"],
        true
    );
    assert_eq!(
        destroyed(&project).len(),
        3,
        "destroy ran after the failed login"
    );
    assert_eq!(guest.logins().lines().count(), 2, "{}", guest.logins());

    let listed = command(root, &hmux, &["environment", "list"]);
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    let statuses = listed["environments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|environment| environment["status"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(statuses, ["destroyed"; 3], "{listed}");
    stop_owned_service(root, &read_descriptor(root));
}
