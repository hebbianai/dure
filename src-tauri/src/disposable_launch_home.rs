//! Managed launches read the home directory, the installed Dure CLI and the
//! settings this app process published. A test of one therefore runs alone in
//! a process of its own, with a disposable home that holds all three.
//!
//! The Hmux runtime found there is an executable that is not one, so a launch
//! stops before it installs or starts anything, whether or not this build has
//! a runtime staged beside it.

use std::path::PathBuf;

/// What a launch reports when it reaches the runtime in a disposable home.
#[cfg(unix)]
pub(crate) const NO_RUNTIME: &str = "hmux_bundled_runtime_invalid: build info is malformed";

const HOME_VARIABLE: &str = "DURE_QA_DISPOSABLE_LAUNCH_HOME";
const OWNER: (&str, &[u8]) = ("disposable-launch-home", b"managed-launch-v1");

/// Runs this binary's ignored test `name` there and expects it to pass.
pub(crate) fn run(name: &str) {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let install = home.join(".local/share/hebbian-ide-cli");
    let launcher = install.join("launcher/dure.mjs");
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::fs::create_dir_all(install.join("bin")).unwrap();
    let runtime = home.join("not-a-runtime");
    for program in [&launcher, &runtime] {
        #[cfg(unix)]
        crate::fixture_executable::write_fixture_executable(program, "#!/bin/sh\nexit 0\n");
        #[cfg(not(unix))]
        std::fs::write(program, "#!/bin/sh\nexit 0\n").unwrap();
    }
    std::fs::create_dir(home.join(".dure")).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(home.join(".dure"), std::fs::Permissions::from_mode(0o700)).unwrap();
    symlink("../launcher/dure.mjs", install.join("bin/dure")).unwrap();
    std::fs::write(home.join(OWNER.0), OWNER.1).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env(HOME_VARIABLE, &home)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CFFIXED_USER_HOME", &home)
        .env("DURE_HOME", home.join(".dure"))
        .env("HMUX_DISCOVERY_ROOT", home.join("discovery"))
        .env("DURE_APP_CHANNEL", "stable")
        .env_remove("HEBBIAN_APP_CHANNEL")
        .env("HMUX_RUNTIME", &runtime)
        .env_remove("HEBBIAN_HMUX_RUNTIME")
        .env_remove("HMUX_INSTALL_ROOT")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{name} did not run: {text}");
}

/// The disposable home [`run`] started this process in.
pub(crate) fn home() -> PathBuf {
    let home = PathBuf::from(std::env::var_os(HOME_VARIABLE).unwrap());
    assert_eq!(std::fs::read(home.join(OWNER.0)).unwrap(), OWNER.1);
    assert_eq!(dirs::home_dir().unwrap(), home);
    home
}

/// The `env` of each Claude settings document launches composed under `home`
/// beside the published one.
#[cfg(unix)]
pub(crate) fn composed_claude_environments(home: &std::path::Path) -> Vec<serde_json::Value> {
    let directory = home.join(".dure/claude-launch-settings");
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .map(|path| {
            let document: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert!(document["hooks"].is_object(), "a launch keeps the managed hooks");
            document["env"].clone()
        })
        .collect()
}
