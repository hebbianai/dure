use super::*;

fn harbor() -> OrgId {
    OrgId::new(format!("org-{}", "5a".repeat(16))).unwrap()
}

fn device(name: &str) -> DeviceId {
    DeviceId::new(name).unwrap()
}

const NOW: i64 = 1_700_000_000_000;

fn mina() -> Vec<u8> {
    let principal = dure_team::id::PrincipalId::new("prn-mina").unwrap();
    watcher(&harbor(), &principal, Some(&device("mdev-mina")))
}

/// A cursor opens for the watcher it was sealed for, and for nobody
/// else: not another device, person or organization, another host, nor
/// one changed by a byte.
#[test]
fn a_cursor_opens_only_for_its_watcher() {
    let key = CursorKey::new();
    let cursor = key.seal_for(&mina(), 42, NOW);
    assert_eq!(key.open_for(&mina(), &cursor), Some((42, NOW)));

    let theo = dure_team::id::PrincipalId::new("prn-theo").unwrap();
    let mina_s = dure_team::id::PrincipalId::new("prn-mina").unwrap();
    let cove = OrgId::new(format!("org-{}", "c0".repeat(16))).unwrap();
    let others = [
        watcher(&harbor(), &mina_s, Some(&device("mdev-theo"))),
        watcher(&harbor(), &theo, Some(&device("mdev-mina"))),
        watcher(&harbor(), &mina_s, None),
        watcher(&cove, &mina_s, Some(&device("mdev-mina"))),
    ];
    for other in &others {
        assert_eq!(key.open_for(other, &cursor), None);
    }
    assert_eq!(CursorKey::new().open_for(&mina(), &cursor), None);
    let text = String::from(cursor.clone());
    for at in [0, 2, 30, text.len() - 1] {
        let mut changed = text.clone().into_bytes();
        changed[at] = if changed[at] == b'0' { b'1' } else { b'0' };
        let changed = Cursor::new(String::from_utf8(changed).unwrap()).unwrap();
        assert_eq!(key.open_for(&mina(), &changed), None, "byte {at}");
    }
    let forged = Cursor::new("not a cursor of this host's").unwrap();
    assert_eq!(key.open_for(&mina(), &forged), None);
}

/// A cursor shows nothing of what it holds: every one is as long, and
/// two that hold the same position look nothing alike.
#[test]
fn a_cursor_shows_nothing_of_its_position() {
    let key = CursorKey::new();
    let early = String::from(key.seal_for(&mina(), 1, NOW));
    let late = String::from(key.seal_for(&mina(), u64::MAX, NOW));
    let again = String::from(key.seal_for(&mina(), 1, NOW));
    assert_eq!(early.len(), CURSOR_BYTES * 2);
    assert_eq!(late.len(), early.len());
    assert_ne!(early, again, "a fresh nonce each time");
    // Nothing past the version byte is the same in two seals of one
    // position, beyond what chance allows.
    let alike = early
        .bytes()
        .zip(again.bytes())
        .skip(2)
        .filter(|(a, b)| a == b)
        .count();
    assert!(alike < early.len() / 4, "{alike} hex digits alike");
}
