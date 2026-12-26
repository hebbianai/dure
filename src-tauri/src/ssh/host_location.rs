use crate::remote_path::RemotePosixPath;
use hmux_client::gateway_invocation::RUNTIME_HOME_PATH;

/// Prints the canonical home and the installed runtime it links, leaving both
/// in `hmux_location_home` and `hmux_location_runtime` for a script that
/// continues after it.
pub(crate) fn host_location_probe() -> String {
    format!(
        r#"set -eu
hmux_location_home=$(CDPATH= cd -- "$HOME" && pwd -P)
printf 'home=%s\n' "$hmux_location_home"
hmux_location_runtime=$(readlink -f "$hmux_location_home/{RUNTIME_HOME_PATH}" 2>/dev/null) || hmux_location_runtime=
if [ -n "$hmux_location_runtime" ] && [ -f "$hmux_location_runtime" ] && [ -x "$hmux_location_runtime" ]; then
  printf 'runtime=%s\n' "$hmux_location_runtime"
else
  hmux_location_runtime=
fi"#
    )
}

/// Location observation never installs, activates or executes a runtime.
/// A new host still has a usable home when no native session can be launched.
pub(crate) fn observed_host_location(
    opts: &super::SshOptions,
) -> Result<(RemotePosixPath, Option<RemotePosixPath>), String> {
    let result = super::exec_once(opts, &host_location_probe())?;
    if result.code != 0 {
        return Err(format!(
            "remote_hmux_home_unavailable: {}",
            result.stderr.trim()
        ));
    }
    let home = result
        .stdout
        .lines()
        .find_map(remote_home_of)
        .ok_or_else(|| {
            "remote_hmux_home_unavailable: canonical home was not observed".to_string()
        })?;
    let runtime = result.stdout.lines().find_map(remote_runtime_of);
    Ok((home, runtime))
}

pub(crate) fn remote_home_of(line: &str) -> Option<RemotePosixPath> {
    remote_absolute_path_of(line, "home=")
}

pub(crate) fn remote_runtime_of(line: &str) -> Option<RemotePosixPath> {
    remote_absolute_path_of(line, "runtime=")
}

fn remote_absolute_path_of(line: &str, prefix: &str) -> Option<RemotePosixPath> {
    RemotePosixPath::from_absolute(line.strip_prefix(prefix)?).ok()
}

// The probe is a script for a Host's `sh`; these run it in one.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn probe(home: &std::path::Path) -> String {
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(host_location_probe())
            .env("HOME", home)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn the_probe_reports_the_canonical_home_and_the_runtime_once_it_is_linked() {
        let temporary = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(temporary.path()).unwrap();
        let observed = probe(temporary.path());
        assert_eq!(
            observed.lines().find_map(remote_home_of).unwrap().as_str(),
            home.to_str().unwrap()
        );
        assert!(observed.lines().find_map(remote_runtime_of).is_none());

        let build = home.join(".local/share/hmux/versions/build-1/bin/hmux-runtime");
        std::fs::create_dir_all(build.parent().unwrap()).unwrap();
        std::fs::write(&build, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&build, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        symlink(&build, home.join(RUNTIME_HOME_PATH)).unwrap();
        assert_eq!(
            probe(temporary.path())
                .lines()
                .find_map(remote_runtime_of)
                .unwrap()
                .as_str(),
            build.to_str().unwrap()
        );
    }
}
