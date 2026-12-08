//! The contract's worked example, which its author computed without any of
//! this code.

use super::input::sha256;
use super::*;
use crate::id::{ClientId, DeviceId, InviteId, OrgId, PrincipalId, ResourceId};

fn key(hex: &str) -> PublicKey {
    PublicKey::parse(hex).expect("a key")
}

fn organization() -> OrgId {
    OrgId::new("org-harbor").expect("valid")
}

#[test]
fn the_commitment_and_the_code_are_the_contract_s() {
    let joiner = JoinerKeys {
        invite: InviteId::new("inv-7f3a").expect("valid"),
        person_key: key("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"),
        device_key: key("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"),
        random: Random::new([0x11; 32]),
    };
    assert_eq!(
        joiner.commitment().to_string(),
        "4c397913f05c67cdfd5f5a6dcd1dd27d8d68deb70567a67f9804ddfc60ee28ea"
    );
    let code = JoinCode::of(
        &HostFingerprint::new(sha256(b"example host certificate")),
        &organization(),
        &key("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
        &joiner,
        &Random::new([0x22; 32]),
    );
    assert_eq!(code.to_string(), "575597");
}

#[test]
fn a_message_is_signed_over_the_contract_s_bytes() {
    let name = |device: &str, client_id: &str| MessageName {
        device: DeviceId::new(device).expect("valid"),
        client_id: ClientId::new(client_id).expect("valid"),
    };
    let person = |id: &str| PrincipalId::new(id).expect("valid");
    let (posted, root) = (name("mdev-theo1", "c-0001"), name("mdev-mina1", "c-0042"));
    let conversation = ResourceId::new("cnv-general").expect("valid");
    let mentions = [person("prn-mina"), person("prn-ada")];
    let top_level = Written {
        name: &posted,
        conversation: &conversation,
        thread_root: None,
        sent_at_ms: 1_796_700_000_000,
        body: "Shipping at 3.\nOK?",
        mentions: &mentions,
    };
    let reply = Written {
        thread_root: Some(&root),
        mentions: &[],
        ..top_level
    };
    for (written, expected) in [
        (
            top_level,
            "003a8f3fc2c0dc582d663004c8eab83c46581e73e0623dc842695720678ca3c6",
        ),
        (
            reply,
            "39a4bcc7898aae7cb33ee7b9edf4b7717bc0a90ccb0769873aacd6118eda55c8",
        ),
    ] {
        let input = written
            .signing_input(&organization(), &Version::posted(posted.device.clone()))
            .expect("a message as it was posted");
        // Printed as a key is: lowercase hexadecimal.
        assert_eq!(PublicKey::new(input.digest()).to_string(), expected);
    }
}
