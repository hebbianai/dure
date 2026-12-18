//! `hmux remote-managed-attach --ssh-config-alias`, end to end (#2232): a real
//! session, its real gateway behind a real `sshd`, and real OpenSSH for every
//! jump host on the way.
//!
//! The attachment is not on a terminal here, so its input and output are the
//! session's own bytes: a line typed in comes back as `relayed:<line>`.
#![cfg(unix)]

mod route_lab;

use hmux_client::{LocalSession, LocalSessionCatalog, StandaloneCreateRequest};
use hmux_client::{SessionDescriptor, SessionSelector, StandaloneSessionCreator};
use route_lab::sshd_lab::{self, current_username};
use route_lab::{RouteLab, children, gone_by};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const HMUX: &str = env!("CARGO_BIN_EXE_hmux");
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
/// Ctrl-\ then `d`.
const DETACH: &[u8] = b"\x1cd";
/// The signals that end the command and its route.
const ENDING: [libc::c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM];

/// A session on the machine the lab's server stands for, which serves its
/// gateway to every login.
struct AttachLab {
    route: RouteLab,
    catalog: LocalSessionCatalog,
    session: LocalSession,
    descriptor: SessionDescriptor,
    _state: tempfile::TempDir,
}

impl AttachLab {
    fn start() -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let runtime = Path::new(HMUX).with_file_name("hmux-runtime");
        assert!(
            runtime.is_file(),
            "build hmux-runtime first: {}",
            runtime.display()
        );
        let session = StandaloneSessionCreator::new(runtime)
            .with_discovery_root(&discovery_root)
            .create(
                StandaloneCreateRequest::new(
                    std::env::current_dir().unwrap().canonicalize().unwrap(),
                    Some("attach-lab".to_string()),
                    vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        "while IFS= read -r line; do printf 'relayed:%s\\n' \"$line\"; done".into(),
                    ],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap()
            .session()
            .clone();
        let catalog = LocalSessionCatalog::new(&discovery_root);
        let descriptor = catalog
            .find(&SessionSelector::new(
                session.descriptor().session_id.clone(),
                Some(session.descriptor().workspace_id.clone()),
            ))
            .unwrap();
        let route = RouteLab::start_with(&format!(
            "ForceCommand {HMUX} --discovery-root {} mobile-gateway --role controller\n",
            discovery_root.display()
        ));
        Self {
            route,
            catalog,
            session,
            descriptor,
            _state: state,
        }
    }

    fn fence(&self) -> String {
        let descriptor = &self.descriptor;
        serde_json::json!({
            "workspace_id": descriptor.workspace_id,
            "session_id": descriptor.session_id,
            "runner_principal": descriptor.runner_principal,
            "runner_instance": descriptor.runner_instance,
            "channel_epoch": descriptor.channel_epoch,
            "host_instance_id": descriptor.host_instance_id,
            "terminal_epoch": descriptor.terminal_epoch,
        })
        .to_string()
    }

    /// The command as `dure attach` runs it, for a profile saved at
    /// `saved_host` with the keys in `pins`, following `alias`.
    fn attach(&self, alias: Option<&str>, saved_host: &str, pins: &Path) -> Command {
        self.attach_with(&self.route.lab.path("client_key"), alias, saved_host, pins)
    }

    /// [`Self::attach`], logging in with `identity`.
    fn attach_with(
        &self,
        identity: &Path,
        alias: Option<&str>,
        saved_host: &str,
        pins: &Path,
    ) -> Command {
        let mut attach = Command::new(HMUX);
        attach
            .args(["remote-managed-attach", &self.descriptor.session_id])
            .args(["--workspace", &self.descriptor.workspace_id])
            .args(["--host", saved_host])
            .args(["--port", &self.route.lab.port.to_string()])
            .args(["--user", &current_username()])
            .args(["--connect-timeout-ms", "10000", "--identity-file"])
            .arg(identity)
            .arg("--known-hosts-file")
            .arg(pins)
            .args(["--expected-fence-json", &self.fence()])
            .env("HOME", &self.route.home)
            .env("SHELL", "/bin/sh")
            .env("TMPDIR", self.route.temporary())
            .env_remove("HMUX")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(alias) = alias {
            attach.args(["--ssh-config-alias", alias]);
        }
        // A signal this test run was started to ignore would stay ignored.
        // SAFETY: `signal` is async-signal-safe.
        unsafe {
            attach.pre_exec(|| {
                for signal in ENDING {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        attach
    }

    fn attached(&self, alias: Option<&str>, saved_host: &str) -> Attached {
        let pins = self.route.pins(saved_host);
        Attached::start(self.attach(alias, saved_host, &pins))
    }

    /// What the command says when it attaches nothing.
    fn refused(&self, alias: &str, pins: &Path) -> Output {
        let output = self
            .attach(None, "127.0.0.1", pins)
            .arg(format!("--ssh-config-alias={alias}"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        output
    }
}

impl Drop for AttachLab {
    fn drop(&mut self) {
        let _ = self
            .session
            .terminate_standalone(&self.catalog, Duration::from_secs(2));
    }
}

/// A running attachment.
struct Attached {
    child: Child,
    shown: Arc<Mutex<Vec<u8>>>,
}

impl Attached {
    fn start(mut command: Command) -> Self {
        let mut child = command.spawn().unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let mut stdout = child.stdout.take().unwrap();
        let showing = Arc::clone(&shown);
        thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            while let Ok(read @ 1..) = stdout.read(&mut chunk) {
                showing.lock().unwrap().extend_from_slice(&chunk[..read]);
            }
        });
        Self { child, shown }
    }

    fn type_in(&mut self, bytes: &[u8]) {
        self.child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }

    /// Types `line` and waits for the session to answer it.
    fn relays(&mut self, line: &str) {
        self.type_in(format!("{line}\n").as_bytes());
        let answer = format!("relayed:{line}");
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        loop {
            let shown = String::from_utf8_lossy(&self.shown.lock().unwrap()).into_owned();
            if shown.contains(&answer) {
                return;
            }
            if self.child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
                let _ = self.child.kill();
                let mut said = String::new();
                let _ = self.child.stderr.take().unwrap().read_to_string(&mut said);
                panic!("no {answer:?} in {shown:?}; stderr: {said}");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The process group of the route's proxy, the attachment's one child.
    fn route_group(&self) -> i32 {
        let children = children(self.child.id());
        assert_eq!(children.len(), 1, "one proxy runs the route");
        children[0]
    }

    /// Detaches, and waits for the command to finish well.
    fn detach(mut self) {
        self.type_in(DETACH);
        let status = self.child.wait().unwrap();
        let mut said = String::new();
        let _ = self.child.stderr.take().unwrap().read_to_string(&mut said);
        assert!(status.success(), "{status}: {said}");
    }

    /// Sends the command `signal`, and returns the signal that ended it.
    fn ended_by(mut self, signal: libc::c_int) -> Option<libc::c_int> {
        let pid = i32::try_from(self.child.id()).unwrap();
        // SAFETY: the child is this test's own and not reaped yet.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.signal();
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                panic!("signal {signal} did not end the attachment");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Each detach leaves nothing of the route behind.
#[test]
fn an_attachment_takes_its_aliass_whole_route() {
    let lab = AttachLab::start();
    let mut logins = 0;
    for (alias, saved_host, hops, hops_by_hmux) in [
        ("one-jump", "127.0.0.1", 2, true),
        ("two-jumps", "127.0.0.1", 3, true),
        // The saved address reaches nothing: only the person's command does,
        // which is their own `ssh` with their own options for the hop.
        ("commanded", "192.0.2.1", 2, false),
    ] {
        let mut attached = lab.attached(Some(alias), saved_host);
        attached.relays(alias);
        logins += hops;
        assert_eq!(lab.route.await_logins(logins), logins, "{alias}");
        let group = attached.route_group();
        if hops_by_hmux {
            assert!(lab.route.hops_forwarded_nothing(), "{alias}");
        }
        attached.detach();
        assert!(
            gone_by(-group, Instant::now() + Duration::from_secs(1)),
            "a hop of {alias} outlived the attachment"
        );
        assert_eq!(
            lab.route.route_profiles_left(),
            Vec::<String>::new(),
            "{alias}"
        );
    }
}

#[test]
fn a_direct_alias_and_no_alias_are_dialled_without_a_proxy() {
    let lab = AttachLab::start();
    for (alias, logins) in [(Some("direct"), 1), (None, 2)] {
        let mut attached = lab.attached(alias, "127.0.0.1");
        attached.relays("straight");
        assert_eq!(children(attached.child.id()), Vec::<i32>::new());
        attached.detach();
        assert_eq!(lab.route.await_logins(logins), logins);
    }
}

#[test]
fn a_refused_route_is_told_before_any_login() {
    let lab = AttachLab::start();
    let pins = lab.route.pins("127.0.0.1");
    let untrusted = said(&lab.refused("second-hop-unknown", &pins));
    assert!(
        untrusted.contains("hmux_ssh_jump_host_untrusted")
            && untrusted.contains("the jump host stranger has no enrolled known_hosts key"),
        "{untrusted}"
    );
    let lost = said(&lab.refused("gone", &pins));
    assert!(lost.contains("hmux_ssh_alias_lost"), "{lost}");
    for word in ["-oProxyCommand=true", "$(id)", "two words"] {
        let refused = said(&lab.refused(word, &pins));
        assert!(refused.contains("hmux_ssh_route_unavailable"), "{refused}");
    }
    assert_eq!(lab.route.logins(), 0);
}

#[test]
fn a_jump_host_that_stops_the_route_is_named() {
    let lab = AttachLab::start();
    let pins = lab.route.pins("127.0.0.1");
    for (alias, words) in [
        (
            "second-closed",
            "the connection to the jump host closed was refused",
        ),
        (
            "first-locked",
            "the jump host locked refused the sign-in. Check the user and key your SSH config uses for locked",
        ),
        (
            "second-changed",
            "the host key of the jump host changed doesn't match the one this computer trusts. Ask whoever runs changed whether the key was changed",
        ),
        (
            "second-silent",
            "the jump host silent didn't answer in time",
        ),
    ] {
        let refused = said(&lab.refused(alias, &pins));
        assert!(refused.contains(words), "{alias}: {refused}");
    }
}

#[test]
fn only_a_pinned_key_is_accepted_at_the_end_of_the_route() {
    let lab = AttachLab::start();
    sshd_lab::keygen("ed25519", &lab.route.lab.path("other_key"));
    let other_key = std::fs::read_to_string(lab.route.lab.path("other_key.pub")).unwrap();
    let port = lab.route.lab.port;
    let write = |name: &str, lines: String| -> PathBuf {
        let pins = lab.route.lab.path(name);
        std::fs::write(&pins, lines).unwrap();
        std::fs::set_permissions(&pins, PermissionsExt::from_mode(0o600)).unwrap();
        pins
    };
    let other = write("other-pins", format!("[127.0.0.1]:{port} {other_key}"));
    let refused = said(&lab.refused("one-jump", &other));
    assert!(refused.contains("hmux_ssh_host_key_rejected"), "{refused}");
    // The jump host was logged in to; the endpoint never was.
    assert_eq!(lab.route.await_logins(1), 1);

    // A name that pins a pool of machines accepts any of them.
    let pool = write(
        "pool-pins",
        format!(
            "[127.0.0.1]:{port} {other_key}[127.0.0.1]:{port} {}\n",
            lab.route.host_key_line()
        ),
    );
    let mut attached = Attached::start(lab.attach(Some("one-jump"), "127.0.0.1", &pool));
    attached.relays("pooled");
    attached.detach();
}

/// The endpoint is reached and trusted, and then refuses the login.
#[test]
fn a_refused_login_leaves_nothing_of_the_route() {
    let lab = AttachLab::start();
    // The jump host is sent the key its own configuration names.
    let identity = lab.route.lab.path("stranger_key");
    sshd_lab::keygen("ed25519", &identity);
    let pins = lab.route.pins("127.0.0.1");
    let output = lab
        .attach_with(&identity, Some("one-jump"), "127.0.0.1", &pins)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        said(&output).contains("hmux_ssh_authentication_refused"),
        "{output:?}"
    );
    assert_eq!(lab.route.await_logins(1), 1);
    assert_eq!(lab.route.route_profiles_left(), Vec::<String>::new());
}

/// A closed terminal, an interrupt or a quit while connecting, and `kill`.
#[test]
fn the_route_ends_with_an_attachment_a_signal_ends() {
    let lab = AttachLab::start();
    for signal in ENDING {
        let mut attached = lab.attached(Some("two-jumps"), "127.0.0.1");
        attached.relays("signalled");
        let group = attached.route_group();
        assert_eq!(attached.ended_by(signal), Some(signal));
        assert!(
            gone_by(-group, Instant::now() + Duration::from_secs(1)),
            "a hop outlived an attachment that signal {signal} ended"
        );
        assert_eq!(lab.route.route_profiles_left(), Vec::<String>::new());
    }
}

/// Nothing runs in a killed command, so its hops end as their input does.
#[test]
fn no_hop_outlives_a_killed_attachment() {
    let lab = AttachLab::start();
    let mut attached = lab.attached(Some("two-jumps"), "127.0.0.1");
    attached.relays("killed");
    let group = attached.route_group();
    assert_eq!(attached.ended_by(libc::SIGKILL), Some(libc::SIGKILL));
    assert!(
        gone_by(-group, Instant::now() + Duration::from_secs(5)),
        "a hop outlived its killed attachment"
    );
}
