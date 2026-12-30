//! The transport's own checks: profiles and their SSH materials, the routes
//! they pin, the SSH argv, and what a connection accepts from a backend.
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::{FileExt as _, MetadataExt, PermissionsExt as _};
use std::path::{Path, PathBuf};

use dure_app_protocol::MAX_ACCEPTED_BACKEND_CAPABILITIES_V1;
use serde_json::{Value, json};
use tokio::net::UnixStream;
use tokio::time::{Duration, Instant};

use crate::pinned_keys::PinnedKey;
use crate::test_support::*;
use crate::*;
#[test]
fn backend_capability_contract_accepts_current_identity_and_bounded_growth() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let current: Vec<String> =
        serde_json::from_value(manifest["identity"]["capabilities"].clone()).unwrap();
    // Readers accept more than any build advertises, so a later build may
    // advertise more without locking this client out.
    let maximum: Vec<String> = (0..MAX_ACCEPTED_BACKEND_CAPABILITIES_V1)
        .map(|index| format!("capability.{index}"))
        .collect();
    assert!(maximum.len() > dure_app_protocol::MAX_ADVERTISED_BACKEND_CAPABILITIES_V1);
    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    for capabilities in [current, maximum.clone()] {
        selected.profile.expected.capabilities = capabilities.clone();
        validate_profile(&selected.profile).unwrap();
        let mut response: Value = serde_json::from_slice(&response_for(
            &json!({ "requestId": "capability-bound" }),
            &selected.profile.expected.backend_id,
            &selected.profile.expected.generation,
        ))
        .unwrap();
        response["backend"]["capabilities"] = json!(capabilities);
        let reply = parse_response(
            &serde_json::to_vec(&response).unwrap(),
            "capability-bound",
            &selected,
            &[&capabilities[0]],
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(reply).unwrap()["commandApproval"],
            capabilities
                .iter()
                .any(|capability| capability == "agent_spawn.command_approval.v1")
        );
    }
    for extra in ["capability.extra", "capability.1", "invalid capability"] {
        let mut invalid = maximum.clone();
        if extra != "capability.extra" {
            invalid.pop();
        }
        invalid.push(extra.into());
        selected.profile.expected.capabilities = invalid.clone();
        assert!(validate_profile(&selected.profile).is_err());
        let backend = WireBackend {
            id: selected.profile.expected.backend_id.clone(),
            generation: selected.profile.expected.generation.clone(),
            protocol: ProtocolVersion { major: 1, minor: 0 },
            capabilities: invalid,
            observed_at_ms: now_ms().unwrap(),
        };
        assert!(validate_wire_backend(&backend, &selected, &[]).is_err());
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn an_isolated_request_requires_a_verified_backend_before_the_first_byte() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let socket = root.path().join("backend.sock");
    write_catalog(root.path(), local_profile(&socket));
    let config = RuntimeConfig::default();
    let selected = selected_profile(root.path(), &config, Some("local")).unwrap();
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let selected = &selected;
    let exchange = |program: peer::BackendProgram| async move {
        exchange_alone(
            &program,
            selected,
            b"\n",
            Instant::now() + Duration::from_secs(2),
        )
        .await
    };
    let receive = move |listener: tokio::net::UnixListener| {
        tokio::spawn(async move {
            let (mut peer, _) = listener.accept().await.unwrap();
            let mut byte = [0];
            let count = peer.read(&mut byte).await.unwrap();
            if count > 0 {
                peer.write_all(b"\n").await.unwrap();
            }
            (listener, count)
        })
    };
    #[cfg(target_os = "linux")]
    let program =
        peer::BackendProgram::installed(root.path().join("backend-profiles.json")).unwrap();
    #[cfg(target_os = "macos")]
    let program = peer::BackendProgram::Release;
    let read = receive(listener);
    let result = exchange(program).await;
    let (listener, count) = read.await.unwrap();
    assert_eq!(count, 0);
    assert_eq!(result.unwrap_err().code, "backend_transport_peer_untrusted");

    let read = receive(listener);
    let result = exchange(peer::BackendProgram::this_build().unwrap()).await;
    let (_, count) = read.await.unwrap();
    assert_eq!(count, 1);
    assert!(result.is_ok());
}

/// A question about another request is a malformed response, never answered.
#[tokio::test]
async fn only_the_question_about_the_sent_request_is_answered() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let socket = root.path().join("backend.sock");
    write_catalog(root.path(), local_profile(&socket));
    let selected = selected_profile(root.path(), &RuntimeConfig::default(), Some("local")).unwrap();
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    for (about, answered) in [("mine", true), ("another", false)] {
        let backend = async {
            let (mut app, _) = listener.accept().await.unwrap();
            let mut byte = [0];
            app.read_exact(&mut byte).await.unwrap();
            let line = AppCheckV1::ask(about).unwrap().line().unwrap();
            app.write_all(&line).await.unwrap();
            // The whole answer: closing on unread bytes resets the connection.
            let mut given = vec![0; line.len() + "answer".len() - "check".len()];
            let given = app.read_exact(&mut given);
            let given = tokio::time::timeout(Duration::from_millis(200), given).await;
            assert_eq!(given.is_ok(), answered);
            app.write_all(b"done").await.unwrap();
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let request = exchange_answering(&selected, "mine", b"\n", deadline);
        let (response, ()) = tokio::join!(request, backend);
        let response = response.unwrap();
        assert!(response.ends_with(b"done"));
        assert_eq!(response.len() == 4, answered);
    }
}

#[tokio::test]
async fn a_local_backend_of_this_account_is_taken() {
    let (stream, _peer) = UnixStream::pair().unwrap();
    assert!(verify_local_backend_peer(&stream).is_ok());
}

#[test]
fn durable_observation_target_ignores_replaceable_connection_material() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let mut rotated = selected.clone();
    rotated.profile.expected.generation = "remote-v2".into();
    rotated.profile.deadline_ms += 1_000;
    if let ProfileTransport::Ssh {
        connect_timeout_ms,
        strict_host_key_checking,
        ..
    } = &mut rotated.profile.transport
    {
        *connect_timeout_ms = Some(2_000);
        *strict_host_key_checking = "accept-new".into();
    }
    rotated
        .ssh_references
        .as_mut()
        .unwrap()
        .known_hosts_file
        .state
        .inode += 1;

    assert!(selected.same_observation_target(&rotated));
    assert!(!selected.same_connection_identity(&rotated));
}

#[test]
fn durable_observation_target_rejects_a_backend_or_ssh_retarget() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let mut retargeted = selected.clone();
    if let ProfileTransport::Ssh { user, .. } = &mut retargeted.profile.transport {
        *user = "other_runner".into();
    }
    assert!(!selected.same_observation_target(&retargeted));

    let mut other_backend = selected.clone();
    other_backend.profile.expected.backend_id = "other-backend".into();
    assert!(!selected.same_observation_target(&other_backend));
}

#[test]
fn shared_ssh_reference_catalog_isolates_two_profiles() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-catalog-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    let mut composed = remote_profile("remote-shared", false);
    composed["auth"]["reference"] = Value::from("credential-profile:remote-b");
    composed["trust"]["reference"] = Value::from("known-hosts-profile:remote-a");
    write_catalog_profiles(
        root,
        vec![
            remote_profile("remote-a", true),
            remote_profile("remote-b", false),
            composed,
        ],
    );

    let remote_a = selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap();
    let remote_b = selected_profile(root, &RuntimeConfig::default(), Some("remote-b")).unwrap();
    let remote_shared =
        selected_profile(root, &RuntimeConfig::default(), Some("remote-shared")).unwrap();
    let remote_a_references = remote_a.ssh_references.unwrap();
    let remote_b_references = remote_b.ssh_references.unwrap();
    assert_eq!(
        remote_a_references.known_hosts_file.path,
        paths["__KNOWN_HOSTS_A__"]
    );
    assert_eq!(
        remote_a_references.identity_file.unwrap().path,
        paths["__IDENTITY_A__"]
    );
    assert_eq!(
        remote_b_references.known_hosts_file.path,
        paths["__KNOWN_HOSTS_B__"]
    );
    assert_eq!(
        remote_b_references.identity_file.unwrap().path,
        paths["__IDENTITY_B__"]
    );
    let shared_references = remote_shared.ssh_references.unwrap();
    assert_eq!(
        shared_references.known_hosts_file.path,
        paths["__KNOWN_HOSTS_A__"]
    );
    assert_eq!(
        shared_references.identity_file.unwrap().path,
        paths["__IDENTITY_B__"]
    );
}

/// A copy Dure took every key out of, or one that is gone, pins nothing:
/// the profile is refused with its own code before anything dials (#2232).
#[test]
fn a_profile_whose_copy_pins_no_key_is_refused_as_not_pinned() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-not-pinned-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    write_catalog_profiles(root, vec![remote_profile("remote-a", true)]);
    let select = || selected_profile(root, &RuntimeConfig::default(), Some("remote-a"));
    assert!(select().is_ok());

    let copy = &paths["__KNOWN_HOSTS_A__"];
    std::fs::remove_file(copy).unwrap();
    write_owner_file(
        copy,
        b"# Dure stopped trusting ssh-ed25519 SHA256:RXm/ruZ0eTzRXKwi1AQEDynB0VgHQ2ac9KPSFdf/YnA\n",
        false,
    );
    let refused = select().unwrap_err();
    assert_eq!(refused.code, "backend_transport_host_key_not_pinned");
    assert!(!refused.message.contains(root.to_str().unwrap()));

    std::fs::remove_file(copy).unwrap();
    assert_eq!(
        select().unwrap_err().code,
        "backend_transport_host_key_not_pinned"
    );
}

#[test]
fn ssh_reference_catalog_replacement_during_read_fails_closed() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-replace-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root);
    let catalog_path = root.join(ssh_references::CATALOG_FILE);
    let replacement = root.join("backend-ssh-references.next.json");
    let source = std::fs::read(&catalog_path).unwrap();
    let error = ssh_references::read_catalog_with_hook(&catalog_path, || {
        write_owner_file(&replacement, &source, false);
        std::fs::rename(&replacement, &catalog_path).unwrap();
    })
    .unwrap_err();
    assert_eq!(error.code, "backend_transport_reference_unavailable");
    assert!(!error.message.contains(root.to_str().unwrap()));
}

#[test]
fn exact_route_revision_tracks_resolved_ssh_reference_file_identity() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-route-ssh-reference-identity-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let selected = selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap();
    let captured = route_authority::authority_for(&selected);

    let replacement = root.join("known-hosts-a.next");
    write_owner_file(&replacement, b"replacement fixture material\n", false);
    std::fs::rename(replacement, &paths["__KNOWN_HOSTS_A__"]).unwrap();

    let changed = selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap();
    let observed = route_authority::authority_for(&changed);
    assert_ne!(captured, observed);
    let error = route_authority::select(
        root,
        &RuntimeConfig::default(),
        &DureBackendRouteV1::Exact {
            authority: captured,
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "backend_transport_authority_changed");
}

#[test]
fn exact_route_revision_includes_the_internal_material_digest() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-route-ssh-reference-digest-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let mut selected = selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap();
    let captured = route_authority::authority_for(&selected);

    selected
        .ssh_references
        .as_mut()
        .unwrap()
        .known_hosts_file
        .digest[0] ^= 1;

    assert_ne!(route_authority::authority_for(&selected), captured);
}

#[test]
fn exact_route_rejects_same_size_ssh_material_rewritten_with_restored_mtime() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-route-ssh-reference-ctime-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let material = &paths["__KNOWN_HOSTS_A__"];
    let before = std::fs::metadata(material).unwrap();
    let original_mtime = before.modified().unwrap();
    let captured = route_authority::authority_for(
        &selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap(),
    );

    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(material)
        .unwrap();
    file.write_all(b"changed-material\n").unwrap();
    file.sync_all().unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(original_mtime))
        .unwrap();
    let after = std::fs::metadata(material).unwrap();
    assert_eq!(before.dev(), after.dev());
    assert_eq!(before.ino(), after.ino());
    assert_eq!(before.len(), after.len());
    assert_eq!(before.mtime(), after.mtime());
    assert_eq!(before.mtime_nsec(), after.mtime_nsec());
    assert_ne!(
        (before.ctime(), before.ctime_nsec()),
        (after.ctime(), after.ctime_nsec())
    );

    let observed = route_authority::authority_for(
        &selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap(),
    );
    assert_ne!(
        serde_json::to_value(&captured).unwrap()["revision"],
        serde_json::to_value(&observed).unwrap()["revision"]
    );
    let error = route_authority::select(
        root,
        &RuntimeConfig::default(),
        &DureBackendRouteV1::Exact {
            authority: captured,
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "backend_transport_authority_changed");
}

#[test]
fn exact_route_stays_valid_when_only_timeout_policy_changes() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-route-timeout-policy-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root);
    let mut original = remote_profile("remote-a", true);
    original["transport"]["connectTimeoutMs"] = Value::from(1_000);
    write_catalog(root, original);
    let captured = route_authority::authority_for(
        &selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap(),
    );

    let mut changed = remote_profile("remote-a", true);
    changed["deadlineMs"] = Value::from(4_000);
    changed["transport"]["connectTimeoutMs"] = Value::from(3_000);
    replace_catalog(root, changed);

    let selected = route_authority::select(
        root,
        &RuntimeConfig::default(),
        &DureBackendRouteV1::Exact {
            authority: captured.clone(),
        },
    )
    .unwrap();
    assert_eq!(route_authority::authority_for(&selected), captured);
}

#[test]
fn folded_ssh_uses_its_own_material_route_and_host_until_withdrawal() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let paths = write_ssh_reference_fixture(root);
    let mut profile = remote_profile("remote-a", true);
    let mut ssh: Value =
        serde_json::from_str(include_str!("../testdata/profile-ssh.json")).unwrap();
    ssh["knownHostsFile"] = json!(paths["__KNOWN_HOSTS_B__"]);
    ssh["identityFile"] = json!(paths["__IDENTITY_B__"]);
    profile["ssh"] = ssh;
    write_catalog_profiles(
        root,
        vec![profile.clone(), remote_profile("remote-b", false)],
    );
    let select = || selected_profile(root, &RuntimeConfig::default(), Some("remote-a"));
    let selected = select().unwrap();
    let references = selected.ssh_references.unwrap();
    assert_eq!(references.known_hosts_file.path, paths["__KNOWN_HOSTS_B__"]);
    assert_eq!(
        references.identity_file.unwrap().path,
        paths["__IDENTITY_B__"]
    );
    assert_eq!(references.ssh_config_alias.as_deref(), Some("build-box"));
    assert_eq!(selected.app_host_id.as_deref(), Some("ssh-build"));
    let catalog = read_catalog(root).unwrap();
    let (links, _) = host_links::profile_links(root, &catalog.profiles);
    assert_eq!(
        links[0]
            .automatic_repin_of("generation-remote-a")
            .unwrap()
            .to_release,
        "0.3.34"
    );
    assert!(links[0].automatic_repin_of("later").is_none());
    assert!(selected_profile(root, &RuntimeConfig::default(), Some("remote-b")).is_ok());

    // Omitted fields stay absent even when the old files are unreadable.
    write_owner_file(&root.join(ssh_route::ROUTES_FILE), b"invalid", false);
    write_owner_file(&root.join(host_links::HOST_LINKS_FILE), b"invalid", false);
    profile["auth"] = json!({"kind": "ssh_agent"});
    profile["ssh"] = json!({"knownHostsFile": paths["__KNOWN_HOSTS_B__"]});
    replace_catalog(root, profile);
    let agent = select().unwrap();
    assert_eq!(agent.app_host_id, None);
    let references = agent.ssh_references.unwrap();
    assert_eq!(references.ssh_config_alias, None);
    assert_eq!(references.identity_file, None);
    std::fs::write(&paths["__KNOWN_HOSTS_B__"], b"# withdrawn\n").unwrap();
    assert_eq!(
        select().unwrap_err().code,
        "backend_transport_host_key_not_pinned"
    );
}

#[test]
fn folded_ssh_refuses_incomplete_or_invalid_records_before_selection() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let mut profile = remote_profile("remote-a", true);
    let ssh = json!({"knownHostsFile": root.join("pins"), "identityFile": root.join("key"), "hostId": "ssh-a"});
    for invalid in [
        Value::Null,
        json!({"knownHostsFile": root.join("pins")}),
        json!({"knownHostsFile": "relative", "identityFile": root.join("key")}),
        json!({"sshConfigAlias": "-bad", "knownHostsFile": root.join("pins"), "identityFile": root.join("key")}),
    ] {
        profile["ssh"] = invalid;
        replace_catalog(root, profile.clone());
        assert_eq!(
            read_catalog(root).unwrap_err().code,
            "backend_transport_profile_invalid"
        );
    }
    profile["ssh"] = ssh.clone();
    let mut other = remote_profile("remote-b", false);
    other["ssh"] = ssh.clone();
    replace_catalog_profiles(root, vec![profile, other]);
    assert!(read_catalog(root).is_err());
    let mut local = local_profile(&root.join("backend.sock"));
    local["ssh"] = ssh;
    replace_catalog(root, local);
    assert!(read_catalog(root).is_err());
}

/// A route names the app SSH Host its profile is linked to, so the app can
/// tell two Hosts at one address apart. The link is no part of which route it
/// is: one written since, or an authority an earlier app saved without a
/// Host, keeps it.
#[test]
fn a_route_names_the_linked_host_and_outlives_a_rewritten_link() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-route-app-host-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let select = || selected_profile(root, &RuntimeConfig::default(), Some("remote-a")).unwrap();
    let link = |host_id: &str| {
        let next = root.join("backend-hosts.next.json");
        let catalog = json!({
            "schemaVersion": 1,
            "kind": "dure.backend_hosts",
            "links": [
                { "profileId": "remote-b", "hostId": "ssh-other" },
                { "profileId": "remote-a", "hostId": host_id },
            ],
        });
        write_owner_file(&next, catalog.to_string().as_bytes(), false);
        std::fs::rename(next, root.join(host_links::HOST_LINKS_FILE)).unwrap();
    };

    let unlinked = select();
    let captured = route_authority::authority_for(&unlinked);
    let target = |selected: &SelectedProfile| {
        serde_json::to_value(route_authority::authority_for(selected)).unwrap()["target"].clone()
    };
    assert!(target(&unlinked).get("appHostId").is_none());
    for host_id in ["ssh-build", "ssh-build-2"] {
        link(host_id);
        let linked = route_authority::select(
            root,
            &RuntimeConfig::default(),
            &DureBackendRouteV1::Exact {
                authority: captured.clone(),
            },
        )
        .unwrap();
        assert_eq!(target(&linked)["appHostId"], host_id);
        assert_eq!(target(&linked)["hostId"], "remote-a");
        assert!(linked.same_connection_identity(&unlinked));
        // As a window holds it: read back with the Host it names.
        let held = route_authority::authority_for(&linked);
        let sent = serde_json::to_value(&held).unwrap();
        assert_eq!(
            serde_json::from_value::<DureBackendRouteAuthorityV1>(sent).unwrap(),
            held
        );
    }

    // A held route still names its profile and its backend: the same profile
    // that reaches another backend refuses it, linked as before or not.
    let held = route_authority::authority_for(&select());
    let mut other_backend = remote_profile("remote-a", true);
    other_backend["expected"]["generation"] = Value::from("generation-other");
    let mut other_computer = remote_profile("remote-a", true);
    other_computer["transport"]["host"] = Value::from("other.example.test");
    for changed in [other_backend, other_computer] {
        replace_catalog(root, changed);
        for authority in [captured.clone(), held.clone()] {
            let error = route_authority::select(
                root,
                &RuntimeConfig::default(),
                &DureBackendRouteV1::Exact { authority },
            )
            .unwrap_err();
            assert_eq!(error.code, "backend_transport_authority_changed");
        }
    }
    replace_catalog(root, remote_profile("remote-a", true));

    // Links this release can't read name no Host, and refuse no request.
    write_owner_file(
        &root.join("backend-hosts.unreadable.json"),
        b"not json",
        false,
    );
    std::fs::rename(
        root.join("backend-hosts.unreadable.json"),
        root.join(host_links::HOST_LINKS_FILE),
    )
    .unwrap();
    assert!(target(&select()).get("appHostId").is_none());
}

#[test]
fn ssh_reference_material_replacement_before_connect_fails_closed() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-material-replace-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let material = root.join("known-hosts");
    let replacement = root.join("known-hosts.next");
    write_owner_file(&material, b"host-a key-a\n", false);
    let error = ssh_references::material_identity_with_hook(material.clone(), || {
        write_owner_file(&replacement, b"host-b key-b\n", false);
        std::fs::rename(&replacement, &material).unwrap();
    })
    .unwrap_err();
    assert_eq!(error.code, "backend_transport_reference_unavailable");
    assert!(!error.message.contains(root.to_str().unwrap()));
}

#[tokio::test]
async fn ssh_reference_replaced_after_selection_fails_before_spawn() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-pre-spawn-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let spawn_log = root.join("spawn.log");
    let fake_ssh = root.join("ssh-fixture");
    write_owner_file(
        &fake_ssh,
        format!(
            "#!/bin/sh\nprintf 'spawned\\n' >> '{}'\nwhile IFS= read -r _line; do :; done\n",
            spawn_log.display()
        )
        .as_bytes(),
        true,
    );
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root, &config, Some("remote-a")).unwrap();
    let known_hosts = &paths["__KNOWN_HOSTS_A__"];
    let replacement = root.join("known-hosts-a.next");
    write_owner_file(&replacement, b"replacement material\n", false);
    std::fs::rename(replacement, known_hosts).unwrap();

    let outcome =
        PersistentConnection::connect(&selected, &config, Instant::now() + Duration::from_secs(2))
            .await;
    let error_code = match outcome {
        Ok(connection) => {
            tokio::time::sleep(Duration::from_millis(100)).await;
            connection.close().await;
            None
        }
        Err(error) => Some(error.code),
    };
    let spawn_count = std::fs::read_to_string(&spawn_log)
        .map(|source| source.lines().count())
        .unwrap_or(0);
    assert_eq!(
        (error_code.as_deref(), spawn_count),
        (Some("backend_transport_reference_unavailable"), 0)
    );
}

#[tokio::test]
async fn ssh_spawn_consumes_the_fd_pinned_material_after_path_replacement() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-pinned-")
        .tempdir_in("/tmp")
        .unwrap();
    let reference_root = temporary
        .path()
        .join("source %h ${DURE_REFERENCE} material");
    std::fs::create_dir(&reference_root).unwrap();
    let root = reference_root.as_path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let original_known_hosts = std::fs::read(&paths["__KNOWN_HOSTS_A__"]).unwrap();
    let original_identity = std::fs::read(&paths["__IDENTITY_A__"]).unwrap();
    let observed_known_hosts = root.join("observed-known-hosts");
    let observed_identity = root.join("observed-identity");
    let observed_known_hosts_path = root.join("observed-known-hosts-path");
    let observed_identity_path = root.join("observed-identity-path");
    let observed_arguments = root.join("observed-arguments");
    let fake_ssh = root.join("ssh-fixture");
    write_owner_file(
        &fake_ssh,
        format!(
            r#"#!/bin/sh
known_hosts_file=''
identity_file=''
printf '%s\n' "$@" > '{}'
for argument in "$@"; do
  case "$argument" in
UserKnownHostsFile=*) known_hosts_file=${{argument#UserKnownHostsFile=}} ;;
IdentityFile=*) identity_file=${{argument#IdentityFile=}} ;;
  esac
done
printf '%s\n' "$known_hosts_file" > '{}'
printf '%s\n' "$identity_file" > '{}'
cat "$known_hosts_file" > '{}'
cat "$identity_file" > '{}'
while IFS= read -r _line; do :; done
"#,
            observed_arguments.display(),
            observed_known_hosts_path.display(),
            observed_identity_path.display(),
            observed_known_hosts.display(),
            observed_identity.display(),
        )
        .as_bytes(),
        true,
    );
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root, &config, Some("remote-a")).unwrap();
    let known_hosts = paths["__KNOWN_HOSTS_A__"].clone();
    let replacement = root.join("known-hosts-a.next");
    let hook_known_hosts = known_hosts.clone();
    let connection = PersistentConnection::connect_with_material_hook(
        &selected,
        &config,
        Instant::now() + Duration::from_secs(2),
        move |opened_path| {
            if opened_path == hook_known_hosts {
                write_owner_file(&replacement, b"replacement material\n", false);
                std::fs::rename(&replacement, &hook_known_hosts).unwrap();
            }
        },
    )
    .await
    .unwrap();
    let observation_deadline = Instant::now() + Duration::from_secs(5);
    while (std::fs::read(&observed_known_hosts).ok().as_deref()
        != Some(original_known_hosts.as_slice())
        || std::fs::read(&observed_identity).ok().as_deref() != Some(original_identity.as_slice()))
        && Instant::now() < observation_deadline
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        std::fs::read(&observed_known_hosts).unwrap(),
        original_known_hosts
    );
    assert_eq!(
        std::fs::read(&observed_identity).unwrap(),
        original_identity
    );
    let pinned_known_hosts = PathBuf::from(
        std::fs::read_to_string(&observed_known_hosts_path)
            .unwrap()
            .trim(),
    );
    let pinned_identity = PathBuf::from(
        std::fs::read_to_string(&observed_identity_path)
            .unwrap()
            .trim(),
    );
    assert_ne!(pinned_known_hosts, known_hosts);
    assert_ne!(pinned_identity, paths["__IDENTITY_A__"]);
    assert_eq!(
        std::fs::metadata(&pinned_known_hosts)
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
    let material_owner = pinned_known_hosts.parent().unwrap().to_path_buf();
    assert!(pinned_identity.starts_with(&material_owner));
    assert_eq!(material_owner.parent(), Some(Path::new("/tmp")));
    assert!(material_owner.to_str().is_some_and(|path| {
        !path.contains('%') && !path.contains('$') && !path.chars().any(char::is_whitespace)
    }));
    let arguments = std::fs::read_to_string(&observed_arguments)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert!(arguments.contains(&"GlobalKnownHostsFile=/dev/null".into()));
    assert!(arguments.contains(&"PreferredAuthentications=publickey".into()));
    assert!(arguments.contains(&"GSSAPIAuthentication=no".into()));
    assert!(arguments.contains(&"HostbasedAuthentication=no".into()));
    assert!(arguments.contains(&"IdentitiesOnly=yes".into()));
    assert_eq!(
        arguments
            .iter()
            .filter(|argument| argument.starts_with("IdentityFile="))
            .collect::<Vec<_>>(),
        vec![&format!("IdentityFile={}", pinned_identity.display())]
    );
    connection.close().await;
    assert!(!material_owner.exists());
}

#[tokio::test]
async fn a_complete_reply_survives_ssh_exiting_before_the_read() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root.path());
    write_catalog(root.path(), remote_profile("remote-a", true));
    let config = RuntimeConfig {
        ssh_command: root.path().join("ssh-fixture"),
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root.path(), &config, Some("remote-a")).unwrap();
    let expected = &selected.profile.expected;
    let reply = response_for(
        &json!({ "requestId": "last" }),
        &expected.backend_id,
        &expected.generation,
    );
    write_owner_file(
        &config.ssh_command,
        format!(
            "#!/bin/sh\nIFS= read -r line || exit 1\nprintf '%s' '{}'\nexit 255\n",
            String::from_utf8(reply).unwrap()
        )
        .as_bytes(),
        true,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let required = &[PERSISTENT_CAPABILITY, "client_view.authority.read"];
    let request = serialize_request(
        &selected,
        "last",
        "client_view.authority.read",
        &json!({
            "schemaVersion": 1,
            "namespace": { "tenantId": "tenant-1", "userId": "user-1", "clientId": "desktop" }
        }),
        required,
        None,
    )
    .unwrap();
    connection.write_request(&request).await.unwrap();
    // The link dropped after the reply reached the pipe, before our task resumed.
    let PersistentConnection::Ssh { child, .. } = &mut connection else {
        unreachable!()
    };
    let status = tokio::time::timeout_at(deadline, child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(255));
    let frame = connection.read_frame().await.unwrap();
    parse_response(&frame, "last", &selected, required).unwrap();
    assert_eq!(
        connection.read_frame().await.unwrap_err().code,
        "backend_transport_ssh_failed"
    );
    // The next request cannot have reached this child.
    let unsent = connection.exchange(b"{}\n", deadline).await.unwrap_err();
    assert_eq!(unsent.code, "backend_transport_ssh_failed");
    assert!(
        unsent
            .unconfirmed_ssh_answer(&selected, "agent_runtime.native.answer_questions")
            .is_none()
    );
    connection.close().await;
}

#[tokio::test]
async fn a_failed_ssh_write_before_the_newline_leaves_the_answer_unsent() {
    use tokio::io::AsyncReadExt as _;

    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root.path());
    write_catalog(root.path(), remote_profile("remote-a", true));
    let config = RuntimeConfig {
        ssh_command: root.path().join("ssh-fixture"),
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root.path(), &config, Some("remote-a")).unwrap();
    write_owner_file(&config.ssh_command, b"#!/bin/sh\nread -r line\n", true);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let PersistentConnection::Ssh { stdin, .. } = &mut connection else {
        unreachable!()
    };
    // A sibling fork can hold the pipe's read end until exec. Give this
    // stream room for the body alone, then break the write of the newline.
    let (writer, mut peer) = tokio::io::duplex(2);
    let child_stdin = std::mem::replace(stdin, Box::new(writer));
    let read_body = async move {
        let mut body = [0; 2];
        tokio::time::timeout_at(deadline, peer.read_exact(&mut body))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&body, b"{}");
        drop(peer);
        drop(child_stdin);
    };
    let (result, ()) = tokio::join!(connection.exchange(b"{}\n", deadline), read_body);
    connection.close().await;
    let error = result.unwrap_err();
    assert_eq!(error.code, "backend_transport_ssh_failed");
    assert_eq!(
        error.message(),
        "the SSH backend request could not be written"
    );
    assert!(error.incomplete_ssh_write);
    assert!(
        error
            .unconfirmed_ssh_answer(&selected, "agent_runtime.native.answer_question")
            .is_none()
    );
}

#[tokio::test]
async fn losing_an_ssh_receipt_after_the_request_line_leaves_each_native_answer_unconfirmed() {
    let endpoint = ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    };
    let selected = ssh_selected(endpoint.clone());
    let error = ended_ssh_script(endpoint, "IFS= read -r line || exit 1\nexit 255").await;
    for operation in [
        "agent_runtime.native.answer_questions",
        "agent_runtime.native.answer_question",
        "agent_runtime.native.answer",
    ] {
        assert_eq!(
            error
                .unconfirmed_ssh_answer(&selected, operation)
                .unwrap()
                .code,
            "agent_runtime_native_answer_unconfirmed"
        );
    }
    assert!(
        error
            .unconfirmed_ssh_answer(&selected, "client_view.authority.read")
            .is_none()
    );
}

/// The server here answers only once it was told that this side is there, and
/// sends a frame in two parts, further apart than the signs of life (#4448).
#[tokio::test]
async fn a_server_is_told_that_this_side_is_there_and_no_frame_is_lost() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-alive-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let fake_ssh = root.join("ssh-fixture");
    let server = b"#!/bin/sh
IFS= read -r _sign
printf '{\"part\":'
sleep 0.5
printf '1}\\n'
while IFS= read -r _sign; do :; done
";
    write_owner_file(&fake_ssh, server, true);
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root, &config, Some("remote-a")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let mut alive = tokio::time::interval(Duration::from_millis(100));
    let frame = connection.read_frame_saying_alive(&mut alive);
    let frame = tokio::time::timeout(Duration::from_secs(10), frame).await;
    assert_eq!(frame.unwrap().unwrap(), b"{\"part\":1}\n");
    connection.close().await;
}

#[tokio::test]
async fn ssh_fd_digest_rejects_same_size_mutation_after_unlink() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-fd-mutation-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = write_ssh_reference_fixture(root);
    write_catalog(root, remote_profile("remote-a", true));
    let spawn_log = root.join("spawn.log");
    let fake_ssh = root.join("ssh-fixture");
    write_owner_file(
        &fake_ssh,
        format!(
            "#!/bin/sh\nprintf 'spawned\\n' >> '{}'\n",
            spawn_log.display()
        )
        .as_bytes(),
        true,
    );
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root, &config, Some("remote-a")).unwrap();
    let known_hosts = paths["__KNOWN_HOSTS_A__"].clone();
    let original_metadata = std::fs::metadata(&known_hosts).unwrap();
    let original_mtime = original_metadata.modified().unwrap();
    let replacement = root.join("known-hosts-a.next");
    write_owner_file(&replacement, b"replacement material\n", false);
    let mutator = OpenOptions::new().write(true).open(&known_hosts).unwrap();
    let hook_known_hosts = known_hosts.clone();

    let outcome = PersistentConnection::connect_with_material_hook(
        &selected,
        &config,
        Instant::now() + Duration::from_secs(2),
        move |opened_path| {
            if opened_path == hook_known_hosts {
                std::fs::rename(&replacement, &hook_known_hosts).unwrap();
                let mutated = b"mutated-material\n";
                assert_eq!(mutated.len() as u64, original_metadata.len());
                mutator.write_all_at(mutated, 0).unwrap();
                mutator.sync_all().unwrap();
                mutator
                    .set_times(std::fs::FileTimes::new().set_modified(original_mtime))
                    .unwrap();
            }
        },
    )
    .await;
    let error_code = match outcome {
        Ok(connection) => {
            tokio::time::sleep(Duration::from_millis(100)).await;
            connection.close().await;
            None
        }
        Err(error) => Some(error.code),
    };
    let spawn_count = std::fs::read_to_string(&spawn_log)
        .map(|source| source.lines().count())
        .unwrap_or(0);
    assert_eq!(
        (error_code.as_deref(), spawn_count),
        (Some("backend_transport_reference_unavailable"), 0)
    );
}

#[test]
fn compatibility_paths_require_an_exact_profile_fence() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-reference-compatibility-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let known_hosts = root.join("known-hosts");
    let identity = root.join("identity");
    write_owner_file(&known_hosts, b"fixture-host key\n", false);
    write_owner_file(&identity, b"fixture-private\n", false);
    write_catalog_profiles(
        root,
        vec![
            remote_profile("remote-a", true),
            remote_profile("remote-b", false),
        ],
    );
    let wrong_fence = RuntimeConfig {
        ssh_reference_profile_override: Some("remote-b".into()),
        known_hosts_override: Some(known_hosts.clone()),
        identity_override: Some(identity.clone()),
        ..RuntimeConfig::default()
    };
    assert_eq!(
        selected_profile(root, &wrong_fence, Some("remote-a"))
            .unwrap_err()
            .code,
        "backend_transport_reference_unavailable"
    );
    let fenced = RuntimeConfig {
        ssh_reference_profile_override: Some("remote-a".into()),
        known_hosts_override: Some(known_hosts),
        identity_override: Some(identity),
        ..RuntimeConfig::default()
    };
    assert!(selected_profile(root, &fenced, Some("remote-a")).is_ok());
    assert_eq!(
        selected_profile(root, &fenced, Some("remote-b"))
            .unwrap_err()
            .code,
        "backend_transport_reference_unavailable"
    );
}

#[test]
fn profile_catalog_is_read_up_to_the_accepted_size() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-backend-profile-catalog-size-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = root.join("backend-profiles.json");
    let mut profile = local_profile(&root.join("backend.sock"));
    // Maximal names make the catalog larger than the 64 KiB older readers took.
    profile["expected"]["capabilities"] = json!(
        (0..MAX_ACCEPTED_BACKEND_CAPABILITIES_V1)
            .map(|index| format!("capability.{index:0>117}"))
            .collect::<Vec<_>>()
    );
    write_catalog(root, profile);
    let size = std::fs::metadata(&catalog).unwrap().len();
    assert!(
        size > 64 * 1024 && size <= MAX_PROFILE_CATALOG_BYTES,
        "{size}"
    );

    let selected = selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap();
    assert_eq!(
        selected.profile.expected.capabilities.len(),
        MAX_ACCEPTED_BACKEND_CAPABILITIES_V1
    );

    let mut oversized = std::fs::read(&catalog).unwrap();
    oversized.resize(MAX_PROFILE_CATALOG_BYTES as usize + 1, b' ');
    std::fs::remove_file(&catalog).unwrap();
    write_owner_file(&catalog, &oversized, false);
    let error = selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap_err();
    assert_eq!(error.code, "backend_transport_profile_untrusted");
}

/// What puts something unreadable where the file at the path is, by name.
type Unreadable = (&'static str, fn(&Path));

/// What can stand where a catalog is expected and not be read. Root reads a file without any permission too, so
/// only another account's run tries that one.
fn unreadable_files() -> Vec<Unreadable> {
    let mut cases: Vec<Unreadable> = vec![
        ("a symlink to a catalog", |path| {
            let target = path.with_extension("elsewhere");
            std::fs::rename(path, &target).unwrap();
            std::os::unix::fs::symlink(target, path).unwrap();
        }),
        ("a symlink to nothing", |path| {
            std::fs::remove_file(path).unwrap();
            std::os::unix::fs::symlink(path.with_extension("nowhere"), path).unwrap();
        }),
    ];
    if unsafe { libc::geteuid() } != 0 {
        cases.push(("a file without permission", |path| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }));
    }
    cases
}

/// What stands at `path`, to tell that a read left it alone.
fn standing(path: &Path) -> (u64, u32, u64, i64) {
    let found = std::fs::symlink_metadata(path).unwrap();
    (found.ino(), found.mode(), found.len(), found.mtime_nsec())
}

/// Only a computer that has no catalog is one without backends (#4302).
#[test]
fn a_catalog_that_is_there_and_cannot_be_read_is_not_a_missing_one() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let code = || {
        let listed = read_catalog(root).unwrap_err().code;
        let selected = selected_profile(root, &RuntimeConfig::default(), Some("local"));
        assert_eq!(selected.unwrap_err().code, listed);
        listed
    };
    assert_eq!(code(), "backend_transport_profile_unavailable");
    assert!(has_no_catalog(root));

    let path = root.join("backend-profiles.json");
    for (name, put) in unreadable_files() {
        write_catalog(root, local_profile(&root.join("backend.sock")));
        put(&path);
        let before = standing(&path);
        assert_eq!(code(), "backend_transport_profile_unreadable", "{name}");
        assert!(!has_no_catalog(root), "{name}");
        assert_eq!(standing(&path), before, "{name}");
        std::fs::remove_file(&path).unwrap();
    }
}

/// A listing goes by the links a missing file has, none, and says when it
/// goes by none because the file can't be read (#4302).
#[test]
fn links_that_cannot_be_read_are_told_from_none_for_the_profiles_that_need_them() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let mut folded = remote_profile("remote-folded", false);
    folded["ssh"] = json!({"knownHostsFile": root.join("pins"), "identityFile": root.join("key")});
    let local = local_profile(&root.join("backend.sock"));
    write_catalog_profiles(root, vec![local, remote_profile("remote-a", false), folded]);
    let profiles = read_catalog(root).unwrap().profiles;
    let by_file: Vec<bool> = profiles.iter().map(host_links::linked_by_file).collect();
    assert_eq!(by_file, [false, true, false]);

    let (links, unread) = host_links::profile_links(root, &profiles);
    assert_eq!((links, unread), (vec![], None));

    let path = root.join(host_links::HOST_LINKS_FILE);
    for (name, put) in unreadable_files() {
        write_owner_file(
            &path,
            br#"{"schemaVersion":1,"kind":"dure.backend_hosts","links":[]}"#,
            false,
        );
        assert_eq!(host_links::profile_links(root, &profiles).1, None);
        put(&path);
        let before = standing(&path);
        let (links, unread) = host_links::profile_links(root, &profiles);
        assert_eq!(links, [], "{name}");
        assert!(unread.is_some(), "{name}");
        assert_eq!(standing(&path), before, "{name}");
        std::fs::remove_file(&path).unwrap();
    }
}

#[test]
fn canonical_profile_maximum_deadline_is_accepted() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-backend-profile-deadline-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = local_profile(&root.join("backend.sock"));
    profile["deadlineMs"] = Value::from(45_000);
    write_catalog(root, profile);

    let selected = selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap();

    assert_eq!(selected.profile.deadline_ms, 45_000);
}

#[tokio::test]
async fn ssh_child_failure_is_typed_as_auth_or_transport_failure() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-persistent-ssh-failure-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let fake_ssh = root.join("ssh-failure");
    write_owner_file(&fake_ssh, b"#!/bin/sh\nexit 255\n", true);
    let known_hosts = root.join("known-hosts");
    write_owner_file(&known_hosts, b"fixture-host key\n", false);
    let selected = SelectedProfile {
        profile: BackendProfile {
            ssh: None,
            id: "remote".into(),
            default: true,
            transport: ProfileTransport::Ssh {
                host: "build.example.test".into(),
                port: 22,
                user: "dure_runner".into(),
                endpoint: ProfileEndpoint::Tcp {
                    host: "127.0.0.1".into(),
                    port: 4681,
                },
                batch_mode: true,
                strict_host_key_checking: "yes".into(),
                connect_timeout_ms: Some(1_000),
            },
            auth: ProfileAuth::SshAgent,
            trust: ProfileTrust::KnownHosts {
                reference: "known-hosts-profile:remote".into(),
            },
            expected: ExpectedBackend {
                backend_id: "remote-backend".into(),
                generation: "remote-v1".into(),
                protocol: ProtocolRange {
                    minimum: ProtocolVersion { major: 1, minor: 0 },
                    maximum: ProtocolVersion { major: 1, minor: 0 },
                },
                capabilities: vec![PERSISTENT_CAPABILITY.into()],
            },
            deadline_ms: 1_000,
        },
        ssh_references: Some(SshReferences {
            known_hosts_file: ssh_references::material_identity_with_hook(known_hosts, || {})
                .unwrap(),
            identity_file: None,
            ssh_config_alias: None,
        }),
        app_host_id: None,
        catalog_profile_ids: BTreeSet::from(["remote".into()]),
    };
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let error = connection.exchange(b"{}\n", deadline).await.unwrap_err();
    assert_eq!(error.code, "backend_transport_ssh_failed");
    connection.close().await;
}

/// What one request over an SSH child that exits with `status` fails with.
async fn ended_ssh(endpoint: ProfileEndpoint, status: &str) -> DureBackendTransportError {
    ended_ssh_script(endpoint, &format!("exit {status}")).await
}

async fn ended_ssh_script(endpoint: ProfileEndpoint, script: &str) -> DureBackendTransportError {
    let temporary = tempfile::Builder::new()
        .prefix("dure-persistent-ssh-ended-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let fake_ssh = root.join("ssh-exit");
    write_owner_file(&fake_ssh, format!("#!/bin/sh\n{script}\n").as_bytes(), true);
    let known_hosts = root.join("known-hosts");
    write_owner_file(&known_hosts, b"fixture-host key\n", false);
    let mut selected = ssh_selected(endpoint);
    selected.app_host_id = Some("my-server".into());
    selected.ssh_references.as_mut().unwrap().known_hosts_file =
        ssh_references::material_identity_with_hook(known_hosts, || {}).unwrap();
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let error = connection.exchange(b"{}\n", deadline).await.unwrap_err();
    connection.close().await;
    error
}

/// `script` run over an `ssh` that runs its command here: what it printed, and
/// the host keys that `ssh` was given.
async fn ran_script(script: &str) -> (Result<String, String>, String) {
    let temporary = tempfile::Builder::new()
        .prefix("dure-ssh-script-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (fake_ssh, pinned) = (root.join("ssh-here"), root.join("pinned"));
    let run_here = format!(
        r#"#!/bin/sh
for each; do
  case "$each" in UserKnownHostsFile=*) cat "${{each#*=}}" > '{}';; esac
done
[ "$each" = 'exec sh -s' ] || exit 9
exec sh -c "$each"
"#,
        pinned.display()
    );
    write_owner_file(&fake_ssh, run_here.as_bytes(), true);
    let known_hosts = root.join("known-hosts");
    write_owner_file(&known_hosts, b"fixture-host key\n", false);
    let mut selected = ssh_selected(ProfileEndpoint::UnixSocket {
        path: "/srv/dure/backend/control-plane.sock".into(),
    });
    selected.ssh_references.as_mut().unwrap().known_hosts_file =
        ssh_references::material_identity_with_hook(known_hosts, || {}).unwrap();
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let key = PinnedKey {
        key_type: "ssh-ed25519".into(),
        blob: "cGlubmVk".into(),
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    let ran = run_script_pinned_to(&selected, &config, deadline, &key, script).await;
    let pinned = std::fs::read_to_string(pinned).unwrap_or_default();
    (ran.map_err(|error| error.code), pinned)
}

#[tokio::test]
async fn a_script_runs_on_the_machine_with_the_pinned_key_alone() {
    let (printed, pinned) = ran_script("read -r line <<'END'\nsaid\nEND\necho \"$line\"\n").await;
    assert_eq!(printed.unwrap(), "said\n");
    assert!(pinned.contains("ssh-ed25519 cGlubmVk"), "{pinned}");
    assert!(!pinned.contains("fixture-host key"), "{pinned}");
    for (script, code) in [
        ("echo said; exit 1\n", "backend_transport_ssh_failed"),
        ("exec sleep 30\n", "backend_transport_timeout"),
    ] {
        assert_eq!(ran_script(script).await.0.unwrap_err(), code);
    }
}

async fn ended_ssh_code(endpoint: ProfileEndpoint, status: &str) -> String {
    ended_ssh(endpoint, status).await.code
}

#[tokio::test]
async fn ssh_drains_stderr_but_only_reports_a_login_refusal_on_status_255() {
    for status in [1, 255] {
        let endpoint = ProfileEndpoint::UnixSocket {
            path: "/srv/dure/backend/control-plane.sock".into(),
        };
        let script = format!(
            "head -c 131072 /dev/zero >&2\n\
            printf '/private/hidden: Permission den' >&2\n\
            printf 'ied (publickey).\\n' >&2\nexit {status}"
        );
        let error = ended_ssh_script(endpoint, &script).await;
        assert_eq!(error.code, "backend_transport_ssh_failed");
        assert_eq!(error.message.contains("Key file"), status == 255);
        assert!(!error.message.contains("hidden"));
        assert_eq!(
            error.details,
            (status == 255).then(|| json!({"login": "denied"}))
        );
        if status == 255 {
            assert!(
                error
                    .message
                    .contains("dure profiles add remote-build --host my-server"),
                "{}",
                error.message
            );
        }
    }
}

#[tokio::test]
async fn a_server_with_another_key_is_told_apart_from_a_lost_connection() {
    for status in [1, 255] {
        let endpoint = ProfileEndpoint::UnixSocket {
            path: "/srv/dure/backend/control-plane.sock".into(),
        };
        // It reads the request first: an answer whose write failed was never
        // delivered, and would leave no doubt.
        let script = format!(
            "IFS= read -r line || exit 1\n\
            printf 'It is hidden.\\nHost key verif' >&2\n\
            printf 'ication failed.\\n' >&2\nexit {status}"
        );
        let error = ended_ssh_script(endpoint, &script).await;
        assert_eq!(error.code, "backend_transport_ssh_failed");
        assert_eq!(
            error.message.contains("isn't the one Dure trusts"),
            status == 255
        );
        assert!(!error.message.contains("hidden"));
        assert!(!error.login_denied());
        assert_eq!(
            error.details,
            (status == 255).then(|| json!({"serverKey": "refused"}))
        );
        // A program that the server's shell starts can say the same, so an
        // answer sent there stays in doubt.
        let selected = ssh_selected(ProfileEndpoint::UnixSocket {
            path: "/srv/dure/backend/control-plane.sock".into(),
        });
        let unconfirmed = error.unconfirmed_ssh_answer(&selected, "agent_runtime.native.answer");
        assert_eq!(unconfirmed.unwrap().message, error.message);
    }
}

#[tokio::test]
async fn the_gateway_status_for_a_replaced_backend_names_it() {
    let gateway = || ProfileEndpoint::UnixSocket {
        path: "/srv/dure/backend/control-plane.sock".into(),
    };
    let replaced = dure_app_protocol::BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1.to_string();
    assert_eq!(
        ended_ssh_code(gateway(), &replaced).await,
        BACKEND_REPLACED_CODE
    );
    // Any other gateway refusal, and that status over a forwarded TCP
    // endpoint, where no gateway runs, stay a failed SSH connection.
    assert_eq!(
        ended_ssh_code(gateway(), "1").await,
        "backend_transport_ssh_failed"
    );
    let forwarded = ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    };
    assert_eq!(
        ended_ssh_code(forwarded, &replaced).await,
        "backend_transport_ssh_failed"
    );
}

#[tokio::test]
async fn a_login_shell_that_found_no_gateway_says_so_on_the_same_failure() {
    let gateway = || ProfileEndpoint::UnixSocket {
        path: "/srv/dure/backend/control-plane.sock".into(),
    };
    let missing = ended_ssh(gateway(), "127").await;
    assert_eq!(missing.code, "backend_transport_ssh_failed");
    assert_eq!(missing.details, Some(json!({ "gateway": "notFound" })));
    // ssh's own failure, a command that can't run, and a forwarded endpoint,
    // where no gateway runs, say nothing of it.
    for status in ["1", "126", "255"] {
        assert_eq!(ended_ssh(gateway(), status).await.details, None, "{status}");
    }
    let forwarded = ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    };
    assert_eq!(ended_ssh(forwarded, "127").await.details, None);
}

#[test]
fn the_same_backend_at_another_generation_was_replaced() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-persistent-replaced-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    write_catalog(root, local_profile(&root.join("backend.sock")));
    let config = RuntimeConfig {
        profile_selector_override: Some("local".into()),
        ..RuntimeConfig::default()
    };
    let selected = selected_profile(root, &config, None).unwrap();
    let answer = |backend_id: &str, generation: &str| {
        let source = response_for(&json!({ "requestId": "request-1" }), backend_id, generation);
        parse_response(&source, "request-1", &selected, &[PERSISTENT_CAPABILITY])
            .unwrap_err()
            .code
    };
    let other_generation = "local-v1-22222222222222222222222222222222";
    assert_eq!(
        answer("dure-local", other_generation),
        BACKEND_REPLACED_CODE
    );
    assert_eq!(
        answer("other-backend", other_generation),
        "backend_transport_handshake_mismatch"
    );
}

#[tokio::test]
async fn malformed_ssh_handshake_retains_material_until_the_child_is_reaped() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-persistent-ssh-handshake-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let known_hosts = root.join("known-hosts");
    write_owner_file(&known_hosts, b"fixture-host key\n", false);
    let material_log = root.join("material.log");
    let pid_log = root.join("pid.log");
    let fake_ssh = root.join("ssh-handshake-failure");
    write_owner_file(
        &fake_ssh,
        format!(
            r#"#!/bin/sh
known_hosts_file=''
for argument in "$@"; do
  case "$argument" in
UserKnownHostsFile=*) known_hosts_file=${{argument#UserKnownHostsFile=}} ;;
  esac
done
printf '%s\n' "$known_hosts_file" > '{}'
printf '%s\n' "$$" > '{}'
while IFS= read -r _line; do
  printf 'not-json\n'
done
"#,
            material_log.display(),
            pid_log.display(),
        )
        .as_bytes(),
        true,
    );
    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    selected.ssh_references.as_mut().unwrap().known_hosts_file =
        ssh_references::material_identity_with_hook(known_hosts, || {}).unwrap();
    let config = RuntimeConfig {
        ssh_command: fake_ssh,
        ..RuntimeConfig::default()
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let response = connection.exchange(b"{}\n", deadline).await.unwrap();
    let error =
        parse_response(&response, "request-1", &selected, &[PERSISTENT_CAPABILITY]).unwrap_err();
    assert_eq!(error.code, "backend_transport_malformed_response");
    let pinned_known_hosts = PathBuf::from(std::fs::read_to_string(&material_log).unwrap().trim());
    let material_owner = pinned_known_hosts.parent().unwrap().to_path_buf();
    let pid = std::fs::read_to_string(&pid_log)
        .unwrap()
        .trim()
        .parse::<i32>()
        .unwrap();
    assert!(material_owner.exists());
    let owner_during_close = material_owner.clone();
    connection
        .close_with_material_hook(move || {
            assert_ne!(
                unsafe { libc::kill(pid, 0) },
                0,
                "SSH material cleanup ran before the exact child was reaped"
            );
            assert!(owner_during_close.exists());
        })
        .await;
    assert!(!material_owner.exists());
}

#[test]
fn strict_ssh_arguments_keep_forwarding_non_interactive() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let references = selected.ssh_references.as_ref().unwrap();
    let arguments = ssh_arguments(
        &selected,
        &references.known_hosts_file.path,
        references
            .identity_file
            .as_ref()
            .map(|identity| identity.path.as_path()),
        None,
    )
    .unwrap();
    // The CLI's backend-ssh-options.mjs is held to the same options.
    let shared: Value =
        serde_json::from_str(include_str!("../testdata/profile-ssh-options.json")).unwrap();
    let shared: Vec<String> = serde_json::from_value(shared["options"].clone()).unwrap();
    assert_eq!(PROFILE_SSH_OPTIONS, shared);
    let fixed: Vec<String> = ["-F", "/dev/null", "-T"]
        .into_iter()
        .map(String::from)
        .chain(
            shared
                .iter()
                .flat_map(|option| ["-o".into(), option.clone()]),
        )
        .collect();
    assert_eq!(arguments[..fixed.len()], fixed);
    assert!(!arguments.iter().any(|arg| arg.starts_with("IdentityFile=")));
    assert!(arguments.contains(&"IdentitiesOnly=no".into()));
    assert!(arguments.contains(&"127.0.0.1:4681".into()));
    assert_eq!(
        arguments.last().map(String::as_str),
        Some("build.example.test")
    );
}

#[test]
fn forwards_an_ipv6_backend_with_a_bracketed_address() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "2001:db8::1".into(),
        port: 4681,
    });
    validate_profile(&selected.profile).unwrap();
    let references = selected.ssh_references.as_ref().unwrap();
    let arguments =
        ssh_arguments(&selected, &references.known_hosts_file.path, None, None).unwrap();
    assert_eq!(
        &arguments[arguments.len() - 4..],
        ["-W", "[2001:db8::1]:4681", "--", "build.example.test"]
    );
}

#[test]
fn strict_ssh_arguments_use_the_fixed_unix_gateway() {
    let selected = ssh_selected(ProfileEndpoint::UnixSocket {
        path: PathBuf::from("/srv/dure/backend/control-plane.sock"),
    });
    let references = selected.ssh_references.as_ref().unwrap();
    let arguments = ssh_arguments(
        &selected,
        &references.known_hosts_file.path,
        references
            .identity_file
            .as_ref()
            .map(|identity| identity.path.as_path()),
        None,
    )
    .unwrap();
    assert!(!arguments.iter().any(|argument| argument == "-W"));
    assert_eq!(
        &arguments[arguments.len() - 7..],
        [
            "build.example.test",
            DURE_CONTROL_PLANE_GATEWAY,
            "gateway",
            "--socket-hex",
            "2f7372762f647572652f6261636b656e642f636f6e74726f6c2d706c616e652e736f636b",
            "--expected-generation",
            "remote-v1",
        ]
    );
}

#[test]
fn a_followed_alias_dials_the_saved_name_through_its_route_command() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let references = selected.ssh_references.as_ref().unwrap();
    let route = "'hmux' ssh-route-stdio --alias 'build-box'";
    let arguments = ssh_arguments(
        &selected,
        &references.known_hosts_file.path,
        None,
        Some(route),
    )
    .unwrap();
    assert!(arguments.windows(2).any(|pair| pair == ["-F", "/dev/null"]));
    assert!(arguments.contains(&"StrictHostKeyChecking=yes".into()));
    assert!(arguments.contains(&format!("ProxyCommand={route}")));
    // The pinned keys are filed under the saved name, which is dialled.
    assert!(
        !arguments
            .iter()
            .any(|argument| argument.starts_with("HostKeyAlias="))
    );
    assert!(arguments.windows(2).any(|pair| pair == ["-p", "22"]));
    assert_eq!(
        arguments.last().map(String::as_str),
        Some("build.example.test")
    );

    let saved = ssh_arguments(&selected, &references.known_hosts_file.path, None, None).unwrap();
    // A route gets a second to say where it stopped before ssh gives up.
    let connect_timeout = |arguments: &[String]| -> u64 {
        let option = arguments
            .iter()
            .find_map(|argument| argument.strip_prefix("ConnectTimeout="));
        option.unwrap().parse().unwrap()
    };
    assert_eq!(connect_timeout(&arguments), connect_timeout(&saved) + 1);
    assert!(
        !saved
            .iter()
            .any(|argument| argument.starts_with("ProxyCommand="))
    );
}

#[test]
fn a_change_to_an_agent_socket_or_default_key_changes_the_login_inputs() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path();
    let ssh = home.join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    let socket = home.join("agent.sock");
    let inputs = || ssh_login_files_at(Some(socket.as_os_str()), Some(home));
    let empty = inputs();
    std::fs::write(ssh.join("unrelated"), "ignored").unwrap();
    assert_eq!(inputs(), empty);
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let agent = inputs();
    assert_ne!(agent, empty);
    std::fs::remove_file(&socket).unwrap();
    let _replacement = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert_ne!(inputs(), agent);
    drop(listener);
    let before = inputs();
    let key = ssh.join("id_ed25519");
    std::fs::write(&key, "key").unwrap();
    let present = inputs();
    assert_ne!(present, before);
    assert_eq!(present, inputs());
    std::fs::write(&key, "changed key").unwrap();
    assert_ne!(present, inputs());
    std::fs::remove_file(&key).unwrap();
    assert_eq!(inputs(), before);
}

#[test]
fn auto_needs_an_agent_socket_or_a_readable_default_key() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    assert!(matches!(selected.profile.auth, ProfileAuth::SshAgent));
    let directory = tempfile::tempdir().unwrap();
    let home = Some(directory.path());
    let socket = directory.path().join("agent.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert!(require_ssh_login_at(&selected, Some(socket.as_os_str()), home).is_ok());
    let file = directory.path().join("not-a-socket");
    std::fs::write(&file, "").unwrap();
    let gone = directory.path().join("gone.sock");
    for missing in [
        None,
        Some(std::ffi::OsStr::new("")),
        Some(file.as_os_str()),
        Some(gone.as_os_str()),
    ] {
        let error = require_ssh_login_at(&selected, missing, home).unwrap_err();
        assert_eq!(error.code, SSH_AGENT_UNAVAILABLE_CODE);
        assert!(error.message.contains("No ssh-agent") && error.message.contains("~/.ssh"));
    }
    let ssh = directory.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    std::fs::create_dir(ssh.join("id_rsa")).unwrap();
    std::fs::write(ssh.join("id_ed25519.pub"), "public").unwrap();
    let key = ssh.join("id_ed25519");
    std::fs::write(&key, "possibly encrypted").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root can read even mode 000.
    if std::fs::File::open(&key).is_err() {
        assert_eq!(
            require_ssh_login_at(&selected, None, home)
                .unwrap_err()
                .code,
            SSH_AGENT_UNAVAILABLE_CODE
        );
    }
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(require_ssh_login_at(&selected, None, home).is_ok());
}

#[test]
fn a_single_request_has_the_same_envelope_without_persistence_and_never_grows_past_the_bound() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let operation = SERVED_ALONE[0];
    let body = json!({"schemaVersion":1,"preview":{"agentId":"worker","conversation":"dm"}});
    let request = serialize_request_alone(&selected, "one", operation, &body, &[]).unwrap();
    assert!(request.0.ends_with(b"\n"));
    let mut regular: Value = serde_json::from_slice(
        &serialize_request(&selected, "one", operation, &body, &[], None).unwrap(),
    )
    .unwrap();
    regular.as_object_mut().unwrap().remove("connection");
    assert!(serde_json::from_slice::<Value>(&request.0).unwrap() == regular);
    assert!(regular["body"] == body);
    let scoped =
        serialize_request_alone_in_scope(&selected, "one", operation, &body, &[], Some("chosen"))
            .unwrap();
    regular["expected"]["scopeId"] = json!("chosen");
    assert!(serde_json::from_slice::<Value>(&scoped.0).unwrap() == regular);
    let large = json!({"value":"x".repeat(MAX_REQUEST_BYTES)});
    assert!(serialize_request_alone(&selected, "two", operation, &large, &[]).is_err());
}
