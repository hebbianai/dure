use super::fixture::{host, route, trusted_key, wrapper};
use super::*;

/// An `ssh` that reaches the remote command only when the known_hosts file it
/// is given holds `accepted`, and keeps the arguments and that file of each
/// attempt.
fn proving(accepted: &str) -> (tempfile::TempDir, SystemSsh) {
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
printf 'Host key verification failed.\n' >> "$log"
exit 255"#
    ))
}

fn attempt(directory: &tempfile::TempDir, index: usize, file: &str) -> String {
    std::fs::read_to_string(directory.path().join(format!("attempt-{index}/{file}"))).unwrap()
}

#[test]
fn ssh_accepts_one_key_per_attempt_and_the_one_it_proved_is_the_pin() {
    let (directory, ssh) = proving("AAAAsecond");
    let (mut route, _) = route();
    route.known_host.known_hosts_command = true;
    route.checks = vec!["NoHostAuthenticationForLocalhost=no"];
    let keys = [
        trusted_key(
            "AAAAfirst",
            "SHA256:iyf7zP84DbFOsPg+ZVHGJ+P4mZm20wy24p1qye5pnjk",
        ),
        trusted_key(
            "AAAAsecond",
            "SHA256:NFcLH9/wH3EK7sALDPE/VAZ2QF7R6V+zAL2UWC6DAqQ",
        ),
    ];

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
            format!("{PINNED_KEY_NAME} ssh-ed25519 {}\n", key.blob)
        );
        let argv = attempt(&directory, index, "argv");
        let options: Vec<&str> = argv
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[0] == "-o")
            .map(|pair| pair[1])
            .collect();
        for expected in [
            format!("HostKeyAlias={PINNED_KEY_NAME}"),
            "GlobalKnownHostsFile=/dev/null".to_owned(),
            "VerifyHostKeyDNS=no".to_owned(),
            "CheckHostIP=no".to_owned(),
            "KnownHostsCommand=none".to_owned(),
            "NoHostAuthenticationForLocalhost=no".to_owned(),
            "StrictHostKeyChecking=yes".to_owned(),
        ] {
            assert!(options.contains(&expected.as_str()), "{expected}: {argv}");
        }
        let algorithms: Vec<&&str> = options
            .iter()
            .filter(|option| option.starts_with("HostKeyAlgorithms="))
            .collect();
        assert_eq!(algorithms, [&"HostKeyAlgorithms=ssh-ed25519"], "{argv}");
    }
}

#[test]
fn no_key_the_server_proves_is_no_pin() {
    let (_directory, ssh) = proving("AAAAnone");
    let (route, keys) = route();
    let refusal = ssh
        .run_authenticated(
            &host(SshInvocation::Explicit),
            &["hmux"],
            "request\n",
            None,
            Candidates {
                route: &route,
                keys: &keys,
            },
            |_| panic!("no key was proved"),
        )
        .unwrap_err();
    assert!(
        refusal.contains("before it ran the remote command: Host key verification failed."),
        "{refusal}"
    );
}
