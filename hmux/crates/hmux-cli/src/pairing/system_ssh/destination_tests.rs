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

fn check(ssh: &SystemSsh, host: &InventoryHost) -> Result<KeyRoute, String> {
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
    let pairing = ssh.command(&alias(), &PAIRING, None, None).unwrap();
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
fn the_key_is_checked_where_the_ssh_config_would_skip_that() {
    let (_directory, ssh) = printing(
        "user dev\nhostname db.example\nport 2222\nnohostauthenticationforlocalhost yes\n",
    );
    assert_eq!(
        check(&ssh, &alias()).unwrap().checks,
        ["NoHostAuthenticationForLocalhost=no"]
    );
    let (_directory, ssh) =
        printing("user dev\nhostname db.example\nport 2222\nnohostauthenticationforlocalhost no\n");
    assert!(check(&ssh, &alias()).unwrap().checks.is_empty());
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
    ] {
        let (_directory, ssh) = printing(config);
        let refusal = check(&ssh, &alias()).unwrap_err();
        assert!(
            refusal.contains(&format!(
                "now leads to {now}, but this Host was saved as dev at db.example, port 2222. \
                 Edit the Host"
            )) && refusal.contains("pairing needs the alias to lead there again")
                && refusal.contains("Nothing was installed"),
            "{refusal}"
        );
    }
}

#[test]
fn an_alias_the_ssh_config_no_longer_has_is_refused_as_lost() {
    // OpenSSH then takes the alias itself for the host name.
    let (_directory, ssh) = printing("user dev\nhostname db-via-bastion\nport 2222\n");
    let refusal = check(&ssh, &alias()).unwrap_err();
    assert!(
        refusal
            .contains("The SSH config no longer has an address for \u{201c}db-via-bastion\u{201d}")
            && refusal.contains("Nothing was installed"),
        "{refusal}"
    );
}

#[test]
fn a_moved_alias_is_refused_also_when_the_saved_address_cannot_be_looked_up() {
    let (_directory, ssh) = wrapper(
        r#"case " $* " in
  *" -F none "*) echo 'ssh: unreadable' >&2; exit 255 ;;
  *) printf 'user dev\nhostname 10.0.0.9\nport 2222\n' ;;
esac"#,
    );
    let refusal = check(&ssh, &alias()).unwrap_err();
    assert!(
        refusal.contains("now leads to dev at 10.0.0.9, port 2222"),
        "{refusal}"
    );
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
    // A Host saved before its name was is checked under its address's name.
    // Editing it records no name, so the refusal says what does.
    let refusal = check(&ssh, &saved_as(None)).unwrap_err();
    assert!(
        refusal.contains(
            "OpenSSH knows the machine \u{201c}db-via-bastion\u{201d} leads to as db-b, and \
             this Host was saved before Dure recorded that name"
        ) && refusal.contains("Import \u{201c}db-via-bastion\u{201d} again from ~/.ssh/config"),
        "{refusal}"
    );
}

#[test]
fn the_name_the_config_gives_is_compared_before_a_search_list_completes_it() {
    // Dialled by its coordinates (`-F none`), the Host's name is not completed.
    let (_directory, ssh) = wrapper(
        r#"case " $* " in
  *" -F none "*) name=db.example completes=false ;;
  *" CanonicalizeHostname=no "*) name=DB.Example completes=true ;;
  *) name=db.example.corp.internal completes=true ;;
esac
printf 'user dev\nhostname %s\nport 2222\ncanonicalizehostname %s\n' "$name" "$completes""#,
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
fn explicit_coordinates_are_asked_without_the_ssh_config() {
    let (directory, ssh) = wrapper(
        r#"printf '%s\n' "$@" > "$(dirname "$0")/argv"
printf 'user dev\nhostname db.example\nport 2222\nuserknownhostsfile /k/known_hosts\n'"#,
    );

    let route = check(&ssh, &host(SshInvocation::Explicit)).unwrap();
    let known_host = route.known_host;

    assert!(route.checks.is_empty());
    assert_eq!(known_host.entry, "[db.example]:2222");
    assert_eq!(known_host.user_files, [PathBuf::from("/k/known_hosts")]);
    assert_eq!(
        known_host.connect.to_string(),
        "ssh -F none -o StrictHostKeyChecking=ask -o BatchMode=no -o ControlPath=none \
         -o VerifyHostKeyDNS=no -p 2222 -l dev -- db.example"
    );
    let asked = std::fs::read_to_string(directory.path().join("argv")).unwrap();
    assert_eq!(
        asked.lines().take(3).collect::<Vec<_>>(),
        ["-G", "-F", "none"]
    );
}

#[test]
fn the_advice_for_explicit_coordinates_logs_in_with_the_saved_key_file() {
    let (_directory, ssh) = wrapper(r#"printf 'user dev\nhostname db.example\nport 2222\n'"#);
    let mut host = host(SshInvocation::Explicit);
    host.auth = "key".into();
    host.key_path = Some("/keys/db_ed25519".into());

    let route = check(&ssh, &host).unwrap();

    assert_eq!(
        route.known_host.connect.to_string(),
        "ssh -F none -o StrictHostKeyChecking=ask -o BatchMode=no -o ControlPath=none \
         -o VerifyHostKeyDNS=no -p 2222 -l dev -o IdentitiesOnly=yes -i /keys/db_ed25519 -- \
         db.example"
    );
}

#[test]
fn an_expired_exchange_asks_nothing() {
    let (directory, ssh) = wrapper("touch \"$(dirname \"$0\")/spawned\"");

    for target in [
        SshInvocation::Explicit,
        SshInvocation::ConfigAlias("db-via-bastion".into()),
    ] {
        let refusal = ssh
            .require_saved_destination(&host(target), &PAIRING, Some(Instant::now()))
            .unwrap_err();
        assert!(refusal.contains("pairing_deadline_elapsed"), "{refusal}");
    }
    assert!(!directory.path().join("spawned").exists());
}
