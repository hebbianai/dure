//! The settings layers of a Claude launch on an SSH Host, read there, for
//! the rule every launch applies
//! ([`dure_provider_adapter::claude_permission_mode`]).

use crate::remote_path::RemotePosixPath;
use dure_provider_adapter::claude_permission_mode::{self, SettingsLayer};

// The settings layers a Claude launch in `cwd` reads, read where it runs, for
// the rule in `dure_provider_adapter::claude_permission_mode`. It runs in the
// launch's login shell and provider state environment, so the config
// directory is the one Claude uses. The directories mirror `ProjectRoots` in
// `dure-provider-profile`: the working directory, the repository's top level
// and the canonical git root (the main checkout of a linked worktree). Only a
// missing file is absent; a FIFO, device or oversized file is never waited on
// or read. Settings can hold secrets, so of each layer only the
// `permissions.defaultMode` it stores crosses SSH stdout. Nothing is written.
const CLAUDE_SETTINGS_LAYERS_SCRIPT: &str = r#"import json, os, stat, subprocess, sys

def refuse(constant):
    raise ValueError(constant)

def layer(text):
    document = json.loads(text, parse_constant=refuse)
    # What Dure's own parser refuses too: numbers out of range, lone surrogates.
    json.dumps(document, ensure_ascii=False, allow_nan=False).encode('utf-8')
    if not isinstance(document, dict): return 'unreadable'
    permissions = document.get('permissions')
    return {'defaultMode': permissions['defaultMode']} if isinstance(permissions, dict) and 'defaultMode' in permissions else {}

def read(path, limit):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
    except FileNotFoundError:
        return 'absent'
    except OSError:
        return 'unreadable'
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_size > limit: return 'unreadable'
        data = b''
        while len(data) <= limit:
            chunk = os.read(fd, 1048576)
            if not chunk: return layer(data.decode('utf-8'))
            data += chunk
        return 'unreadable'
    except (OSError, ValueError, RecursionError):
        return 'unreadable'
    finally:
        os.close(fd)

def git(directory, argument):
    environment = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
    try:
        output = subprocess.run(['git', '--no-replace-objects', '-C', directory, '-c', 'core.hooksPath=/dev/null', 'rev-parse', argument],
            env=environment, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            timeout=10, check=True).stdout.decode('utf-8')
    except (OSError, subprocess.SubprocessError, UnicodeDecodeError):
        raise ValueError('git_failed') from None
    if not output.endswith('\n') or len(output) < 2 or '\n' in output[:-1]: raise ValueError('git_failed')
    # Git names the common directory relative to the one it ran in.
    return os.path.realpath(os.path.join(directory, output[:-1]))

def roots(cwd):
    directory = os.path.realpath(cwd)
    if not os.path.isdir(directory): raise ValueError('cwd_invalid')
    path, repository = directory, False
    while not repository:
        repository = os.path.exists(os.path.join(path, '.git'))
        if os.path.dirname(path) == path: break
        path = os.path.dirname(path)
    if not repository: return [directory]
    toplevel = git(directory, '--show-toplevel')
    common = git(toplevel, '--git-common-dir')
    return [directory, toplevel, os.path.dirname(common) if os.path.basename(common) == '.git' else toplevel]

try:
    spec = json.loads(sys.argv[1])
    layers = []
    for root in roots(spec['cwd']):
        for name in spec['project']:
            if os.path.join(root, name) not in layers: layers.append(os.path.join(root, name))
    config = os.environ.get('CLAUDE_CONFIG_DIR', os.path.join(os.path.expanduser('~'), '.claude'))
    user = read(os.path.join(config, spec['user']), spec['limit']) if os.path.isabs(config) else 'unreadable'
    print(json.dumps({'user': user, 'project': [read(path, spec['limit']) for path in layers]}))
except Exception as error:
    print(str(error) if isinstance(error, ValueError) and str(error) in ('cwd_invalid', 'git_failed') else 'layers_unavailable', file=sys.stderr)
    sys.exit(1)
"#;

/// The permission mode a Claude launch in `cwd` declares for its account
/// ([`claude_permission_mode`]), from the settings layers on the remote host.
/// An error only means the mode is unknown; it never stops the launch.
pub(super) fn stored_mode(
    cwd: &str,
    environment: &hmux_client::ProviderStateEnvironment,
    exec: &mut impl FnMut(&str, Option<&str>) -> Result<crate::ssh::ExecResult, String>,
) -> Result<Option<String>, &'static str> {
    let result = exec(&command(cwd, environment)?, None).map_err(|_| "transport_failed")?;
    if result.code != 0 {
        let reported = result.stderr.lines().last().unwrap_or_default().trim();
        return Err(match reported {
            "cwd_invalid" => "cwd_invalid",
            "git_failed" => "git_failed",
            _ => "unavailable",
        });
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Read {
        #[serde(rename = "defaultMode", default)]
        default_mode: Option<serde_json::Value>,
    }
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Layer {
        Read(Read),
        Missing(String),
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Layers {
        user: Layer,
        project: Vec<Layer>,
    }
    let layer = |layer: Layer| match layer {
        Layer::Read(Read { default_mode }) => SettingsLayer::Read { default_mode },
        Layer::Missing(state) if state == "absent" => SettingsLayer::Absent,
        Layer::Missing(_) => SettingsLayer::Unreadable,
    };
    // A login profile may print before the reader does.
    let reported = result
        .stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty());
    let layers: Layers = reported
        .and_then(|line| serde_json::from_str(line).ok())
        .ok_or("report_invalid")?;
    Ok(claude_permission_mode::offered(
        layer(layers.user),
        layers.project.into_iter().map(layer),
    ))
}

/// Run the settings-layer reader as Claude itself starts: with the launch's
/// provider state environment, in the login shell [`super::launch_command`]
/// uses.
fn command(
    cwd: &str,
    environment: &hmux_client::ProviderStateEnvironment,
) -> Result<String, &'static str> {
    let cwd = RemotePosixPath::from_absolute(cwd).map_err(|_| "cwd_invalid")?;
    let spec = serde_json::json!({
        "cwd": cwd.as_str(),
        "user": claude_permission_mode::USER_SETTINGS_FILE,
        "project": claude_permission_mode::PROJECT_SETTINGS_FILES,
        "limit": claude_permission_mode::MAX_LAYER_BYTES,
    });
    let shell_name = |name: &str| {
        (!name.starts_with(|c: char| c.is_ascii_digit())
            && !name.is_empty()
            && name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()))
        .then_some(())
        .ok_or("environment_invalid")
    };
    let mut command = String::new();
    for name in environment.removals() {
        shell_name(name)?;
        command.push_str(&format!("unset {name}; "));
    }
    for (name, value) in environment.values() {
        shell_name(name)?;
        let value = crate::shell_words::quote(value);
        command.push_str(&format!("{name}={value}; export {name}; "));
    }
    command.push_str(&format!(
        "exec /bin/sh -lc {reader} dure-claude-settings {script} {spec}",
        reader = crate::shell_words::quote(r#"exec python3 -c "$1" "$2""#),
        script = crate::shell_words::quote(CLAUDE_SETTINGS_LAYERS_SCRIPT),
        spec = crate::shell_words::quote(&spec.to_string()),
    ));
    Ok(command)
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::ProviderStart;
    use super::*;

    /// A remote host's home with the provider-default Claude config directory,
    /// a Dure account profile and a project. Commands run here as the SSH
    /// session would run them there.
    struct ClaudeFixture {
        _root: tempfile::TempDir,
        home: std::path::PathBuf,
        project: std::path::PathBuf,
        runtime: crate::remote_hmux_install::RemoteHmuxRuntimeLocation,
    }

    impl ClaudeFixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().canonicalize().unwrap().join("Dure's home");
            let project = home.join("project");
            for directory in [&home.join(".claude"), &home.join("account"), &project] {
                std::fs::create_dir_all(directory).unwrap();
            }
            let runtime = crate::remote_hmux_install::RemoteHmuxRuntimeLocation::fixture(
                home.to_str().unwrap(),
                &format!(
                    "{}/{}",
                    home.display(),
                    hmux_client::gateway_invocation::RUNTIME_HOME_PATH
                ),
            );
            Self {
                _root: root,
                home,
                project,
                runtime,
            }
        }

        /// Store `mode` in the user settings of the account at `config`.
        fn store(&self, config: &std::path::Path, mode: &str) -> Vec<u8> {
            let settings = serde_json::json!({
                "env": { "ANTHROPIC_API_KEY": "private-settings-secret" },
                "permissions": { "defaultMode": mode, "allow": ["Bash(ls)"] },
            });
            let bytes = settings.to_string().into_bytes();
            std::fs::write(config.join("settings.json"), &bytes).unwrap();
            bytes
        }

        fn provider_default() -> hmux_client::ProviderStateEnvironment {
            hmux_client::ProviderStateEnvironment::from_mutations(
                Default::default(),
                ["CLAUDE_CONFIG_DIR".to_string()].into(),
            )
            .unwrap()
        }

        fn account(&self) -> hmux_client::ProviderStateEnvironment {
            hmux_client::ProviderStateEnvironment::new(
                [(
                    "CLAUDE_CONFIG_DIR".to_string(),
                    self.home.join("account").to_string_lossy().into_owned(),
                )]
                .into(),
            )
            .unwrap()
        }

        fn run(&self, command: &str, stdin: Option<&str>) -> crate::ssh::ExecResult {
            use std::io::Write;
            let mut child = std::process::Command::new("/bin/sh")
                .args(["-c", command])
                .env_clear()
                .env("HOME", &self.home)
                .env("PATH", "/usr/bin:/bin")
                .env("CLAUDE_CONFIG_DIR", self.home.join("an-inherited-config"))
                .current_dir(&self.home)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(stdin.unwrap_or_default().as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            crate::ssh::ExecResult {
                code: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8(output.stdout).unwrap(),
                stderr: String::from_utf8(output.stderr).unwrap(),
            }
        }

        fn mode(
            &self,
            cwd: &std::path::Path,
            environment: &hmux_client::ProviderStateEnvironment,
        ) -> Result<Option<String>, &'static str> {
            stored_mode(cwd.to_str().unwrap(), environment, &mut |command, stdin| {
                Ok(self.run(command, stdin))
            })
        }

        /// The settings document a launch in the project publishes, with the
        /// reader's command answered by `reader` instead of the host.
        fn published(
            &self,
            environment: &hmux_client::ProviderStateEnvironment,
            start: ProviderStart,
            mut reader: impl FnMut(&str) -> Result<crate::ssh::ExecResult, String>,
        ) -> serde_json::Value {
            let integration = super::super::ensure_with(
                "claude",
                &self.runtime,
                self.project.to_str().unwrap(),
                environment,
                start,
                serde_json::Map::new(),
                &mut |command, stdin| {
                    if command.contains("dure-claude-settings") {
                        reader(command)
                    } else {
                        Ok(self.run(command, stdin))
                    }
                },
            )
            .unwrap();
            let Some(dure_app::ProviderRuntimeIntegrationV1::SettingsFile { path }) = integration
            else {
                panic!("a remote Claude launch publishes its settings document");
            };
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        }

        fn git(&self, directory: &std::path::Path, arguments: &[&str]) {
            let status = std::process::Command::new("git")
                .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(arguments)
                .current_dir(directory)
                .env("HOME", &self.home)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .status()
                .unwrap();
            assert!(status.success(), "git {arguments:?}");
        }
    }

    #[test]
    fn remote_claude_declares_the_remote_accounts_stored_mode() {
        let f = ClaudeFixture::new();
        let provider_default = f.store(&f.home.join(".claude"), "acceptEdits");
        let account = f.store(&f.home.join("account"), "plan");
        for (environment, stored) in [
            (ClaudeFixture::provider_default(), "acceptEdits"),
            (f.account(), "plan"),
        ] {
            let settings =
                f.published(&environment, ProviderStart::InWorkingDirectory, |command| {
                    let reported = f.run(command, None);
                    // Of each layer, only its permission mode leaves the host.
                    assert!(!reported.stdout.contains("private-settings-secret"));
                    assert!(!reported.stdout.contains("Bash(ls)"));
                    Ok(reported)
                });
            assert_eq!(
                settings["permissions"],
                serde_json::json!({ "defaultMode": stored })
            );
            assert!(settings["hooks"]["SessionStart"].is_array());
        }
        // The accounts' own files stay as they are.
        assert_eq!(
            std::fs::read(f.home.join(".claude/settings.json")).unwrap(),
            provider_default
        );
        assert_eq!(
            std::fs::read(f.home.join("account/settings.json")).unwrap(),
            account
        );
        assert!(!f.home.join(".claude.json").exists());
        assert!(!f.home.join("account/.claude.json").exists());
    }

    #[test]
    fn remote_claude_keeps_a_project_or_local_mode_and_never_guesses() {
        let f = ClaudeFixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        let environment = ClaudeFixture::provider_default();
        // A linked worktree whose main checkout sets a local mode.
        let main = f.home.join("repository");
        let linked = f.home.join("repository linked");
        std::fs::create_dir(&main).unwrap();
        f.git(&main, &["init", "--quiet"]);
        f.git(
            &main,
            &["commit", "--quiet", "--allow-empty", "-m", "start"],
        );
        f.git(
            &main,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "linked",
                linked.to_str().unwrap(),
            ],
        );
        assert_eq!(
            f.mode(&linked, &environment),
            Ok(Some("acceptEdits".into()))
        );
        std::fs::create_dir(main.join(".claude")).unwrap();
        std::fs::write(
            main.join(".claude/settings.local.json"),
            r#"{"permissions":{"defaultMode":"plan"}}"#,
        )
        .unwrap();
        assert_eq!(f.mode(&linked, &environment), Ok(None));
        // The repository's top level, seen from one of its subdirectories.
        std::fs::create_dir(main.join("nested")).unwrap();
        assert_eq!(f.mode(&main.join("nested"), &environment), Ok(None));

        // A layer that cannot be read is never taken for an absent one.
        std::fs::create_dir(f.project.join(".claude")).unwrap();
        let local = f.project.join(".claude/settings.local.json");
        for unreadable in [
            "{ not json",
            r#"{"permissions":{"allow":[]},"size":1e400}"#,
            r#"{"permissions":{"allow":[]},"name":"\ud800"}"#,
        ] {
            // What Dure's own parser refuses on this computer.
            assert_eq!(
                dure_provider_adapter::claude_permission_mode::SettingsLayer::parse(
                    unreadable.as_bytes()
                ),
                SettingsLayer::Unreadable
            );
            std::fs::write(&local, unreadable).unwrap();
            assert_eq!(f.mode(&f.project, &environment), Ok(None), "{unreadable}");
        }
        std::fs::remove_file(&local).unwrap();
        let fifo = std::process::Command::new("mkfifo")
            .arg(&local)
            .status()
            .unwrap();
        assert!(fifo.success());
        assert_eq!(f.mode(&f.project, &environment), Ok(None), "FIFO");
        std::fs::remove_file(&local).unwrap();
        std::fs::File::create(&local)
            .unwrap()
            .set_len(claude_permission_mode::MAX_LAYER_BYTES + 1)
            .unwrap();
        assert_eq!(f.mode(&f.project, &environment), Ok(None), "oversized");
        std::fs::remove_file(&local).unwrap();
        assert_eq!(
            f.mode(&f.project, &environment),
            Ok(Some("acceptEdits".into()))
        );
        assert_eq!(
            f.mode(&f.home.join("missing"), &environment),
            Err("cwd_invalid")
        );
    }

    #[test]
    fn remote_claude_reads_the_config_directory_its_login_shell_sets() {
        let f = ClaudeFixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        let elsewhere = f.home.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        f.store(&elsewhere, "plan");
        // The SSH session's own variable is not the launch's.
        assert_eq!(
            f.mode(&f.project, &ClaudeFixture::provider_default()),
            Ok(Some("acceptEdits".into()))
        );
        // A login profile runs before Claude does, and may print.
        std::fs::write(
            f.home.join(".profile"),
            format!(
                "echo 'Welcome to the fixture host'\nCLAUDE_CONFIG_DIR={}; export CLAUDE_CONFIG_DIR\n",
                crate::shell_words::quote(elsewhere.to_str().unwrap())
            ),
        )
        .unwrap();
        assert_eq!(
            f.mode(&f.project, &ClaudeFixture::provider_default()),
            Ok(Some("plan".into()))
        );
    }

    #[test]
    fn remote_claude_declares_nothing_after_a_setup_command() {
        // A setup command runs first in Claude's own shell, and can change
        // its directory or the account it reads.
        let f = ClaudeFixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        let settings = f.published(
            &ClaudeFixture::provider_default(),
            ProviderStart::AfterSetupCommand,
            |_| panic!("no settings layers are read for a launch Dure cannot place"),
        );
        assert!(settings.get("permissions").is_none(), "{settings}");
        assert!(settings["hooks"]["SessionStart"].is_array());
    }

    #[test]
    fn remote_claude_launches_without_a_mode_when_its_layers_are_unknown() {
        let f = ClaudeFixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        let answer = |code: i32, stdout: &str| crate::ssh::ExecResult {
            code,
            stdout: stdout.into(),
            stderr: String::new(),
        };
        let readers: [Box<dyn Fn() -> Result<crate::ssh::ExecResult, String>>; 5] = [
            Box::new(|| Err("connection reset".into())),
            Box::new(move || Ok(answer(127, ""))),
            Box::new(move || Ok(answer(0, "not a report"))),
            Box::new(move || Ok(answer(0, r#"{"user":"absent"}"#))),
            Box::new(move || {
                Ok(answer(
                    0,
                    r#"{"user":{"defaultMode":"plan"},"project":[],"extra":1}"#,
                ))
            }),
        ];
        for reader in readers {
            let settings = f.published(
                &ClaudeFixture::provider_default(),
                ProviderStart::InWorkingDirectory,
                |_| reader(),
            );
            assert!(settings.get("permissions").is_none(), "{settings}");
            assert!(settings["hooks"]["SessionStart"].is_array());
        }
    }
}
