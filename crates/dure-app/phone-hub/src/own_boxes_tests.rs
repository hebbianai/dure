//! What the hub decides for a box before it dials, over the real `ssh -G` and
//! `ssh-keygen`. Every file is a scratch one, never the user's, and the `.test`
//! names resolve nowhere: nothing here dials.

use super::*;
use std::fs;
use std::process::Command;

const NAME: &str = "[build.test]:2222";

/// A person's home: an SSH config, a known_hosts and keys, and Dure's folder.
struct Person {
    home: tempfile::TempDir,
}

impl Person {
    fn new() -> Self {
        let person = Self {
            home: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(person.path(".ssh")).unwrap();
        fs::create_dir_all(person.path(".dure/ssh")).unwrap();
        fs::write(
            person.path(".ssh/config"),
            format!(
                "Host *\n UserKnownHostsFile \"{}\"\n GlobalKnownHostsFile none\n \
                 KnownHostsCommand none\n RevokedHostKeys none\n",
                person.path(".ssh/known_hosts").display()
            ),
        )
        .unwrap();
        person
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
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
        PersonsSsh::new(
            OpenSsh::new("ssh", self.path(".ssh/config")),
            AcceptedKeys::at(self.path(".dure/ssh")),
            self.home.path().to_path_buf(),
        )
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
    fs::write(
        person.path(".ssh/config"),
        "Host build-alias\n HostName build.test\n Port 2222\n User dev\n",
    )
    .unwrap();
    let mut reasons = vec![person.opens(&told, true).err()];
    told.ssh_config_alias = None;
    reasons.push(person.opens(&told, true).err());
    let host = person.key("host", &ED25519);
    person.trusts(&[&host]);
    reasons.push(person.opens(&told, true).err());
    for reason in reasons {
        let reason = reason.unwrap().to_string();
        for private in ["build", "2222", "dev", "secret-project", "known_hosts"] {
            assert!(!reason.contains(private), "{private}: {reason}");
        }
    }
}

/// The two failures a person can do something about have words of their own. They
/// are told by the transport's codes, so the transport says which those are.
#[test]
fn a_failure_the_person_can_mend_is_named() {
    let rejected = hmux_ssh_transport::SshTransportError::HostKeyRejected {
        target: "build.test:2222".into(),
        fingerprint: String::new(),
        advice: None,
    };
    let refused = hmux_ssh_transport::SshTransportError::Authentication { user: "dev".into() };
    let connect = hmux_ssh_transport::SshTransportError::Connect {
        target: "build.test:2222".into(),
        detail: "refused".into(),
    };
    let why = [rejected, refused, connect].map(|error| Unreached::failed(error.code()));
    let failed = Unreached::Failed("hmux_ssh_unreachable");
    assert_eq!(
        why,
        [Unreached::OtherHostKey, Unreached::LoginRefused, failed]
    );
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
        let boxes = OwnBoxes::new(Arc::new(Told(access)), person.ssh());
        let listed = boxes.catalog(&host, Duration::from_secs(5)).err().unwrap();
        assert_eq!(boxes.gateway(&host, true).err().unwrap(), listed);
        listed
    };
    assert_eq!(why(None), Unreached::NotTold.to_string());
    let password = BoxAccess {
        id: "build".into(),
        login: BoxLogin::Password,
    };
    assert_eq!(why(Some(password)), Unreached::Password.to_string());
}
