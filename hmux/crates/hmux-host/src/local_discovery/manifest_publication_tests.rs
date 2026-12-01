use super::*;

#[test]
fn current_manifest_reads_converge_during_native_publication() {
    use std::sync::Barrier;
    use std::thread;

    const READERS: usize = 2;
    const ROUNDS: usize = 64;
    const READS_PER_ROUND: usize = 32;

    let temp = TempDir::new().unwrap();
    let discovery = session(&temp);
    let lock = discovery.acquire_lifetime_lock().unwrap();
    discovery
        .publish_starting(&lock, standalone_starting("host-1"))
        .unwrap();
    discovery
        .publish_ready(&lock, standalone_ready("host-1"))
        .unwrap();
    let generation = discovery.read_manifest().unwrap().generation();
    let barrier = Barrier::new(READERS + 1);

    thread::scope(|scope| {
        let observer = &discovery;
        let rendezvous = &barrier;
        let readers = (0..READERS)
            .map(|_| {
                scope.spawn(move || {
                    let mut successful_reads = 0;
                    let mut first_error = None;
                    for round in 0..ROUNDS {
                        rendezvous.wait();
                        for _ in 0..READS_PER_ROUND {
                            match observer.read_manifest() {
                                Ok(DiscoveryManifest::Ready(ready))
                                    if ready.common.host_instance_id == "host-1"
                                        && ready.terminal_epoch == "terminal-1" =>
                                {
                                    successful_reads += 1;
                                }
                                Ok(_) => {
                                    first_error.get_or_insert_with(|| {
                                        format!("round {round}: changed lifecycle or generation")
                                    });
                                }
                                Err(error) => {
                                    first_error
                                        .get_or_insert_with(|| format!("round {round}: {error}"));
                                }
                            }
                        }
                        rendezvous.wait();
                    }
                    (successful_reads, first_error)
                })
            })
            .collect::<Vec<_>>();

        // Overlap real publication with reads, retaining the first failure even
        // when a later open succeeds. Complete every round before asserting so
        // an ordinary I/O error cannot strand a reader at the rendezvous.
        let mut publication_error = None;
        for round in 0..ROUNDS {
            barrier.wait();
            let policy = SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 {
                grace_period_ms: SessionRetirementPolicy::MIN_GRACE_PERIOD_MS
                    + u64::try_from(round).unwrap(),
            };
            if let Err(error) =
                discovery.update_ready_retirement_policy(&lock, &generation, Some(policy))
            {
                publication_error.get_or_insert_with(|| format!("round {round}: {error}"));
            }
            barrier.wait();
        }
        let observations = readers
            .into_iter()
            .map(|reader| reader.join().expect("manifest reader panicked"))
            .collect::<Vec<_>>();
        assert!(
            publication_error.is_none() && observations.iter().all(|(_, error)| error.is_none()),
            "publication={publication_error:?}; readers={observations:?}",
        );
    });
}
