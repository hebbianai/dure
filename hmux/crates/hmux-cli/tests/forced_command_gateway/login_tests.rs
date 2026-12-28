//! A phone's key starts sessions only if it was paired for that.
//!
//! What a connection may start, end or type into is read from the gateway's
//! own command line. A key's `authorized_keys` line fixes that line and a phone
//! cannot change it, whatever it asks sshd for. A line that says nothing of who
//! opened it is also refused when sshd ran it in place of a request. These
//! tests make every request
//! a client can make on a session channel — a shell, a command, a subsystem and
//! an empty command — through each line pairing writes, against a real `sshd`
//! of this lab's own, and then the person's own login: a Dure that says who it
//! is, and an older one that doesn't.
//!
//! The account the gateway runs as is this lab's: `HOME` is a directory of the
//! lab's, set by the `environment=` options of each key line, so the gateway
//! reads that directory's `.ssh` and `.hmux` and never the real ones.

use super::*;
use hmux_client::gateway_invocation::{
    GATEWAY_INVOCATION, GatewayLogin, gateway_invocation_for, pairing_invocation,
};
use hmux_client::{SessionProbeStatus, probe_local_session_exact};
use hmux_host::local_protocol::Input;
use hmux_ssh_transport::{
    ExecBudget, HostKeyPolicy, SshAuthentication, SshEndpoint, SshExecConfig,
    execute_bounded_with_input_over_ssh,
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The four requests a client can make on a session channel. Under a forced
/// command each one runs the line the key is bound to; they differ only in
/// what sshd leaves in the gateway's environment.
#[derive(Clone, Copy, Debug)]
enum Request {
    Shell,
    Command,
    Subsystem,
    EmptyCommand,
}

const REQUESTS: [Request; 4] = [
    Request::Shell,
    Request::Command,
    Request::Subsystem,
    Request::EmptyCommand,
];

/// The subsystem this lab's sshd offers, so a subsystem request reaches the
/// forced command instead of failing in sshd.
const SUBSYSTEM: &str = "lab-subsystem";

/// A line pairing can write: watching or typing, with or without
/// `--allow-create`.
#[derive(Clone, Copy, Debug)]
struct PhoneLine {
    typing: bool,
    allow_create: bool,
}

const PHONE_LINES: [PhoneLine; 4] = [
    PhoneLine {
        typing: false,
        allow_create: false,
    },
    PhoneLine {
        typing: true,
        allow_create: false,
    },
    PhoneLine {
        typing: false,
        allow_create: true,
    },
    PhoneLine {
        typing: true,
        allow_create: true,
    },
];

const WATCHING: PhoneLine = PHONE_LINES[0];
const STARTING: PhoneLine = PHONE_LINES[2];

impl PhoneLine {
    /// The forced command exactly as pairing composes it.
    fn forced_command(self) -> String {
        pairing_invocation(self.typing, self.allow_create)
    }
}

/// Where this lab's sshd reads the account's keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeysAt {
    /// `~/.ssh/authorized_keys` of the account, sshd's default.
    Home,
    /// A file elsewhere, as on a server whose sshd is set up to read keys
    /// from another place. The account's `~/.ssh` has no key file.
    Elsewhere,
}

/// One account on a lab sshd: its home, its sessions and two keys, the
/// phone's and the person's own.
struct Account {
    lab: SshdLab,
    home: PathBuf,
    discovery_root: PathBuf,
    catalog: LocalSessionCatalog,
}

impl Account {
    fn start(keys_at: KeysAt) -> Self {
        let lab = SshdLab::start_with_extra(None, &format!("Subsystem {SUBSYSTEM} /bin/cat\n"));
        let home = lab.path("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::create_dir_all(lab.path("tmp")).unwrap();
        // What `$HOME/.local/bin/hmux` in the pairing line runs: this build,
        // with its runtime beside it, as the installer links both
        // (scripts/install-hmux.sh). On macOS `current_exe()` keeps the link's
        // path, so the gateway looks for the runtime in this folder.
        std::os::unix::fs::symlink(hmux(), home.join(".local/bin/hmux")).unwrap();
        std::os::unix::fs::symlink(runtime_executable(), home.join(".local/bin/hmux-runtime"))
            .unwrap();
        if keys_at == KeysAt::Home {
            // sshd reads the file the gateway reads, the account's own.
            std::os::unix::fs::symlink(
                lab.path("authorized_keys"),
                home.join(".ssh/authorized_keys"),
            )
            .unwrap();
        }
        keygen(&lab.path("person_key"), "lab-person");
        let discovery_root = lab.path("discovery");
        let catalog = LocalSessionCatalog::new(&discovery_root);
        Self {
            lab,
            home,
            discovery_root,
            catalog,
        }
    }

    /// The options every key line carries, so the gateway runs in this lab's
    /// account, serves this lab's sessions and saves pastes in this lab.
    fn environment(&self) -> String {
        format!(
            "environment=\"HOME={}\",environment=\"HMUX_DISCOVERY_ROOT={}\",\
             environment=\"TMPDIR={}\"",
            self.home.display(),
            self.discovery_root.display(),
            self.lab.path("tmp").display(),
        )
    }

    fn person_public_key(&self) -> String {
        std::fs::read_to_string(self.lab.path("person_key.pub"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// The line `phone` binds the phone's key to, as pairing writes it, with
    /// this lab's environment after `restrict`.
    fn phone_entry(&self, phone: PhoneLine) -> String {
        format!(
            "command=\"{}\",restrict,{} {}",
            phone
                .forced_command()
                .replace('\\', "\\\\")
                .replace('"', "\\\""),
            self.environment(),
            self.lab.public_key(),
        )
    }

    /// Binds the phone's key to `phone`, if any, beside the person's own key,
    /// which has no forced command.
    fn authorize(&self, phone: Option<PhoneLine>) {
        let mut lines = vec![format!(
            "{} {}",
            self.environment(),
            self.person_public_key()
        )];
        lines.extend(phone.map(|phone| self.phone_entry(phone)));
        std::fs::write(self.lab.path("authorized_keys"), lines.join("\n") + "\n").unwrap();
    }

    /// Binds the person's own key to `wrapper`, a forced command that runs
    /// what the client asks for, with no phone key beside it.
    fn authorize_person_through(&self, wrapper: &str) {
        std::fs::write(
            self.lab.path("authorized_keys"),
            format!(
                "command=\"{}\",{} {}\n",
                wrapper.replace('\\', "\\\\").replace('"', "\\\""),
                self.environment(),
                self.person_public_key()
            ),
        )
        .unwrap();
    }

    /// Where Hmux keeps its own record of paired phones in this account.
    fn record_path(&self) -> PathBuf {
        self.home.join(".hmux/paired-devices.json")
    }

    /// Hmux's own record of paired phones, with one device bound to `phone`,
    /// if any.
    fn record_of(&self, phone: Option<PhoneLine>) -> Vec<u8> {
        let devices: Vec<serde_json::Value> = phone
            .map(|phone| {
                serde_json::json!({
                    "device_id": "lab-phone",
                    "device_name": "Lab phone",
                    "fingerprint": public_key_fingerprint(&self.lab.path("client_key.pub")),
                    "authorized_keys_entry": self.phone_entry(phone),
                    "paired_at_unix_ms": 1,
                    "hosts": []
                })
            })
            .into_iter()
            .collect();
        serde_json::to_vec(&serde_json::json!({ "version": 1, "devices": devices })).unwrap()
    }

    /// Writes Hmux's own record of paired phones in this account, with one
    /// device bound to `phone`.
    fn record_paired_phone(&self, phone: PhoneLine) {
        let record = self.record_path();
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(record, self.record_of(Some(phone))).unwrap();
    }

    /// Sends one request document through the phone's key.
    fn ask_as_phone(&self, request: Request, document: &serde_json::Value) -> serde_json::Value {
        self.ask(
            &self.lab.path("client_key"),
            request,
            // Discarded by sshd: the phone's key runs its forced command. A
            // gateway that ever reached this string would fail to start.
            "this-string-is-discarded-by-the-forced-command",
            document,
        )
    }

    /// Sends one request document through the person's own key, which runs
    /// `command`.
    fn ask_as_person(&self, command: &str, document: &serde_json::Value) -> serde_json::Value {
        self.ask(
            &self.lab.path("person_key"),
            Request::Command,
            command,
            document,
        )
    }

    /// Opens a channel through the person's own key, which runs `command`,
    /// to speak frames on.
    fn open_as_person(&self, command: &str) -> SshRelay {
        self.lab
            .relay_with_key(&self.lab.path("person_key"), command)
    }

    fn ask(
        &self,
        key: &Path,
        request: Request,
        command: &str,
        document: &serde_json::Value,
    ) -> serde_json::Value {
        let payload = serde_json::to_vec(document).unwrap();
        let mut framed = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        framed.extend_from_slice(&payload);
        let (stdout, diagnostics) = match request {
            Request::EmptyCommand => self.exec_empty_command(key, &framed),
            Request::Shell | Request::Command | Request::Subsystem => {
                self.run_ssh(key, request, command, &framed)
            }
        };
        let mut documents = documents_in(&stdout);
        assert_eq!(
            documents.len(),
            1,
            "{request:?} must be answered with one document; {diagnostics}; sshd log: {}",
            std::fs::read_to_string(self.lab.path("sshd.log")).unwrap_or_default()
        );
        documents.pop().unwrap()
    }

    /// OpenSSH's client, which asks for a shell when given no command and for
    /// a subsystem with `-s`.
    fn run_ssh(
        &self,
        key: &Path,
        request: Request,
        command: &str,
        input: &[u8],
    ) -> (Vec<u8>, String) {
        let mut ssh = Command::new("ssh");
        ssh.args(["-F", "/dev/null", "-T"])
            .arg("-p")
            .arg(self.lab.port.to_string())
            .arg("-i")
            .arg(key)
            .args([
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "StrictHostKeyChecking=no",
                "-o",
                "UserKnownHostsFile=/dev/null",
                "-o",
                "LogLevel=ERROR",
                "-o",
                "BatchMode=yes",
            ]);
        if matches!(request, Request::Subsystem) {
            ssh.arg("-s");
        }
        ssh.arg(format!("{}@127.0.0.1", current_username()));
        match request {
            Request::Shell => {}
            Request::Command => {
                ssh.arg(command);
            }
            Request::Subsystem => {
                ssh.arg(SUBSYSTEM);
            }
            Request::EmptyCommand => unreachable!("OpenSSH sends no empty command"),
        }
        let mut child = ssh
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let (sender, finished) = mpsc::channel();
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.read_to_end(&mut out);
            let _ = sender.send(out);
        });
        let stderr = thread::spawn(move || read_bounded_diagnostic(&mut stderr));
        let out = finished.recv_timeout(FRAME_TIMEOUT).unwrap_or_else(|_| {
            let _ = child.kill();
            panic!("{request:?} got no answer before the deadline")
        });
        let status = child.wait();
        (
            out,
            format!("ssh status {status:?}; stderr: {}", stderr.join().unwrap()),
        )
    }

    /// Dure's own SSH client, the only one here that sends an exec request
    /// whose command is empty.
    ///
    /// sshd reads a key's line when the key signs in, and Dure keeps its
    /// connections. Each call names the key once more than the last, which
    /// makes a login of its own: the line under test is the one on file now.
    fn exec_empty_command(&self, key: &Path, input: &[u8]) -> (Vec<u8>, String) {
        static LOGINS: AtomicUsize = AtomicUsize::new(1);
        let key = std::fs::read_to_string(key).unwrap();
        let mut config = SshExecConfig::new(
            SshEndpoint {
                host: "127.0.0.1".into(),
                port: self.lab.port,
            },
            current_username(),
            SshAuthentication::Automatic {
                agent: false,
                keys: vec![key; LOGINS.fetch_add(1, Ordering::Relaxed)],
            },
            HostKeyPolicy::pinned([public_key_fingerprint(&self.lab.path("host_key.pub"))]),
        );
        config.command = String::new();
        let output =
            execute_bounded_with_input_over_ssh(config, input, ExecBudget::lasting(FRAME_TIMEOUT))
                .expect("the empty command reaches sshd");
        let diagnostics = format!(
            "exit status {}; stderr: {}",
            output.exit_status,
            String::from_utf8_lossy(&output.stderr)
        );
        (output.stdout, diagnostics)
    }

    /// A session `name` of this account that was created and never shown,
    /// with the proof that may end it.
    fn unpresented_session(&self, name: &str) -> (SessionDescriptor, String) {
        let created = StandaloneSessionCreator::new(runtime_executable())
            .with_discovery_root(&self.discovery_root)
            .create(
                StandaloneCreateRequest::new(
                    std::env::current_dir().unwrap().canonicalize().unwrap(),
                    Some(name.into()),
                    // Idle until it reads a line, so ending it is not refused
                    // for being busy.
                    vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        "IFS= read -r line; printf 'relayed:%s\\n' \"$line\"; sleep 60".into(),
                    ],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        let proof = created.receipt().launch_owner_proof().to_string();
        let descriptor = self
            .catalog
            .find(&SessionSelector::new(
                created.session().descriptor().session_id.clone(),
                Some(created.session().descriptor().workspace_id.clone()),
            ))
            .unwrap();
        (descriptor, proof)
    }

    fn session_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .catalog
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|descriptor| descriptor.session_id)
            .collect();
        ids.sort_unstable();
        ids
    }

    fn is_live(&self, descriptor: &SessionDescriptor) -> bool {
        probe_local_session_exact(&self.catalog, descriptor) == SessionProbeStatus::Healthy
    }
}

impl Drop for Account {
    fn drop(&mut self) {
        for descriptor in self.catalog.list().unwrap_or_default() {
            if let Ok(session) = self.catalog.open(&SessionSelector::new(
                descriptor.session_id.clone(),
                Some(descriptor.workspace_id.clone()),
            )) {
                let _ = session.terminate_standalone(&self.catalog, Duration::from_secs(2));
            }
        }
    }
}

fn documents_in(stdout: &[u8]) -> Vec<serde_json::Value> {
    let mut documents = Vec::new();
    let mut rest = stdout;
    while rest.len() >= 4 {
        let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let Some(payload) = rest.get(4..4 + length) else {
            break;
        };
        documents.push(serde_json::from_slice(payload).unwrap());
        rest = &rest[4 + length..];
    }
    documents
}

fn create_request(name: &str) -> serde_json::Value {
    serde_json::json!({
        "gateway_request_version": 2,
        "request": {
            "create_standalone": {
                "request_id": format!("create-{name}"),
                "target_session_id": format!("standalone_{name}"),
                "launch_owner_proof": format!("proof-{name}"),
                "session_name": name,
                "bridge_nonce": format!("nonce-{name}"),
                "initial_rows": 24,
                "initial_columns": 80,
                "command_intercepts": [{"command": "codex", "provider_id": "codex"}],
                "retirement_policy": null
            }
        }
    })
}

fn input_request(descriptor: &SessionDescriptor, bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "gateway_request_version": 5,
        "request": {
            "write_session_input": {
                "request_id": "lab-input",
                "expected_fence": {
                    "workspace_id": descriptor.workspace_id,
                    "session_id": descriptor.session_id,
                    "runner_principal": descriptor.runner_principal,
                    "runner_instance": descriptor.runner_instance,
                    "channel_epoch": descriptor.channel_epoch,
                    "host_instance_id": descriptor.host_instance_id,
                    "terminal_epoch": descriptor.terminal_epoch,
                },
                "bytes": bytes
            }
        }
    })
}

fn end_request(descriptor: &SessionDescriptor, proof: &str) -> serde_json::Value {
    serde_json::json!({
        "gateway_request_version": 3,
        "request": {
            "abandon_unpresented_creation": {
                "request_id": "lab-end",
                "session_id": descriptor.session_id,
                "workspace_id": descriptor.workspace_id,
                "launch_owner_proof": proof
            }
        }
    })
}

/// The code of a refusal, or `None` for any other answer.
fn refusal_code(answer: &serde_json::Value) -> Option<&str> {
    (answer["body"]["kind"] == "error")
        .then(|| answer["body"]["payload"]["code"].as_str())
        .flatten()
}

fn refusal_message(answer: &serde_json::Value) -> &str {
    answer["body"]["payload"]["message"].as_str().unwrap_or("")
}

/// Whether `answer` refuses a phone, and tells it the rule its line keeps.
fn refuses_the_phone(answer: &serde_json::Value) -> bool {
    refusal_code(answer) == Some("authorization_denied")
        && refusal_message(answer).starts_with("a phone's key ")
}

/// The person's own login run by an older Dure: the gateway, without saying
/// who it is.
fn older_dure(writable: bool) -> String {
    let role = if writable { " --role controller" } else { "" };
    format!("{GATEWAY_INVOCATION}{role}")
}

/// The person's own login saying who it is: as a current Dure sends it,
/// asking the account's Hmux first, and typed by hand.
fn current_dure(writable: bool) -> [String; 2] {
    [
        gateway_invocation_for(GatewayLogin::Person, writable),
        format!("{} --login person", older_dure(writable)),
    ]
}

/// Every request through every line pairing writes, as one table: a failure
/// names each row that went wrong rather than the first.
fn rows_that_went_wrong(
    account: &Account,
    mut check: impl FnMut(&Account, PhoneLine, Request) -> Option<String>,
) -> Vec<String> {
    let mut wrong = Vec::new();
    for phone in PHONE_LINES {
        account.authorize(Some(phone));
        for request in REQUESTS {
            if let Some(what) = check(account, phone, request) {
                wrong.push(format!("{phone:?} {request:?}: {what}"));
            }
        }
    }
    wrong
}

#[test]
fn a_phone_key_starts_sessions_only_if_it_was_paired_for_that() {
    let account = Account::start(KeysAt::Home);
    let mut started = 0;
    let wrong = rows_that_went_wrong(&account, |account, phone, request| {
        started += 1;
        let name = format!("lab{started:02}");
        let before = account.session_ids();
        let answer = account.ask_as_phone(request, &create_request(&name));
        let after = account.session_ids();
        if phone.allow_create {
            (answer["session"]["session_id"] != format!("standalone_{name}").as_str())
                .then(|| format!("paired to start sessions, answered {answer}"))
        } else if !refuses_the_phone(&answer) || before != after {
            Some(format!("not paired to start sessions, answered {answer}"))
        } else {
            None
        }
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_phone_key_types_into_no_session_through_a_request() {
    let account = Account::start(KeysAt::Home);
    let (session, _) = account.unpresented_session("lab-session");
    let wrong = rows_that_went_wrong(&account, |account, _, request| {
        let answer = account.ask_as_phone(request, &input_request(&session, b"typed\n"));
        // A typing phone types through an attach its role allows, never by
        // request.
        (!refuses_the_phone(&answer)).then(|| format!("answered {answer}"))
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_phone_key_ends_no_session_it_did_not_start() {
    let account = Account::start(KeysAt::Home);
    let mut asked = 0;
    let wrong = rows_that_went_wrong(&account, |account, _, request| {
        // A session for each row, so one row that ends it can't fail the next.
        asked += 1;
        let (session, proof) = account.unpresented_session(&format!("lab-session{asked:02}"));
        let answer = account.ask_as_phone(request, &end_request(&session, &proof));
        if !refuses_the_phone(&answer) {
            Some(format!("answered {answer}"))
        } else {
            (!account.is_live(&session)).then(|| "ended the session".to_string())
        }
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An older Dure doesn't say who it is, so where a phone is paired without
/// `--allow-create` its requests look like that phone's and are refused with
/// the sentence to update. Everywhere else they are served as before.
#[test]
fn an_older_dure_is_refused_only_where_a_phone_is_paired_without_starting_sessions() {
    struct Case {
        what: &'static str,
        keys_at: KeysAt,
        bound: Option<PhoneLine>,
        recorded: Option<PhoneLine>,
        /// Makes the account's key file one the gateway can't read.
        unreadable_keys: bool,
        refused: bool,
    }
    let cases = [
        Case {
            what: "no phone is paired",
            keys_at: KeysAt::Home,
            bound: None,
            recorded: None,
            unreadable_keys: false,
            refused: false,
        },
        Case {
            what: "a watching phone is bound",
            keys_at: KeysAt::Home,
            bound: Some(WATCHING),
            recorded: None,
            unreadable_keys: false,
            refused: true,
        },
        Case {
            what: "a typing phone without --allow-create is bound",
            keys_at: KeysAt::Home,
            bound: Some(PHONE_LINES[1]),
            recorded: None,
            unreadable_keys: false,
            refused: true,
        },
        Case {
            what: "only a phone that may start sessions is bound",
            keys_at: KeysAt::Home,
            bound: Some(STARTING),
            recorded: None,
            unreadable_keys: false,
            refused: false,
        },
        Case {
            what: "sshd reads keys elsewhere and Hmux records no phone",
            keys_at: KeysAt::Elsewhere,
            bound: Some(WATCHING),
            recorded: None,
            unreadable_keys: false,
            refused: false,
        },
        Case {
            what: "sshd reads keys elsewhere and Hmux records a watching phone",
            keys_at: KeysAt::Elsewhere,
            bound: Some(WATCHING),
            recorded: Some(WATCHING),
            unreadable_keys: false,
            refused: true,
        },
        Case {
            what: "sshd reads keys elsewhere and Hmux records only a phone that may start",
            keys_at: KeysAt::Elsewhere,
            bound: Some(STARTING),
            recorded: Some(STARTING),
            unreadable_keys: false,
            refused: false,
        },
        Case {
            what: "the account's key file can't be read",
            keys_at: KeysAt::Elsewhere,
            bound: None,
            recorded: None,
            unreadable_keys: true,
            refused: true,
        },
    ];
    let mut wrong = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let account = Account::start(case.keys_at);
        account.authorize(case.bound);
        if let Some(phone) = case.recorded {
            account.record_paired_phone(phone);
        }
        if case.unreadable_keys {
            // A directory where the file would be: unreadable for any user,
            // root included.
            std::fs::create_dir(account.home.join(".ssh/authorized_keys")).unwrap();
        }
        let (session, proof) = account.unpresented_session("lab-session");
        let name = format!("older{index}");
        let answers = [
            (
                "starting",
                account.ask_as_person(&older_dure(false), &create_request(&name)),
            ),
            (
                "typing",
                account.ask_as_person(&older_dure(true), &input_request(&session, b"older\n")),
            ),
            (
                "ending",
                account.ask_as_person(&older_dure(false), &end_request(&session, &proof)),
            ),
        ];
        for (action, answer) in answers {
            let code = refusal_code(&answer);
            let right = if case.refused {
                code == Some("authorization_denied")
                    && refusal_message(&answer).ends_with("Update Dure")
            } else {
                code.is_none()
            };
            if !right {
                wrong.push(format!("{}: {action} answered {answer}", case.what));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A current Dure says on the gateway's command line that it is the person's
/// own login, so a watching phone beside it changes nothing for it. Typed by
/// hand, the same option does the same.
#[test]
fn the_persons_own_login_says_who_it_is_and_starts_ends_and_types_beside_a_watching_phone() {
    let account = Account::start(KeysAt::Home);
    account.authorize(Some(WATCHING));
    account.record_paired_phone(WATCHING);

    for (index, how) in [(0, "as Dure sends it"), (1, "typed by hand")] {
        let name = format!("person{index}");
        let created = account.ask_as_person(&current_dure(false)[index], &create_request(&name));
        assert_eq!(
            created["session"]["session_id"],
            format!("standalone_{name}").as_str(),
            "the person's own login, {how}, starts sessions: {created}"
        );

        let (session, _) = account.unpresented_session(&format!("typed-into{index}"));
        let typed = account.ask_as_person(
            &current_dure(true)[index],
            &input_request(&session, b"own\n"),
        );
        assert_eq!(
            typed["receipt"]["state"], "written_to_pty",
            "the person's own login, {how}, types: {typed}"
        );

        let (unshown, unshown_proof) = account.unpresented_session(&format!("ended{index}"));
        let ended = account.ask_as_person(
            &current_dure(false)[index],
            &end_request(&unshown, &unshown_proof),
        );
        assert_eq!(
            ended["receipt"]["state"], "retirement_armed",
            "the person's own login, {how}, ends a session it never showed: {ended}"
        );
    }
}

fn fence_of(descriptor: &SessionDescriptor) -> SessionFence {
    SessionFence {
        workspace_id: descriptor.workspace_id.clone(),
        session_id: descriptor.session_id.clone(),
        runner_principal: descriptor.runner_principal.clone(),
        runner_instance: descriptor.runner_instance.clone(),
        channel_epoch: descriptor.channel_epoch.parse().unwrap(),
        host_instance_id: descriptor.host_instance_id.clone(),
        terminal_epoch: descriptor.terminal_epoch.clone(),
    }
}

/// What a computer's phone hub opens on another Host for a phone, over the
/// person's own login: the phone lists that Host's sessions, attaches and
/// types through its attach, and pastes there, and it starts, ends and types
/// into no session by request, as through the hub's own gateway.
#[test]
fn a_phone_the_hub_serves_on_another_host_lists_attaches_and_pastes_but_changes_nothing_by_request()
{
    let account = Account::start(KeysAt::Home);
    account.authorize(None);
    let hub = gateway_invocation_for(GatewayLogin::Phone, true);
    let (session, proof) = account.unpresented_session("on-another-host");

    let mut listing = account.open_as_person(&hub);
    listing.send_document(LIST_REQUEST);
    let (listed, _) = listing.drain_documents();
    assert!(
        listed
            .iter()
            .any(|document| document["session"]["session_id"] == session.session_id.as_str()),
        "the phone lists the Host's sessions: {listed:?}"
    );

    let mut attach = account.open_as_person(&hub);
    attach.send_frame(FrameBody::Hello(Hello {
        supported_versions: VersionRange {
            minimum: PROTOCOL_V1,
            maximum: PROTOCOL_V1,
        },
        requested_capabilities: vec![
            "screen_snapshot".into(),
            "live_output".into(),
            "terminal_input".into(),
        ],
        expected_fence: fence_of(&session),
        requested_mode: AttachMode::Controller,
        reconnect_cursor: None,
        capability_token: "relayed-placeholder".into(),
        authorization_proof_reference: None,
        initial_snapshot_profile: None,
        input_actor: None,
    }));
    let FrameBody::HelloAck(ack) = attach.next_frame() else {
        panic!("the phone attaches: {}", attach.diagnostics());
    };
    attach.send_raw(
        &FrameCodec::new(FrameLimits::default())
            .encode(&WireFrame {
                protocol_version: PROTOCOL_V1,
                frame_id: 2,
                body: FrameBody::Input(Input {
                    request_id: "typed-through-the-attach".into(),
                    controller_generation: ack.controller_generation,
                    bytes: b"from-the-hub\n".to_vec(),
                }),
            })
            .unwrap(),
    );
    let mut echoed = Vec::new();
    while !contains_bytes(&echoed, b"relayed:from-the-hub") {
        match attach.next_frame() {
            FrameBody::OutputDelta(delta) => echoed.extend_from_slice(&delta.bytes),
            FrameBody::Error(error) => panic!("typing through the attach failed: {error:?}"),
            _ => {}
        }
    }
    drop(attach);

    let picture = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x10\0\0\0\x10\x08\x06\0\0\0";
    let request = serde_json::json!({
        "gateway_request_version":
            hmux_ssh_transport::session_paste::STAGE_SESSION_FILE_REQUEST_VERSION,
        "request": { "stage_session_file": {
            "expected_fence": fence_of(&session),
            "image": { "media_type": "image/png", "bytes": picture.len() },
        } },
    });
    let mut paste = account.open_as_person(&hub);
    paste.send_document(&serde_json::to_vec(&request).unwrap());
    paste.send_document(picture);
    let (answers, _) = paste.drain_documents();
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0]["kind"], "saved", "the phone pastes: {answers:?}");

    for (what, document) in [
        ("starting", create_request("byhub")),
        ("typing", input_request(&session, b"by-request\n")),
        ("ending", end_request(&session, &proof)),
    ] {
        let answer = account.ask_as_person(&hub, &document);
        assert_eq!(
            refusal_code(&answer),
            Some("authorization_denied"),
            "{what} by request: {answer}"
        );
    }
    assert!(account.is_live(&session), "the session still runs");
    assert!(
        !account
            .session_ids()
            .contains(&"standalone_byhub".to_string()),
        "nothing was started"
    );
}

/// A phone whose key sshd reads from somewhere the gateway doesn't look, and
/// that this account's Hmux never recorded, still starts, ends and types into
/// nothing through a command, a subsystem or an empty command: sshd ran the
/// phone's line in place of each, and a line that says nothing is refused
/// then.
#[test]
fn a_phone_key_read_from_elsewhere_and_never_recorded_changes_nothing_through_a_replaced_request() {
    let account = Account::start(KeysAt::Elsewhere);
    let mut wrong = Vec::new();
    let mut asked = 0;
    for phone in [WATCHING, PHONE_LINES[1]] {
        account.authorize(Some(phone));
        for request in [Request::Command, Request::Subsystem, Request::EmptyCommand] {
            asked += 1;
            let name = format!("elsewhere{asked:02}");
            let (session, proof) = account.unpresented_session(&format!("unrecorded{asked:02}"));
            for (action, document) in [
                ("starting", create_request(&name)),
                ("typing", input_request(&session, b"typed\n")),
                ("ending", end_request(&session, &proof)),
            ] {
                let answer = account.ask_as_phone(request, &document);
                if !refuses_the_phone(&answer) {
                    wrong.push(format!("{phone:?} {request:?}: {action} answered {answer}"));
                }
            }
            if !account.is_live(&session) {
                wrong.push(format!("{phone:?} {request:?}: ended the session"));
            }
            if account
                .session_ids()
                .contains(&format!("standalone_{name}"))
            {
                wrong.push(format!("{phone:?} {request:?}: started a session"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Makes a named pipe at `path`.
fn make_pipe(path: &Path) {
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `name` is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
}

/// Writes `contents` into the pipe at `path` once something opens it to
/// read, and says whether that happened within `within`. If nothing did, the
/// test opens it itself, so the writer is not left waiting.
fn offer_through_pipe(path: &Path, contents: Vec<u8>, within: Duration) -> bool {
    let (opened, taken) = mpsc::channel();
    let pipe = path.to_path_buf();
    let writer = thread::spawn(move || {
        // Opening a pipe to write waits for a reader.
        let mut writing = std::fs::OpenOptions::new().write(true).open(pipe).unwrap();
        let _ = opened.send(());
        let _ = writing.write_all(&contents);
    });
    let read = taken.recv_timeout(within).is_ok();
    if !read {
        let _ = std::fs::read(path);
    }
    writer.join().unwrap();
    read
}

/// A phone's key line removed while its connection is open changes nothing
/// that connection may do: the gateway read the account when it started. The
/// phone asks for a shell, which leaves `SSH_ORIGINAL_COMMAND` unset, so only
/// that first reading can refuse it.
///
/// Hmux's own record of paired phones, which the gateway reads and sshd
/// never does, is a pipe here, so the test knows the gateway has read it
/// once the gateway took what was written into it.
#[test]
fn a_phone_whose_key_line_is_removed_while_connected_changes_nothing_by_its_next_request() {
    let account = Account::start(KeysAt::Elsewhere);
    account.authorize(Some(WATCHING));
    let record = account.record_path();
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    make_pipe(&record);

    let mut connection = account
        .lab
        .relay_asking(&account.lab.path("client_key"), None);
    let read_as_it_started =
        offer_through_pipe(&record, account.record_of(Some(WATCHING)), FRAME_TIMEOUT);

    // Unpaired: its line leaves the key file sshd reads and Hmux's record.
    account.authorize(None);
    let unpaired = record.with_extension("unpaired");
    std::fs::write(&unpaired, account.record_of(None)).unwrap();
    std::fs::rename(&unpaired, &record).unwrap();

    connection.send_document(&serde_json::to_vec(&create_request("removed")).unwrap());
    let (answers, _) = connection.drain_documents();
    assert_eq!(
        answers.len(),
        1,
        "{answers:?}: {}",
        connection.diagnostics()
    );
    assert!(
        refuses_the_phone(&answers[0]),
        "the next request is refused as the phone's: {}; the gateway read the record as it started: {read_as_it_started}",
        answers[0]
    );
    assert!(
        !account
            .session_ids()
            .contains(&"standalone_removed".to_string()),
        "nothing was started"
    );
}

/// The person's own key can carry a wrapper command that runs what the
/// client asks for, and sshd sets `SSH_ORIGINAL_COMMAND` for it as for a
/// phone's key. A current Dure says `--login person` and is served; an older
/// Dure's line, which says nothing, is refused with the sentence to update.
#[test]
fn a_persons_login_through_a_wrapper_command_is_served_when_it_says_who_it_is() {
    let account = Account::start(KeysAt::Home);
    account.authorize_person_through("exec /bin/sh -c \"$SSH_ORIGINAL_COMMAND\"");
    struct Login {
        who: &'static str,
        line: fn(bool) -> String,
        served: bool,
    }
    let logins = [
        Login {
            who: "a current Dure",
            line: |writable| gateway_invocation_for(GatewayLogin::Person, writable),
            served: true,
        },
        Login {
            who: "an older Dure",
            line: older_dure,
            served: false,
        },
    ];
    let mut wrong = Vec::new();
    for (index, Login { who, line, served }) in logins.into_iter().enumerate() {
        let name = format!("wrapped{index}");
        let (typed_into, _) = account.unpresented_session(&format!("wrapped-typed{index}"));
        let (unshown, proof) = account.unpresented_session(&format!("wrapped-ended{index}"));
        let started = account.ask_as_person(&line(false), &create_request(&name));
        let typed = account.ask_as_person(&line(true), &input_request(&typed_into, b"own\n"));
        let ended = account.ask_as_person(&line(false), &end_request(&unshown, &proof));
        for (action, answer, done) in [
            (
                "starting",
                &started,
                started["session"]["session_id"] == format!("standalone_{name}").as_str(),
            ),
            (
                "typing",
                &typed,
                typed["receipt"]["state"] == "written_to_pty",
            ),
            (
                "ending",
                &ended,
                ended["receipt"]["state"] == "retirement_armed",
            ),
        ] {
            let right = if served {
                done
            } else {
                refusal_code(answer) == Some("authorization_denied")
                    && refusal_message(answer).ends_with("Update Dure")
            };
            if !right {
                wrong.push(format!("{who}: {action} answered {answer}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
