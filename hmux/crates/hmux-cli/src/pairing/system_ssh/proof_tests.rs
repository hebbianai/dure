use super::fixture::{host, route, trusted_key, wrapper};
use super::*;

/// An `ssh` that reaches the remote command only when the known_hosts file it
/// is given holds `accepted`, and otherwise writes `otherwise` and exits. It
/// keeps the arguments and that file of each attempt.
fn proving(accepted: &str, otherwise: &str) -> (tempfile::TempDir, SystemSsh) {
    wrapper(&format!(
        r#"here="$(dirname "$0")"
attempt="$here/attempt-$(ls "$here" | grep -c '^attempt-')"
mkdir "$attempt"
printf '%s\n' "$@" > "$attempt/argv"
log=""
previous=""
for argument in "$@"; do
  [ "$previous" = "-E" ] && log="$argument"
  case "$argument" in UserKnownHostsFile=*) known="${{argument#UserKnownHostsFile=}}" ;; esac
  previous="$argument"
done
known="${{known#\"}}"
known="${{known%\"}}"
cp "$known" "$attempt/known_hosts"
if grep -q ' {accepted}$' "$known"; then
  printf 'debug1: Sending command: x\n' >> "$log"
  IFS= read -r payload
  printf 'done\n'
  exit 0
fi
printf '%s\n' '{otherwise}' >> "$log"
exit 255"#
    ))
}

const REFUSED: &str = "Host key verification failed.";

fn attempt(directory: &tempfile::TempDir, index: usize, file: &str) -> String {
    std::fs::read_to_string(directory.path().join(format!("attempt-{index}/{file}"))).unwrap()
}

fn attempts(directory: &tempfile::TempDir) -> usize {
    std::fs::read_dir(directory.path())
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("attempt-")
        })
        .count()
}

fn options(argv: &str) -> Vec<&str> {
    argv.lines()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|pair| pair[0] == "-o")
        .map(|pair| pair[1])
        .collect()
}

fn two_keys() -> [HostKey; 2] {
    [
        trusted_key(
            "AAAAfirst",
            "SHA256:iyf7zP84DbFOsPg+ZVHGJ+P4mZm20wy24p1qye5pnjk",
        ),
        trusted_key(
            "AAAAsecond",
            "SHA256:NFcLH9/wH3EK7sALDPE/VAZ2QF7R6V+zAL2UWC6DAqQ",
        ),
    ]
}

#[test]
fn ssh_accepts_one_key_per_attempt_and_the_one_it_proved_is_the_pin() {
    let (directory, ssh) = proving("AAAAsecond", REFUSED);
    let (mut route, _) = route();
    route.known_host.known_hosts_command = true;
    route.checks = vec!["GSSAPIKeyExchange=no"];
    let keys = two_keys();

    let mut pinned = None;
    let stdout = ssh
        .run_authenticated(
            &host(SshInvocation::ConfigAlias("db-via-bastion".into())),
            &["hmux", "pair", "apply-authorized-key"],
            "request\n",
            None,
            Candidates {
                route: &route,
                keys: &keys,
                asking: Asking::AsThePhone,
            },
            |pin| {
                pinned = Some(pin.as_str().to_owned());
                Ok(())
            },
        )
        .unwrap();

    assert_eq!(stdout.trim(), "done");
    assert_eq!(pinned.as_deref(), Some(keys[1].fingerprint.as_str()));
    for (index, key) in keys.iter().enumerate() {
        assert_eq!(
            attempt(&directory, index, "known_hosts"),
            format!("* ssh-ed25519 {}\n", key.blob)
        );
        let argv = attempt(&directory, index, "argv");
        let options = options(&argv);
        for expected in [
            "GlobalKnownHostsFile=/dev/null",
            "VerifyHostKeyDNS=no",
            "CheckHostIP=no",
            "NoHostAuthenticationForLocalhost=no",
            "KnownHostsCommand=none",
            "GSSAPIKeyExchange=no",
            "StrictHostKeyChecking=yes",
        ] {
            assert!(options.contains(&expected), "{expected}: {argv}");
        }
        assert!(
            !options
                .iter()
                .any(|option| option.starts_with("HostKeyAlias=")),
            "the configuration's name for the key stays: {argv}"
        );
        // Asked as the phone asks, so the key proved is the one it is shown.
        let algorithms: Vec<&&str> = options
            .iter()
            .filter(|option| option.starts_with("HostKeyAlgorithms="))
            .collect();
        let as_the_phone = format!("HostKeyAlgorithms={}", openssh_host_key_algorithms());
        assert_eq!(algorithms, [&as_the_phone.as_str()], "{argv}");
    }
}

#[test]
fn a_recorded_key_is_asked_for_by_its_type_alone() {
    let (directory, ssh) = proving("AAAAkey", REFUSED);
    let (route, keys) = route();
    ssh.run_authenticated(
        &host(SshInvocation::Explicit),
        &["hmux"],
        "request\n",
        None,
        Candidates {
            route: &route,
            keys: &keys,
            asking: Asking::ForTheKeyTried,
        },
        |_| Ok(()),
    )
    .unwrap();
    let argv = attempt(&directory, 0, "argv");
    let options = options(&argv);
    let algorithms: Vec<&&str> = options
        .iter()
        .filter(|option| option.starts_with("HostKeyAlgorithms="))
        .collect();
    assert_eq!(algorithms, [&"HostKeyAlgorithms=ssh-ed25519"], "{argv}");
}

#[test]
fn only_a_refused_key_tries_the_next_one() {
    let unreachable = "ssh: connect to host db.example port 2222: Connection refused";
    let (directory, ssh) = proving("AAAAsecond", unreachable);
    let (route, _) = route();
    let failure = ssh
        .run_authenticated(
            &host(SshInvocation::Explicit),
            &["hmux"],
            "request\n",
            None,
            Candidates {
                route: &route,
                keys: &two_keys(),
                asking: Asking::AsThePhone,
            },
            |_| panic!("no key was proved"),
        )
        .unwrap_err();
    assert_eq!(attempts(&directory), 1);
    assert_eq!(failure.refused, None);
    assert!(
        failure.message.ends_with(unreachable),
        "{}",
        failure.message
    );
}

#[test]
fn no_key_the_server_proves_is_no_pin() {
    let (directory, ssh) = proving("AAAAnone", REFUSED);
    let (route, _) = route();
    let failure = ssh
        .run_authenticated(
            &host(SshInvocation::Explicit),
            &["hmux"],
            "request\n",
            None,
            Candidates {
                route: &route,
                keys: &two_keys(),
                asking: Asking::AsThePhone,
            },
            |_| panic!("no key was proved"),
        )
        .unwrap_err();
    assert_eq!(attempts(&directory), 2);
    assert_eq!(failure.refused, Some(Refused::OtherKey));
    assert!(
        failure
            .message
            .ends_with("before it ran the remote command: Host key verification failed."),
        "{}",
        failure.message
    );
}

#[test]
fn a_server_without_a_key_type_asked_for_is_not_asked_again() {
    let (directory, ssh) = proving(
        "AAAAsecond",
        "Unable to negotiate with 127.0.0.1 port 2222: no matching host key type found. \
         Their offer: ssh-rsa",
    );
    let (route, _) = route();
    let failure = ssh
        .run_authenticated(
            &host(SshInvocation::Explicit),
            &["hmux"],
            "request\n",
            None,
            Candidates {
                route: &route,
                keys: &two_keys(),
                asking: Asking::ForTheKeyTried,
            },
            |_| panic!("no key was proved"),
        )
        .unwrap_err();
    assert_eq!(attempts(&directory), 1);
    assert_eq!(failure.refused, Some(Refused::NoKeyType));
}
