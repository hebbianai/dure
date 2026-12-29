//! Dure-owned process routing, independent of the Hmux broker's environment.
//! Provider authentication, user tool configuration and isolation roots survive.

use std::path::{Path, PathBuf};

/// Ambient launcher/build state must not select a different app or runtime in
/// the provider's descendants. The caller binds DURE_APP_CHANNEL explicitly.
pub const INHERITED_LAUNCH_KEYS: &[&str] = &[
    "DURE_APP_CHANNEL",
    "HEBBIAN_APP_CHANNEL",
    "DURE_HMUX_BIN",
    "HEBBIAN_HMUX_BIN",
    "DURE_HMUX_RUNTIME_BIN",
    "HMUX_RUNTIME",
    "HEBBIAN_HMUX_RUNTIME",
    "DURE_BUILD_ID",
    "DURE_DEV_LAUNCH_GENERATION",
    "DURE_BACKEND_RUNTIME_FINGERPRINT",
    "HMUX_INSTALL_DIR",
    "HMUX_INSTALL_ROOT",
    "HMUX_INSTALL_LOCK_WAIT_SECONDS",
    "TAURI_CONFIG",
    "INIT_CWD",
    "OUT_DIR",
    "CARGO_MANIFEST_DIR",
    "CARGO_MANIFEST_PATH",
    "CARGO_PKG_NAME",
    "CARGO_PKG_VERSION",
    "CARGO_PKG_VERSION_MAJOR",
    "CARGO_PKG_VERSION_MINOR",
    "CARGO_PKG_VERSION_PATCH",
    "CARGO_PKG_VERSION_PRE",
    "CARGO_CRATE_NAME",
    "CARGO_PRIMARY_PACKAGE",
    "npm_lifecycle_event",
    "npm_lifecycle_script",
    "npm_package_json",
    "npm_package_name",
    "npm_package_version",
    "npm_execpath",
    "npm_node_execpath",
];

/// `$0` of every Dure launch wrapper layer, which also names it in process lists.
const WRAPPER_NAME: &str = "dure-managed-environment";
/// Prepends the agent command directory that serves `dure`, when one is given,
/// to PATH.
const COMMAND_PATH_SCRIPT: &str =
    "if [ -n \"$1\" ]; then PATH=\"$1:${PATH:-}\"; export PATH; fi; shift; exec \"$@\"";
// Keep the check in the recorded command. A restart may run a different
// installation, including on an SSH host. Only the first option belongs to
// this check. The prompt and conversation ID must remain opaque.
const APPROVAL_CHECK: &str = r#"option=$1
program=$2
shift 2
case "${1-}" in
  "$option="*)
    support=unknown
    # A descendant can keep a pipe open after the probe has been killed.
    # A private file bounds the wait even then, without requiring GNU timeout.
    if out=$(mktemp "${TMPDIR:-/tmp}/dure-help.XXXXXXXX"); then
      NO_COLOR=1 "$program" --help </dev/null >"$out" 2>&1 &
      probe=$!
      (sleep 5; kill -KILL "$probe" 2>/dev/null) </dev/null >/dev/null 2>&1 &
      watchdog=$!
      result=0
      wait "$probe" 2>/dev/null || result=$?
      kill "$watchdog" 2>/dev/null || :
      wait "$watchdog" 2>/dev/null || :
      if [ "$result" = 0 ] && [ "$(wc -c <"$out")" -le 131072 ]; then
        while read -r first second rest || [ -n "$first" ]; do
          case "$first" in -?,) first=$second ;; esac
          case "${first%%=*}" in
            "$option") support=yes; break ;;
            --resume) support=legacy ;;
          esac
        done <"$out"
      fi
      rm -f "$out"
    fi
    case "$support" in
      yes) ;;
      legacy)
        echo "This version of Oh My Pi runs commands without asking. Its own approval rules apply." >&2
        shift ;;
      *) echo "Dure could not check Oh My Pi. Its own approval rules apply." >&2; shift ;;
    esac ;;
esac
exec "$program" "$@""#;

pub const APPROVAL_UNCHECKED: &str = "Dure could not check Oh My Pi. Its own approval rules apply.";
pub const APPROVAL_LEGACY: &str =
    "This version of Oh My Pi runs commands without asking. Its own approval rules apply.";
const NOTICE: &str = r#"echo "$1" >&2; shift; exec "$@""#;

pub fn unix_launch_notice(message: &str) -> Vec<String> {
    wrapper_layer(NOTICE.into(), message)
}

/// Prefix for the provider command on a Unix host, including a remote host.
pub fn unix_approval_prefix(provider: &str) -> Vec<String> {
    crate::terminal_approval_option(provider)
        .map(|option| wrapper_layer(APPROVAL_CHECK.into(), option))
        .unwrap_or_default()
}

/// The fixed end of the environment layer. Its `unset` list grows between
/// releases, so a recorded launch is recognized by this tail alone.
const ENVIRONMENT_SCRIPT_TAIL: &str = "; export DURE_APP_CHANNEL=\"$1\"; shift; exec \"$@\"";

/// Unix desktop/control-plane adapters use the same argv prefix. No provider
/// credentials or caller-provided strings are interpolated into shell source.
pub fn unix_managed_environment_prefix(channel: &str) -> Vec<String> {
    wrapper_layer(
        format!(
            "unset {}{ENVIRONMENT_SCRIPT_TAIL}",
            INHERITED_LAUNCH_KEYS.join(" ")
        ),
        channel,
    )
}

/// The argv a Unix control-plane launch puts before its provider program: the
/// agent command PATH layer, then [`unix_managed_environment_prefix`].
pub fn unix_managed_launch_prefix(channel: &str, command_directory: Option<&Path>) -> Vec<String> {
    let directory = command_directory
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut prefix = wrapper_layer(COMMAND_PATH_SCRIPT.into(), &directory);
    prefix.extend(unix_managed_environment_prefix(channel));
    prefix
}

pub use hmux_runtime_contract::windows_launch::{
    WINDOWS_LAUNCH_COMMAND, WindowsLaunch, windows_managed_launch_prefix,
};

/// The program a recorded launch finally executes: argv[0] once the layers of
/// [`unix_managed_launch_prefix`] or [`windows_managed_launch_prefix`] are
/// removed. A command without those layers executes its own argv[0].
pub fn managed_launch_program(command: &[String]) -> Option<&str> {
    if let [launcher, arguments @ ..] = command
        && let Some(launch) = WindowsLaunch::from_command(launcher, arguments)
    {
        return Some(launch.program);
    }
    let mut command = command;
    if let Some((_, rest)) = strip_wrapper_layer(command, |script| script == COMMAND_PATH_SCRIPT) {
        command = rest;
    }
    if let Some((_, rest)) = strip_wrapper_layer(command, |script| {
        script.starts_with("unset ") && script.ends_with(ENVIRONMENT_SCRIPT_TAIL)
    }) {
        command = rest;
    }
    if let Some((_, rest)) = strip_wrapper_layer(command, |script| {
        script == APPROVAL_CHECK || script == NOTICE
    }) {
        command = rest;
    }
    command.first().map(String::as_str)
}

/// A recorded launch whose agent command PATH layer names a directory that
/// `current` maps to another one, rebuilt with that directory and otherwise
/// unchanged. `None` when the launch has no directory in that layer, or
/// `current` keeps it.
pub fn managed_launch_with_command_directory(
    command: &[String],
    current: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Option<Vec<String>> {
    if let [launcher, arguments @ ..] = command
        && let Some(launch) = WindowsLaunch::from_command(launcher, arguments)
    {
        let recorded = launch.command_directory?;
        let directory = current(Path::new(recorded))?;
        let directory = directory.to_str().filter(|current| *current != recorded)?;
        let refreshed = WindowsLaunch {
            command_directory: Some(directory),
            ..launch
        };
        return Some(refreshed.to_command(launcher));
    }
    let (recorded, rest) = strip_wrapper_layer(command, |script| script == COMMAND_PATH_SCRIPT)
        .filter(|(directory, _)| !directory.is_empty())?;
    let directory = current(Path::new(recorded))?
        .into_os_string()
        .into_string()
        .ok()?;
    if directory == recorded {
        return None;
    }
    let mut refreshed = wrapper_layer(COMMAND_PATH_SCRIPT.into(), &directory);
    refreshed.extend_from_slice(rest);
    Some(refreshed)
}

fn wrapper_layer(script: String, argument: &str) -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        script,
        WRAPPER_NAME.into(),
        argument.into(),
    ]
}

/// A leading wrapper layer's own argument and the argv it executes.
fn strip_wrapper_layer(
    command: &[String],
    script: impl Fn(&str) -> bool,
) -> Option<(&str, &[String])> {
    match command {
        [shell, flag, body, name, argument, rest @ ..]
            if shell == "/bin/sh" && flag == "-c" && name == WRAPPER_NAME && script(body) =>
        {
            Some((argument, rest))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn windows_launch_keeps_the_current_path_with_or_without_a_command_directory() {
        let path = std::env::join_paths(["/system", "/installed", "/inherited"]).unwrap();
        for directory in [None, Some("/commands")] {
            let mut command = windows_managed_launch_prefix("dure.exe", "stable", directory);
            command.push("agent.exe".into());
            let launch = WindowsLaunch::parse(&command[2..]).unwrap();
            let expected = directory
                .into_iter()
                .chain(["/system", "/installed", "/inherited"]);
            assert_eq!(
                launch.command_path(Some(path.clone())).unwrap(),
                Some(std::env::join_paths(expected).unwrap())
            );
            assert_eq!(
                launch.command_path(None).unwrap(),
                directory.map(Into::into)
            );
        }
    }

    #[test]
    fn a_launch_on_windows_says_what_its_launcher_starts() {
        let provider = strings(&[r"C:\Program Files\claude.exe", "--", "a & b", ""]);
        for directory in [None, Some(r"C:\Users\a b\bin")] {
            let mut command =
                windows_managed_launch_prefix("Dure-Control-Plane.EXE", "stable", directory);
            command.extend(provider.clone());
            assert_eq!(managed_launch_program(&command), Some(provider[0].as_str()));
            assert_eq!(
                WindowsLaunch::parse(&command[2..]),
                Some(WindowsLaunch {
                    channel: "stable",
                    command_directory: directory,
                    hook: None,
                    setup: None,
                    program: &provider[0],
                    arguments: &provider[1..],
                })
            );
            let after_setup = WindowsLaunch {
                setup: Some("--\nnpm ci && echo \"done\""),
                ..WindowsLaunch::parse(&command[2..]).unwrap()
            };
            let command = after_setup.to_command(&command[0]);
            assert_eq!(WindowsLaunch::parse(&command[2..]), Some(after_setup));
            assert_eq!(managed_launch_program(&command), Some(provider[0].as_str()));
        }
        for broken in [
            &["stable"][..],
            &["stable", "--"],
            &["stable", "claude.exe"],
            &["stable", "--setup", "", "--", "claude.exe"],
            &["stable", "--setup", "npm ci"],
            &[],
        ] {
            assert_eq!(WindowsLaunch::parse(&strings(broken)), None, "{broken:?}");
        }
    }

    #[test]
    fn windows_hooks_survive_setup_resume_and_a_channel_command_refresh() {
        let launcher = "dure-control-plane.exe";
        let hook = r"C:\a & b\managed-pi-extension.mjs";
        let recorded = strings(&[
            launcher,
            "managed-launch",
            "stable",
            "--commands",
            "old",
            "--hook",
            hook,
            "--",
            "pi.exe",
            "--resume",
            "exact",
        ]);
        let launch = WindowsLaunch::from_command(launcher, &recorded[1..]).unwrap();
        assert_eq!(launch.hook, Some(hook));
        assert_eq!(launch.to_command(launcher), recorded);
        let setup = WindowsLaunch {
            setup: Some("echo ready"),
            ..launch
        };
        let updated = managed_launch_with_command_directory(&setup.to_command(launcher), |_| {
            Some("new".into())
        })
        .unwrap();
        let refreshed = WindowsLaunch::from_command(launcher, &updated[1..]).unwrap();
        assert_eq!(
            refreshed,
            WindowsLaunch {
                command_directory: Some("new"),
                ..setup
            }
        );
        assert_eq!(managed_launch_program(&updated), Some("pi.exe"));
        assert_eq!(refreshed.arguments, ["--resume", "exact"]);
        assert!(
            WindowsLaunch::parse(&strings(&["stable", "--hook", "", "--", "pi.exe"])).is_none()
        );
    }

    #[test]
    fn a_wrapped_launch_names_the_provider_program_after_its_layers() {
        let mut command =
            unix_managed_launch_prefix("stable", Some(Path::new("/cli/versions/0.2.70/commands")));
        command.extend(strings(&["/opt/homebrew/bin/claude", "--resume", "id"]));
        assert_eq!(
            managed_launch_program(&command),
            Some("/opt/homebrew/bin/claude")
        );

        let mut without_directory = unix_managed_launch_prefix("stable", None);
        without_directory.push("/usr/local/bin/codex".into());
        assert_eq!(
            managed_launch_program(&without_directory),
            Some("/usr/local/bin/codex")
        );
    }

    #[test]
    fn a_recorded_launch_with_an_older_unset_list_is_still_recognized() {
        // The shape of a rehost recipe recorded by 0.2.68, with a shorter
        // `unset` list than this release builds.
        let recorded = strings(&[
            "/bin/sh",
            "-c",
            "if [ -n \"$1\" ]; then PATH=\"$1:${PATH:-}\"; export PATH; fi; shift; exec \"$@\"",
            "dure-managed-environment",
            "/cli/versions/0.2.68/commands",
            "/bin/sh",
            "-c",
            "unset DURE_APP_CHANNEL HEBBIAN_APP_CHANNEL; export DURE_APP_CHANNEL=\"$1\"; shift; exec \"$@\"",
            "dure-managed-environment",
            "stable",
            "/opt/homebrew/Caskroom/claude-code@latest/2.1.325/claude",
            "--dangerously-skip-permissions",
            "--resume",
            "__HMUX_EXACT_CONVERSATION_ID__",
        ]);
        assert_eq!(
            managed_launch_program(&recorded),
            Some("/opt/homebrew/Caskroom/claude-code@latest/2.1.325/claude")
        );
    }

    #[test]
    fn a_recorded_launch_is_rebuilt_with_the_directory_its_path_layer_maps_to() {
        let mut recorded =
            unix_managed_launch_prefix("stable", Some(Path::new("/cli/versions/0.2.70/commands")));
        recorded.extend(strings(&["/opt/provider", "--resume", "id"]));
        let refreshed = managed_launch_with_command_directory(&recorded, |directory| {
            assert_eq!(directory, Path::new("/cli/versions/0.2.70/commands"));
            Some(PathBuf::from("/cli/bin"))
        })
        .unwrap();
        let mut expected = unix_managed_launch_prefix("stable", Some(Path::new("/cli/bin")));
        expected.extend(strings(&["/opt/provider", "--resume", "id"]));
        assert_eq!(refreshed, expected);
        assert_eq!(managed_launch_program(&refreshed), Some("/opt/provider"));
    }

    #[test]
    fn a_launch_recorded_on_windows_is_rebuilt_as_well() {
        let launch = |directory| {
            let mut command =
                windows_managed_launch_prefix("dure-control-plane", "stable", directory);
            command.extend(strings(&["claude.exe", "--resume", "a & b"]));
            command
        };
        let recorded = launch(Some("old"));
        assert_eq!(
            managed_launch_with_command_directory(&recorded, |directory| {
                assert_eq!(directory, Path::new("old"));
                Some("new".into())
            }),
            Some(launch(Some("new")))
        );
        let after_setup = |directory| {
            WindowsLaunch {
                setup: Some("npm ci"),
                ..WindowsLaunch::parse(&launch(directory)[2..]).unwrap()
            }
            .to_command("dure-control-plane")
        };
        assert_eq!(
            managed_launch_with_command_directory(&after_setup(Some("old")), |_| {
                Some("new".into())
            }),
            Some(after_setup(Some("new")))
        );
        for (recorded, current) in [(&recorded, "old"), (&launch(None), "new")] {
            assert_eq!(
                managed_launch_with_command_directory(recorded, |_| Some(current.into())),
                None
            );
        }
    }

    #[test]
    fn a_launch_keeps_its_command_when_no_directory_changes() {
        let mut recorded =
            unix_managed_launch_prefix("stable", Some(Path::new("/cli/versions/0.2.70/commands")));
        recorded.push("/opt/provider".into());
        let unchanged = |directory: &Path| Some(directory.to_path_buf());
        assert_eq!(
            managed_launch_with_command_directory(&recorded, unchanged),
            None
        );
        assert_eq!(
            managed_launch_with_command_directory(&recorded, |_| None),
            None
        );
        // No directory recorded, or no PATH layer at all: nothing to map.
        let mut without_directory = unix_managed_launch_prefix("stable", None);
        without_directory.push("/opt/provider".into());
        let mut environment_only = unix_managed_environment_prefix("stable");
        environment_only.push("/opt/provider".into());
        for command in [without_directory, environment_only] {
            assert_eq!(
                managed_launch_with_command_directory(&command, |_| {
                    panic!("a launch without a recorded directory has nothing to map")
                }),
                None
            );
        }
    }

    #[test]
    fn only_the_control_plane_owns_the_windows_launch_arguments() {
        for launcher in [
            "other.exe",
            "dure-control-plane.cmd",
            "my-dure-control-plane.exe",
        ] {
            let mut command = windows_managed_launch_prefix(launcher, "stable", Some("old"));
            command.push("qwen.exe".into());
            assert_eq!(managed_launch_program(&command), Some(launcher));
            assert_eq!(
                managed_launch_with_command_directory(&command, |_| Some("new".into())),
                None
            );
        }
    }

    #[test]
    fn other_commands_execute_their_own_first_argument() {
        assert_eq!(
            managed_launch_program(&strings(&["/usr/local/bin/codex", "resume"])),
            Some("/usr/local/bin/codex")
        );
        // A shell running some other script is not a Dure wrapper layer.
        let foreign = strings(&[
            "/bin/sh",
            "-c",
            "exec \"$@\"",
            "dure-managed-environment",
            "x",
            "/opt/provider",
        ]);
        assert_eq!(managed_launch_program(&foreign), Some("/bin/sh"));
        assert_eq!(managed_launch_program(&[]), None);
    }
}

#[cfg(all(test, unix))]
#[test]
fn approval_check_keeps_the_message_and_resume_target_out_of_the_probe() {
    use crate::fixture_executable::write_fixture_executable;
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("an omp");
    write_fixture_executable(
        &program,
        br#"#!/bin/sh
if [ "$1" = --help ]; then
  [ "$#" = 1 ] || exit 5
  if [ "$HELP" = stderr ]; then echo ' --approval-mode' >&2; exit 0; fi
  if [ "$HELP" = slow ]; then exec sleep 12; fi
  [ "$HELP" != failed ] || exit 6
  if [ "$HELP" = broken ]; then echo 'could not read --resume options'; exit 0; fi
  printf 'omp\n  --resume=<id>\n'
  if [ "$HELP" = current ]; then printf '  --approval-mode=<value>\n'; fi
  exit 0
fi
printf '%s\n' "$@"
"#,
    );
    let mut prefix = unix_approval_prefix("oh-my-pi");
    assert!(!prefix.is_empty());
    assert!(unix_approval_prefix("cline").is_empty());
    prefix.push(program.to_str().unwrap().into());
    assert_eq!(managed_launch_program(&prefix), program.to_str());
    for flag in ["--approval-mode=always-ask", "--approval-mode=yolo"] {
        for args in [
            ["--", "--approval-mode=yolo"],
            ["--resume", "15c6e93bd08a03fc"],
        ] {
            let run = |help| {
                Command::new(&prefix[0])
                    .args(&prefix[1..])
                    .arg(flag)
                    .args(args)
                    .env("HELP", help)
                    .output()
                    .unwrap()
            };
            let current = run("current");
            assert!(current.status.success());
            let rest = args.join("\n") + "\n";
            assert_eq!(current.stdout, format!("{flag}\n{rest}").as_bytes());
            let old = run("old");
            assert!(old.status.success());
            assert_eq!(old.stdout, rest.as_bytes());
            assert!(String::from_utf8_lossy(&old.stderr).contains("own approval rules"));
            if args[0] == "--" && flag.ends_with("always-ask") {
                let before = std::time::Instant::now();
                let slow = run("slow");
                assert!(before.elapsed() < std::time::Duration::from_secs(8));
                assert!(slow.status.success());
                assert_eq!(slow.stdout, rest.as_bytes());
            }
            assert_eq!(run("stderr").stdout, current.stdout);
            for error in ["failed", "broken"] {
                let failed = run(error);
                assert!(failed.status.success());
                assert_eq!(failed.stdout, rest.as_bytes());
                assert!(String::from_utf8_lossy(&failed.stderr).contains("own approval rules"));
            }
        }
    }
}
