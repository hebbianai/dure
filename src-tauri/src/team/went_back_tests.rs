//! A host that went back (`went_back.rs`): what the app decides, sends and
//! tells.

use dure_team::identity::LogHead;

use super::super::test_host::Organization;
use super::start_delay;

/// Apps that decide in the same second begin apart: the delay comes from
/// the device's key, and stays the same for one decision.
#[test]
fn the_start_is_spread_by_the_device() {
    let first = Organization::new();
    let second = Organization::new();
    let organization = first.id();
    let head = first.head();
    let mine = start_delay(&first.member.kept.joined().device_key, organization, head);
    assert_eq!(
        mine,
        start_delay(&first.member.kept.joined().device_key, organization, head)
    );
    let theirs = start_delay(&second.member.kept.joined().device_key, organization, head);
    assert_ne!(mine, theirs);
    assert!(mine < std::time::Duration::from_secs(30));
    assert_ne!(
        mine,
        start_delay(
            &first.member.kept.joined().device_key,
            organization,
            LogHead::START
        )
    );
}
