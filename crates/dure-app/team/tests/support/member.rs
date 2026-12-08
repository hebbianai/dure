//! People with keys, for what only someone with a device of their own does:
//! making an organization, joining one and leaving it.

use dure_team::host::{Caller, Founding, NewDevice, Newcomer};
use dure_team::id::{DeviceId, Handle, PrincipalId};
use dure_team::identity::PublicKey;
use dure_team::policy::{Attested, Context};
use dure_team::principal::{DeviceKind, Keystore};

use super::world::NOW;

/// A key of its own for each `name`. Nothing here signs with it.
pub fn key(name: &str) -> PublicKey {
    let mut bytes = [0; 32];
    for (index, byte) in name.bytes().enumerate() {
        bytes[index % 32] ^= byte.rotate_left((index / 32) as u32);
    }
    PublicKey::new(bytes)
}

pub fn handle(name: &str) -> Handle {
    Handle::new(name).expect("a handle")
}

/// Someone on a desktop app whose keystore binds its keys.
pub fn newcomer(name: &str, display_name: &str) -> Newcomer {
    Newcomer {
        handle: handle(name),
        display_name: display_name.to_string(),
        key: key(&format!("{name} person")),
        device: NewDevice {
            key: key(&format!("{name} device")),
            kind: DeviceKind::Desktop,
            keystore: Keystore::Bound,
        },
    }
}

pub fn founding(name: &str, owner: Newcomer) -> Founding {
    Founding {
        name: name.to_string(),
        owner,
    }
}

/// A person's caller on a device of theirs, and what it proved.
pub fn on_device(person: &PrincipalId, device: &DeviceId, attested: Attested) -> Caller {
    Caller {
        principal: person.clone(),
        device: Some(device.clone()),
        home: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested,
        },
    }
}
