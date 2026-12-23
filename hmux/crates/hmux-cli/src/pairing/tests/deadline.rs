use super::*;

#[derive(Default)]
struct SlowFleet {
    started: Mutex<Vec<String>>,
    mutated: Mutex<Vec<String>>,
}

impl AuthorizedKeyInstaller for SlowFleet {
    fn install(
        &self,
        host: &InventoryHost,
        _entry: &str,
        deadline: Option<Instant>,
        before_mutation: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Result<bool, String> {
        self.started.lock().unwrap().push(host.id.clone());
        if host.id == "slow" {
            std::thread::sleep(deadline.unwrap().saturating_duration_since(Instant::now()));
        }
        before_mutation("SHA256:fixture-endpoint")?;
        self.mutated.lock().unwrap().push(host.id.clone());
        Ok(true)
    }
}

fn complete_with_deadline(
    hosts: &[InventoryHost],
    installer: &impl AuthorizedKeyInstaller,
    deadline: Instant,
) -> (PairingResponse, DeviceRegistryLease, tempfile::TempDir) {
    let now = SystemTime::now();
    let mut session = PairingSession::new(PairingToken::generate(), now, Duration::from_secs(120));
    let request = signed_request(session.token(), "phone", &phone_public_key());
    let verified = verify_request(&mut session, &request, now, deadline)
        .unwrap_or_else(|_| panic!("the phone proved its token"));
    let directory = tempfile::tempdir().unwrap();
    let mut registry =
        DeviceRegistry::acquire(directory.path().join("devices.json"), None).unwrap();
    let response = complete_after_lease(
        &session,
        hosts,
        PairingTerms {
            forced_command: entry::DEFAULT_FORCED_COMMAND,
            device_id: None,
        },
        installer,
        &mut registry,
        verified,
        now,
    );
    (response, registry, directory)
}

#[test]
fn an_expired_exchange_cannot_begin_even_while_its_qr_remains_valid() {
    let installer = SlowFleet::default();
    let (response, registry, _directory) = complete_with_deadline(
        &[remote_host("later", "later server")],
        &installer,
        Instant::now(),
    );
    assert!(
        installer.mutated.lock().unwrap().is_empty(),
        "an expired exchange installed a key after its waiting phone timed out"
    );
    assert_eq!(refusal(&response).reason, "pairing_deadline_elapsed");
    assert!(registry.devices().is_empty());
}

#[test]
fn one_slow_host_cannot_reset_the_remaining_fleet_budget() {
    let installer = SlowFleet::default();
    let hosts = [
        remote_host("ready", "ready server"),
        remote_host("slow", "slow server"),
        remote_host("later", "later server"),
    ];
    let (response, registry, _directory) =
        complete_with_deadline(&hosts, &installer, Instant::now() + Duration::from_secs(1));
    assert_eq!(
        *installer.mutated.lock().unwrap(),
        ["ready"],
        "a timed-out host or a later host must not mutate the fleet"
    );
    assert_eq!(*installer.started.lock().unwrap(), ["ready", "slow"]);
    assert_eq!(refusal(&response).reason, PAIRING_DEADLINE_ELAPSED);
    let record = &registry.devices()[0];
    assert_eq!(record.hosts.len(), 3, "partial installs remain revocable");
    assert!(record.hosts[0].installed);
    assert!(record.hosts[1..].iter().all(|host| {
        !host.installed && host.failure.as_deref() == Some(PAIRING_DEADLINE_ELAPSED)
    }));
}

#[test]
fn the_phone_and_laptop_observe_timeout_after_a_partial_fleet_install() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("devices.json");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let now = SystemTime::now();
    let mut session = PairingSession::new(PairingToken::generate(), now, Duration::from_secs(120));
    let mut request = signed_request(session.token(), "phone", &phone_public_key());
    request.push(b'\n');
    let installer = SlowFleet::default();
    std::thread::scope(|scope| {
        let laptop = scope.spawn(|| {
            let (stream, _) = listener.accept().unwrap();
            connection::handle_connection(
                stream,
                &mut session,
                &[
                    remote_host("ready", "ready"),
                    remote_host("slow", "slow"),
                    remote_host("later", "later"),
                ],
                PairingTerms {
                    forced_command: entry::DEFAULT_FORCED_COMMAND,
                    device_id: None,
                },
                &installer,
                &path,
                Instant::now() + Duration::from_secs(1),
            )
        });
        let mut phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        phone
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        phone.write_all(&request).unwrap();
        let mut raw = Vec::new();
        BufReader::new(phone).read_until(b'\n', &mut raw).unwrap();
        let response: PairingResponse = serde_json::from_slice(&raw).unwrap();
        assert_eq!(refusal(&response).reason, PAIRING_DEADLINE_ELAPSED);
        assert!(
            laptop
                .join()
                .unwrap()
                .unwrap_err()
                .contains(PAIRING_DEADLINE_ELAPSED)
        );
    });
    assert_eq!(*installer.mutated.lock().unwrap(), ["ready"]);
    assert_eq!(*installer.started.lock().unwrap(), ["ready", "slow"]);
    let registry = DeviceRegistry::load(path).unwrap();
    assert_eq!(
        registry.devices()[0]
            .hosts
            .iter()
            .filter(|host| host.installed)
            .count(),
        1
    );
}

/// The registry lease wait gives up at the exchange's deadline instead of
/// starting a budget of its own. The lease is released a second after that
/// deadline by the holder's clock, so a wait that honours the deadline gives
/// up on any runner, however slow, and one that waited on takes the lease.
#[test]
fn the_registry_lease_wait_consumes_the_same_exchange_budget() {
    /// How long after the waiter's deadline the holder releases the lease,
    /// which leaves a waiter that looked at its deadline just before it
    /// time to reach its try at the lock.
    const RELEASE_AFTER_DEADLINE: Duration = Duration::from_secs(1);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("devices.json");
    let lease = DeviceRegistry::acquire(path.clone(), None).unwrap();
    let deadline = Instant::now() + Duration::from_millis(100);
    let release = std::thread::spawn(move || {
        let release_at = deadline + RELEASE_AFTER_DEADLINE;
        while Instant::now() < release_at {
            std::thread::sleep(release_at.saturating_duration_since(Instant::now()));
        }
        drop(lease);
    });
    let result = DeviceRegistry::acquire(path.clone(), Some(deadline));
    release.join().unwrap();
    assert_eq!(
        result.map(drop).unwrap_err().0,
        PAIRING_DEADLINE_ELAPSED,
        "the registry lease wait outlived the exchange's deadline"
    );
    assert!(
        DeviceRegistry::acquire(path, None)
            .unwrap()
            .devices()
            .is_empty()
    );
}
