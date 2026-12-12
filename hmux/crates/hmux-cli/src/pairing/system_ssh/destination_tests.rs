use super::fixture::{host, wrapper};
use super::*;

const PAIRING: [&str; 3] = ["hmux", "pair", "apply-authorized-key"];

fn alias() -> InventoryHost {
    host(SshInvocation::ConfigAlias("db-via-bastion".into()))
}

/// An `ssh` whose `ssh -G` prints `config` for the alias, and the saved
/// coordinates for a Host dialled by them (`-F none`).
fn printing(config: &str) -> (tempfile::TempDir, SystemSsh) {
    wrapper(&format!(
        r#"case " $* " in
  *" -F none "*) printf 'user dev\nhostname db.example\nport 2222\n' ;;
  *) printf '%s' '{config}' ;;
esac"#
    ))
}

fn check(ssh: &SystemSsh, host: &InventoryHost) -> Result<(), String> {
    ssh.require_saved_destination(host, &PAIRING, None)
}

#[test]
fn openssh_is_asked_about_the_exact_command_pairing_runs() {
    let (directory, ssh) = wrapper(
        r#"printf '%s\n' "$@" > "$(dirname "$0")/argv"
printf 'user dev\nhostname db.example\nport 2222\ncanonicalizehostname false\n'"#,
    );

    check(&ssh, &alias()).unwrap();

    let asked = std::fs::read_to_string(directory.path().join("argv")).unwrap();
    let pairing = ssh.command(&alias(), &PAIRING, None).unwrap();
    let expected: Vec<String> = std::iter::once("-G".to_owned())
        .chain(
            pairing
                .get_args()
                .map(|argument| argument.to_string_lossy().into_owned()),
        )
        .collect();
    assert_eq!(asked.lines().collect::<Vec<_>>(), expected);
}

#[test]
fn an_alias_that_leads_anywhere_else_is_refused_with_both_addresses() {
    for (config, now) in [
        (
            "user dev\nhostname 10.0.0.9\nport 2222\n",
            "dev at 10.0.0.9, port 2222",
        ),
        (
            "user dev\nhostname db.example\nport 22\n",
            "dev at db.example, port 22",
        ),
        (
            "user root\nhostname db.example\nport 2222\n",
            "root at db.example, port 2222",
        ),
        // What OpenSSH answers once the SSH config no longer has the alias.
        (
            "user dev\nhostname db-via-bastion\nport 2222\n",
            "dev at db-via-bastion, port 2222",
        ),
    ] {
        let (_directory, ssh) = printing(config);
        let refusal = check(&ssh, &alias()).unwrap_err();
        assert!(
            refusal.contains(&format!(
                "now leads to {now}, but this Host was saved as dev at db.example, port 2222"
            )) && refusal.contains("Nothing was installed"),
            "{refusal}"
        );
    }
}

#[test]
fn the_same_address_under_another_known_hosts_name_is_another_machine() {
    let saved_as = |name: Option<&str>| InventoryHost {
        known_hosts_name: name.map(str::to_owned),
        ..alias()
    };
    let (_directory, ssh) =
        printing("user dev\nhostname db.example\nport 2222\nhostkeyalias db-b\n");

    check(&ssh, &saved_as(Some("db-b"))).unwrap();
    let refusal = check(&ssh, &saved_as(Some("db-a"))).unwrap_err();
    assert!(
        refusal.contains("now leads to dev at db.example, port 2222, known as db-b")
            && refusal.contains("saved as dev at db.example, port 2222, known as db-a"),
        "{refusal}"
    );
    // A Host saved before its name was is known by its address, until it is
    // saved again.
    let refusal = check(&ssh, &saved_as(None)).unwrap_err();
    assert!(refusal.contains("known as [db.example]:2222"), "{refusal}");
}

#[test]
fn the_name_the_config_gives_is_compared_before_a_search_list_completes_it() {
    let (_directory, ssh) = wrapper(
        r#"case " $* " in
  *" CanonicalizeHostname=no "*) name=DB.Example ;;
  *) name=db.example.corp.internal ;;
esac
printf 'user dev\nhostname %s\nport 2222\ncanonicalizehostname true\n' "$name""#,
    );
    // OpenSSH files the key under the completed name.
    let saved = InventoryHost {
        known_hosts_name: Some("[db.example.corp.internal]:2222".into()),
        ..alias()
    };

    check(&ssh, &saved).unwrap();
}

#[test]
fn an_address_literal_is_compared_as_openssh_itself_writes_it() {
    let (directory, ssh) = wrapper(r#"exec ssh -F "$(dirname "$0")/config" "$@""#);
    let config = directory.path().join("config");
    let alias_to = |address: &str| {
        let entry = format!("Host db-via-bastion\n  HostName {address}\n  Port 2222\n");
        std::fs::write(&config, entry).unwrap();
    };
    for written in ["2001:0db8::5", "FD00:0:0:0:0:0:0:5", "127.1", "DB.Example"] {
        alias_to(written);
        let saved = InventoryHost {
            host: written.into(),
            ..alias()
        };
        check(&ssh, &saved).unwrap_or_else(|refusal| panic!("{written}: {refusal}"));
    }

    alias_to("2001:db8::6");
    let saved = InventoryHost {
        host: "2001:0db8::5".into(),
        ..alias()
    };
    let refusal = check(&ssh, &saved).unwrap_err();
    assert!(
        refusal.contains("now leads to dev at 2001:db8::6, port 2222"),
        "{refusal}"
    );
}

#[test]
fn openssh_that_cannot_say_where_the_alias_leads_refuses() {
    let (_directory, ssh) = wrapper("echo 'Bad configuration option: matchx' >&2; exit 255");
    let refusal = check(&ssh, &alias()).unwrap_err();
    assert!(refusal.contains("Bad configuration option"), "{refusal}");

    let (_directory, ssh) = printing("user dev\nhostname db.example\n");
    let refusal = check(&ssh, &alias()).unwrap_err();
    assert!(refusal.contains("port"), "{refusal}");
}

#[test]
fn explicit_coordinates_and_an_expired_exchange_ask_nothing() {
    let (directory, ssh) = wrapper("touch \"$(dirname \"$0\")/spawned\"");

    check(&ssh, &host(SshInvocation::Explicit)).unwrap();
    let refusal = ssh
        .require_saved_destination(&alias(), &PAIRING, Some(Instant::now()))
        .unwrap_err();

    assert!(refusal.contains("pairing_deadline_elapsed"), "{refusal}");
    assert!(!directory.path().join("spawned").exists());
}
