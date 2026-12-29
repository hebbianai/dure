use super::*;
use dure_phone_hub::identity::TEAM_SERVER_ID_FILE;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

/// A desktop app's identity as it keeps it today: certificate, server ID, one
/// paired phone, and the record of a hub with its relay on.
fn app_identity(app_data: &Path) -> (HubCertificate, String, String) {
    let certificate = identity::load_or_create_certificate(app_data).unwrap();
    let server_id = identity::load_or_create_server_id(app_data).unwrap();
    let token = DeviceRegistry::new(app_data)
        .register("phone".into())
        .unwrap()
        .token;
    fs::write(
        app_data.join(RECORD),
        r#"{"hub_autostart_version":1,"address":"192.168.0.7","relay_endpoint":"relay.example:8787"}"#,
    )
    .unwrap();
    (certificate, server_id, token)
}

/// The released app's channel, as owner of a home.
fn stable() -> HomeOwner {
    HomeOwner::App("stable".into())
}

fn hosted(home: &HubHome, lock: &HostLock) -> HostedIdentity {
    match home.state(lock) {
        HomeState::Hosted(hosted) => *hosted,
        HomeState::Absent => panic!("the home is absent"),
        HomeState::Broken(detail) => panic!("the home is broken: {detail}"),
    }
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_apps_identity_moves_whole_and_phones_keep_their_pin_and_token() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    let (certificate, server_id, token) = app_identity(app_data.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();

    assert!(matches!(home.state(&lock), HomeState::Absent));
    assert_eq!(
        home.adopt(&lock, app_data.path(), "stable").unwrap(),
        Adoption::Moved
    );

    let hosted = hosted(&home, &lock);
    assert_eq!(hosted.certificate.fingerprint(), certificate.fingerprint());
    assert_eq!(hosted.server_id, server_id);
    let devices = hosted.registry.load().unwrap();
    assert!(identity::authenticate(&token, &devices).is_some());
    let record = hosted.record.clone().expect("the record moved");
    assert_eq!(record.relay_endpoint.as_deref(), Some("relay.example:8787"));
    assert_eq!(record.owner_channel, "stable");
    assert!(!hosted.copied);

    #[cfg(unix)]
    assert_eq!(mode(&home.directory()), 0o700);
    #[cfg(windows)]
    dure_private_files::assert_owner_directory(&home.directory()).unwrap();
    for file in IDENTITY_FILES.iter().chain([&RECORD]) {
        #[cfg(unix)]
        assert_eq!(mode(&home.directory().join(file)), 0o600, "{file}");
        #[cfg(windows)]
        dure_private_files::assert_owner_regular_file(&home.directory().join(file)).unwrap();
        assert!(!app_data.path().join(file).exists(), "{file} stayed");
        assert!(
            app_data
                .path()
                .join(format!("{file}{MOVED_SUFFIX}"))
                .exists(),
            "{file} was not kept under a name no app loads"
        );
    }
    assert!(!dure_home.path().join(STAGING_DIRECTORY).exists());
}

/// The app revokes a phone while the move starts. The move waits for what the
/// revoke writes: a list from before it would bring the phone back.
#[test]
fn a_revoke_that_races_the_move_never_brings_the_phone_back() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    let (_, _, token) = app_identity(app_data.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    let app = DeviceRegistry::new(app_data.path());
    // The revoke has its lock, and has not written yet.
    let revoking = app.writer().unwrap();

    std::thread::scope(|scope| {
        let moving = scope.spawn(|| home.adopt(&lock, app_data.path(), "stable").unwrap());
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !moving.is_finished(),
            "the move did not wait for the revoke"
        );
        fs::write(
            app_data.path().join(DEVICES),
            r#"{"hub_devices_version":1,"devices":[]}"#,
        )
        .unwrap();
        drop(revoking);
        assert_eq!(moving.join().unwrap(), Adoption::Moved);
    });

    let devices = hosted(&home, &lock).registry.load().unwrap();
    assert!(identity::authenticate(&token, &devices).is_none());
    assert!(app.load().unwrap().is_empty());
}

#[test]
fn an_app_without_an_identity_moves_nothing() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();

    assert_eq!(
        home.adopt(&lock, app_data.path(), "stable").unwrap(),
        Adoption::NothingToMove
    );
    assert!(matches!(home.state(&lock), HomeState::Absent));
}

/// A second move, or one finishing after a crash between the home's rename
/// and the app copies' renames, only renames what is left.
#[test]
fn moving_the_same_identity_again_only_renames_the_apps_copies() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    app_identity(app_data.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.adopt(&lock, app_data.path(), "stable").unwrap();
    // As if the crash came before the app's copies were renamed.
    for file in IDENTITY_FILES.iter().chain([&RECORD]) {
        let moved = app_data.path().join(format!("{file}{MOVED_SUFFIX}"));
        fs::rename(&moved, app_data.path().join(file)).unwrap();
    }

    assert_eq!(
        home.adopt(&lock, app_data.path(), "stable").unwrap(),
        Adoption::AlreadyHere
    );
    assert!(!app_data.path().join(CERTIFICATE_FILE).exists());
    assert_eq!(
        home.adopt(&lock, app_data.path(), "stable").unwrap(),
        Adoption::AlreadyHere
    );
}

#[test]
fn a_home_holding_another_identity_is_never_overwritten() {
    let dure_home = crate::fixture_files::private_root();
    let first_app = crate::fixture_files::private_root();
    let second_app = crate::fixture_files::private_root();
    let (first, _, _) = app_identity(first_app.path());
    let (second, _, _) = app_identity(second_app.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.adopt(&lock, first_app.path(), "stable").unwrap();

    assert_eq!(
        home.adopt(&lock, second_app.path(), "stable").unwrap(),
        Adoption::Conflict {
            home_fingerprint: first.fingerprint(),
            app_fingerprint: second.fingerprint(),
        }
    );
    assert_eq!(
        hosted(&home, &lock).certificate.fingerprint(),
        first.fingerprint()
    );
    assert!(
        second_app.path().join(CERTIFICATE_FILE).exists(),
        "both are kept"
    );
}

#[test]
fn a_home_missing_a_file_is_reported_and_never_minted_again() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    app_identity(app_data.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.adopt(&lock, app_data.path(), "stable").unwrap();
    fs::remove_file(home.directory().join(KEY)).unwrap();

    let HomeState::Broken(detail) = home.state(&lock) else {
        panic!("a home without its key opened");
    };
    assert!(detail.contains(KEY), "{detail}");
    assert!(!home.directory().join(KEY).exists(), "the key was minted");
}

/// A backup or a migrated copy of `DURE_HOME` opens, but restores nothing
/// on its own: its record names the directory it was written in.
#[test]
fn a_copied_home_does_not_take_the_relay_route_on_its_own() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    app_identity(app_data.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.adopt(&lock, app_data.path(), "stable").unwrap();

    let copied_home = crate::fixture_files::private_root();
    let copy = HubHome::in_dure_home(copied_home.path());
    dure_private_files::create_private_directory(&copy.directory()).unwrap();
    for file in IDENTITY_FILES.iter().chain([&RECORD]) {
        fs::copy(home.directory().join(file), copy.directory().join(file)).unwrap();
    }
    let copy_lock = copy.lock_host_in_test();

    let copied = hosted(&copy, &copy_lock);
    assert!(copied.copied);
    assert!(copied.record.is_none());
}

/// The record as it was written before the volume got another device number,
/// as macOS may give it one at the next boot.
fn renumber(home: &HubHome) {
    let path = home.directory().join(RECORD);
    let bytes = private_record::read(&path).unwrap().unwrap();
    let mut record: HostRecord = serde_json::from_slice(&bytes).unwrap();
    record.home.device = record.home.device.wrapping_add(1);
    private_record::write(&path, &record).unwrap();
}

/// After a reboot this folder is still the one its record was written in: its
/// phones keep their way to it, and Start over still remembers it.
#[test]
fn a_home_whose_volume_was_renumbered_is_no_copy() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.create(&lock, &stable()).unwrap();
    let here = hosted(&home, &lock);
    let relay = Some("relay.example:8787".to_string());
    home.remember_relay(&lock, &here, relay.clone(), &stable())
        .unwrap();
    renumber(&home);

    let after = hosted(&home, &lock);
    assert!(!after.copied);
    assert_eq!(after.record.unwrap().relay_endpoint, relay);

    let fingerprint = after.certificate.fingerprint();
    fs::write(home.directory().join(KEY), b"broken").unwrap();
    home.start_over(&lock, &stable()).unwrap();
    assert_eq!(home.retired(&lock), [fingerprint]);
}

#[test]
fn a_staging_directory_left_by_a_crash_does_not_stop_the_move() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    app_identity(app_data.path());
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    let staging = dure_home.path().join(STAGING_DIRECTORY);
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join(CERTIFICATE_FILE), b"half").unwrap();

    assert_eq!(
        home.adopt(&lock, app_data.path(), "stable").unwrap(),
        Adoption::Moved
    );
    assert!(!staging.exists());
}

/// A second host is told the identity is held, at once and as often as it
/// asks, until the first lets go; then it holds it.
#[test]
fn a_second_host_holds_the_identity_once_the_first_lets_go() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let first = home.lock_host_in_test();

    let second = HubHome::in_dure_home(dure_home.path());
    for _ in 0..2 {
        assert!(
            second.try_lock_host().unwrap().is_none(),
            "two hosts held the identity at once"
        );
    }
    drop(first);
    second.lock_host_in_test();
}

#[test]
fn a_first_identity_is_minted_only_where_none_is() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();

    home.create(&lock, &stable()).unwrap();
    let minted = hosted(&home, &lock);
    assert!(minted.registry.load().unwrap().is_empty());
    assert_eq!(
        minted
            .record
            .as_ref()
            .map(|record| record.relay_endpoint.clone()),
        Some(None)
    );
    assert!(!dure_home.path().join(MINTING_DIRECTORY).exists());

    assert!(
        home.create(&lock, &stable()).is_err(),
        "a second identity was minted"
    );
    assert_eq!(
        hosted(&home, &lock).certificate.fingerprint(),
        minted.certificate.fingerprint()
    );
}

/// The team organizations' name at the relay belongs to the backend's home.
/// An identity moved from the app brings none, even one the app's directory
/// holds, and the home makes its own.
#[test]
fn an_identity_moved_from_the_app_brings_no_team_name() {
    let dure_home = crate::fixture_files::private_root();
    let app_data = crate::fixture_files::private_root();
    app_identity(app_data.path());
    let apps = identity::load_or_create_team_server_id(app_data.path()).unwrap();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();

    home.adopt(&lock, app_data.path(), "stable").unwrap();
    assert!(!home.directory().join(TEAM_SERVER_ID_FILE).exists());
    let own = identity::load_or_create_team_server_id(&hosted(&home, &lock).directory).unwrap();
    assert_ne!(own, apps);
    assert_eq!(
        identity::load_team_server_id(app_data.path()).unwrap(),
        apps,
        "the app's directory was changed"
    );
}

/// Starting over takes the team name away with the certificate: every
/// member's pin breaks with it anyway, and a new identity is no continuation
/// of the old one. The old name stays beside it, with the rest.
#[test]
fn starting_over_takes_the_team_name_away_with_the_certificate() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.create(&lock, &stable()).unwrap();
    let team = identity::load_or_create_team_server_id(&home.directory()).unwrap();
    fs::remove_file(home.directory().join(DEVICES)).unwrap();

    home.start_over(&lock, &stable()).unwrap();
    assert!(matches!(
        identity::load_team_server_id(&hosted(&home, &lock).directory),
        Err(IdentityError::Missing(TEAM_SERVER_ID_FILE))
    ));
    let aside = dure_home.path().join(format!("{DIRECTORY}.broken-1"));
    assert_eq!(identity::load_team_server_id(&aside).unwrap(), team);
}

/// Starting over remembers the identity it set aside, by its certificate
/// alone, and nothing when that can't be read: only these prove that this
/// home once hosted a team organization founded at them.
#[test]
fn starting_over_remembers_the_identity_it_set_aside() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.create(&lock, &stable()).unwrap();
    assert!(home.retired(&lock).is_empty());
    let first = identity::load_certificate(&home.directory())
        .unwrap()
        .fingerprint();
    // Broken by its key: the certificate still says which it was.
    fs::remove_file(home.directory().join(KEY)).unwrap();
    home.start_over(&lock, &stable()).unwrap();
    let second = identity::load_certificate(&home.directory())
        .unwrap()
        .fingerprint();
    assert_ne!(first, second);
    assert_eq!(home.retired(&lock), [first.as_str()]);
    // Broken by its certificate: nothing says which it was.
    fs::remove_file(home.directory().join(CERTIFICATE_FILE)).unwrap();
    home.start_over(&lock, &stable()).unwrap();
    assert_eq!(home.retired(&lock), [first.as_str()]);
    // Owner-only, and kept beside the home, not in it.
    let retired = dure_home.path().join(RETIRED);
    #[cfg(unix)]
    assert_eq!(mode(&retired), 0o600);
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(&retired).unwrap();
    // One that can't be read proves nothing.
    fs::write(&retired, b"{").unwrap();
    assert!(home.retired(&lock).is_empty());
}

/// Starting over a home that is a link to another channel's home, or a copy
/// of one, sets it aside and remembers nothing of its identity: this home
/// never hosted it. The other home is left as it is.
#[test]
fn starting_over_remembers_nothing_of_a_home_it_did_not_install() {
    let other = crate::fixture_files::private_root();
    let theirs = HubHome::in_dure_home(other.path());
    let their_lock = theirs.lock_host_in_test();
    theirs
        .create(&their_lock, &HomeOwner::App("beta".into()))
        .unwrap();
    #[cfg(unix)]
    {
        let their_certificate = fs::read(theirs.directory().join(CERTIFICATE_FILE)).unwrap();

        // A link to it: not a home of its own.
        let linked = crate::fixture_files::private_root();
        let home = HubHome::in_dure_home(linked.path());
        let lock = home.lock_host_in_test();
        std::os::unix::fs::symlink(theirs.directory(), home.directory()).unwrap();
        assert!(matches!(home.state(&lock), HomeState::Broken(_)));
        home.start_over(&lock, &stable()).unwrap();
        assert!(home.retired(&lock).is_empty());
        assert!(matches!(home.state(&lock), HomeState::Hosted(_)));
        assert_eq!(
            fs::read(theirs.directory().join(CERTIFICATE_FILE)).unwrap(),
            their_certificate
        );
        assert!(matches!(theirs.state(&their_lock), HomeState::Hosted(_)));
    }

    // A copy of it without its key: its record names the home it came from.
    let copied = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(copied.path());
    let lock = home.lock_host_in_test();
    dure_private_files::create_private_directory(&home.directory()).unwrap();
    for file in [CERTIFICATE_FILE, SERVER_ID, DEVICES, RECORD] {
        let to = home.directory().join(file);
        crate::fixture_files::write_private(&to, fs::read(theirs.directory().join(file)).unwrap());
    }
    assert!(matches!(home.state(&lock), HomeState::Broken(_)));
    home.start_over(&lock, &stable()).unwrap();
    assert!(home.retired(&lock).is_empty());
}

/// A list of the identities set aside that can't be read is never written
/// over, and Start over makes the new home all the same.
#[test]
fn starting_over_never_writes_over_a_list_it_cannot_read() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.create(&lock, &stable()).unwrap();
    fs::remove_file(home.directory().join(KEY)).unwrap();
    home.start_over(&lock, &stable()).unwrap();
    let first = home.retired(&lock);
    assert_eq!(first.len(), 1);
    let retired = dure_home.path().join(RETIRED);
    let kept = fs::read(&retired).unwrap();
    // Loosened by something else: unreadable as a private record.
    dure_backend_client::test_support::for_everyone(&retired);
    fs::remove_file(home.directory().join(KEY)).unwrap();
    home.start_over(&lock, &stable()).unwrap();
    assert!(matches!(home.state(&lock), HomeState::Hosted(_)));
    assert_eq!(fs::read(&retired).unwrap(), kept);
    #[cfg(unix)]
    fs::set_permissions(&retired, fs::Permissions::from_mode(0o600)).unwrap();
    #[cfg(windows)]
    crate::private_record::write_bytes(&retired, &kept).unwrap();
    assert_eq!(home.retired(&lock), first);
}

/// A full Host's own hub's home names no app channel, so no app attaches as
/// its screen. A backend that predates it reads the record all the same, as
/// a home nobody's app owns. It stays the Host's whoever turns it on later,
/// and Start over begins the Host's again.
#[test]
fn a_hosts_own_hub_is_nobodys_apps_home() {
    let dure_home = crate::fixture_files::private_root();
    let home = HubHome::in_dure_home(dure_home.path());
    let lock = home.lock_host_in_test();
    home.create(&lock, &HomeOwner::Host).unwrap();
    let record = hosted(&home, &lock).record.expect("a record");
    assert_eq!(record.owner(), HomeOwner::Host);
    assert_eq!(record.owner().screen_channel(), None);
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(home.directory().join(RECORD)).unwrap()).unwrap();
    assert_eq!(written["owner_channel"], HOST_OWNER);

    let here = hosted(&home, &lock);
    let relay = Some("relay.example:8787".to_string());
    let kept = home
        .remember_relay(&lock, &here, relay.clone(), &stable())
        .unwrap();
    assert_eq!(
        (kept.owner(), kept.relay_endpoint),
        (HomeOwner::Host, relay)
    );

    fs::write(home.directory().join(KEY), b"broken").unwrap();
    home.start_over(&lock, &HomeOwner::Host).unwrap();
    assert_eq!(
        hosted(&home, &lock).record.expect("a record").owner(),
        HomeOwner::Host
    );
    assert_eq!(stable().screen_channel(), Some("stable"));
}
