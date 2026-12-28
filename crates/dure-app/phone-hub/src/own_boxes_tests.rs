//! What the hub decides for a box before it dials, over the real `ssh -G` and
//! `ssh-keygen`. Every file is a scratch one, never the user's, and the `.test`
//! names resolve nowhere: nothing here dials.

use super::*;
use crate::trouble::{TerminalStep, take_reported};
use std::fs;
use std::io::Write as _;
use std::process::Command;

const NAME: &str = "[build.test]:2222";

/// A person's home: an SSH config, a known_hosts and keys, and Dure's folder.
struct Person {
    _root: tempfile::TempDir,
    home: PathBuf,
}

impl Person {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let person = Self {
            home: root.path().join("home"),
            _root: root,
        };
        // Keys outside .ssh inherit the home directory's access list too.
        dure_private_files::create_private_folders(&person.path(".ssh")).unwrap();
        dure_private_files::create_private_folders(&person.path(".dure/ssh")).unwrap();
        let mut config =
            dure_private_files::create_private_file(&person.path(".ssh/config")).unwrap();
        write!(
            config,
            "Host *\n UserKnownHostsFile \"{}\"\n GlobalKnownHostsFile none\n \
                 KnownHostsCommand none\n RevokedHostKeys none\n",
            person
                .path(".ssh/known_hosts")
                .to_str()
                .unwrap()
                .replace(std::path::MAIN_SEPARATOR, "/")
        )
        .unwrap();
        person
    }

    /// Adds `lines` to the person's SSH config.
    fn configure(&self, lines: &str) {
        let config = self.path(".ssh/config");
        let before = fs::read_to_string(&config).unwrap();
        fs::write(config, format!("{lines}{before}")).unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.join(name)
    }

    /// Makes a key pair at `path`, and answers its public line.
    fn key(&self, path: &str, kind: &[&str]) -> String {
        let made = Command::new("ssh-keygen")
            .args(["-q", "-N", "", "-C", ""])
            .args(kind)
            .arg("-f")
            .arg(self.path(path))
            .status()
            .unwrap();
        assert!(made.success());
        let public = fs::read_to_string(self.path(&format!("{path}.pub"))).unwrap();
        public.trim().to_string()
    }

    fn file(&self, path: &str, keys: &[&str]) {
        let lines: String = keys.iter().map(|key| format!("{NAME} {key}\n")).collect();
        fs::write(self.path(path), lines).unwrap();
        hmux_ssh_transport::forget_known_host_lookups();
    }

    /// The person's own known_hosts holds `keys` for the box.
    fn trusts(&self, keys: &[&str]) {
        self.file(".ssh/known_hosts", keys);
    }

    fn ssh(&self) -> PersonsSsh {
        self.ssh_run_by("ssh".into())
    }

    /// Where the computer keeps its own config, this scratch computer does too.
    fn ssh_run_by(&self, client: PathBuf) -> PersonsSsh {
        let ssh = PersonsSsh::of(client, self.home.clone(), &self.path(".dure"));
        #[cfg(windows)]
        let ssh = PersonsSsh {
            computers_config: self.path("computer/ssh_config"),
            ..ssh
        };
        ssh
    }

    fn opens(&self, address: &BoxAddress, named: bool) -> Result<SshExecConfig, Unreached> {
        self.ssh().config(address, named)
    }
}

fn address(key_path: Option<&str>) -> BoxAddress {
    BoxAddress {
        host: "build.test".into(),
        port: 2222,
        user: "dev".into(),
        key_path: key_path.map(str::to_string),
        ssh_config_alias: None,
        known_hosts_name: None,
        route_digest: None,
    }
}

const ED25519: [&str; 2] = ["-t", "ed25519"];
const RSA: [&str; 4] = ["-t", "rsa", "-b", "2048"];

#[test]
fn a_private_key_must_be_a_plain_file() {
    let person = Person::new();
    let path = person.path("key");
    dure_private_files::create_private_file(&path)
        .unwrap()
        .write_all(b"secret")
        .unwrap();
    assert_eq!(read_windows_key(&path).unwrap(), "secret");
    assert!(read_windows_key(&person.home).is_err());
    assert!(trust_file(&person.path("missing")).unwrap().is_none());
    assert!(trust_file(&person.path(".ssh/config")).unwrap().is_some());
    assert!(trust_file(&person.home).is_err());
    #[cfg(unix)]
    {
        let link = person.path("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_windows_key(&link).is_err());
        assert!(trust_file(&link).is_err());
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
        assert!(read_windows_key(&path).is_err());
        assert!(trust_file(&path).is_err());
    }
    assert_eq!(fs::read(path).unwrap(), b"secret");
}

/// Each of the files that say which key a box has, one after another.
#[cfg(windows)]
#[test]
fn a_file_another_account_can_write_opens_no_box() {
    for shared in [
        ".ssh/config",
        "computer/ssh_config",
        ".ssh/known_hosts",
        ".dure/ssh/known_hosts",
    ] {
        let person = Person::new();
        dure_private_files::create_private_folders(&person.path("computer")).unwrap();
        dure_private_files::create_private_file(&person.path("computer/ssh_config")).unwrap();
        person.key(".ssh/id_ed25519", &ED25519);
        let host = person.key("host", &ED25519);
        let trusted = if shared.ends_with("config") {
            ".ssh/known_hosts"
        } else {
            shared
        };
        person.file(trusted, &[&host]);
        person.opens(&address(None), false).unwrap();
        let granted = Command::new("icacls")
            .arg(person.path(shared))
            .args(["/grant", "*S-1-1-0:(M)"])
            .output()
            .unwrap();
        assert!(granted.status.success(), "{granted:?}");
        let refused = person.opens(&address(None), false).unwrap_err();
        assert_eq!(refused, Unreached::UnsafeFiles, "{shared}");
    }
}

/// Nobody else may write it now, but the account it belongs to can change that.
#[cfg(windows)]
#[test]
fn a_config_that_belongs_to_another_account_opens_no_box() {
    const GUESTS: &str = "*S-1-5-32-546";
    for theirs in [".ssh/config", "computer/ssh_config"] {
        let person = Person::new();
        person.key(".ssh/id_ed25519", &ED25519);
        let host = person.key("host", &ED25519);
        person.trusts(&[&host]);
        dure_private_files::create_private_folders(&person.path("computer")).unwrap();
        let config = person.path(theirs);
        if !config.exists() {
            dure_private_files::create_private_file(&config).unwrap();
        }
        person.opens(&address(None), false).unwrap();
        let given = Command::new("icacls")
            .arg(&config)
            .args(["/setowner", GUESTS])
            .output()
            .unwrap();
        assert!(given.status.success(), "{given:?}");
        let refused = person.opens(&address(None), false).unwrap_err();
        assert_eq!(refused, Unreached::UnsafeFiles, "{theirs}");
    }
}

/// A config that isn't there when the lookup begins, and that another account
/// can write once it is over. The client here makes it, then answers as `ssh`.
#[cfg(windows)]
#[test]
fn a_config_that_comes_during_a_lookup_opens_no_box() {
    for late in [None, Some(".ssh/config"), Some("computer/ssh_config")] {
        let person = Person::new();
        person.key(".ssh/id_ed25519", &ED25519);
        let host = person.key("host", &ED25519);
        person.trusts(&[&host]);
        dure_private_files::create_private_folders(&person.path("computer")).unwrap();
        let read = person.path("read");
        fs::rename(person.path(".ssh/config"), &read).unwrap();
        let mut client = String::from("@echo off\r\n");
        if let Some(late) = late {
            let late = person.path(late);
            let late = late.display();
            client += &format!("echo # late> \"{late}\"\r\n");
            client += &format!("icacls \"{late}\" /grant *S-1-1-0:(M) > nul\r\n");
        }
        client += &format!(
            "ssh -F \"{}\" -G -p 2222 -l dev -- build.test\r\n",
            read.display()
        );
        let path = person.path("client.cmd");
        fs::write(&path, client).unwrap();
        let opened = person.ssh_run_by(path).config(&address(None), false);
        let expected = late.map(|_| Unreached::UnsafeFiles);
        assert_eq!(opened.err(), expected, "{late:?}");
    }
}

/// The person's own `ssh` may add a host key during a lookup, but nobody can
/// put another file in the place of one that was checked.
#[cfg(windows)]
#[test]
fn a_checked_file_stays_the_one_that_was_checked() {
    let person = Person::new();
    person.trusts(&[]);
    let (list, other) = (person.path(".ssh/known_hosts"), person.path("other"));
    fs::write(&other, "other").unwrap();
    let held = TrustedFiles::of([&list]).unwrap();
    let mut open = fs::File::options().append(true).open(&list).unwrap();
    open.write_all(b"# added\n").unwrap();
    drop(open);
    assert!(fs::rename(&other, &list).is_err());
    held.still().unwrap();
    fs::rename(&other, &list).unwrap();
}

#[test]
fn a_file_that_comes_during_a_lookup_is_checked_too() {
    let person = Person::new();
    let late = person.path("late");
    let looked = || TrustedFiles::of([&late]).unwrap();
    looked().still().unwrap();
    let before = looked();
    let known = person.path(".ssh/config");
    let mut lists = vec![late.clone(), known.clone()];
    before.leave_out_missing(&mut lists);
    assert_eq!(lists, [known], "it is not read");
    fs::create_dir(&late).unwrap();
    assert_eq!(before.still(), Err(Unreached::UnsafeFiles));
}

#[test]
fn a_lookup_leaves_the_persons_ssh_files_as_they_were() {
    let person = Person::new();
    assert!(
        dure_private_files::Entry::at(&person.home)
            .unwrap()
            .owner_only()
    );
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    let snapshot = || {
        [".ssh/config", ".ssh/known_hosts", ".ssh/id_ed25519"].map(|name| {
            let path = person.path(name);
            let entry = dure_private_files::Entry::at(&path).unwrap();
            (entry.id(), entry.changed(), fs::read(path).unwrap())
        })
    };
    let before = snapshot();
    person.opens(&address(None), false).unwrap();
    assert!(
        snapshot() == before,
        "the lookup changed a person's SSH files"
    );
}

#[test]
fn a_box_is_opened_only_with_a_host_key_the_person_trusts() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    let address = address(Some("~/.ssh/id_ed25519"));
    let refused = person.opens(&address, true).unwrap_err();
    assert!(matches!(refused, Unreached::Untrusted), "{refused:?}");

    person.trusts(&[&host]);
    let config = person.opens(&address, true).unwrap();
    assert_eq!((config.user.as_str(), config.endpoint.port), ("dev", 2222));
    person.trusts(&[]);
    assert!(person.opens(&address, true).is_err(), "looked up each time");
}

/// A key accepted in Dure counts like the person's own, until they have one.
#[test]
fn a_key_accepted_in_dure_counts_until_the_person_has_their_own() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let accepted = person.key("accepted", &ED25519);
    let theirs = person.key("theirs", &ED25519);
    person.file(".dure/ssh/known_hosts", &[&accepted]);
    let auto = address(None);
    assert!(person.opens(&auto, false).is_ok());
    person.trusts(&[&theirs]);
    assert!(person.opens(&auto, false).is_ok());
    let kept = fs::read_to_string(person.path(".dure/ssh/known_hosts")).unwrap();
    assert_eq!(kept, "");
    person.trusts(&[]);
    assert!(person.opens(&auto, false).is_err(), "it fills no gap again");
}

#[test]
fn a_box_that_needs_rsa_says_so() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    person.key(".ssh/id_rsa", &RSA);
    person.key("old_rsa", &["-t", "rsa", "-b", "2048", "-m", "PEM"]);
    let (rsa, ed25519) = (person.key("host_rsa", &RSA), person.key("host", &ED25519));
    let with = |key: &str| person.opens(&address(Some(key)), true).err();

    person.trusts(&[&rsa]);
    assert_eq!(with("~/.ssh/id_ed25519"), Some(Unreached::RsaHostKey));
    person.trusts(&[&rsa, &ed25519]);
    assert_eq!(with("~/.ssh/id_ed25519"), None);
    assert_eq!(with("~/.ssh/id_rsa"), Some(Unreached::RsaLogin));
    assert_eq!(with("~/old_rsa"), Some(Unreached::RsaLogin));
}

/// `auto` signs in with the first usual key there, as the app does.
#[test]
fn a_box_without_a_named_key_uses_the_first_usual_one() {
    let person = Person::new();
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    let none = person.opens(&address(None), false).unwrap_err();
    assert!(matches!(none, Unreached::NoKeyFile), "{none:?}");
    person.key(".ssh/id_rsa", &RSA);
    let rsa = person.opens(&address(None), false).err();
    assert_eq!(rsa, Some(Unreached::RsaLogin));
    person.key(".ssh/id_ed25519", &ED25519);
    assert!(person.opens(&address(None), false).is_ok());
}

/// A phone is told why, and never how the box is reached.
#[test]
fn a_reason_names_nothing_of_how_a_box_is_reached() {
    let person = Person::new();
    let mut told = address(Some("~/keys/secret-project"));
    told.ssh_config_alias = Some("build-alias".into());
    told.known_hosts_name = Some(NAME.into());
    person.configure("Host build-alias\n HostName build.test\n Port 2222\n User dev\n");
    let mut reasons = vec![person.opens(&told, true).err()];
    told.ssh_config_alias = None;
    reasons.push(person.opens(&told, true).err());
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    reasons.push(person.opens(&told, true).err());
    let (untrusted, no_file) = (Unreached::Untrusted, Unreached::NoKeyFile);
    assert_eq!(reasons, [Some(untrusted), Some(untrusted), Some(no_file)]);
    for reason in reasons {
        let reason = reason.unwrap().to_string();
        for private in ["build", "2222", "dev", "secret-project", "known_hosts"] {
            assert!(!reason.contains(private), "{private}: {reason}");
        }
    }
}

/// The failures a person can do something about have words of their own. They are
/// told by the transport's codes, so the transport says which those are.
#[test]
fn a_failure_the_person_can_mend_is_named() {
    use hmux_ssh_transport::{
        FailedJumpHost, JumpHostFailure, ProxyRoute, SshTransportError as Error,
    };
    let jump = ProxyRoute::Jump(vec!["gate.test".into()]);
    assert_eq!(Unreached::refused_route(Some(&jump)), Unreached::Untrusted);
    assert_eq!(
        Unreached::refused_route(Some(&ProxyRoute::Command)),
        Unreached::Route
    );
    let target = || "build.test:2222".to_string();
    let detail = || "refused".to_string();
    let rejected = Error::HostKeyRejected {
        target: target(),
        fingerprint: String::new(),
        advice: None,
    };
    let code = rejected.code();
    assert_eq!(Unreached::failed(code, false), Unreached::OtherHostKey);
    // It had shown the trusted key, and the handshake broke off after that.
    assert_eq!(Unreached::failed(code, true), Unreached::Failed(code));
    let user = "dev".to_string();
    let refused = Error::Authentication { user, agent: None }.code();
    assert_eq!(Unreached::failed(refused, true), Unreached::LoginRefused);
    let key = Error::PrivateKey { detail: detail() }.code();
    assert_eq!(Unreached::failed(key, true), Unreached::KeyUnusable);
    let name = "gate.test".to_string();
    let failure = JumpHostFailure::Untrusted;
    let stopped = [
        Error::JumpHostFailed(FailedJumpHost { name, failure }),
        Error::RouteUnclear { target: target() },
        Error::Connect {
            target: target(),
            detail: detail(),
        },
    ];
    for error in stopped {
        let code = error.code();
        assert_eq!(Unreached::failed(code, false), Unreached::Unreachable);
    }
}

/// A revoked key is not one the person has yet to accept.
#[test]
fn a_revoked_host_key_says_so() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    let lines = format!("{NAME} {host}\n@revoked * {host}\n");
    fs::write(person.path(".ssh/known_hosts"), lines).unwrap();
    let why = person.opens(&address(Some("~/.ssh/id_ed25519")), true);
    assert_eq!(why.err(), Some(Unreached::Revoked));
}

/// `ssh` would stop at a jump host whose key nobody trusts, and so does the hub,
/// also where the box behind it is trusted.
#[test]
fn a_jump_host_without_a_trusted_key_is_not_passed() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    person.configure(
        "Host build-alias\n HostName build.test\n Port 2222\n User dev\n ProxyJump gate.test\n",
    );
    person.trusts(&[&host]);
    let mut behind = address(Some("~/.ssh/id_ed25519"));
    behind.ssh_config_alias = Some("build-alias".into());
    behind.known_hosts_name = Some(NAME.into());
    assert_eq!(
        person.opens(&behind, true).err(),
        Some(Unreached::Untrusted)
    );
}

/// The app takes a key path as a person typed it, and so does the hub.
#[test]
fn a_key_path_is_read_as_the_app_reads_it() {
    let person = Person::new();
    person.key("keys", &ED25519);
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    for typed in ["~/keys", "$HOME/keys", "  ~/keys  "] {
        assert!(person.opens(&address(Some(typed)), true).is_ok(), "{typed}");
    }
    fs::write(person.path("keys"), "-----BEGIN PRIVATE KEY-----\nMA==\n").unwrap();
    let why = person.opens(&address(Some("~/keys")), true).err();
    assert_eq!(why, Some(Unreached::KeyUnusable));
}

/// Dure uses no passphrase, open or closed, so a locked key is told apart from one
/// the app can use.
#[test]
fn a_key_with_a_passphrase_says_so() {
    let person = Person::new();
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    for (name, form) in [
        ("own", &[][..]),
        ("pem", &["-m", "PEM"]),
        ("pkcs8", &["-m", "PKCS8"]),
    ] {
        let made = Command::new("ssh-keygen")
            .args(["-q", "-t", "ecdsa", "-N", "a passphrase", "-C", "", "-f"])
            .arg(person.path(name))
            .args(form)
            .status()
            .unwrap();
        assert!(made.success());
        let why = person.opens(&address(Some(&format!("~/{name}"))), true);
        assert_eq!(why.err(), Some(Unreached::KeyLocked), "{name}");
    }
}

struct Told(Option<BoxAccess>);

impl KnownBoxes for Told {
    fn access(&self, box_id: &str) -> Option<BoxAccess> {
        self.0.clone().filter(|access| access.id == box_id)
    }
}

#[test]
fn a_box_nothing_is_known_of_or_with_a_password_is_never_dialed() {
    let host = RemoteHost {
        id: "build".into(),
        name: "Build box".into(),
        ssh: None,
    };
    let person = Person::new();
    let why = |access| {
        let boxes = OwnBoxes::new(Arc::new(Told(access)), person.ssh(), Arc::default());
        let listed = boxes.catalog(&host, Duration::from_secs(5)).err().unwrap();
        assert_eq!(
            boxes
                .gateway(&host, true, &PhonePermission::always())
                .err()
                .unwrap()
                .detail,
            listed
        );
        listed
    };
    let _ = take_reported();
    assert_eq!(why(None), Unreached::NotTold.to_string());
    let not_told = HubTrouble::Terminal(TerminalStep::OtherHost(Some("not_told")));
    assert_eq!(take_reported(), [(not_told, None)]);
    let password = BoxAccess {
        id: "build".into(),
        login: BoxLogin::Password,
    };
    assert_eq!(why(Some(password)), Unreached::Password.to_string());
}

/// A box that moved, or whose last phone left, while it was looked up.
struct MovesMeanwhile(std::sync::atomic::AtomicU16);

impl KnownBoxes for MovesMeanwhile {
    fn access(&self, box_id: &str) -> Option<BoxAccess> {
        let mut address = address(Some("~/.ssh/id_ed25519"));
        let asked = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        address.user = format!("dev-{asked}");
        Some(BoxAccess {
            id: box_id.to_string(),
            login: BoxLogin::Key(address),
        })
    }
}

#[test]
fn a_box_that_moves_while_it_is_looked_up_is_not_dialed() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    let boxes = OwnBoxes::new(
        Arc::new(MovesMeanwhile(0.into())),
        person.ssh(),
        Arc::default(),
    );
    let build = RemoteHost {
        id: "build".into(),
        name: "Build box".into(),
        ssh: None,
    };
    assert_eq!(
        boxes.config(&build, Some(&PhonePermission::always())).err(),
        Some(Unreached::NotTold)
    );
}

/// What is asked right before a login: a phone that was removed, or a hub that
/// ended everything meanwhile, opens nothing.
#[test]
fn a_login_is_for_somebody_who_still_may_have_it() {
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    let build = RemoteHost {
        id: "build".into(),
        name: "Build box".into(),
        ssh: None,
    };
    let told = Told(Some(BoxAccess {
        id: "build".into(),
        login: BoxLogin::Key(address(Some("~/.ssh/id_ed25519"))),
    }));
    let reach = Arc::<OwnReach>::default();
    let boxes = OwnBoxes::new(Arc::new(told), person.ssh(), Arc::clone(&reach));
    let there = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let paired = Arc::clone(&there);
    let asked =
        PhonePermission::given_while(move || paired.load(std::sync::atomic::Ordering::SeqCst));
    let wanted =
        |asked: &PhonePermission| boxes.config(&build, Some(asked)).map(|it| it.still_wanted);

    let first = wanted(&asked).unwrap();
    assert!(first.says_so());
    reach.leave();
    assert!(!first.says_so(), "the last phone left");
    let next = wanted(&asked).unwrap();
    assert!(next.says_so(), "another phone asks");
    there.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(!next.says_so(), "it was removed");
    assert!(wanted(&asked).is_err());
    let held = reach.hold();
    assert!(wanted(&PhonePermission::always()).is_err(), "the hub stops");
    drop(held);
    assert!(wanted(&PhonePermission::always()).is_ok());
}

/// What the hub opens on a box is for a phone, and the gateway there hears so:
/// the phone lists, watches and types through an attach, and starts, ends and
/// types into nothing by request, as on this computer.
#[test]
fn what_the_hub_opens_on_a_box_says_it_is_for_a_phone() {
    use hmux_client::gateway_invocation::gateway_invocation_for;
    let person = Person::new();
    person.key(".ssh/id_ed25519", &ED25519);
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    let build = RemoteHost {
        id: "build".into(),
        name: "Build box".into(),
        ssh: None,
    };
    let told = Told(Some(BoxAccess {
        id: "build".into(),
        login: BoxLogin::Key(address(Some("~/.ssh/id_ed25519"))),
    }));
    let boxes = OwnBoxes::new(Arc::new(told), person.ssh(), Arc::default());
    let listing = boxes.config(&build, None).unwrap();
    assert_eq!(
        listing.command,
        gateway_invocation_for(GatewayLogin::Phone, false)
    );
    for writable in [false, true] {
        let gateway = boxes
            .gateway_config(&build, writable, &PhonePermission::always())
            .unwrap();
        assert_eq!(
            gateway.command,
            gateway_invocation_for(GatewayLogin::Phone, writable),
            "writable: {writable}"
        );
    }
}
