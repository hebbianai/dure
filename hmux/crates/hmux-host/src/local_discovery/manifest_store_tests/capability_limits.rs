use super::*;
use crate::local_protocol::MAX_ADVERTISED_CAPABILITIES_V1;

/// What a discovery reader enforced before readers accepted more (#2037).
const OLDER_READER_MAX_CAPABILITIES: usize = 64;

fn capabilities(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("capability_{index}_v1"))
        .collect()
}

fn starting_listing(count: usize) -> StartingManifest {
    let mut manifest = starting("host-1");
    manifest.common.capabilities = capabilities(count).into();
    manifest
}

fn ready_listing(count: usize) -> ReadyManifest {
    let mut manifest = ready("host-1");
    manifest.common.capabilities = capabilities(count).into();
    manifest
}

fn exited_listing(count: usize) -> ExitedManifest {
    let mut manifest = exited("host-1");
    manifest.common.capabilities = capabilities(count).into();
    manifest
}

#[test]
fn a_host_creates_no_session_listing_more_than_older_readers_accept() {
    let refused = TempDir::new().unwrap();
    let session_refused = session(&refused);
    let lock = session_refused.acquire_lifetime_lock().unwrap();
    let past = MAX_ADVERTISED_CAPABILITIES_V1 + 1;
    assert!(matches!(
        session_refused.publish_starting(&lock, starting_listing(past)),
        Err(DiscoveryError::ManifestValidation(ManifestValidationError::TooMany {
            field: "capabilities",
            actual,
            maximum: MAX_ADVERTISED_CAPABILITIES_V1,
        })) if actual == past
    ));
    assert_eq!(session_refused.read_manifest_if_present().unwrap(), None);

    let created = TempDir::new().unwrap();
    let session_created = session(&created);
    let lock = session_created.acquire_lifetime_lock().unwrap();
    session_created
        .publish_starting(&lock, starting_listing(MAX_ADVERTISED_CAPABILITIES_V1))
        .unwrap();
}

/// A newer Host that lists more than 64 shares the discovery root with this
/// build's readers and reapers. They read its session and record its exit with
/// the list it chose; a reader that predates #2037 refuses the same manifest.
#[test]
fn a_newer_host_listing_more_than_64_is_read_here_and_refused_by_an_older_reader() {
    let temp = TempDir::new().unwrap();
    let root = DiscoveryRoot::create(temp.path().join("hmux")).unwrap();
    let session = root
        .session(DiscoveryKey::new("workspace", "session", "runner-1", 4).unwrap())
        .unwrap();
    let count = OLDER_READER_MAX_CAPABILITIES + 1;
    let lock = session.acquire_lifetime_lock().unwrap();
    // The newer Host's own creation check allows its list; the store below it
    // is the same.
    session
        .write_manifest(&DiscoveryManifest::Starting(starting_listing(count)))
        .unwrap();
    session.publish_ready(&lock, ready_listing(count)).unwrap();

    let listed = root.list_sessions().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].manifest.common().capabilities.len(), count);

    let older = DiscoveryRoot::open_with_limits(
        root.path(),
        ManifestLimits {
            max_capabilities: OLDER_READER_MAX_CAPABILITIES,
            ..ManifestLimits::default()
        },
    )
    .unwrap();
    let refused = older
        .session(DiscoveryKey::new("workspace", "session", "runner-1", 4).unwrap())
        .unwrap()
        .read_manifest();
    assert!(matches!(
        refused,
        Err(DiscoveryError::ManifestValidation(ManifestValidationError::TooMany {
            field: "capabilities",
            actual,
            maximum: OLDER_READER_MAX_CAPABILITIES,
        })) if actual == count
    ));

    session
        .publish_exited(&lock, exited_listing(count))
        .unwrap();
    assert_eq!(
        session.read_manifest().unwrap(),
        DiscoveryManifest::Exited(exited_listing(count))
    );
}
