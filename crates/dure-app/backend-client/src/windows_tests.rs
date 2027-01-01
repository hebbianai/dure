//! A profile on disk, the pipe it names, a request and its answer, and what is
//! refused on the way.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::time::{Duration, Instant};

use super::*;
use crate::local_stream::LocalListener;
use crate::test_support::{
    for_everyone, grant_everyone, local_profile, ssh_selected, write_catalog,
    write_ssh_reference_fixture,
};

/// A name as a backend gives its pipe, of which every call has its own.
fn pipe() -> PathBuf {
    let mut name = [0; 16];
    getrandom::fill(&mut name).unwrap();
    format!(r"\\.\pipe\dure-{:032x}", u128::from_ne_bytes(name)).into()
}

fn junction(at: &Path, to: &Path) {
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([at, to])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[tokio::test]
async fn a_saved_profile_reaches_the_backend_behind_its_pipe() {
    let root = tempfile::tempdir().unwrap();
    let address = pipe();
    write_catalog(root.path(), local_profile(&address));
    let config = RuntimeConfig::default();
    let selected = selected_profile(root.path(), &config, Some("local")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);

    let nobody = PersistentConnection::connect(&selected, &config, deadline).await;
    assert_eq!(
        nobody.err().unwrap().code(),
        "backend_transport_unavailable"
    );

    let listener = LocalListener::bind(&address).unwrap();
    let backend = async {
        let stream = listener.accept().await.unwrap().check().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut request = String::new();
        stream.read_line(&mut request).await.unwrap();
        stream.get_mut().write_all(b"answer\n").await.unwrap();
        request
    };
    let client = async {
        let connected = PersistentConnection::connect(&selected, &config, deadline).await;
        connected.unwrap().exchange(b"request\n", deadline).await
    };
    let (request, answer) = tokio::join!(backend, client);
    assert_eq!(request, "request\n");
    assert_eq!(answer.unwrap(), b"answer\n");
}

#[test]
fn a_catalog_others_may_change_is_not_taken() {
    let root = tempfile::tempdir().unwrap();
    write_catalog(root.path(), local_profile(&pipe()));
    assert_eq!(read_catalog(root.path()).unwrap().profiles.len(), 1);
    let catalog = root.path().join("backend-profiles.json");
    grant_everyone(&catalog, "M");
    let refused = read_catalog(root.path()).unwrap_err();
    assert_eq!(refused.code(), "backend_transport_profile_untrusted");
}

/// As the command line writes it, after another program let its own accounts
/// read Dure's folder.
#[test]
fn a_catalog_written_anew_where_others_may_read_is_closed_and_taken() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("dure");
    dure_private_files::create_private_directory(&root).unwrap();
    let catalog = root.join("backend-profiles.json");
    let removals = root.join(profile_removals::PROFILE_REMOVALS_DIRECTORY);
    write_catalog(&root, local_profile(&pipe()));
    let text = std::fs::read(&catalog).unwrap();
    let write_anew = || {
        let staged = root.join("staged");
        std::fs::write(&staged, &text).unwrap();
        std::fs::rename(&staged, &catalog).unwrap();
        let _ = std::fs::remove_dir_all(&removals);
        std::fs::create_dir(&removals).unwrap();
        for path in [&catalog, &removals] {
            assert!(!dure_private_files::Entry::at(path).unwrap().owner_only());
        }
    };
    grant_everyone(&root, "(OI)(CI)RX");
    write_anew();
    assert_eq!(read_catalog(&root).unwrap().profiles.len(), 1);
    assert!(
        profile_removals::profile_removals(&root)
            .unwrap()
            .is_empty()
    );
    for path in [&catalog, &removals] {
        assert!(dure_private_files::Entry::at(path).unwrap().owner_only());
    }

    // The command line writes a removal beside the folder and links it in, so
    // it brings the list of where it was written.
    let mut known = Vec::new();
    for at in [1, 2] {
        let removal = profile_removals::ProfileRemoval {
            profile_id: "local".into(),
            removed_at_ms: at,
        };
        let staged = root.join("staged");
        let text = serde_json::to_vec(&removal).unwrap();
        std::fs::write(&staged, text).unwrap();
        let recorded = removals.join(removal.file_name());
        std::fs::hard_link(&staged, &recorded).unwrap();
        std::fs::remove_file(&staged).unwrap();
        let entry = dure_private_files::Entry::at(&recorded).unwrap();
        assert!(!entry.owner_only());
        known.push(removal);
        assert_eq!(profile_removals::profile_removals(&root).unwrap(), known);
    }

    // Where others may change what is in the folder, nothing is taken.
    grant_everyone(&root, "(OI)(CI)M");
    write_anew();
    let refused = read_catalog(&root).unwrap_err();
    assert_eq!(refused.code(), "backend_transport_profile_untrusted");
    assert!(profile_removals::profile_removals(&root).is_err());
}

#[test]
fn a_key_file_changed_or_opened_to_others_is_told_from_the_one_selected() {
    let root = tempfile::tempdir().unwrap();
    let paths = write_ssh_reference_fixture(root.path());
    let key = paths["__IDENTITY_A__"].clone();
    let state = || ssh_references::material_identity_with_hook(key.clone(), || {});
    let selected = state().unwrap();
    assert_eq!(state().unwrap(), selected);
    std::fs::write(&key, "another key\n").unwrap();
    assert_ne!(state().unwrap().state, selected.state);
    for_everyone(&key);
    assert!(state().is_err());
}

#[test]
fn a_key_file_that_is_a_link_or_replaced_while_it_is_read_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let paths = write_ssh_reference_fixture(root.path());
    let (key, other) = (&paths["__IDENTITY_A__"], &paths["__IDENTITY_B__"]);
    let link = root.path().join("link");
    std::os::windows::fs::symlink_file(key, &link).unwrap();
    assert!(ssh_references::material_identity_with_hook(link, || {}).is_err());
    let replaced = ssh_references::material_identity_with_hook(key.clone(), || {
        std::fs::rename(key, root.path().join("aside")).unwrap();
        std::fs::rename(other, key).unwrap();
    });
    assert!(replaced.is_err());
    assert!(ssh_references::material_identity_with_hook(key.clone(), || {}).is_ok());
}

#[test]
fn the_record_of_removed_profiles_is_made_private_again() {
    let root = tempfile::tempdir().unwrap();
    let record = root
        .path()
        .join(profile_removals::PROFILE_REMOVALS_DIRECTORY);
    dure_private_files::create_private_directory(&record).unwrap();
    assert!(
        profile_removals::profile_removals(root.path())
            .unwrap()
            .is_empty()
    );
    grant_everyone(&record, "M");
    assert!(profile_removals::profile_removals(root.path()).is_err());
    std::fs::write(record.join("not-a-removal"), json!({}).to_string()).unwrap();
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("kept"), "").unwrap();
    junction(&record.join("link"), &elsewhere);
    profile_removals::reset_profile_removals(root.path()).unwrap();
    assert!(
        profile_removals::profile_removals(root.path())
            .unwrap()
            .is_empty()
    );

    std::fs::remove_dir(&record).unwrap();
    junction(&record, &elsewhere);
    assert!(profile_removals::profile_removals(root.path()).is_err());
    profile_removals::reset_profile_removals(root.path()).unwrap();
    assert!(!record.exists());
    assert!(elsewhere.join("kept").exists());
}

#[tokio::test]
async fn a_missing_ssh_and_an_alias_are_refused_with_what_to_do() {
    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 1,
    });
    let auth = ProfileAuth::IdentityFile {
        reference: "credential-profile:a".into(),
    };
    selected.profile.auth = auth.clone();
    let config = RuntimeConfig::default();
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    assert_eq!(config.ssh_command, system.join(r"System32\OpenSSH\ssh.exe"));
    assert!(config.ssh_command.is_file());

    let root = tempfile::tempdir().unwrap();
    let paths = write_ssh_reference_fixture(root.path());
    let references = |alias: Option<&str>| {
        let known_hosts = paths["__KNOWN_HOSTS_A__"].clone();
        let key = paths["__IDENTITY_A__"].clone();
        ssh_references::from_paths(&auth, known_hosts, Some(key), alias.map(Into::into)).unwrap()
    };
    let missing = RuntimeConfig {
        ssh_command: root.path().join("ssh.exe"),
        ..config
    };
    for (alias, code, says) in [
        (
            None,
            "backend_transport_ssh_unavailable",
            "Optional features",
        ),
        (
            Some("work"),
            "backend_transport_ssh_route_unsupported",
            "SSH config alias",
        ),
    ] {
        selected.ssh_references = Some(references(alias));
        let deadline = Instant::now() + Duration::from_secs(5);
        let refused = PersistentConnection::connect(&selected, &missing, deadline).await;
        let refused = refused.err().unwrap();
        assert_eq!(refused.code(), code);
        assert!(refused.message().contains(says), "{refused:?}");
    }
}

/// `ssh -G` says how it read what it was given.
#[test]
fn windows_ssh_reads_the_key_and_the_host_keys_under_any_name() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("a b 50% 키&(");
    std::fs::create_dir(&folder).unwrap();
    let paths = write_ssh_reference_fixture(&folder);
    let auth = ProfileAuth::IdentityFile {
        reference: "credential-profile:a".into(),
    };
    let key = paths["__IDENTITY_A__"].clone();
    let references =
        ssh_references::from_paths(&auth, paths["__KNOWN_HOSTS_A__"].clone(), Some(key), None)
            .unwrap();
    let pinned = ssh_references::pin(&references, None, |_| {}).unwrap();
    let identity = pinned.identity_file().unwrap();
    assert!(!identity.to_str().unwrap().starts_with(r"\\?\"));
    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 1,
    });
    selected.profile.auth = auth;
    // The copy has a plain name in a temporary folder, which may have any.
    let known_hosts = &paths["__KNOWN_HOSTS_A__"];
    let arguments = ssh_arguments(&selected, known_hosts, Some(identity), None).unwrap();
    let shown = Command::new(RuntimeConfig::default().ssh_command)
        .arg("-G")
        .args(arguments)
        .output()
        .unwrap();
    assert!(shown.status.success(), "{shown:?}");
    let shown = String::from_utf8(shown.stdout).unwrap();
    for (name, path) in [
        ("identityfile", identity),
        ("userknownhostsfile", known_hosts),
    ] {
        let value = shown.lines().find_map(|line| line.strip_prefix(name));
        let plain = path.to_str().unwrap().replace('\\', "/");
        // Before `%` is expanded or after it, by version.
        let value = value.unwrap().trim().replace("%%", "%");
        assert_eq!(value, plain);
    }
    assert!(windows_option_path(r"C:\${HOME}\key").is_none());
}

/// As Windows' own `ssh` has it: whatever others may do with a key, it isn't
/// used, and the sentence names the file and the command that closes it.
#[test]
fn a_key_others_can_open_is_named_with_the_command_that_closes_it() {
    let root = tempfile::tempdir().unwrap();
    let key = root.path().join("it's Jay\u{2019}s $key");
    std::fs::write(&key, "made up\n").unwrap();
    let read = || ssh_references::material_identity_with_hook(key.clone(), || {});
    read().unwrap();
    for rights in ["R", "W", "RA"] {
        grant_everyone(&key, &format!("({rights})"));
        let refused = read().unwrap_err();
        assert_eq!(refused.code(), "backend_transport_reference_unavailable");
        assert!(refused.message().contains(key.to_str().unwrap()));
        assert!(!refused.message_without_route().contains("$key"));
        let (_, command) = refused.message().split_once("then try again: ").unwrap();
        let ran = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", command])
            .output()
            .unwrap();
        assert!(ran.status.success(), "{ran:?}");
        read().unwrap();
    }
    // `ssh` takes one that the Administrators group owns.
    for_administrators(&key);
    read().unwrap();
}

/// A refused login names a default key that `ssh` passed over, and of a link
/// the file behind it.
#[test]
fn a_default_key_that_ssh_passes_over_is_named() {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    let key = ssh.join("id_ed25519");
    std::fs::write(&key, "made up\n").unwrap();
    assert!(crate::ssh::passed_over_default_key(home.path()).is_none());
    grant_everyone(&key, "(R)");
    let named = || crate::ssh::passed_over_default_key(home.path()).unwrap();
    assert!(named().message().contains(r".ssh\id_ed25519"));

    let behind = home.path().join("kept elsewhere");
    std::fs::rename(&key, &behind).unwrap();
    // An ordinary account can't make such a link.
    if std::os::windows::fs::symlink_file(&behind, &key).is_ok() {
        let message = named().message().to_owned();
        assert!(message.contains("kept elsewhere"), "{message}");
        assert!(!message.contains("id_ed25519"), "{message}");
    }
}

/// `ssh` asks the agent that `SSH_AUTH_SOCK` names, and only without one
/// Windows' own.
#[tokio::test]
async fn an_agent_is_looked_for_where_ssh_asks_it() {
    let runs = |address: &str| crate::ssh::agent_runs(Some(address.as_ref()));
    let pipe = pipe();
    let address = pipe.to_str().unwrap();
    assert!(!runs(address));
    let _agent = tokio::net::windows::named_pipe::ServerOptions::new()
        .create(&pipe)
        .unwrap();
    assert!(runs(address));
    assert!(runs(&address.replace('\\', "/")));
    assert!(!runs("/tmp/ssh-made-up/agent.1"));
}

/// A home folder on a company's server resolves to the long form of a network
/// path, which `ssh` can't take. The key is read under its plain name.
#[test]
fn a_key_on_a_network_drive_reaches_ssh_under_its_plain_name() {
    let root = tempfile::tempdir().unwrap();
    let local = ssh_references::plain_path(&root.path().canonicalize().unwrap());
    let shared = format!(
        r"\\localhost\{}",
        local.to_str().unwrap().replacen(':', "$", 1)
    );
    // Only an administrator reaches this computer's drives that way.
    let Ok(resolved) = std::fs::canonicalize(&shared) else {
        return;
    };
    assert!(resolved.to_str().unwrap().starts_with(r"\\?\UNC\"));
    let plain = ssh_references::plain_path(&resolved);
    assert_eq!(plain, Path::new(&shared));
    let keygen = RuntimeConfig::default()
        .ssh_command
        .with_file_name("ssh-keygen.exe");
    let key = local.join("id");
    let made = Command::new(&keygen)
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let option = windows_option_path(plain.join("id").to_str().unwrap()).unwrap();
    let read = Command::new(&keygen)
        .args(["-y", "-f", option.trim_matches('"')])
        .output()
        .unwrap();
    assert!(read.status.success(), "{read:?}");
}

/// What the CLI writes gets the list of Dure's folder, which others may read.
#[test]
fn host_keys_the_command_line_pinned_are_closed_and_taken() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("dure");
    dure_private_files::create_private_directory(&root).unwrap();
    let paths = write_ssh_reference_fixture(&root);
    grant_everyone(&root, "(OI)(CI)RX");
    let pins = &paths["__KNOWN_HOSTS_A__"];
    std::fs::remove_file(pins).unwrap();
    std::fs::write(pins, "server ssh-ed25519 AAAA\n").unwrap();
    let entry = || dure_private_files::Entry::at(pins).unwrap();
    assert!(!entry().owner_only());
    let no_other = ssh_references::Compatibility {
        profile_id: None,
        known_hosts_file: None,
        identity_file: None,
    };
    let trust = ProfileTrust::KnownHosts {
        reference: "known-hosts-profile:remote-a".into(),
    };
    ssh_references::resolve(&root, "remote-a", &ProfileAuth::SshAgent, &trust, no_other).unwrap();
    assert!(entry().owner_only());
}

/// Gives `path` to the Administrators group, as a program running as
/// administrator can leave it.
fn for_administrators(path: &Path) {
    let output = Command::new("icacls")
        .arg(path)
        .args(["/setowner", "*S-1-5-32-544"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn a_file_an_administrators_program_left_is_taken_back_or_the_way_out_is_named() {
    let root = tempfile::tempdir().unwrap();
    write_catalog(root.path(), local_profile(&pipe()));
    write_ssh_reference_fixture(root.path());
    let record = root
        .path()
        .join(profile_removals::PROFILE_REMOVALS_DIRECTORY);
    dure_private_files::create_private_directory(&record).unwrap();
    let profiles = root.path().join("backend-profiles.json");
    let references = root.path().join(ssh_references::CATALOG_FILE);
    let ours = |path: &Path| {
        let entry = dure_private_files::Entry::at(path).unwrap();
        entry.owner_only()
    };
    for path in [&profiles, &references, &record] {
        for_administrators(path);
        assert!(!ours(path));
    }
    read_catalog(root.path()).unwrap();
    ssh_references::read_catalog(&references).unwrap().unwrap();
    profile_removals::profile_removals(root.path()).unwrap();
    for path in [&profiles, &references, &record] {
        assert!(ours(path), "{}", path.display());
    }

    // Changing its owner would change what the other name stands for.
    for path in [&profiles, &references] {
        std::fs::hard_link(path, path.with_extension("second")).unwrap();
        for_administrators(path);
    }
    let refused = read_catalog(root.path()).unwrap_err();
    assert_eq!(refused.code(), "backend_transport_profile_untrusted");
    assert!(refused.message().contains("Properties"), "{refused:?}");
    let refused = ssh_references::read_catalog(&references).unwrap_err();
    assert_eq!(refused.code(), "backend_transport_reference_unavailable");
    assert!(refused.message().contains("Properties"), "{refused:?}");
}

#[test]
fn a_files_state_counts_from_1970_and_sees_a_rename_and_a_new_access_list() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    std::fs::write(&path, "12345").unwrap();
    let state = |path: &Path| FileState::of(&dure_private_files::Entry::at(path).unwrap());
    let first = state(&path);
    let written = std::fs::metadata(&path).unwrap().modified().unwrap();
    let written = written.duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(first.size, 5);
    assert_eq!(first.modified_seconds, written.as_secs() as i64);
    assert_eq!(
        first.modified_nanoseconds,
        i64::from(written.subsec_nanos())
    );
    assert!(first.device <= u64::from(u32::MAX) && first.inode != 0);

    std::thread::sleep(std::time::Duration::from_millis(50));
    let renamed = root.path().join("renamed");
    std::fs::rename(&path, &renamed).unwrap();
    let second = state(&renamed);
    assert_ne!(second, first);
    assert!(first.same_content(&second));
    std::thread::sleep(std::time::Duration::from_millis(50));
    for_everyone(&renamed);
    assert_ne!(state(&renamed), second);
}

/// Node writes down which Claude program it checked, and Rust compares that with
/// what it is about to start.
#[test]
fn a_files_state_is_what_node_says_of_it() {
    const NODE: &str = r#"
        const fs = require("node:fs");
        const s = 1000000000n;
        for (const file of process.argv.slice(1)) {
            const open = fs.openSync(file, "r");
            const options = { bigint: true };
            for (const t of [fs.lstatSync(file, options), fs.statSync(file, options), fs.fstatSync(open, options)])
                console.log([t.dev, t.ino, t.size, t.mtimeNs / s, t.mtimeNs % s, t.ctimeNs / s, t.ctimeNs % s].join(" "));
            fs.closeSync(open);
        }"#;
    let root = tempfile::tempdir().unwrap();
    let [plain, aged, first, renamed] =
        ["plain", "aged", "first", "Renamed \u{fc}"].map(|name| root.path().join(name));
    std::fs::write(&plain, "12345").unwrap();
    std::fs::write(&first, "abc").unwrap();
    std::fs::rename(&first, &renamed).unwrap();
    // Its two times must differ, or a mix-up would not show.
    std::fs::write(&aged, "1234567").unwrap();
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_001_250);
    let file = std::fs::File::options().write(true).open(&aged).unwrap();
    file.set_modified(long_ago).unwrap();
    drop(file);

    let files = [plain, aged, renamed];
    let said = std::process::Command::new("node")
        .args(["-e", NODE])
        .args(&files)
        .output()
        .unwrap();
    assert!(said.status.success(), "{said:?}");
    let ours = files.iter().flat_map(|path| {
        let state = FileState::of(&dure_private_files::Entry::at(path).unwrap());
        let line = format!(
            "{} {} {} {} {} {} {}",
            state.device,
            state.inode,
            state.size,
            state.modified_seconds,
            state.modified_nanoseconds,
            state.changed_seconds,
            state.changed_nanoseconds,
        );
        // As `lstat`, `stat` and `fstat` give it.
        std::iter::repeat_n(line, 3)
    });
    assert_eq!(
        String::from_utf8(said.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ours.collect::<Vec<_>>()
    );
}

#[test]
fn a_backend_that_started_again_under_a_new_name_is_on_the_same_route() {
    let config = RuntimeConfig::default();
    let route = |generation: Option<&str>| {
        let root = tempfile::tempdir().unwrap();
        let mut profile = local_profile(&pipe());
        if let Some(generation) = generation {
            profile["expected"]["generation"] = json!(generation);
        }
        write_catalog(root.path(), profile);
        let selected = selected_profile(root.path(), &config, Some("local")).unwrap();
        route_authority::authority_for(&selected)
    };
    let first = route(None);
    assert!(first.same_route(&route(None)));
    let other = format!("local-v1-{}", "b".repeat(32));
    assert!(!first.same_route(&route(Some(&other))));
}

#[test]
fn only_a_pipe_a_backend_can_have_is_this_computers() {
    let taken = |endpoint: serde_json::Value| {
        let root = tempfile::tempdir().unwrap();
        let mut profile = local_profile(&pipe());
        profile["transport"]["endpoint"] = endpoint;
        write_catalog(root.path(), profile);
        let config = RuntimeConfig::default();
        selected_profile(root.path(), &config, Some("local")).map(|_| ())
    };
    let named = |name: &str| json!({ "kind": "windows_named_pipe", "name": name });
    let name = pipe().to_str().unwrap().to_owned();
    taken(named(&name)).unwrap();
    for other in [
        name.to_uppercase(),
        format!("{name}0"),
        name.replace(r"\\.\", r"\\server\"),
        name.replace("dure-", "other-"),
        r"C:\dure.sock".to_owned(),
    ] {
        let refused = taken(named(&other)).unwrap_err();
        assert_eq!(
            refused.code(),
            "backend_transport_profile_invalid",
            "{other}"
        );
    }
    let socket = json!({ "kind": "unix_socket", "path": name });
    assert_eq!(
        taken(socket).unwrap_err().code(),
        "backend_transport_profile_invalid"
    );
}
